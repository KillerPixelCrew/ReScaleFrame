// SPDX-License-Identifier: MIT
//! The Runtime's Vulkan host for an engine integration that owns its device and WSI
//! (`rescaleframe/native_vulkan_host.h`): settings and their reconstruction generation, provider
//! admission from the session's capability facts (Auto resolved by the Runtime's adapter policy),
//! the FG presenter the engine's WSI owner creates, the SR session with its retirement rules, the
//! frame capture and the status record. One lock is the session's guard and serializes every
//! borrowed engine and Runtime object; Runtime capture calls from nested SDK WSI skip it while it
//! is held. `creation.rs` is the resolver the engine creates its instance and devices through.

use crate::fg_choice::{rsf_fg_default_backend, rsf_fg_select_auto_backend};
use crate::sr_prepare::{Preparation, defer};
use crate::sys::*;
use crate::vulkan_fsr4_fg::rsf_fsr4gvk_probe;
use crate::vulkan_sr_session::{
    Session, linked, rsf_core_srvk_session_close, rsf_core_srvk_session_plan,
    rsf_core_srvk_session_retire,
};
use ash::vk;
use creation::{DeviceReceipt, VkFunction, VkProc};
use rsf_game_sys::backend_result;
use rsf_game_sys::ffi_util::{ascii_wide, checked, lock_or_recover, wide};
use rsf_game_sys::vendor_paths::VendorPaths;
use rsf_game_sys::win32::typed_export;
use rsf_game_sys::{
    RSF_FG_BACKEND_AUTO, RSF_FG_BACKEND_DLSS, RSF_FG_BACKEND_FSR3, RSF_FG_BACKEND_FSR4,
    RSF_FG_BACKEND_XESS, RSF_FG_OFF, RSF_FRAME_FLAG_RESET, RSF_GAME_FRAME_ABI_VERSION,
    RSF_GAME_RENDER_FINAL_SCENE, RSF_GAME_RENDER_RESET, RSF_GAME_RENDER_SR, RSF_REFLEX_OFF,
    RSF_SCREEN_FLIGHT, RSF_SCREEN_GAMEPLAY, RSF_SR_AUTO, RSF_SR_DLSS, RSF_SR_FSR3, RSF_SR_FSR4,
    RSF_SR_NONE, RSF_SR_SPATIAL, RSF_SR_STUAA, RSF_SR_XESS, rsf_frame_record, rsf_game_log_fn,
};
use std::ffi::{CStr, CString, c_int, c_void};
use std::mem::size_of_val;
use std::ptr;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{LazyLock, Mutex, MutexGuard, OnceLock};
use windows_sys::Win32::System::LibraryLoader::{LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};

mod capture;
mod creation;

type Handle = *mut c_void;
type Settings = rsf_vkhost_settings;
type Status = rsf_vkhost_status;
const SHADER_READ: u32 = 5;
const TRANSFER_DST: u32 = 7;
const PRESENT_LAYOUT: u32 = 1_000_001_002;
/// The first registered window message; the PCL ping message is one when Streamline bound it.
const REGISTERED_MESSAGE: u32 = 0xc000;
/// Logged refusals per session: rejected passes, FSR4 dispatch failures and input refusals.
const DIAGNOSTIC_LIMIT: u32 = 4;
/// The Vulkan SR providers, and with them the Vulkan frame dump (both need the Vulkan headers).
const SR_BUILT: bool = cfg!(feature = "ffx-vk");

/// A Vulkan handle from the pointer-sized word the records carry.
fn handle<H: vk::Handle>(pointer: *mut c_void) -> H {
    H::from_raw(pointer.addr() as u64)
}

/// The settings a session starts from; the sharpening request is empty.
fn default_settings() -> Settings {
    Settings {
        struct_size: size_of::<Settings>() as u32,
        abi_version: RSF_VKHOST_SETTINGS_ABI_VERSION,
        sr_backend: RSF_SR_AUTO,
        quality: 1,
        dlss_preset: 0,
        fg_backend: RSF_FG_BACKEND_AUTO,
        fg_mode: RSF_FG_OFF,
        generated_frames: 1,
        latency_mode: RSF_REFLEX_OFF,
        frame_limit_us: 0,
        gameplay: 1,
        ..Default::default()
    }
}

/// The settings whose change retires the SR session.
fn reconstruction_key(settings: &Settings) -> (u32, u32, u32) {
    (settings.sr_backend, settings.quality, settings.dlss_preset)
}

fn fg_enabled(settings: &Settings, screen: u32) -> bool {
    settings.fg_mode != RSF_FG_OFF
        && settings.gameplay != 0
        && matches!(screen, RSF_SCREEN_FLIGHT | RSF_SCREEN_GAMEPLAY)
}

fn status_header() -> Status {
    Status {
        struct_size: size_of::<Status>() as u32,
        abi_version: RSF_VKHOST_ABI_VERSION,
        ..Default::default()
    }
}

#[derive(Default)]
struct State {
    settings: Settings,
    generation: u64,
    status: Status,
    /// The engine's primary window as `rsf_vkhost_window` last reported it, admitted or not: the
    /// FG presenter's host window and the FSR4 and XeSS FG precondition. Null from each start.
    primary_window: Handle,
    frame: u64,
    explicit: bool,
    directory: CString,
    streamline: CString,
    fsr4: CString,
    intel: Vec<u16>,
    log: rsf_game_log_fn,
    log_user: Handle,
    resolver: Option<VkProc>,
    presenter: *mut rsf_fgvk,
    /// The presenter's device borrows; never a runtime directory.
    graphics: rsf_srvk_setup,
    shutdown_pending: bool,
    graph_handoff: bool,
    /// The engine opens no native secondary window unless it reports one.
    embedded_windows: bool,
    /// The engine reported a native secondary window's WSI this session.
    secondary_window: bool,
    streamline_ready: bool,
    capture: capture::Capture,
    /// The Runtime SR session and the request it was opened for.
    sr: *mut Session,
    /// The last open succeeded; a session kept after a failed open is retired next pass.
    sr_ready: bool,
    /// The engine device and its proc the session was opened on, kept for retirement.
    sr_device: Handle,
    sr_device_proc: Option<VkProc>,
    sr_generation: u64,
    sr_backend: u32,
    diagnostics: u32,
    /// The FSR or XeSS session a worker is opening and the request it is for; sessions opened for
    /// requests since superseded, closed here once their workers finish; and the request whose
    /// opening was refused with its result, which is not tried again.
    preparing: Option<(Request, Preparation<Staged>)>,
    retiring: Vec<Preparation<Staged>>,
    // The engine's recording-begin callback proves the previous use of that command buffer
    // completed. An old session stays alive until all recordings that referenced it retire.
    sr_commands: Vec<Handle>,
    submitted_sessions: Vec<RecordedSession>,
    refused: Option<(Request, i32)>,
}

struct RecordedSession {
    session: *mut Session,
    commands: Vec<Handle>,
}

// Device, presenter and logger borrows have engine lifetimes; the lock serializes their users.
unsafe impl Send for State {}

static ACTIVE: AtomicBool = AtomicBool::new(false);
static STATE: LazyLock<Mutex<State>> = LazyLock::new(|| {
    Mutex::new(State {
        settings: default_settings(),
        generation: 1,
        status: status_header(),
        ..Default::default()
    })
});

fn state() -> MutexGuard<'static, State> {
    lock_or_recover(&STATE)
}

fn booted() -> bool {
    ACTIVE.load(Ordering::Acquire)
}

impl State {
    fn log(&self, message: &CStr) {
        if let Some(logger) = self.log {
            unsafe { logger(self.log_user, message.as_ptr()) };
        }
    }

    fn log_text(&self, message: String) {
        if let Ok(message) = CString::new(message) {
            self.log(&message);
        }
    }

    fn presenter_backend(&self) -> u32 {
        let mut backend = 0;
        if !self.presenter.is_null() {
            let _ = unsafe { rsf_fgvk_backend(self.presenter, &mut backend) };
        }
        backend
    }

    /// The SR providers this session can serve on the device of `receipt`: DLSS needs the
    /// Streamline session started with DLSS SR and FG; XeSS the device created with the XeSS
    /// requirements; FSR4 its build, the engine's graph lease capability and the interop device.
    /// FSR3 and STUAA are always served.
    fn sr_choices(&self, receipt: &DeviceReceipt) -> u32 {
        let fsr4 = cfg!(feature = "fsr4-vk") && self.graph_handoff && receipt.interop;
        choice(true, RSF_SR_FSR3)
            | choice(self.streamline_ready, RSF_SR_DLSS)
            | choice(receipt.xess, RSF_SR_XESS)
            | choice(fsr4, RSF_SR_FSR4)
            | choice(true, RSF_SR_STUAA)
    }

    /// The FG providers offered to Auto: FSR3; XeSS with its build, the interop device and the
    /// primary window; DLSS-G with the Streamline session while no native secondary window can be
    /// in use (`auto_without_dlssg`). FSR4 FG needs a provider probe that Auto does not trigger.
    fn fg_choices(&self, receipt: &DeviceReceipt) -> u32 {
        let xess =
            cfg!(feature = "xess-fg-vk") && receipt.interop && !self.primary_window.is_null();
        let dlss = self.streamline_ready && !self.auto_without_dlssg();
        choice(true, RSF_FG_BACKEND_FSR3)
            | choice(xess, RSF_FG_BACKEND_XESS)
            | choice(dlss, RSF_FG_BACKEND_DLSS)
    }

    /// A DLSS-G presenter that coexisted with a native secondary window ends the process with an
    /// access violation in vkDestroyDevice (docs/research/godot-vulkan-dlss-fg.md, root cause
    /// open), and Auto's presenter exists with FG off, so Auto passes over DLSS-G unless the engine
    /// embeds its secondary windows and has reported none. An explicit DLSS-G request stands.
    fn auto_without_dlssg(&self) -> bool {
        !self.embedded_windows || self.secondary_window
    }

    /// `settings`' SR and FG providers with Auto resolved by the Runtime's adapter policy among
    /// the providers this session can serve on the device of `receipt`. Without adapter facts
    /// vendor and software are zero, the Runtime's unknown adapter.
    fn providers(&self, settings: &Settings, receipt: &DeviceReceipt) -> (u32, u32) {
        let adapter = receipt.adapter.unwrap_or_default();
        let sr = match settings.sr_backend {
            RSF_SR_AUTO => crate::rsf_gpu_select_sr_backend(
                adapter.vendor,
                adapter.software,
                self.sr_choices(receipt),
            ),
            backend => backend,
        };
        let fg = match settings.fg_backend {
            RSF_FG_BACKEND_AUTO => rsf_fg_select_auto_backend(
                rsf_fg_default_backend(adapter.vendor, adapter.software),
                self.fg_choices(receipt),
            ),
            backend => backend,
        };
        (sr, fg)
    }

    /// Device readiness and provider refusals, in the order they are checked. The FSR4 FG probe
    /// and the presenter capacity are asked only when reached.
    fn admit(&self, value: &Settings) -> bool {
        let receipt = creation::render_receipt();
        // DLSS admission is still verified by its live provider at evaluation.
        if matches!(value.sr_backend, RSF_SR_XESS | RSF_SR_FSR4)
            && self.sr_choices(&receipt) & choice(true, value.sr_backend) == 0
        {
            return false;
        }
        let selected = self.providers(value, &receipt).1;
        if !matches!(
            selected,
            RSF_FG_BACKEND_DLSS | RSF_FG_BACKEND_FSR3 | RSF_FG_BACKEND_FSR4 | RSF_FG_BACKEND_XESS
        ) {
            return false;
        }
        let presenter = !self.presenter.is_null();
        if selected == RSF_FG_BACKEND_FSR4 {
            if !cfg!(feature = "fsr4-fg-vk") {
                return false;
            }
            if !presenter
                || !receipt.interop
                || self.primary_window.is_null()
                || value.generated_frames != 1
            {
                return false;
            }
            // Refuse before asking the engine to retire its working WSI owner.
            let setup = rsf_srvk_setup {
                runtime_directory_utf8: self.fsr4.as_ptr(),
                ..self.graphics
            };
            let mut info = rsf_fsr4fg_info {
                struct_size: size_of::<rsf_fsr4fg_info>() as u32,
                abi_version: RSF_FSR4FG_BRIDGE_ABI_VERSION,
                ..Default::default()
            };
            if unsafe { rsf_fsr4gvk_probe(&setup, &mut info) } != backend_result::OK
                || info.max_generated < 1
            {
                return false;
            }
        }
        if selected == RSF_FG_BACKEND_XESS
            && self.fg_choices(&receipt) & choice(true, selected) == 0
        {
            return false;
        }
        if value.fg_mode != 0
            && (!presenter || (selected == RSF_FG_BACKEND_FSR3 && value.generated_frames != 1))
        {
            return false;
        }
        if value.fg_mode != 0 && self.presenter_backend() == selected {
            let mut maximum = 0;
            if unsafe { rsf_fgvk_max_generated(self.presenter, &mut maximum) } != backend_result::OK
                || value.generated_frames > maximum
            {
                return false;
            }
        }
        true
    }

    /// After a presenter drain, wait for the device before asking the Runtime to close the SR
    /// session.
    fn retire(&mut self) -> bool {
        if self.sr.is_null() && self.submitted_sessions.is_empty() {
            return true;
        }
        let wait = self.sr_device_proc.and_then(|get| {
            // Win64 Vulkan dispatch uses PFN_vkVoidFunction as its transport.
            unsafe {
                std::mem::transmute::<Option<VkFunction>, Option<vk::PFN_vkDeviceWaitIdle>>(get(
                    self.sr_device,
                    c"vkDeviceWaitIdle".as_ptr(),
                ))
            }
        });
        if wait.is_none_or(|wait| unsafe { wait(handle(self.sr_device)) } != vk::Result::SUCCESS) {
            return false;
        }
        self.submitted_sessions.retain(|old| unsafe {
            rsf_core_srvk_session_close(old.session) != backend_result::OK
        });
        if !self.submitted_sessions.is_empty()
            || (!self.sr.is_null()
                && unsafe { rsf_core_srvk_session_close(self.sr) } != backend_result::OK)
        {
            return false;
        }
        self.sr_commands.clear();
        self.sr = ptr::null_mut();
        self.sr_ready = false;
        true
    }

    fn replace_on_device(&mut self) {
        self.submitted_sessions.push(RecordedSession {
            session: std::mem::replace(&mut self.sr, ptr::null_mut()),
            commands: std::mem::take(&mut self.sr_commands),
        });
        self.sr_ready = false;
        self.reap_recordings(ptr::null_mut());
    }

    fn reap_recordings(&mut self, commands: Handle) {
        self.submitted_sessions.retain_mut(|old| {
            if let Some(i) = old
                .commands
                .iter()
                .position(|&recorded| recorded == commands)
            {
                unsafe { rsf_core_srvk_session_retire(old.session, commands) };
                old.commands.swap_remove(i);
            }
            !old.commands.is_empty()
                || unsafe { rsf_core_srvk_session_close(old.session) } != backend_result::OK
        });
    }

    /// Retires the current session after its frames: the presenter's drain, then retire().
    fn retire_current(&mut self) -> bool {
        (self.presenter.is_null()
            || unsafe { rsf_fgvk_drain(self.presenter) } == backend_result::OK)
            && self.retire()
    }

    /// Waits for every worker opening a session and closes what they built. A Vulkan device holds
    /// no reference a worker could keep, so none may still run when the engine can destroy it.
    fn join_preparations(&mut self) {
        if let Some((_, preparation)) = self.preparing.take() {
            drop(preparation.wait());
        }
        for preparation in std::mem::take(&mut self.retiring) {
            drop(preparation.wait());
        }
        self.refused = None;
    }

    /// Counts one refusal against the session's budget; whether it may still be logged.
    fn spend(&mut self) -> bool {
        let within = self.diagnostics < DIAGNOSTIC_LIMIT;
        self.diagnostics = self.diagnostics.wrapping_add(1);
        within
    }

    /// The final image of a Present for an armed frame dump. `owner` is the presenter whose
    /// images are presented, or null for the engine's own swapchain.
    fn capture_present(
        &mut self,
        owner: *mut rsf_fgvk,
        info: *const c_void,
        result: i32,
        begin: bool,
    ) {
        if !SR_BUILT {
            return;
        }
        let armed = unsafe { rsf_input_dump_requested() } != 0;
        unsafe { rsf_input_dump_poll() };
        if !armed || info.is_null() || !self.capture.can_present() || self.frame == 0 {
            return;
        }
        let (session, backend, frame) =
            (self.status.session_id, self.settings.sr_backend, self.frame);
        if self
            .capture
            .present(owner, info, result, begin, session, backend, frame)
        {
            self.log(c"Core frame dump: final Vulkan image could not be read; see the bundle's missing stage.");
        }
    }
}

/// Bit `id` of a Runtime choices mask when `servable`.
fn choice(servable: bool, id: u32) -> u32 {
    if servable { 1 << id } else { 0 }
}

fn system_resolver() -> Option<VkProc> {
    static SYSTEM: OnceLock<Option<VkProc>> = OnceLock::new();
    *SYSTEM.get_or_init(|| {
        const DLL: [u16; 13] = ascii_wide(b"vulkan-1.dll\0");
        // Keep this loader mapped through the engine's late Vulkan destruction.
        let module =
            unsafe { LoadLibraryExW(DLL.as_ptr(), ptr::null_mut(), LOAD_LIBRARY_SEARCH_SYSTEM32) };
        unsafe { typed_export::<VkProc>(module, c"vkGetInstanceProcAddr") }
    })
}

#[unsafe(no_mangle)]
extern "C" fn rsf_vkhost_window(window: Handle) {
    state().primary_window = window;
}

#[unsafe(no_mangle)]
extern "C" fn rsf_vkhost_supported() -> i32 {
    SR_BUILT.into()
}

#[unsafe(no_mangle)]
extern "C" fn rsf_vkhost_booted() -> i32 {
    booted().into()
}

#[unsafe(no_mangle)]
extern "C" fn rsf_vkhost_resolver() -> Option<VkProc> {
    state().resolver
}

#[unsafe(no_mangle)]
extern "C" fn rsf_vkhost_capabilities(flags: u32) -> i32 {
    let mut state = state();
    if booted() || flags & !(RSF_VKHOST_GRAPH_HANDOFF | RSF_VKHOST_EMBEDDED_WINDOWS) != 0 {
        return 0;
    }
    state.graph_handoff = flags & RSF_VKHOST_GRAPH_HANDOFF != 0;
    state.embedded_windows = flags & RSF_VKHOST_EMBEDDED_WINDOWS != 0;
    1
}

/// From then on in this session FG Auto passes over DLSS-G; a presenter it resolved to DLSS-G is
/// recreated at its next acquire.
#[unsafe(no_mangle)]
extern "C" fn rsf_vkhost_secondary_window() {
    state().secondary_window = true;
}

/// The directories, Streamline and XeSS initialization and the creation resolver of a new
/// session. The generation keeps counting across sessions.
///
/// # Safety
/// `setup` is null or a readable record of its stated size whose strings are NUL-terminated.
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_boot(setup: *const rsf_vkhost_setup) -> i32 {
    let Some(setup) = (unsafe { checked(setup) }) else {
        return 0;
    };
    if setup.abi_version != RSF_VKHOST_ABI_VERSION || setup.runtime_directory.is_null() || !SR_BUILT
    {
        return 0;
    }
    let mut state = state();
    if booted() || state.shutdown_pending {
        return 0;
    }
    state.settings = default_settings();
    state.status = status_header();
    state.status.session_id =
        unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() }.wrapping_add(1);
    state.status.fg_result = backend_result::NOT_SUPPORTED;
    state.diagnostics = 0;
    state.primary_window = ptr::null_mut();
    state.secondary_window = false;
    state.frame = 0;
    state.explicit = false;
    state.streamline_ready = false;
    let vendors = VendorPaths::new(unsafe { CStr::from_ptr(setup.runtime_directory) });
    state.directory = vendors.fidelityfx_vulkan;
    state.fsr4 = vendors.fidelityfx;
    state.streamline = vendors.streamline_vulkan;
    state.log = setup.log;
    state.log_user = setup.log_user;
    let latency = rsf_slvk_setup {
        struct_size: size_of::<rsf_slvk_setup>() as u32,
        abi_version: RSF_SLVK_ABI_VERSION,
        runtime_directory_utf8: state.streamline.as_ptr(),
        project_id: setup.project_id,
        features: RSF_SLVK_DLSS_SR | RSF_SLVK_DLSS_FG,
    };
    let latency_result = unsafe { rsf_slvk_initialize(&latency) };
    let xess = vendors.xess;
    let Ok(intel) = xess.to_str() else { return 0 };
    state.intel = wide(intel);
    let xess = rsf_xessvk_setup {
        struct_size: size_of::<rsf_xessvk_setup>() as u32,
        abi_version: RSF_XESSVK_REQUIREMENTS_ABI_VERSION,
        runtime_directory_utf8: xess.as_ptr(),
    };
    let xess_result = unsafe { rsf_xessvk_initialize(&xess) };
    let base =
        if unsafe { rsf_latencyvk_instance_proc(ptr::null_mut(), c"vkCreateInstance".as_ptr()) }
            .is_some()
        {
            Some(rsf_latencyvk_instance_proc as VkProc)
        } else {
            system_resolver()
        };
    state.resolver = creation::resolver(
        base,
        xess_result == backend_result::OK,
        setup.log,
        setup.log_user,
    );
    state.streamline_ready = latency_result == backend_result::OK;
    state.log(if state.streamline_ready {
        c"Vulkan host ready with Streamline Vulkan dispatch and PCL startup."
    } else {
        c"Vulkan host ready. Streamline Vulkan initialization failed; platform latency capabilities are queried at device creation."
    });
    ACTIVE.store(true, Ordering::Release);
    1
}

/// The presenter is disabled and drained, then the SR session retires before the capture, XeSS
/// and SDK stop. A refused step keeps the session booted.
#[unsafe(no_mangle)]
extern "C" fn rsf_vkhost_shutdown() -> c_int {
    let mut state = state();
    if !booted() {
        return 1;
    }
    if !state.presenter.is_null() {
        let _ = unsafe { rsf_fgvk_enable(state.presenter, 0) };
        if unsafe { rsf_fgvk_drain(state.presenter) } != backend_result::OK {
            return 0;
        }
    }
    state.join_preparations();
    if !state.retire() {
        return 0;
    }
    let user = state.capture.user();
    if state.capture.release(user) != backend_result::OK
        || unsafe { rsf_xessvk_shutdown() } != backend_result::OK
    {
        return 0;
    }
    creation::stop();
    // Scene teardown precedes the engine's swapchain destruction; a surviving presenter needs the
    // SDK through swapchain retirement.
    state.shutdown_pending = !state.presenter.is_null();
    if !state.shutdown_pending && unsafe { rsf_latencyvk_shutdown() } != backend_result::OK {
        return 0;
    }
    state.streamline_ready = false;
    state.capture.stop();
    ACTIVE.store(false, Ordering::Release);
    state.status.active_sr = 0;
    state.status.sr_result = backend_result::NOT_READY;
    // The device borrow ends with the session.
    state.sr_device = ptr::null_mut();
    state.sr_device_proc = None;
    unsafe { rsf_input_dump_cancel(state.status.session_id) };
    state.directory = CString::default();
    1
}

/// # Safety
/// `settings` is null or a readable record of its stated size.
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_configure(settings: *const Settings) -> c_int {
    let Some(settings) = (unsafe { checked(settings) }) else {
        return 0;
    };
    let mut state = state();
    if !booted() || !state.admit(settings) {
        return 0;
    }
    if unsafe { rsf_latencyvk_options(settings.latency_mode, settings.frame_limit_us) }
        != backend_result::OK
    {
        return 0;
    }
    if reconstruction_key(&state.settings) != reconstruction_key(settings) {
        state.generation = state.generation.wrapping_add(1);
    }
    state.settings = *settings;
    1
}

// A provider may still be serving an earlier configuration while a worker prepares
// its replacement. Only publish sampling for the requested generation.
fn sampling_plan(state: &State, render: [u32; 2]) -> Option<rsf_game_sys::rsf_game_render_config> {
    let output = [state.status.output_width, state.status.output_height];
    if !state.sr_ready
        || state.shutdown_pending
        || state.generation != state.sr_generation
        || render.into_iter().zip(output).any(|(r, o)| r == 0 || r > o)
    {
        return None;
    }
    Some(rsf_game_sys::rsf_game_render_config::plan(
        true,
        state.sr_backend,
        output,
        render,
    ))
}

/// # Safety
/// `output` is null or a writable record with its capacity in struct_size.
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_render_config(
    output: *mut rsf_game_sys::rsf_game_render_config,
) -> c_int {
    if !unsafe { rsf_game_sys::ffi_util::has_capacity(output) } {
        return 0;
    }
    let state = state();
    if !booted() || state.sr.is_null() || !state.sr_ready || state.shutdown_pending {
        return 0;
    }
    let (mut width, mut height) = (0, 0);
    if unsafe { rsf_core_srvk_session_plan(state.sr, &mut width, &mut height) }
        != backend_result::OK
    {
        return 0;
    }
    let Some(plan) = sampling_plan(&state, [width, height]) else {
        return 0;
    };
    unsafe { output.write(plan) };
    1
}

/// # Safety
/// `output` is null or writable for a settings record.
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_settings_get(output: *mut Settings) -> c_int {
    if output.is_null() {
        return 0;
    }
    unsafe { output.write(state().settings) };
    c_int::from(booted())
}

/// The record with the Streamline Vulkan latency overlay, also when the session is not booted.
///
/// # Safety
/// `output` is null or writable for a status record.
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_status_get(output: *mut Status) -> c_int {
    if output.is_null() {
        return 0;
    }
    let mut value = {
        let state = state();
        let mut value = state.status;
        // The overlay's FG reason when Auto would have chosen DLSS-G.
        let adapter = creation::render_receipt().adapter.unwrap_or_default();
        if state.settings.fg_backend == RSF_FG_BACKEND_AUTO
            && state.streamline_ready
            && state.auto_without_dlssg()
            && rsf_fg_default_backend(adapter.vendor, adapter.software) == RSF_FG_BACKEND_DLSS
        {
            value.reason = RSF_VKHOST_REASON_AUTO_WITHOUT_DLSSG;
        }
        value
    };
    let mut latency = rsf_latencyvk_status {
        struct_size: size_of::<rsf_latencyvk_status>() as u32,
        abi_version: RSF_LATENCYVK_ABI_VERSION,
        ..Default::default()
    };
    if unsafe { rsf_latencyvk_get_status(&mut latency) } == backend_result::OK {
        value.latency_available = latency.low_latency_available;
        value.latency_report_available = latency.report_available;
        value.pcl_available = u32::from(latency.pcl_message >= REGISTERED_MESSAGE);
        value.latency_mode = latency.mode;
        value.sleep_calls = latency.sleep_calls;
        value.marker_calls = latency.marker_calls;
        value.latency_owner = latency.owner;
    }
    unsafe { output.write(value) };
    c_int::from(booted())
}

#[unsafe(no_mangle)]
extern "C" fn rsf_vkhost_render_begin(frame: u64, explicit: u32) {
    if explicit == 0 {
        unsafe { rsf_latencyvk_render(frame) };
    }
    let mut state = state();
    state.frame = frame;
    state.explicit = explicit != 0;
}

/// A native Present the engine issues itself. A nested SDK WSI call is already inside the
/// provider-owned Present, which holds the guard.
#[unsafe(no_mangle)]
extern "C" fn rsf_vkhost_capture_present(info: *const c_void, result: i32, begin: u32) {
    if let Ok(mut state) = STATE.try_lock() {
        state.capture_present(ptr::null_mut(), info, result, begin != 0);
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_create(
    setup: *const rsf_fgvk_setup,
    out: *mut Handle,
    chain: *mut u64,
) -> i32 {
    if !booted() || out.is_null() || chain.is_null() {
        return backend_result::INVALID_ARGUMENT;
    }
    let Some(setup) = (unsafe { checked(setup) }) else {
        return backend_result::INVALID_ARGUMENT;
    };
    let mut state = state();
    if !state.presenter.is_null() {
        return backend_result::NOT_SUPPORTED;
    }
    creation::report_render_device(setup.graphics.device);
    let receipt = creation::render_receipt();
    let requested = state.settings;
    let selected = state.providers(&requested, &receipt).1;
    let mut value = *setup;
    let readable = capture::readable_create(setup);
    if let Some(readable) = readable.as_ref() {
        value.create_info = ptr::from_ref(readable).cast();
        state.capture.setup(&value);
    }
    value.graphics.runtime_directory_utf8 = match selected {
        RSF_FG_BACKEND_DLSS => state.streamline.as_ptr(),
        RSF_FG_BACKEND_FSR4 => state.fsr4.as_ptr(),
        _ => state.directory.as_ptr(),
    };
    let host = rsf_fgvk_host_options {
        struct_size: size_of::<rsf_fgvk_host_options>() as u32,
        abi_version: RSF_FGVK_HOST_ABI_VERSION,
        window: state.primary_window,
        timeline_enabled: u32::from(receipt.interop),
        intel_runtime_directory: state.intel.as_ptr(),
    };
    let mut owner = ptr::null_mut();
    let result = unsafe {
        rsf_fgvk_create_with_host(
            &value,
            selected,
            requested.generated_frames,
            &host,
            &mut owner,
            chain,
        )
    };
    state.presenter = owner;
    unsafe { out.write(owner.cast()) };
    let ready = result == backend_result::OK && !owner.is_null();
    let mut maximum = 0;
    if ready {
        let _ = unsafe { rsf_fgvk_max_generated(owner, &mut maximum) };
        state.graphics = rsf_srvk_setup {
            runtime_directory_utf8: ptr::null(),
            ..setup.graphics
        };
        let _ = unsafe { rsf_latencyvk_presentation(owner.cast()) };
        let _ = unsafe { rsf_latencyvk_options(requested.latency_mode, requested.frame_limit_us) };
    }
    let status = &mut state.status;
    status.fg_available = u32::from(ready);
    status.fg_backend = if ready { selected } else { 0 };
    status.max_generated_frames = maximum;
    let queues = if owner.is_null() { 0 } else { 4 };
    state.log_text(format!(
        "Vulkan host swapchain owner: create={result} reserved queues={queues}"
    ));
    result
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_capture_setup(setup: *const rsf_fgvk_setup) {
    if !booted() {
        return;
    }
    let Some(setup) = (unsafe { checked(setup) }) else {
        return;
    };
    if setup.graphics.instance_proc.is_none() || setup.graphics.device_proc.is_none() {
        return;
    }
    let mut state = state();
    creation::report_render_device(setup.graphics.device);
    state.capture.setup(setup);
}

#[unsafe(no_mangle)]
extern "C" fn rsf_vkhost_capture_release(user: Handle) -> i32 {
    state().capture.release(user)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_images(owner: Handle, count: *mut u32, images: *mut u64) -> i32 {
    unsafe { rsf_fgvk_images(owner.cast(), count, images) }
}

/// A provider change needs the engine to recreate its WSI owner; the Runtime presenter manages
/// guide sizes at retired slot reuse.
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_acquire(
    owner: Handle,
    timeout: u64,
    semaphore: u64,
    fence: u64,
    index: *mut u32,
) -> i32 {
    let state = state();
    let mut backend = 0;
    if unsafe { rsf_fgvk_backend(owner.cast(), &mut backend) } != backend_result::OK {
        return vk::Result::ERROR_INITIALIZATION_FAILED.as_raw();
    }
    if backend
        != state
            .providers(&state.settings, &creation::render_receipt())
            .1
    {
        return vk::Result::ERROR_OUT_OF_DATE_KHR.as_raw();
    }
    unsafe { rsf_fgvk_acquire(owner.cast(), timeout, semaphore, fence, index) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_image_layout(owner: Handle) -> u32 {
    let mut layout = PRESENT_LAYOUT;
    if !owner.is_null() {
        let _ = unsafe { rsf_fgvk_image_layout(owner.cast(), &mut layout) };
    }
    layout
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_present(owner: Handle, info: *const c_void) -> i32 {
    let mut state = state();
    if !state.explicit {
        unsafe { rsf_latencyvk_submit_end(state.frame) };
    }
    state.capture_present(owner.cast(), info, 0, true);
    let result = unsafe { rsf_fgvk_present(owner.cast(), info) };
    state.capture_present(owner.cast(), info, result, false);
    let mut presented = rsf_fgvk_status {
        struct_size: size_of::<rsf_fgvk_status>() as u32,
        abi_version: RSF_FGVK_ABI_VERSION,
        ..Default::default()
    };
    if unsafe { rsf_fgvk_get_status(owner.cast(), &mut presented) } == backend_result::OK {
        let frames = state.settings.generated_frames;
        let status = &mut state.status;
        status.fg_active = presented.enabled;
        status.fg_result = presented.result;
        status.generated_callbacks = presented.generated_callbacks;
        status.generated_frames = if presented.enabled != 0 { frames } else { 0 };
        status.total_presented = presented.last_present_count;
        status.tagged_frames = presented.tagged;
    }
    result
}

#[unsafe(no_mangle)]
extern "C" fn rsf_vkhost_recording_begin(commands: Handle) {
    let mut state = state();
    if SR_BUILT {
        state.capture.retire(commands);
    }
    // The engine reports the recycled recording only after its previous use retired.
    unsafe { rsf_core_srvk_session_retire(state.sr, commands) };
    state.sr_commands.retain(|&recorded| recorded != commands);
    state.reap_recordings(commands);
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_submitted(commands: *const Handle, count: u32) {
    let state = state();
    if !state.presenter.is_null() {
        unsafe { rsf_fgvk_submitted(state.presenter, commands, count) };
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_destroy(owner: Handle) -> i32 {
    let mut state = state();
    let live = owner == state.presenter.cast();
    if live {
        let user = state.capture.user();
        if state.capture.release(user) != backend_result::OK {
            return backend_result::NOT_READY;
        }
    }
    let result = unsafe { rsf_fgvk_destroy(owner.cast()) };
    if result == backend_result::OK && live {
        state.presenter = ptr::null_mut();
        state.graphics = rsf_srvk_setup::default();
        let status = &mut state.status;
        status.fg_available = 0;
        status.fg_active = 0;
        status.fg_backend = 0;
        status.max_generated_frames = 0;
        status.generated_frames = 0;
        if state.shutdown_pending {
            if unsafe { rsf_latencyvk_shutdown() } == backend_result::OK {
                state.shutdown_pending = false;
            } else {
                state.log(c"Vulkan host SDK shutdown refused after owner retirement; retaining the mapped session.");
            }
        }
    }
    result
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_drain(owner: Handle) -> i32 {
    let _state = state();
    unsafe { rsf_fgvk_drain(owner.cast()) }
}

fn image(packet: &rsf_vkhost_packet, value: &rsf_vkhost_image, layout: u32) -> rsf_srvk_image {
    rsf_srvk_image {
        device: packet.device,
        image: value.image,
        format: value.format,
        width: value.width,
        height: value.height,
        layout,
        copy_source: value.copy_source,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_render(commands: Handle, packet: *const rsf_vkhost_packet) -> i32 {
    unsafe { render(commands, packet, None, ptr::null_mut()) }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_vkhost_render_handoff(
    commands: Handle,
    packet: *const rsf_vkhost_packet,
    handoff: *const rsf_fsr4vk_handoff,
    continuation: *mut Handle,
) -> i32 {
    if continuation.is_null() {
        return 0;
    }
    unsafe { continuation.write(commands) };
    let Some(handoff) = (unsafe { checked(handoff) }) else {
        return 0;
    };
    if handoff.abi_version != RSF_SRVK_SPLIT_ABI_VERSION {
        return 0;
    }
    unsafe { render(commands, packet, Some(handoff), continuation) }
}

/// One SR or final-scene pass: the FG recording, then the SR session's evaluation or the
/// Runtime's spatial fallback.
unsafe fn render(
    commands: Handle,
    packet: *const rsf_vkhost_packet,
    handoff: Option<&rsf_fsr4vk_handoff>,
    continuation: *mut Handle,
) -> i32 {
    if !continuation.is_null() {
        unsafe { continuation.write(commands) };
    }
    if !booted() || commands.is_null() {
        return 0;
    }
    let Some(packet) = (unsafe { checked(packet) }) else {
        return 0;
    };
    let pass = &packet.pass;
    if packet.abi_version != RSF_VKHOST_ABI_VERSION
        || packet.device.is_null()
        || packet.instance_proc.is_none()
        || packet.device_proc.is_none()
        || pass.struct_size < size_of_val(pass) as u32
        || !matches!(pass.role, RSF_GAME_RENDER_SR | RSF_GAME_RENDER_FINAL_SCENE)
        || pass.camera_valid == 0
    {
        return 0;
    }
    let mut state = state();
    if rsf_game_sys::depth_domains_requested(&pass.depth_domains) {
        return 0;
    }
    let camera = pass.camera;
    let record = rsf_frame_record {
        struct_size: size_of::<rsf_frame_record>() as u32,
        abi_version: RSF_GAME_FRAME_ABI_VERSION,
        session_id: pass.session_id,
        frame_id: pass.source_frame_id,
        view_id: pass.view_key as u32,
        screen: pass.screen,
        resource_generation: pass.resource_generation,
        camera,
        frame_time_ms: camera.frame_time_seconds * 1000.0,
        render_width: camera.render_width,
        render_height: camera.render_height,
        output_width: camera.output_width,
        output_height: camera.output_height,
        flags: if pass.flags & RSF_GAME_RENDER_RESET != 0 {
            RSF_FRAME_FLAG_RESET
        } else {
            0
        },
        ..Default::default()
    };
    if SR_BUILT {
        let backend = state.settings.sr_backend;
        state.capture.render(commands, packet, record, backend);
    }

    // The FG outcome of this pass: no presenter on this device is not ready.
    let settings = state.settings;
    let enabled = u32::from(fg_enabled(&settings, record.screen));
    let owner = state.presenter;
    let options = if !owner.is_null() && state.graphics.device == packet.device {
        unsafe { rsf_fgvk_enable_options(owner, enabled, settings.generated_frames) }
    } else {
        backend_result::NOT_READY
    };
    let fg_result = if options != backend_result::OK {
        options
    } else {
        let fg = rsf_fgvk_frame {
            struct_size: size_of::<rsf_fgvk_frame>() as u32,
            abi_version: RSF_FGVK_ABI_VERSION,
            record: &record,
            depth: image(packet, &packet.depth, SHADER_READ),
            motion: image(packet, &packet.motion, SHADER_READ),
            hudless: image(packet, &packet.color, SHADER_READ),
            motion_scale_x: -(camera.render_width as f32) * pass.motion_to_uv[0],
            motion_scale_y: -(camera.render_height as f32) * pass.motion_to_uv[1],
        };
        unsafe {
            if pass.role == RSF_GAME_RENDER_SR {
                rsf_fgvk_prepare(owner, commands, &fg)
            } else {
                rsf_fgvk_hudless(owner, commands, &fg)
            }
        }
    };
    state.status.generated_frames = if enabled != 0 && options == backend_result::OK {
        settings.generated_frames
    } else {
        0
    };
    state.status.fg_result = fg_result;
    if pass.role == RSF_GAME_RENDER_FINAL_SCENE {
        return i32::from(fg_result == backend_result::OK);
    }
    let mut sr = Sr {
        state,
        packet,
        handoff,
        continuation,
        commands,
        record: &record,
        plan: [0; 2],
    };
    sr.pass()
}

/// A preparation's own result while it is not a backend result (see `Sr::stage`).
const PENDING: i32 = 1;

/// The backends whose sessions are opened off the recording thread: the FSR and XeSS providers
/// build their pipelines at creation (the FSR4 split by warming its DX12 bridge). DLSS creates its
/// feature at its first evaluate through Streamline, which stays on this thread.
fn prepared(backend: u32) -> bool {
    rsf_game_sys::sampling::backend_jitters(backend)
}

/// What an SR session is opened for; a change to any part retires it.
#[derive(Clone, Copy, PartialEq)]
struct Request {
    backend: u32,
    generation: u64,
    device: usize,
    output: (u32, u32),
}

/// A session a worker opened, or its refusal. Whoever holds it last closes it.
struct Staged {
    result: i32,
    session: *mut Session,
}

// SAFETY: one thread at a time uses the session: the worker that opens it, then the holder.
unsafe impl Send for Staged {}

impl Staged {
    fn into_session(mut self) -> *mut Session {
        std::mem::replace(&mut self.session, ptr::null_mut())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        // It recorded no frame: nothing of the engine's waits on it.
        if !self.session.is_null() {
            let _ = unsafe { rsf_core_srvk_session_close(self.session) };
        }
    }
}

/// What opening a session needs, copied from the pass: the worker runs while the engine moves on.
struct Recipe {
    dlss: Option<Result<Box<crate::vulkan_dlss_sr::Owner>, i32>>,
    setup: rsf_srvk_setup,
    directory: CString,
    fsr4: CString,
    handoff: Option<rsf_fsr4vk_handoff>,
    preset: u32,
}

// SAFETY: the handles are the engine's instance and device, which outlive the worker
// (State::join_preparations), and creating Vulkan objects on a device is free-threaded; the
// session records nothing and submits nothing until the recording thread holds it. The FSR4
// handoff's callback is only called when a frame is recorded.
unsafe impl Send for Recipe {}

impl Recipe {
    fn open(self) -> Staged {
        let Recipe {
            dlss,
            mut setup,
            directory,
            fsr4,
            handoff,
            preset,
        } = self;
        setup.runtime_directory_utf8 = directory.as_ptr();
        let backend = setup.backend;
        let started = std::time::Instant::now();
        let mut session = ptr::null_mut();
        let result = if let Some(dlss) = dlss {
            match dlss.and_then(|owner| crate::vulkan_sr::finish_dlss(owner, setup, preset)) {
                Ok(owner) => {
                    session = linked::prepared_native(owner);
                    backend_result::OK
                }
                Err(result) => result,
            }
        } else {
            unsafe {
                linked::open(
                    &setup,
                    handoff.as_ref().map_or(ptr::null(), ptr::from_ref),
                    fsr4.as_ptr(),
                    preset,
                    &mut session,
                )
            }
        };
        defer(
            format!(
                "Vulkan SR backend {backend} session prepared in {:.0} ms (result {result})",
                started.elapsed().as_secs_f64() * 1000.0
            )
            .as_bytes(),
        );
        Staged { result, session }
    }
}

/// The SR section of one pass, under the guard. Every outcome is reported to the status record/// once.
struct Sr<'a> {
    state: MutexGuard<'static, State>,
    packet: &'a rsf_vkhost_packet,
    handoff: Option<&'a rsf_fsr4vk_handoff>,
    continuation: *mut Handle,
    /// The command buffer recording continues on.
    commands: Handle,
    record: &'a rsf_frame_record,
    plan: [u32; 2],
}

impl Sr<'_> {
    fn pass(&mut self) -> c_int {
        let settings = self.state.settings;
        let receipt = creation::device_receipt(self.packet.device.addr());
        let backend = self.state.providers(&settings, &receipt).0;
        let camera = self.packet.pass.camera;
        let output = (camera.output_width, camera.output_height);
        // A failed open, a new SR request, another resolved provider, another device or an output
        // other than the last reported pass's retires the session.
        let state = &mut *self.state;
        if !state.submitted_sessions.is_empty()
            && state.sr_device != self.packet.device
            && !state.retire_current()
        {
            return self.record(None, backend_result::NOT_READY, false);
        }
        let stale = !state.sr_ready
            || state.generation != state.sr_generation
            || backend != state.sr_backend
            || self.packet.device != state.sr_device
            || (state.status.output_width, state.status.output_height) != output;
        let request = Request {
            backend,
            generation: state.generation,
            device: self.packet.device.addr(),
            output,
        };
        // A worker may not outlive the device it creates on.
        if state
            .preparing
            .as_ref()
            .is_some_and(|(pending, _)| pending.device != request.device)
        {
            state.join_preparations();
        }
        if stale && prepared(backend) {
            let result = self.stage(request, &settings);
            let state = &mut *self.state;
            // While the new session is opened, or after it was refused, the current one serves
            // its own device and output.
            let serves = !state.sr.is_null()
                && state.sr_ready
                && state.sr_device == self.packet.device
                && (state.status.output_width, state.status.output_height) == output;
            if result != backend_result::OK && !serves {
                if !state.sr.is_null()
                    && state.sr_device != self.packet.device
                    && !state.retire_current()
                {
                    return self.record(None, backend_result::NOT_READY, false);
                }
                let result = if result == PENDING {
                    backend_result::NOT_READY
                } else {
                    result
                };
                return self.record(None, result, false);
            }
        } else {
            if let Some((previous, preparation)) = state.preparing.take() {
                state.log_text(format!(
                    "Vulkan SR drops the session being prepared for backend {}: backend {backend} is requested.",
                    previous.backend
                ));
                state.retiring.push(preparation);
            }
            if !state.sr.is_null() && stale {
                if state.sr_device == self.packet.device {
                    state.replace_on_device();
                } else if !state.retire_current() {
                    return self.record(None, backend_result::NOT_READY, false);
                }
            }
        }
        let state = &mut *self.state;
        let status = &mut state.status;
        status.requested_sr = settings.sr_backend;
        (status.output_width, status.output_height) = output;
        status.render_width = camera.render_width;
        status.render_height = camera.render_height;
        status.source_frame_id = self.packet.pass.source_frame_id;
        // Auto with no servable provider: the engine rendered at Auto's reduced extent.
        if backend == RSF_SR_NONE && settings.sr_backend == RSF_SR_AUTO {
            return self.record(None, backend_result::NOT_SUPPORTED, false);
        }
        // The engine evaluates FSR1 itself; no session passes the engine's output through.
        if backend == RSF_SR_NONE || backend == RSF_SR_SPATIAL {
            self.report(backend_result::OK, Some(backend));
            return 1;
        }
        if self.state.sr.is_null() {
            let result = self.open(backend, &settings);
            if self.state.sr.is_null() || result != backend_result::OK {
                return self.record(None, result, false);
            }
        }
        let state = &mut *self.state;
        let (mut width, mut height) = (0, 0);
        let _ = unsafe { rsf_core_srvk_session_plan(state.sr, &mut width, &mut height) };
        self.plan = [width, height];
        state.status.render_width = width;
        state.status.render_height = height;
        let sharpening = if settings.sharpening.struct_size != 0 {
            settings.sharpening
        } else {
            unsafe { rsf_sharpening_core_defaults() }
        };
        self.record(Some(sharpening), backend_result::OK, true)
    }

    /// The session setup for `backend` on the pass's device.
    fn setup(&self, backend: u32, settings: &Settings) -> rsf_srvk_setup {
        let packet = self.packet;
        let camera = packet.pass.camera;
        rsf_srvk_setup {
            struct_size: size_of::<rsf_srvk_setup>() as u32,
            abi_version: RSF_SRVK_ABI_VERSION,
            instance: packet.instance,
            physical_device: packet.physical_device,
            device: packet.device,
            instance_proc: packet.instance_proc,
            device_proc: packet.device_proc,
            backend,
            quality: settings.quality,
            output_width: camera.output_width,
            output_height: camera.output_height,
            depth_inverted: camera.depth_inverted,
            depth_infinite: u32::from(camera.far_plane.is_infinite()),
            motion_jittered: camera.motion_jittered,
            runtime_directory_utf8: self.state.directory.as_ptr(),
        }
    }

    /// The engine's FSR4 split handoff, when this pass can continue on a second command buffer.
    fn handoff(&self) -> Option<&rsf_fsr4vk_handoff> {
        self.handoff
            .filter(|handoff| !self.continuation.is_null() && handoff.split_record.is_some())
    }

    /* An FSR or XeSS session for `request`, opened on a worker: FSR3 and XeSS build their
    pipelines when their contexts are created, and the FSR4 split warms its DX12 bridge as it is
    created (vulkan_fsr4_sr.rs). PENDING until it is open; then the current session retires after
    its frames and the new one takes over at this pass. The latest request wins: a superseded one
    finishes on its worker and is closed here, never left running on the engine's device. A
    refused request answers its refusal without being tried again. */
    fn stage(&mut self, request: Request, settings: &Settings) -> i32 {
        let recipe_setup = self.setup(request.backend, settings);
        let handoff = self.handoff().copied();
        let packet = self.packet;
        let state = &mut *self.state;
        state
            .retiring
            .retain(|preparation| preparation.take().is_none());
        if let Some((refused, result)) = state.refused
            && refused == request
        {
            return result;
        }
        if state
            .preparing
            .as_ref()
            .is_none_or(|(pending, _)| *pending != request)
        {
            if let Some((previous, preparation)) = state.preparing.take() {
                state.log_text(format!(
                    "Vulkan SR supersedes the session being prepared for backend {}.",
                    previous.backend
                ));
                state.retiring.push(preparation);
            }
            state.refused = None;
            state.log_text(format!(
                "Vulkan SR preparing backend {} for {}x{} on a worker thread; the current session serves until it is open.",
                request.backend, request.output.0, request.output.1
            ));
            let recipe = Recipe {
                dlss: (request.backend == RSF_SR_DLSS)
                    .then(|| crate::vulkan_sr::begin_dlss(&recipe_setup)),
                setup: recipe_setup,
                directory: state.directory.clone(),
                fsr4: state.fsr4.clone(),
                handoff,
                preset: settings.dlss_preset,
            };
            state.preparing = Some((
                request,
                Preparation::start(crate::sr_prepare::thread, move || recipe.open()),
            ));
        }
        let Some((_, preparation)) = &state.preparing else {
            return PENDING;
        };
        let say = |state: &State, lines: Vec<Vec<u8>>| {
            for line in lines {
                state.log_text(String::from_utf8_lossy(&line).into_owned());
            }
        };
        say(state, preparation.lines());
        // The current session may have recorded frames: it retires before the new one serves.
        let Some(result) = preparation.inspect(|candidate| candidate.result) else {
            return PENDING;
        };
        if result == backend_result::OK && !state.sr.is_null() {
            if state.sr_device == packet.device {
                state.replace_on_device();
            } else if !state.retire_current() {
                return PENDING;
            }
        }
        let Some((_, preparation)) = state.preparing.take() else {
            return PENDING;
        };
        let staged = preparation.wait();
        say(state, preparation.lines());
        if staged.result != backend_result::OK {
            state.refused = Some((request, staged.result));
            state.log_text(format!(
                "Vulkan SR backend {} refused ({}); the engine's image is kept.",
                request.backend, staged.result
            ));
            return staged.result;
        }
        state.sr = staged.into_session();
        state.sr_ready = true;
        state.sr_device = packet.device;
        state.sr_device_proc = packet.device_proc;
        state.sr_generation = request.generation;
        state.sr_backend = request.backend;
        state.log_text(format!(
            "Vulkan SR backend {} session open; it serves from this pass.",
            request.backend
        ));
        backend_result::OK
    }

    /// Opens the Runtime SR session for `backend` on the pass's device.
    fn open(&mut self, backend: u32, settings: &Settings) -> i32 {
        let setup = self.setup(backend, settings);
        let handoff = self.handoff().copied();
        let packet = self.packet;
        let state = &mut *self.state;
        state.sr_ready = false;
        state.sr_device = packet.device;
        state.sr_device_proc = packet.device_proc;
        let mut owner = ptr::null_mut();
        let result = unsafe {
            linked::open(
                &setup,
                handoff.as_ref().map_or(ptr::null(), ptr::from_ref),
                state.fsr4.as_ptr(),
                settings.dlss_preset,
                &mut owner,
            )
        };
        state.sr = owner;
        if !owner.is_null() && result == backend_result::OK {
            state.sr_generation = state.generation;
            state.sr_backend = backend;
            state.sr_ready = true;
        }
        result
    }

    /// Records the session's evaluation when `sharpening` is given, else only the Runtime's
    /// spatial fallback, and reports the outcome. Diagnostics are best effort and never change it.
    fn record(
        &mut self,
        sharpening: Option<rsf_sharpening_options>,
        result: i32,
        evaluate: bool,
    ) -> c_int {
        let packet = self.packet;
        let fallback = rsf_srvk_fallback {
            struct_size: size_of::<rsf_srvk_fallback>() as u32,
            abi_version: RSF_SRVK_ABI_VERSION,
            instance: packet.instance,
            physical_device: packet.physical_device,
            device: packet.device,
            instance_proc: packet.instance_proc,
            device_proc: packet.device_proc,
            command_buffer: self.commands,
            color: image(packet, &packet.color, SHADER_READ),
            output: image(packet, &packet.output, TRANSFER_DST),
        };
        let owner = if evaluate {
            self.state.sr
        } else {
            ptr::null_mut()
        };
        let frame = sharpening
            .filter(|_| evaluate)
            .map(|sharpening| rsf_srvk_frame {
                struct_size: size_of::<rsf_srvk_frame>() as u32,
                abi_version: RSF_SRVK_ABI_VERSION,
                record: self.record,
                color: fallback.color,
                depth: image(packet, &packet.depth, SHADER_READ),
                motion: image(packet, &packet.motion, SHADER_READ),
                output: fallback.output,
                motion_scale_x: -(self.record.render_width as f32) * packet.pass.motion_to_uv[0],
                motion_scale_y: -(self.record.render_height as f32) * packet.pass.motion_to_uv[1],
                pre_exposure: 1.0,
                sharpening,
                log: self.state.log,
                log_user: self.state.log_user,
                reactive: Default::default(),
                composition: Default::default(),
                exposure: Default::default(),
                bias_current_color: Default::default(),
            });
        let mut next = ptr::null_mut();
        let mut provider = 0;
        let output = unsafe {
            linked::record(
                owner,
                frame.as_ref().map_or(ptr::null(), ptr::from_ref),
                &fallback,
                self.handoff.is_some() && !self.continuation.is_null(),
                &mut provider,
                &mut next,
            )
        };
        if !owner.is_null() {
            for commands in [self.commands, next] {
                if !commands.is_null() && !self.state.sr_commands.contains(&commands) {
                    self.state.sr_commands.push(commands);
                }
            }
        }
        self.commands = next;
        if !self.continuation.is_null() {
            unsafe { self.continuation.write(next) };
        }
        let result = if owner.is_null() { result } else { provider };
        let backend = self.state.sr_backend;
        if evaluate {
            if backend == RSF_SR_FSR4 && result != backend_result::OK && self.state.spend() {
                let continuing = u32::from(!next.is_null());
                self.state.log_text(format!(
                    "Vulkan FSR4 dispatch: result={result} continuation={continuing}"
                ));
            }
            unsafe { rsf_input_dump_result(self.record, c"sr".as_ptr(), backend, result) };
            if result == backend_result::INVALID_ARGUMENT && self.state.spend() {
                self.log_input_refusal();
            }
        }
        if evaluate && result == backend_result::OK && output == backend_result::OK {
            self.report(result, Some(backend));
        } else {
            let refused = !next.is_null();
            if refused && self.state.spend() {
                self.state.log_text(format!(
                    "Vulkan SR rejected: provider={result} spatial fallback={output}"
                ));
            }
            self.state.status.sr_result = result;
            self.state.status.active_sr = 0;
            if refused {
                self.state.status.refused_frames = self.state.status.refused_frames.wrapping_add(1);
            }
        }
        c_int::from(output == backend_result::OK)
    }

    /// An evaluated pass of `backend`.
    fn report(&mut self, result: i32, backend: Option<u32>) {
        let status = &mut self.state.status;
        status.sr_result = result;
        status.active_sr = backend.unwrap_or(0);
        status.evaluated_frames = status.evaluated_frames.wrapping_add(1);
    }

    fn log_input_refusal(&self) {
        let record = self.record;
        let packet = self.packet;
        let [width, height] = self.plan;
        self.state.log_text(format!(
            "Vulkan SR input refusal: frame={} render={}x{} plan={width}x{height} output={}x{} formats={}/{}/{}/{} sizes={}x{}/{}x{}/{}x{}/{}x{} ms={:.3} near={:.3} far={:.3} fov={:.3}",
            record.frame_id,
            record.render_width,
            record.render_height,
            record.output_width,
            record.output_height,
            packet.color.format,
            packet.depth.format,
            packet.motion.format,
            packet.output.format,
            packet.color.width,
            packet.color.height,
            packet.depth.width,
            packet.depth.height,
            packet.motion.width,
            packet.motion.height,
            packet.output.width,
            packet.output.height,
            record.frame_time_ms,
            record.camera.near_plane,
            record.camera.far_plane,
            record.camera.vertical_fov_radians,
        ));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use creation::Adapter;

    #[test]
    fn sampling_follows_the_resolved_session_and_expires_on_reconfiguration() {
        let mut host = State {
            sr_ready: true,
            sr_backend: RSF_SR_FSR3,
            status: Status {
                output_width: 3840,
                output_height: 2160,
                ..Default::default()
            },
            ..Default::default()
        };
        let render = [2560, 1440];
        let plan = sampling_plan(&host, render).unwrap();
        assert_eq!(plan.sr_backend, RSF_SR_FSR3);
        assert_eq!(plan.checked_render_extent([3840, 2160]), Some(render));
        assert!(plan.jitters() && plan.lod_bias < 0.0);
        assert!(sampling_plan(&host, [0, 1440]).is_none());
        assert!(sampling_plan(&host, [2560, 2161]).is_none());
        host.generation += 1;
        assert!(sampling_plan(&host, render).is_none());
        host.sr_generation = host.generation;
        host.shutdown_pending = true;
        assert!(sampling_plan(&host, render).is_none());
    }

    #[test]
    fn render_config_rejects_short_output_without_writing() {
        let mut config = rsf_game_sys::rsf_game_render_config::request();
        config.struct_size -= 1;
        config.render_width = 42;
        assert_eq!(unsafe { rsf_vkhost_render_config(&mut config) }, 0);
        assert_eq!(config.render_width, 42);
        assert_eq!(unsafe { rsf_vkhost_render_config(ptr::null_mut()) }, 0);
    }

    const NVIDIA: u32 = 0x10de;

    #[test]
    fn presenter_accepts_only_the_two_gameplay_screen_classes() {
        let settings = Settings {
            fg_mode: rsf_game_sys::RSF_FG_FIXED,
            ..default_settings()
        };
        for screen in 0..=RSF_SCREEN_GAMEPLAY + 1 {
            assert_eq!(
                fg_enabled(&settings, screen),
                matches!(screen, RSF_SCREEN_FLIGHT | RSF_SCREEN_GAMEPLAY),
                "screen {screen}"
            );
        }
    }

    #[test]
    fn both_gameplay_classes_require_fg_mode_and_gameplay_enabled() {
        for screen in [RSF_SCREEN_FLIGHT, RSF_SCREEN_GAMEPLAY] {
            let mut settings = default_settings();
            assert!(!fg_enabled(&settings, screen));
            settings.fg_mode = rsf_game_sys::RSF_FG_AUTO;
            assert!(fg_enabled(&settings, screen));
            settings.gameplay = 0;
            assert!(!fg_enabled(&settings, screen));
        }
    }

    fn resolved(state: &State, fg_backend: u32) -> u32 {
        let receipt = DeviceReceipt {
            adapter: Some(Adapter {
                vendor: NVIDIA,
                ..Default::default()
            }),
            ..Default::default()
        };
        let settings = Settings {
            fg_backend,
            ..default_settings()
        };
        state.providers(&settings, &receipt).1
    }

    #[test]
    fn auto_passes_over_dlssg_only_while_native_secondary_windows_can_be_in_use() {
        let mut state = State {
            streamline_ready: true,
            ..Default::default()
        };
        // An engine that did not report embedded windows: today's Godot module and any other.
        assert_eq!(resolved(&state, RSF_FG_BACKEND_AUTO), RSF_FG_BACKEND_FSR3);
        assert!(state.auto_without_dlssg());
        state.embedded_windows = true;
        assert_eq!(resolved(&state, RSF_FG_BACKEND_AUTO), RSF_FG_BACKEND_DLSS);
        state.secondary_window = true;
        assert_eq!(resolved(&state, RSF_FG_BACKEND_AUTO), RSF_FG_BACKEND_FSR3);
        // DLSS-G stays an explicit choice in every case.
        assert_eq!(resolved(&state, RSF_FG_BACKEND_DLSS), RSF_FG_BACKEND_DLSS);
        // Without the Streamline session Auto never offers DLSS-G.
        state.secondary_window = false;
        state.streamline_ready = false;
        assert_eq!(resolved(&state, RSF_FG_BACKEND_AUTO), RSF_FG_BACKEND_FSR3);
    }
}

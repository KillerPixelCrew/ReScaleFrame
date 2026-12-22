// SPDX-License-Identifier: MIT
//! The one D3D12 render host, behind render_host.h, render_frontend.h and callback_render_host.h.
//!
//! Every D3D12 integration reports into this module. The vendor packages, the engine identity, the
//! SR context setup and the overlay's SR card are one implementation (`Vendors`, `sr_card`). The
//! integration's retirement contract picks the entry: this file serves an engine whose recordings
//! the host retires by fence (RDR2, `rsf_render_host_create`); `callback` serves an adapter whose
//! callbacks guarantee command-slot retirement and that may report its engine's own spatial
//! scaler (Unity Mono, `rsf_callback_host_start`).
//!
//! Rust owns admission, host and control state, SR backend resolution, settings translation and
//! commit, SR context lifetime, recording slots, fence retirement, scene and Present matching,
//! the frontend status and overlay routing. Settings keys and text belong to settings_store.rs,
//! SR vendor selection to rsf_gpu_select_sr_backend and FG provider admission to fg_choice.rs.
use crate::com_ref;
use crate::d3d12_observer::ObserverSetup;
use crate::fg_choice;
use crate::overlay_settings::{
    apply_settings_intent, fill_sharpening_stats, settings_changed, sr_name,
};
use crate::present_rates::Rates;
use crate::retain_object;
use crate::settings_store::{
    self, read_settings_and_fg_mode, rsf_settings_store_read_layout, rsf_settings_store_write,
    rsf_settings_store_write_layout, set_sharpening, sharpening_of,
};
use crate::sharpening_policy;
use crate::sr_choices::{directory, package_has, sr_backends, sr_quality};
use crate::sync::lock;
use crate::sys::{
    RSF_DLSS_ABI_VERSION, RSF_FG_BACKEND_AUTO, RSF_FG_FIXED, RSF_FG_OFF,
    RSF_FG_STAT_TOTAL_PRESENTED, RSF_RENDER_FRONTEND_ABI_VERSION,
    rsf_native_fg_options as FgOptions, rsf_native_fg_status as FgStatus,
    rsf_render_settings as Settings, rsf_sharpening_options as Sharpening,
};
use crate::sys::{
    RSF_OVERLAY_FG_RUNTIME_SWITCH, RSF_OVERLAY_HOST_OPTION_TOGGLE, RSF_OVERLAY_SR_CHANGE_APPLIED,
    RSF_OVERLAY_SR_CHANGE_REFUSED, RSF_REFLEX_ON, rsf_overlay_host_option as HostOption,
    rsf_overlay_intent as Intent, rsf_overlay_stats as Stats, rsf_render_status as Status,
};
use crate::sys::{
    RSF_SR_AUTO, RSF_SR_DLSS, RSF_SR_NONE, RSF_SR_SPATIAL, RSF_SR_STUAA, RSF_SR_XESS,
};
use crate::sys::{rsf_backend_log_fn, rsf_fg12_setup as FgSetup};
use crate::sys::{rsf_dlss_setup as DlssSetup, rsf_sr12_setup as SrSetup};
use crate::wide::copy_nul as wide_copy;
#[cfg(not(test))]
use crate::{d3d12_observer::Observer, dlss_native12::Registration};
use rsf_game_sys::ffi_util::{checked, has_capacity};
use rsf_game_sys::vendor_paths::VendorPaths;
use rsf_game_sys::{
    RSF_GAME_ABI_VERSION, RSF_GAME_RENDER_FINAL_SCENE, RSF_GAME_RENDER_RECONFIGURE,
    RSF_GAME_RENDER_RESET, RSF_GAME_RENDER_WINDOW, rsf_game_cpu_event as CpuEvent,
    rsf_game_host_services as Services, rsf_game_latency_event as LatencyEvent, rsf_game_log_fn,
    rsf_game_render_config as Config, rsf_game_render_feedback as Feedback,
    rsf_game_render_pass as Pass,
};
use rsf_game_sys::{
    RSF_RENDER_HOST_ABI_VERSION as HOST_ABI_VERSION,
    RSF_RENDER_HOST_ENGINE_PRESENTATION as ENGINE_PRESENTATION,
    RSF_RENDER_HOST_EXPLICIT_PRESENTATION as EXPLICIT_PRESENTATION, rsf_render_host_setup as Setup,
};
use std::cell::Cell;
use std::collections::HashMap;
use std::collections::hash_map::Entry;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::ptr::{self, null, null_mut};
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, Ordering};
use std::sync::{Mutex, MutexGuard};
use windows::core::{IUnknown, Interface};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;
use windows_sys::Win32::System::WindowsProgramming::GetPrivateProfileStringW;
use windows_sys::core::w;

mod callback;
mod prepare;

#[cfg(feature = "test-fixtures")]
pub(crate) fn device_fixture_prepare(setup: &SrSetup, pass: &Pass) -> i32 {
    static ALLOCATED: AtomicBool = AtomicBool::new(false);
    static DEVICE: prepare::Leaves = prepare::Leaves {
        allocate: |context, camera, source| {
            let result = (LEAVES.allocate)(context, camera, source);
            ALLOCATED.store(result == BACKEND_OK, Ordering::Release);
            result
        },
        ..LEAVES
    };
    ALLOCATED.store(false, Ordering::Release);
    let standby = Default::default();
    let mut pending = prepare::Pending::start((), setup, &DEVICE, &standby, pass);
    let deadline = std::time::Instant::now() + std::time::Duration::from_secs(120);
    while std::time::Instant::now() < deadline {
        if let Some(staged) = pending.settle(|line| println!("{}", String::from_utf8_lossy(line))) {
            return if staged.result == BACKEND_OK && !ALLOCATED.load(Ordering::Acquire) {
                NOT_READY
            } else {
                staged.result
            };
        }
        std::thread::sleep(std::time::Duration::from_millis(2));
    }
    NOT_READY
}
#[cfg(test)]
mod tests;

type Handle = *mut c_void;
#[cfg(test)]
type Observer = c_void;
#[cfg(test)]
type Registration = c_void;
type WindowFn = Option<unsafe extern "C" fn(*mut c_void, *mut c_void) -> c_int>;

const OK: i32 = 0;
const INVALID: i32 = -1;
const ABI_MISMATCH: i32 = -2;
const NOT_READY: i32 = -3;
const BUSY: i32 = -4;
const NATIVE_REFUSED: i32 = -5;
const BACKEND_OK: i32 = 0;
const BACKEND_NOT_READY: i32 = -8;

const PRESENT_TEST: u32 = 1;
const SLOTS: usize = 3;
const SCENES: usize = 64;
const CAPTURE_PATH: usize = 32768;
const GRAPHICS_DIAGNOSTICS: usize = 0;
const FENCE_TIMEOUT_MS: u32 = 15000;
// Present-ratio quality index: native, quality, balanced, performance, ultra performance.
const QUALITY_RATIOS: [f32; 5] = [1.0, 1.5, 1.72, 2.0, 3.0];
const RENDERER_REASONS: [&str; 8] = [
    "",
    "Unsupported game inputs",
    "Unsupported input rectangle",
    "Camera unavailable",
    "Unsupported output",
    "Invalid camera or frozen jitter",
    "Presentation queue unavailable",
    "SR backend refused frame",
];

// Values for keys missing from the section, unchanged from the original frontend reads.
const DEFAULTS: Settings = Settings {
    struct_size: size_of::<Settings>() as u32,
    abi_version: RSF_RENDER_FRONTEND_ABI_VERSION,
    sr_enabled: 1,
    sr_backend: RSF_SR_AUTO,
    dlss_preset: 0,
    fg_enabled: 0,
    fg_backend: RSF_FG_BACKEND_AUTO,
    generated_frames: 1,
    latency: RSF_REFLEX_ON,
    frame_limit_us: 0,
    status_overlay: 1,
    sr_quality: 2,
    ..unsafe { std::mem::zeroed() }
};

// Production calls the leaves in render_host_native; unit tests call same-named fakes.
#[cfg(not(test))]
use crate::render_host_native as leaf;
#[cfg(test)]
use tests as leaf;

// The leaves this host prepares FSR and XeSS contexts with (render_host/prepare.rs).
const LEAVES: prepare::Leaves = prepare::Leaves {
    register: |setup, out| unsafe {
        leaf::registration_create(setup.device, &setup.dlss, std::ptr::from_mut(out).cast())
    },
    #[cfg(not(test))]
    allocate: |context, camera, source| unsafe {
        crate::sr12::preallocate_dlss(context, camera, source)
    },
    #[cfg(test)]
    allocate: leaf::allocate_private,
    spawn: leaf::spawn,
    create: |setup, out| unsafe { leaf::sr12_create(setup, out) },
    #[cfg(not(test))]
    build_dlss: |setup, out| unsafe { crate::sr12::build_dlss_resources(setup, out) },
    #[cfg(test)]
    build_dlss: |setup, out| unsafe { leaf::sr12_create(setup, out) },
    warm_up: |context| unsafe { leaf::sr12_warm_up(context) },
    destroy: |context| unsafe { leaf::sr12_destroy(context) },
};
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct Adapter {
    pub(super) vendor: u32,
    pub(super) device: u32,
    pub(super) software: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
pub(super) struct ResourceDesc {
    pub(super) width: u64,
    pub(super) height: u32,
    pub(super) format: u32,
    pub(super) samples: u32,
}

/// The vendor packages and the engine identity that an SR context and the offered set come from.
struct Vendors {
    paths: VendorPaths,
    engine_type: u32,
    application_id: u32,
    engine_version: CString,
    project_id: CString,
}

impl Vendors {
    /// What the panel offers on this adapter: the packages beside the Runtime, the integration's
    /// limit, and FSR1, which every D3D12 host serves: the engine's own scaler where the
    /// integration reports one, sr12's otherwise.
    fn offered(&self, vendor: Option<u32>, limit: u32) -> u32 {
        let paths = &self.paths;
        let packages =
            [&paths.streamline, &paths.fidelityfx, &paths.xess].map(|text| directory(text));
        sr_backends(vendor, package_has(packages), true) & limit
    }

    /// The SR context setup for `backend` on `device`; the entry adds what its integration reports.
    fn sr_setup(
        &self,
        device: Handle,
        (backend, quality, preset): (u32, u32, u32),
        log: rsf_backend_log_fn,
        user: Handle,
    ) -> SrSetup {
        SrSetup {
            struct_size: size_of::<SrSetup>() as u32,
            abi_version: 1,
            device,
            backend,
            quality,
            fsr2_directory_utf8: self.paths.fidelityfx.as_ptr(),
            fsr3_directory_utf8: self.paths.fidelityfx.as_ptr(),
            fsr4_directory_utf8: self.paths.fidelityfx.as_ptr(),
            xess_directory_utf8: self.paths.xess.as_ptr(),
            log,
            user,
            dlss: DlssSetup {
                struct_size: size_of::<DlssSetup>() as u32,
                abi_version: RSF_DLSS_ABI_VERSION,
                interposer_path_utf8: self.paths.interposer.as_ptr(),
                plugin_directory_utf8: self.paths.streamline.as_ptr(),
                engine: self.engine_type,
                engine_version_utf8: self.engine_version.as_ptr(),
                project_id_utf8: if self.project_id.is_empty() {
                    null()
                } else {
                    self.project_id.as_ptr()
                },
                application_id: self.application_id,
                require_signature: 1,
                log,
                log_user: user,
                preset,
                ..DlssSetup::default()
            },
            ..SrSetup::default()
        }
    }
}

/// The overlay's SR card for either entry. `selected` may be Auto; `resolved` is the backend it
/// runs as, zero until Auto resolves, and until then Auto offers the levels every provider it can
/// pick accepts.
fn sr_card(stats: &mut Stats, selected: u32, resolved: u32, offered: u32) {
    stats.backend = selected;
    stats.backend_name = sr_name(resolved).as_ptr();
    stats.sr_backend_choices = offered;
    stats.sr_quality_choices = sr_quality(if resolved != 0 { resolved } else { selected });
    stats.dlss_preset_available = 1;
}

#[derive(Clone, Copy)]
struct Slot {
    commands: Handle,
    serial: u64,
    fence_value: u64,
    pending: bool,
    capture_retired: bool,
    native_frame: u64,
}

const EMPTY_SLOT: Slot = Slot {
    commands: null_mut(),
    serial: 0,
    fence_value: 0,
    pending: false,
    capture_retired: false,
    native_frame: 0,
};

#[derive(Clone, Copy, Default)]
struct Scene {
    session: u64,
    frame: u64,
    source: u64,
    recording: u64,
    surface: usize,
    submitted: bool,
    captured: bool,
    // The engine's own command list the final scene was recorded on, when that is not the list of
    // the frame's SR evaluation (an engine that composes its picture in a separate present list).
    // The scene is submitted when this list is. Zero for a scene on the SR recording's list.
    list: usize,
}

#[derive(Clone, Copy, Default, PartialEq, Eq)]
struct ContextKey {
    backend: u32,
    quality: u32,
    preset: u32,
    exposure: bool,
    render: (u32, u32),
    output: (u32, u32),
}

struct State {
    standby: std::sync::Arc<prepare::Standby>,
    device: Option<IUnknown>,
    fence: Option<IUnknown>,
    queue: Option<IUnknown>,
    overlay_queue: Option<IUnknown>,
    context: Handle,
    // Old contexts whose last recording has been submitted but is still executing on the GPU.
    retired_contexts: Vec<(u64, Handle)>,
    // The game retains native NGX handles for pause and fallback. Global SDK shutdown during a
    // backend change invalidates those handles, so the registration belongs to the session.
    dlss_registration: *mut Registration,
    poll_tick: u64,
    serial: u64,
    fence_value: u64,
    // requested_backend is the saved setting, possibly Auto; backend is what it resolves to.
    backend: u32,
    requested_backend: u32,
    preset: u32,
    sharpening: Sharpening,
    enabled: bool,
    reset: bool,
    key: ContextKey,
    // The render configuration a RECONFIGURE pass planned from the saved backend and quality,
    // published through render_config, and the quality it was planned for. Disabled at its
    // output extent when no plan serves the current settings.
    plan: Config,
    plan_quality: u32,
    settings: Settings,
    capture_enabled: bool,
    capture_directory: CString,
    capture_update: bool,
    graphics_diagnostics: bool,
    fg_backend_requested: u32,
    fg_switch_result: i32,
    slots: [Slot; SLOTS],
    scenes: [Scene; SCENES],
    scene_reports: u32,
    renderer_reason: u32,
    status_overlay: bool,
    feedback_tick: u64,
    native_frame: u64,
    application_presents: u64,
    rates: Rates,
    // Recording serials snapshotted before Execute, so a recycled list cannot retire a newer slot.
    submitting: HashMap<u64, Vec<(usize, u64)>>,
    // Frames whose final scene was recorded on a list of the engine's own, snapshotted before the
    // Execute that carries that list.
    submitting_scenes: HashMap<u64, Vec<u64>>,
    last_result: i32,
    last_dispatch: i32,
    // The FSR or XeSS context being prepared off the recording thread, and the key whose
    // preparation was refused with its result, which is not tried again.
    preparing: Option<prepare::Pending<ContextKey>>,
    refused: Option<(ContextKey, i32)>,
}

pub(crate) struct Host {
    state: Mutex<State>,
    ini: Vec<u16>,
    section: Vec<u16>,
    session: u64,
    sr_choices: u32,
    vendors: Vendors,
    window_filter: WindowFn,
    window_user: *mut c_void,
    logger: rsf_game_log_fn,
    logger_user: *mut c_void,
    engine_streamline: bool,
    // EXPLICIT presentation: generation installed without detours, no observer, and the engine
    // creates its chain through rsf_render_host_create_swapchain.
    explicit: bool,
    fg_installed: AtomicBool,
    observer: AtomicPtr<Observer>,
    // Auto resolves once against the adapter that owns the game's device.
    automatic_backend: AtomicU32,
    poisoned: AtomicBool,
    latency_reports: AtomicU32,
    observed_commands: [AtomicPtr<c_void>; SLOTS],
    graphics_ready: AtomicBool,
    // Panel layout word, saved under its own key next to the render settings.
    ui_preferences: AtomicU32,
}

// The process-lifetime host behind the frontend entries. It is never freed.
static FRONTEND: AtomicPtr<Host> = AtomicPtr::new(null_mut());
static CREATION: Mutex<()> = Mutex::new(());

fn has(mask: u32, bit: u32) -> bool {
    1u32.checked_shl(bit).is_some_and(|bit| mask & bit != 0)
}

// Terminated UTF-16 copy of a terminated wide string.
fn utf8(text: &[u16]) -> String {
    let end = text.iter().position(|&c| c == 0).unwrap_or(text.len());
    String::from_utf16_lossy(&text[..end])
}

fn c_string(text: String) -> CString {
    CString::new(text).unwrap_or_default()
}

// Present-ratio quality from the actual inputs. The game applies resolution changes
// asynchronously, so the backend stays configured for the inputs it actually receives.
fn infer_quality(render_width: u32, output_width: u32) -> u32 {
    let ratio = output_width as f32 / render_width as f32;
    let mut best = 0;
    for (index, candidate) in QUALITY_RATIOS.iter().enumerate().skip(1) {
        if (ratio - candidate).abs() < (ratio - QUALITY_RATIOS[best]).abs() {
            best = index;
        }
    }
    best as u32
}

// The configuration without SR at `output`: native extents, no jitter plan of a provider.
fn native_plan(output: [u32; 2]) -> Config {
    Config::plan(false, 0, output, output)
}

fn host_from<'a>(user: *mut c_void) -> &'a Host {
    unsafe { &*user.cast::<Host>() }
}

// The published host when `user` is that host.
fn published<'a>(user: *mut c_void) -> Option<&'a Host> {
    let host = FRONTEND.load(Ordering::Acquire);
    (!host.is_null() && host.cast::<c_void>() == user).then(|| unsafe { &*host })
}

fn frontend<'a>() -> Option<&'a Host> {
    let host = FRONTEND.load(Ordering::Acquire);
    (!host.is_null()).then(|| unsafe { &*host })
}

unsafe extern "C" fn backend_log(user: *mut c_void, message: *const c_char) {
    // A context being prepared logs from its worker: queued for the recording thread.
    if !message.is_null() && crate::sr_prepare::defer(unsafe { CStr::from_ptr(message) }.to_bytes())
    {
        return;
    }
    let host = host_from(user);
    if let Some(logger) = host.logger {
        unsafe { logger(host.logger_user, message) };
    }
}

unsafe extern "C" fn accept_window(user: *mut c_void, window: *mut c_void) -> c_int {
    let host = host_from(user);
    c_int::from(
        host.window_filter
            .is_some_and(|filter| unsafe { filter(host.window_user, window) } != 0),
    )
}

impl State {
    fn new() -> Self {
        Self {
            standby: Default::default(),
            device: None,
            fence: None,
            queue: None,
            overlay_queue: None,
            context: null_mut(),
            retired_contexts: Vec::new(),
            dlss_registration: null_mut(),
            poll_tick: 0,
            serial: 0,
            fence_value: 0,
            backend: 0,
            requested_backend: RSF_SR_AUTO,
            preset: 0,
            sharpening: unsafe { std::mem::zeroed() },
            enabled: true,
            reset: true,
            key: ContextKey::default(),
            plan: Config::request(),
            plan_quality: 0,
            settings: DEFAULTS,
            capture_enabled: false,
            capture_directory: CString::default(),
            capture_update: false,
            graphics_diagnostics: false,
            fg_backend_requested: u32::MAX,
            fg_switch_result: i32::MAX,
            slots: [EMPTY_SLOT; SLOTS],
            scenes: [Scene::default(); SCENES],
            scene_reports: 0,
            renderer_reason: 0,
            status_overlay: true,
            feedback_tick: 0,
            native_frame: 0,
            application_presents: 0,
            rates: Rates::default(),
            submitting: HashMap::new(),
            submitting_scenes: HashMap::new(),
            last_result: i32::MAX,
            last_dispatch: i32::MAX,
            preparing: None,
            refused: None,
        }
    }
}

impl Host {
    fn user(&self) -> Handle {
        ptr::from_ref(self).cast_mut().cast()
    }

    fn log(&self, message: &str) {
        if let (Some(logger), Ok(text)) = (self.logger, CString::new(message)) {
            unsafe { logger(self.logger_user, text.as_ptr()) };
        }
    }

    fn lock(&self) -> MutexGuard<'_, State> {
        lock(&self.state)
    }

    fn try_lock(&self) -> Option<MutexGuard<'_, State>> {
        crate::sync::try_lock(&self.state)
    }

    fn fg_installed(&self) -> bool {
        self.fg_installed.load(Ordering::Acquire)
    }

    // One section read: the public settings and the stored FG value FG12 takes as its mode.
    fn read_settings_and_fg_mode(&self) -> (Settings, u32) {
        let defaults = sharpening_policy::defaults();
        let (mut value, fg_mode) = unsafe {
            read_settings_and_fg_mode(
                self.ini.as_ptr(),
                self.section.as_ptr(),
                &DEFAULTS,
                &defaults,
            )
        }
        .unwrap_or((DEFAULTS, DEFAULTS.fg_enabled));
        let options = sharpening_policy::sanitize(sharpening_of(&value, &defaults));
        set_sharpening(&mut value, &options);
        (value, fg_mode)
    }

    fn adapter(&self, s: &State) -> Option<Adapter> {
        let device = s.device.as_ref()?;
        let mut adapter = Adapter::default();
        (unsafe { leaf::adapter(device.as_raw(), &mut adapter) } != 0).then_some(adapter)
    }

    fn resolve_backend(&self, s: &State) -> u32 {
        if s.requested_backend != RSF_SR_AUTO {
            return s.requested_backend;
        }
        let selected = self.automatic_backend.load(Ordering::Relaxed);
        if selected != 0 {
            return selected;
        }
        let Some(adapter) = self.adapter(s) else {
            return RSF_SR_NONE;
        };
        // Among the providers this machine serves, as the panel offers them.
        let offered = self.vendors.offered(Some(adapter.vendor), self.sr_choices);
        let selected = crate::rsf_gpu_select_sr_backend(adapter.vendor, adapter.software, offered);
        self.automatic_backend.store(selected, Ordering::Relaxed);
        self.log(&format!(
            "Auto SR selected backend {selected} from owning adapter vendor={:#x} device={:#x}",
            adapter.vendor, adapter.device
        ));
        selected
    }

    // Applies the saved settings at most once per second, or at once after a commit.
    fn poll(&self, s: &mut State) {
        let now = unsafe { leaf::tick() };
        if now < s.poll_tick {
            return;
        }
        s.poll_tick = now + 1000;
        let (values, fg_mode) = self.read_settings_and_fg_mode();
        s.settings = values;
        s.sharpening = sharpening_of(&values, &sharpening_policy::defaults());
        if !s.context.is_null() {
            let _ = unsafe { leaf::sr12_set_sharpening(s.context, &s.sharpening) };
        }
        s.enabled = values.sr_enabled != 0;
        s.requested_backend = values.sr_backend;
        s.backend = self.resolve_backend(s);
        s.preset = values.dlss_preset;
        s.status_overlay = values.status_overlay != 0;
        // A plan serves only the settings it was made for; the integration plans again.
        if s.plan.enabled != 0
            && (!s.enabled || s.backend != s.plan.sr_backend || values.sr_quality != s.plan_quality)
        {
            s.plan = native_plan([s.plan.output_width, s.plan.output_height]);
        }
        let layout =
            unsafe { rsf_settings_store_read_layout(self.ini.as_ptr(), self.section.as_ptr()) };
        self.ui_preferences.store(layout, Ordering::Relaxed);
        if !self.fg_installed() {
            return;
        }
        let options = FgOptions {
            struct_size: size_of::<FgOptions>() as u32,
            // The stored value, not fg_enabled: 2 and 3 are RSF_FG_AUTO and RSF_FG_DYNAMIC.
            mode: fg_mode,
            generated_frames: values.generated_frames,
            reflex_mode: values.latency,
            frame_limit_us: values.frame_limit_us,
            debug: 0,
        };
        unsafe { leaf::fg_options(&options) };
        let mut desired = values.fg_backend;
        if desired == RSF_FG_BACKEND_AUTO && s.device.is_some() {
            let vendor = self.adapter(s).map_or(0, |adapter| adapter.vendor);
            desired = fg_choice::resolve(
                desired,
                leaf::fg_default_backend(vendor, 0),
                leaf::present_backend_choices(),
            );
        }
        if desired != RSF_FG_BACKEND_AUTO
            && desired != s.fg_backend_requested
            && leaf::present_has_owner() != 0
        {
            let result = leaf::present_request(desired);
            if result == BACKEND_OK {
                s.fg_backend_requested = desired;
            }
            if result != s.fg_switch_result {
                self.log(&format!(
                    "Native renderer FG backend request={desired} result={result}."
                ));
                s.fg_switch_result = result;
            }
        }
    }

    fn completed(&self, fence: &IUnknown) -> Option<u64> {
        let completed = unsafe { leaf::fence_completed(fence.as_raw()) };
        if completed == u64::MAX {
            self.poisoned.store(true, Ordering::Relaxed);
            None
        } else {
            Some(completed)
        }
    }

    fn wait(&self, s: &State, value: u64) -> bool {
        if value == 0 {
            return true;
        }
        let Some(fence) = s.fence.as_ref() else {
            return false;
        };
        let Some(completed) = self.completed(fence) else {
            return false;
        };
        if completed >= value {
            return true;
        }
        match unsafe { leaf::fence_wait(fence.as_raw(), value, FENCE_TIMEOUT_MS) } {
            0 => false,
            result if result > 0 => self.completed(fence).is_some_and(|done| done >= value),
            _ => {
                self.poisoned.store(true, Ordering::Relaxed);
                false
            }
        }
    }

    // Never waits for work the engine has not submitted. Its producer might be this worker.
    fn drain(&self, s: &State) -> bool {
        !s.slots.iter().any(|slot| slot.pending) && self.wait(s, s.fence_value)
    }

    fn flush_captures(&self, s: &mut State) {
        if s.context.is_null() {
            return;
        }
        let Some(fence) = s.fence.as_ref() else {
            return;
        };
        let Some(completed) = self.completed(fence) else {
            return;
        };
        for (_, context) in s
            .retired_contexts
            .extract_if(.., |(value, _)| *value <= completed)
        {
            unsafe { leaf::sr12_destroy(context) };
        }
        for (index, slot) in s.slots.iter_mut().enumerate() {
            if !slot.pending
                && !slot.capture_retired
                && slot.fence_value != 0
                && completed >= slot.fence_value
            {
                slot.capture_retired =
                    unsafe { leaf::sr12_capture_flush(s.context, index as u32) == BACKEND_OK };
            }
        }
    }

    // Replaces the SR context for a changed backend, quality, preset, exposure or extent. A
    // planned context takes its render extent from the provider for `key.quality`; otherwise the
    // engine owns its render extents.
    fn configure(&self, s: &mut State, pass: &Pass, key: ContextKey, planned: bool) -> i32 {
        let camera = &pass.camera;
        let device = s.device.as_ref().map_or(null_mut(), Interface::as_raw);
        let mut setup = self.vendors.sr_setup(
            device,
            (s.backend, key.quality, s.preset),
            Some(backend_log),
            self.user(),
        );
        // The engine may supply its exposure.
        setup.abi_version = 2;
        (setup.output_width, setup.output_height) = (camera.output_width, camera.output_height);
        if !planned {
            (setup.render_width, setup.render_height) = (camera.render_width, camera.render_height);
            setup.engine_input_extents = 1;
        }
        setup.inverted_depth = camera.depth_inverted;
        setup.external_exposure = u32::from(!pass.exposure.is_null());
        setup.streamline_host = leaf::present_host();
        // The scene is linear floating-point HDR even when the swapchain is SDR.
        if s.backend == RSF_SR_DLSS && setup.streamline_host.is_null() {
            if self.engine_streamline && s.dlss_registration.is_null() {
                let mut registration = null_mut();
                let registered =
                    unsafe { leaf::registration_borrow(device, &setup.dlss, &mut registration) };
                if registered != BACKEND_OK {
                    return registered;
                }
                s.dlss_registration = registration;
                self.log(
                    "Native renderer NGX registration retained for native game handles across backend changes.",
                );
            }
            setup.dlss_registration = s.dlss_registration.cast();
        }
        // FSR and XeSS build their pipelines at the first dispatch: prepared off this thread.
        if prepare::prepared(s.backend) {
            return self.stage(s, &setup, key, pass);
        }
        if let Some(previous) = s.preparing.take() {
            self.log(&format!(
                "Native renderer abandons the SR context prepared for backend={}.",
                previous.key.backend
            ));
        }
        // Retire this SR feature's resources after GPU completion. Its registration remains
        // alive for native evaluation and for a later SR context on the same device.
        if !s.context.is_null() {
            unsafe { leaf::sr12_destroy(s.context) };
            s.context = null_mut();
        }
        let mut replacement = null_mut();
        let result = unsafe { leaf::sr12_create(&setup, &mut replacement) };
        if result != BACKEND_OK {
            return result;
        }
        self.adopt(s, replacement, key);
        BACKEND_OK
    }

    fn adopt(&self, s: &mut State, context: Handle, key: ContextKey) {
        s.context = context;
        let _ = unsafe { leaf::sr12_set_sharpening(s.context, &s.sharpening) };
        s.capture_update = s.capture_enabled;
        s.key = key;
        s.reset = true;
        self.log(&format!(
            "Native renderer SR context backend={} quality={} input={}x{} output={}x{}.",
            key.backend, key.quality, key.render.0, key.render.1, key.output.0, key.output.1
        ));
    }

    /* An FSR or XeSS context for `key`, created and warmed on a worker (render_host/prepare.rs)
    while the current context keeps serving. PENDING until it is built; the first pass after that
    which finds the slots drained replaces the current context with it. The latest key wins, and
    a refused key answers its refusal without being tried again. */
    fn stage(&self, s: &mut State, setup: &SrSetup, key: ContextKey, pass: &Pass) -> i32 {
        if let Some((refused, result)) = s.refused
            && refused == key
        {
            return result;
        }
        if s.preparing
            .as_ref()
            .is_none_or(|pending| pending.key != key)
        {
            if let Some(previous) = s.preparing.take() {
                self.log(&format!(
                    "Native renderer supersedes the SR context prepared for backend={}.",
                    previous.key.backend
                ));
            }
            s.refused = None;
            self.log(&format!(
                "Native renderer preparing SR backend={} quality={} output={}x{} on a worker \
                 thread; the current context serves until its resources are ready.",
                key.backend, key.quality, key.output.0, key.output.1
            ));
            s.preparing = Some(prepare::Pending::start(
                key, setup, &LEAVES, &s.standby, pass,
            ));
        }
        let say = |line: &[u8]| self.log(&String::from_utf8_lossy(line));
        let Some(pending) = s.preparing.as_ref() else {
            return prepare::PENDING;
        };
        // The submission callback must first identify the fence of every old recording. GPU
        // completion controls retirement of the old context, not adoption of the new one.
        if !pending.finished() || s.slots.iter().any(|slot| slot.pending) {
            pending.log(say);
            return prepare::PENDING;
        }
        let Some(staged) = s.preparing.as_mut().and_then(|pending| pending.settle(say)) else {
            return prepare::PENDING;
        };
        s.preparing = None;
        if staged.result != BACKEND_OK {
            s.refused = Some((key, staged.result));
            self.log(&format!(
                "Native renderer SR backend={} refused ({}); keeping the current context.",
                key.backend, staged.result
            ));
            return staged.result;
        }
        if !s.context.is_null() {
            if s.fence_value == 0
                || s.fence
                    .as_ref()
                    .and_then(|fence| self.completed(fence))
                    .is_some_and(|value| value >= s.fence_value)
            {
                unsafe { leaf::sr12_destroy(s.context) };
            } else {
                s.retired_contexts.push((s.fence_value, s.context));
            }
            // Each context owns its heaps and recording slots. All previous lists have already
            // been submitted, and their common fence value protects the retired context.
            s.slots.fill(EMPTY_SLOT);
        }
        self.adopt(s, staged.into_context(), key);
        // A context prepared for a RECONFIGURE plan publishes that plan now.
        if key.render == (0, 0) {
            self.publish_plan(s, key);
        }
        BACKEND_OK
    }

    // Publishes a planned context's render extent (rsf_sr12_plan) with its vendor's sampling.
    fn publish_plan(&self, s: &mut State, key: ContextKey) -> bool {
        let output = [key.output.0, key.output.1];
        let (mut width, mut height) = (0, 0);
        let planned = unsafe { leaf::sr12_plan(s.context, &mut width, &mut height) };
        if planned != BACKEND_OK
            || !(1..=output[0]).contains(&width)
            || !(1..=output[1]).contains(&height)
        {
            return false;
        }
        s.key.render = (width, height);
        s.plan = Config::plan(true, key.backend, output, [width, height]);
        s.plan_quality = key.quality;
        self.log(&format!(
            "Native renderer render plan backend={} quality={} {width}x{height} -> {}x{}, \
             jitter phases {}, LOD bias {:.3}.",
            key.backend, key.quality, output[0], output[1], s.plan.jitter_phases, s.plan.lod_bias
        ));
        true
    }

    // A RECONFIGURE pass: plans the saved backend and quality at the pass's output extent and
    // publishes the result through render_config. The provider's context chooses the render
    // extent, and its vendor sampling gives jitter phases and LOD bias; the integration applies
    // them. The context stays for inputs that arrive at the planned extents. The engine keeps
    // its native evaluation for this pass either way.
    fn plan(&self, s: &mut State, pass: &Pass, served: bool) -> i32 {
        let camera = &pass.camera;
        let output = [camera.output_width, camera.output_height];
        s.reset = true;
        s.plan = native_plan(output);
        if output.contains(&0) {
            return INVALID;
        }
        if !served {
            return NOT_READY;
        }
        // A prepared backend drains only to commit (stage).
        if !prepare::prepared(s.backend) && !self.drain(s) {
            return BUSY;
        }
        let key = ContextKey {
            backend: s.backend,
            quality: s.settings.sr_quality,
            preset: s.preset,
            exposure: !pass.exposure.is_null(),
            render: (0, 0),
            output: (output[0], output[1]),
        };
        // Pending: the plan stays native, and is published when the context commits.
        let result = self.configure(s, pass, key, true);
        if result == prepare::PENDING {
            return NOT_READY;
        }
        if result != BACKEND_OK {
            return result;
        }
        self.publish_plan(s, key);
        NOT_READY
    }

    fn process(&self, commands: Handle, pass: *const Pass) -> i32 {
        let Some(pass) = (unsafe { checked(pass) }) else {
            return INVALID;
        };
        // A RECONFIGURE pass only plans; it needs the output extent, not a camera.
        let reconfigure = pass.flags & RSF_GAME_RENDER_RECONFIGURE != 0;
        if commands.is_null()
            || (pass.camera_valid == 0 && !reconfigure)
            || pass.session_id != self.session
        {
            return INVALID;
        }
        if unsafe { leaf::depth_domains(pass) } != 0 {
            return INVALID;
        }
        let mut guard = self.lock();
        let s = &mut *guard;
        self.flush_captures(s);
        self.poll(s);
        if reconfigure
            && (self.poisoned.load(Ordering::Relaxed)
                || !s.enabled
                || leaf::dlss_preset_valid(s.preset) == 0)
        {
            let output = [pass.camera.output_width, pass.camera.output_height];
            s.plan = native_plan(output);
            s.reset = true;
            return NOT_READY;
        }
        if self.poisoned.load(Ordering::Relaxed)
            || !s.enabled
            || leaf::dlss_preset_valid(s.preset) == 0
        {
            s.reset = true;
            return NOT_READY;
        }
        let Some(owner) = (unsafe { com_ref::owned(leaf::child_device(commands)) }) else {
            return NOT_READY;
        };
        if s.device.is_none() {
            let Some(fence) = (unsafe { com_ref::owned(leaf::create_fence(owner.as_raw())) })
            else {
                return NOT_READY;
            };
            s.device = Some(owner.clone());
            s.fence = Some(fence);
        }
        if s.device
            .as_ref()
            .is_some_and(|device| device.as_raw() != owner.as_raw())
        {
            return NATIVE_REFUSED;
        }
        drop(owner);
        // Auto needs the owning adapter, which is known only once the game records a pass.
        s.backend = self.resolve_backend(s);
        let served = matches!(
            s.backend,
            RSF_SR_DLSS..=RSF_SR_XESS | RSF_SR_SPATIAL | RSF_SR_STUAA
        ) && has(self.sr_choices, s.backend);
        if reconfigure {
            return self.plan(s, pass, served);
        }
        if !served {
            s.reset = true;
            return NOT_READY;
        }
        let camera = &pass.camera;
        let render = (camera.render_width, camera.render_height);
        let output = (camera.output_width, camera.output_height);
        // Inputs at the planned extents run the planned quality; others the nearest ratio's.
        let planned = s.plan.enabled != 0
            && s.plan.sr_backend == s.backend
            && (s.plan.render_width, s.plan.render_height) == render
            && (s.plan.output_width, s.plan.output_height) == output;
        let key = ContextKey {
            backend: s.backend,
            quality: if planned {
                s.plan_quality
            } else {
                infer_quality(camera.render_width, camera.output_width)
            },
            preset: s.preset,
            exposure: !pass.exposure.is_null(),
            render,
            output,
        };
        // A context being prepared for a RECONFIGURE plan stays the target until it commits.
        let key = match &s.preparing {
            Some(pending)
                if pending.key.render == (0, 0)
                    && (
                        pending.key.backend,
                        pending.key.output,
                        pending.key.exposure,
                    ) == (key.backend, key.output, key.exposure) =>
            {
                pending.key
            }
            _ => key,
        };
        if s.context.is_null() || s.key != key {
            // A prepared backend drains only to commit (stage); the others replace it here.
            if !prepare::prepared(s.backend) && !self.drain(s) {
                return BUSY;
            }
            let result = self.configure(s, pass, key, key.render == (0, 0));
            // While another context is built, or after it was refused, the current one serves
            // inputs at its own extents.
            let serves = !s.context.is_null()
                && (s.key.render, s.key.output, s.key.exposure)
                    == (key.render, key.output, key.exposure);
            if result != BACKEND_OK && !(serves && prepare::prepared(s.backend)) {
                if result == prepare::PENDING {
                    s.reset = true;
                    return NOT_READY;
                }
                return result;
            }
        }
        self.update_capture(s, pass.native_frame);
        let Some(completed) = s.fence.as_ref().and_then(|fence| self.completed(fence)) else {
            s.reset = true;
            return NOT_READY;
        };
        let mut index = s
            .slots
            .iter()
            .position(|slot| !slot.pending && completed >= slot.fence_value);
        if index.is_none() {
            // A submitted slot can be joined. An unsubmitted one must never block its producer.
            index =
                (0..SLOTS).find(|&i| !s.slots[i].pending && self.wait(s, s.slots[i].fence_value));
        }
        let Some(index) = index else {
            s.reset = true;
            return BUSY;
        };
        let mut copied = *pass;
        if s.reset {
            copied.flags |= RSF_GAME_RENDER_RESET;
        }
        // Reserve before evaluation: a failure can still contain normalization or vendor commands.
        s.serial += 1;
        s.slots[index] = Slot {
            commands,
            serial: s.serial,
            fence_value: 0,
            pending: true,
            capture_retired: !s.capture_enabled,
            native_frame: pass.native_frame,
        };
        self.observed_commands[index].store(commands, Ordering::Release);
        let result = unsafe { leaf::sr12_evaluate(s.context, commands, &copied, index as u32) };
        s.reset = result != BACKEND_OK;
        if result != s.last_result {
            self.log(&format!(
                "Native renderer RSF SR evaluation result={result} frame={}.",
                pass.native_frame
            ));
            s.last_result = result;
        }
        result
    }

    fn submit(&self, native_queue: Handle, id: u64, count: u32, lists: *const Handle, begin: bool) {
        let mut guard = self.lock();
        let s = &mut *guard;
        if native_queue.is_null() {
            return;
        }
        // The plugin observes only the renderer's selected DIRECT queue. Retain it before the
        // first upscale so the overlay also works on the opening menus.
        if s.queue.is_none() && !self.engine_streamline {
            s.queue = unsafe { retain_object(native_queue) };
        }
        if s.context.is_null() {
            return;
        }
        let Some(fence) = s.fence.as_ref().map(Interface::as_raw) else {
            return;
        };
        if begin {
            let lists = if lists.is_null() || count == 0 {
                &[][..]
            } else {
                unsafe { std::slice::from_raw_parts(lists, count as usize) }
            };
            let snapshot: Vec<(usize, u64)> = s
                .slots
                .iter()
                .enumerate()
                .filter(|(_, slot)| slot.pending && lists.contains(&slot.commands))
                .map(|(index, slot)| (index, slot.serial))
                .collect();
            if !snapshot.is_empty()
                && let Entry::Vacant(entry) = s.submitting.entry(id)
            {
                entry.insert(snapshot);
            }
            // Final scenes recorded on one of these lists apart from their SR evaluation.
            let scenes: Vec<u64> = s
                .scenes
                .iter()
                .filter(|scene| {
                    scene.list != 0 && !scene.submitted && lists.contains(&(scene.list as Handle))
                })
                .map(|scene| scene.frame)
                .collect();
            if !scenes.is_empty()
                && let Entry::Vacant(entry) = s.submitting_scenes.entry(id)
            {
                entry.insert(scenes);
            }
            return;
        }
        // Their list was executed: the scene is submitted, on whichever queue the engine presents
        // from. It retires no SR slot and needs no fence value of its own.
        for frame in s.submitting_scenes.remove(&id).unwrap_or_default() {
            let scene = &mut s.scenes[(frame % SCENES as u64) as usize];
            if scene.frame == frame && scene.list != 0 && !scene.submitted {
                scene.submitted = true;
                unsafe { leaf::fg_submitted(scene.session, scene.source) };
            }
        }
        let Some(entry) = s.submitting.remove(&id) else {
            return;
        };
        if s.queue
            .as_ref()
            .is_some_and(|queue| queue.as_raw() != native_queue)
        {
            self.poisoned.store(true, Ordering::Relaxed);
            self.log("Native renderer SR refused: its recordings reached multiple DIRECT queues.");
            return;
        }
        if s.queue.is_none() {
            s.queue = unsafe { retain_object(native_queue) };
        }
        s.fence_value += 1;
        let value = s.fence_value;
        if unsafe { leaf::queue_signal(native_queue, fence, value) } == 0 {
            self.poisoned.store(true, Ordering::Relaxed);
            self.log("Native renderer SR queue fence signal failed; GPU resources remain pinned.");
            return;
        }
        for (index, recording) in entry {
            let slot = &mut s.slots[index];
            if slot.pending && slot.serial == recording {
                slot.pending = false;
                slot.fence_value = value;
                self.observed_commands[index].store(null_mut(), Ordering::Release);
            }
            let frame = slot.native_frame;
            let scene = &mut s.scenes[(frame % SCENES as u64) as usize];
            if scene.frame == frame && scene.recording == recording {
                scene.submitted = true;
                unsafe { leaf::fg_submitted(scene.session, scene.source) };
            }
        }
    }

    fn scene(&self, commands: Handle, pass: &Pass) {
        let mut guard = self.lock();
        let s = &mut *guard;
        if s.context.is_null()
            || pass.session_id != self.session
            || pass.color_input.is_null()
            || pass.scene_surface.is_null()
            || pass.native_frame == 0
        {
            return;
        }
        let recorded = s.slots.iter().position(|slot| {
            slot.pending && slot.commands == commands && slot.native_frame == pass.native_frame
        });
        let scene = match recorded {
            // On the list that carries the frame's SR evaluation: captured with it and submitted
            // with that recording.
            Some(index) => {
                let result =
                    unsafe { leaf::sr12_capture_scene(s.context, commands, pass, index as u32) };
                Scene {
                    session: pass.session_id,
                    frame: pass.native_frame,
                    source: pass.source_frame_id,
                    recording: s.slots[index].serial,
                    surface: pass.scene_surface as usize,
                    submitted: false,
                    captured: result == BACKEND_OK,
                    list: 0,
                }
            }
            // On a list of the engine's own, after the frame's SR evaluation was recorded on
            // another (an engine that composes its final picture in a separate present list). The
            // frame number pairs the two; the scene is submitted when this list is. The SR
            // capture belongs to the evaluation's command slot and is not taken here.
            None if !commands.is_null()
                && s.slots
                    .iter()
                    .any(|slot| slot.serial != 0 && slot.native_frame == pass.native_frame) =>
            {
                // A list reused before its earlier scene was submitted carries only the new one.
                for earlier in s.scenes.iter_mut() {
                    if earlier.list == commands as usize && !earlier.submitted {
                        earlier.list = 0;
                    }
                }
                Scene {
                    session: pass.session_id,
                    frame: pass.native_frame,
                    source: pass.source_frame_id,
                    recording: 0,
                    surface: pass.scene_surface as usize,
                    submitted: false,
                    captured: false,
                    list: commands as usize,
                }
            }
            None => return,
        };
        s.scenes[(pass.native_frame % SCENES as u64) as usize] = scene;
        if pass.source_frame_id != 0 {
            unsafe { leaf::fg_hudless(commands, pass) };
        }
    }

    fn window(&self, pass: &Pass) {
        let mut guard = self.lock();
        let s = &mut *guard;
        if pass.native_frame == 0 {
            return;
        }
        let scene = s.scenes[(pass.native_frame % SCENES as u64) as usize];
        let matched = scene.session == pass.session_id
            && scene.frame == pass.native_frame
            && scene.surface == pass.scene_surface as usize
            && scene.submitted;
        if matched && pass.source_frame_id != 0 && scene.source == pass.source_frame_id {
            unsafe { leaf::fg_window(pass) };
        }
        let report = s.scene_reports < 8;
        s.scene_reports += 1;
        if report || scene.captured {
            self.log(&format!(
                "Native renderer scene/Present frame={} input={} submitted={} surface_match={} captured={}.",
                pass.native_frame,
                pass.source_frame_id,
                u32::from(scene.submitted),
                u32::from(matched),
                u32::from(scene.captured)
            ));
        }
    }

    fn present(&self, swapchain: Handle, interval: u32, flags: u32, begin: bool) {
        let test = flags & PRESENT_TEST != 0;
        if begin && !test {
            self.overlay(swapchain);
        }
        let mut guard = self.lock();
        let s = &mut *guard;
        self.flush_captures(s);
        if !begin && !test {
            s.application_presents += 1;
        }
        let begin = u32::from(begin);
        let result = unsafe {
            let registration = if s.dlss_registration.is_null() {
                s.standby.handle().cast()
            } else {
                s.dlss_registration
            };
            if !registration.is_null() {
                leaf::registration_present(registration, swapchain, interval, flags, begin)
            } else if !s.context.is_null() {
                leaf::sr12_present(s.context, swapchain, interval, flags, begin)
            } else {
                BACKEND_OK
            }
        };
        if result != BACKEND_OK {
            self.poisoned.store(true, Ordering::Relaxed);
            self.log(
                "Native renderer SR manual Present bookkeeping failed; native evaluation retained.",
            );
        }
    }

    // The frontend status from saved `values`, the FG snapshot and the host state.
    fn status(&self, s: &mut State, values: &Settings, fg: &FgStatus, now: u64) -> Status {
        let backend = leaf::present_backend();
        let valid =
            fg.available != 0 && fg.vendor.valid_statistics & RSF_FG_STAT_TOTAL_PRESENTED != 0;
        s.rates.sample(
            s.application_presents,
            backend,
            fg.vendor.total_presented,
            valid,
            now,
        );
        let recent = s.feedback_tick != 0 && now.wrapping_sub(s.feedback_tick) < 1000;
        let mut value = Status {
            struct_size: size_of::<Status>() as u32,
            abi_version: RSF_RENDER_FRONTEND_ABI_VERSION,
            sr_enabled: u32::from(s.enabled),
            sr_requested_backend: s.backend,
            sr_effective_backend: if s.enabled
                && s.renderer_reason == 0
                && s.last_dispatch == 0
                && now.wrapping_sub(s.feedback_tick) < 1000
            {
                s.key.backend
            } else {
                0
            },
            render_width: s.key.render.0,
            render_height: s.key.render.1,
            output_width: s.key.output.0,
            output_height: s.key.output.1,
            fg_requested_backend: values.fg_backend,
            fg_effective_backend: backend,
            fg_requested: u32::from(values.fg_enabled != 0),
            fg_active: fg.vendor.active,
            requested_generated: values.generated_frames,
            effective_generated: fg.vendor.effective_generated_frames,
            max_generated: fg.vendor.max_generated_frames,
            foreground: unsafe { leaf::foreground() },
            latency_requested: values.latency,
            latency_effective: fg.vendor.effective_reflex,
            renderer_reason: s.renderer_reason,
            fg_reason: fg.reason,
            sr_result: s.last_dispatch,
            fg_result: fg.last_result,
            fg_vendor_result: fg.vendor.vendor_status,
            output_fps_valid: u32::from(s.rates.output_valid && valid),
            status_overlay: u32::from(s.status_overlay),
            sr_backend_choices: self.sr_choices,
            fg_backend_choices: leaf::present_backend_choices(),
            base_fps: s.rates.base_fps,
            output_fps: s.rates.output_fps,
            native_frame: s.native_frame,
            source_frame: fg.source_frame_id,
            tagged_frames: fg.tagged_frames,
            application_presents: s.application_presents,
            output_presents: fg.vendor.total_presented,
            ..Status::default()
        };
        if value.fg_requested == 0 {
            value.fg_requested_backend = 0;
            if fg.vendor.configured_mode == RSF_FG_OFF {
                value.fg_effective_backend = 0;
            }
        }
        let reason = if value.fg_requested == 0 {
            "Disabled by setting"
        } else if value.sr_enabled == 0 {
            "RSF SR input path is disabled"
        } else if self.poisoned.load(Ordering::Relaxed) {
            "GPU submission or presentation failed"
        } else if recent && s.renderer_reason != 0 {
            RENDERER_REASONS
                .get(s.renderer_reason as usize)
                .copied()
                .unwrap_or("Renderer refused frame")
        } else if fg.available == 0 {
            "FG presentation unavailable"
        } else if fg.last_result != 0 {
            "FG backend error"
        } else if let Some(description) = crate::fg_reasons::text(fg.reason) {
            description
        } else if fg.vendor.active != 0 {
            "Active"
        } else if value.foreground == 0 {
            "Game is in background"
        } else {
            "SDK reports inactive"
        };
        crate::write_c_text(&mut value.reason, reason.as_bytes());
        value
    }

    fn empty_fg() -> FgStatus {
        FgStatus {
            struct_size: size_of::<FgStatus>() as u32,
            ..unsafe { std::mem::zeroed() }
        }
    }

    fn status_get(&self) -> Result<Status, i32> {
        let mut fg = Self::empty_fg();
        if unsafe { leaf::fg_status_try(&mut fg) } == 0 && self.fg_installed() {
            return Err(BUSY);
        }
        let mut state = self.try_lock().ok_or(BUSY)?;
        let values = state.settings;
        let now = unsafe { leaf::tick() };
        Ok(self.status(&mut state, &values, &fg, now))
    }

    fn settings_get(&self) -> Result<Settings, i32> {
        Ok(self.try_lock().ok_or(BUSY)?.settings)
    }

    // Checked by the Runtime's settings rule, then saved in one section write and applied.
    fn settings_apply(&self, request: &Settings) -> i32 {
        if settings_store::refused(request, self.sr_choices) != 0 {
            return INVALID;
        }
        let Some(mut state) = self.try_lock() else {
            return BUSY;
        };
        let written =
            unsafe { rsf_settings_store_write(self.ini.as_ptr(), self.section.as_ptr(), request) };
        if written != OK {
            return written;
        }
        state.poll_tick = 0;
        self.poll(&mut state);
        OK
    }

    fn update_capture(&self, state: &mut State, first_frame: u64) {
        if !state.capture_update {
            return;
        }
        let (path, frames) = if state.capture_enabled {
            (state.capture_directory.as_ptr(), 4)
        } else {
            (c"".as_ptr(), 0)
        };
        let result = unsafe { leaf::sr12_capture(state.context, path, first_frame, frames) };
        if result == BACKEND_OK {
            state.capture_update = false;
        }
    }

    fn diagnostic_options(&self, graphics: bool) -> [HostOption; 1] {
        [HostOption {
            label: c"D3D12 validation and DRED".as_ptr(),
            kind: RSF_OVERLAY_HOST_OPTION_TOGGLE,
            value: i32::from(graphics),
            minimum: 0,
            maximum: 1,
            step: 1,
            divisor: 1,
            restart: 1,
            reserved: 0,
        }]
    }

    fn diagnostic_intent(&self, intent: &Intent) {
        if intent.host_option_changed == 0
            || intent.host_option_index as usize != GRAPHICS_DIAGNOSTICS
            || !(0..=1).contains(&intent.host_option_value)
        {
            return;
        }
        let Some(mut state) = self.try_lock() else {
            self.log("Diagnostic setting request refused while the render host is busy.");
            return;
        };
        let enabled = intent.host_option_value != 0;
        if unsafe {
            settings_store::rsf_settings_store_write_integer(
                self.ini.as_ptr(),
                self.section.as_ptr(),
                c"GraphicsDiagnostics".as_ptr(),
                u32::from(enabled),
            )
        } != OK
        {
            self.log("Could not save the diagnostic setting.");
            return;
        }
        state.graphics_diagnostics = enabled;
    }

    fn overlay(&self, chain: Handle) {
        thread_local! {
            static STATUS: Cell<Status> = Cell::new(Status {
                struct_size: size_of::<Status>() as u32,
                abi_version: RSF_RENDER_FRONTEND_ABI_VERSION,
                ..Status::default()
            });
            static FG: Cell<FgStatus> = Cell::new(Host::empty_fg());
            // Upscale workers own the renderer lock for most of a busy frame. A busy settings
            // observer must not remove the HUD or panel from that frame.
            static PREFS: Cell<Option<Settings>> = const { Cell::new(None) };
            static SR_CHANGE: Cell<[u32; 2]> = const { Cell::new([0; 2]) };
        }
        let (queue, quality, graphics) = {
            let s = self.lock();
            (
                s.overlay_queue.clone().or_else(|| s.queue.clone()),
                s.key.quality,
                s.graphics_diagnostics,
            )
        };
        let Some(queue) = queue else {
            return;
        };
        let Some(device) = (unsafe { com_ref::owned(leaf::child_device(queue.as_raw())) }) else {
            return;
        };
        let mut fresh = Self::empty_fg();
        let fg_fresh = unsafe { leaf::fg_status_try(&mut fresh) } != 0;
        // One published snapshot serves both status and panel settings.
        if let Some(mut state) = self.try_lock() {
            let values = state.settings;
            if fg_fresh || !self.fg_installed() {
                let now = unsafe { leaf::tick() };
                STATUS.set(self.status(&mut state, &values, &fresh, now));
            }
            PREFS.set(Some(values));
        }
        if fg_fresh {
            FG.set(fresh);
        }
        let status = STATUS.get();
        let fg = FG.get();
        let Some(mut prefs) = PREFS.get() else {
            return;
        };
        let mut stats = Stats {
            struct_size: size_of::<Stats>() as u32,
            backend_loaded: 1,
            backend_supported: u32::from(status.sr_effective_backend != 0),
            ..Stats::default()
        };
        // Auto stays the selected choice and is named by the provider it resolved to.
        let resolved = if prefs.sr_backend == RSF_SR_AUTO {
            self.automatic_backend.load(Ordering::Relaxed)
        } else {
            prefs.sr_backend
        };
        let mut adapter = Adapter::default();
        let vendor = (unsafe { leaf::adapter(device.as_raw(), &mut adapter) } != 0)
            .then_some(adapter.vendor);
        let offered = self.vendors.offered(vendor, self.sr_choices);
        sr_card(&mut stats, prefs.sr_backend, resolved, offered);
        stats.requested_backend = stats.backend;
        stats.enabled = prefs.sr_enabled;
        stats.quality = quality;
        [stats.sr_change_id, stats.sr_change_status] = SR_CHANGE.get();
        stats.sharpening_available = 1;
        fill_sharpening_stats(
            &mut stats,
            &sharpening_of(&prefs, &sharpening_policy::defaults()),
        );
        stats.have_depth = u32::from(status.sr_effective_backend != 0);
        stats.dlss_preset = prefs.dlss_preset;
        stats.refusal_reason = if status.fg_requested != 0 && status.fg_active == 0 {
            status.reason.as_ptr()
        } else {
            null()
        };
        stats.render_width = status.render_width;
        stats.render_height = status.render_height;
        stats.output_width = status.output_width;
        stats.output_height = status.output_height;
        stats.application_presented_frames = status.application_presents;
        stats.show_performance_hud = prefs.status_overlay;
        stats.ui_preferences = self.ui_preferences.load(Ordering::Relaxed);
        stats.sample_qpc = crate::now_qpc();
        stats.qpc_frequency = crate::qpc_frequency();
        unsafe { leaf::overlay_fill_fg(&mut stats, &fg) };
        // Keep the saved provider for re-enabling FG, but Off is the selected UI choice while
        // disabled. A retained SDK context is not an active provider.
        stats.fg_requested_backend = if prefs.fg_enabled != 0 {
            prefs.fg_backend
        } else {
            0
        };
        if prefs.fg_enabled == 0 && fg.vendor.configured_mode == RSF_FG_OFF {
            stats.fg_backend = 0;
        }
        stats.fg_backend_choices = leaf::present_backend_choices()
            | RSF_OVERLAY_FG_RUNTIME_SWITCH
            | 1
            | (1 << RSF_FG_BACKEND_AUTO);
        stats.fg_requested_mode = if prefs.fg_enabled != 0 {
            RSF_FG_FIXED
        } else {
            RSF_FG_OFF
        };
        stats.fg_requested_generated = prefs.generated_frames;
        stats.reflex_requested_mode = prefs.latency;
        stats.frame_limit_us = prefs.frame_limit_us;
        stats.display_refresh_mhz = crate::frame_limit::pacing_refresh_mhz();
        let options = self.diagnostic_options(graphics);
        stats.host_options = options.as_ptr();
        stats.host_option_count = options.len() as u32;
        let saved = crate::overlay_saved::Frame::new(self.user());
        saved.attach(&mut stats);
        let mut intent = Intent {
            struct_size: size_of::<Intent>() as u32,
            ..Intent::default()
        };
        let shown = unsafe {
            leaf::overlay_present(
                device.as_raw(),
                queue.as_raw(),
                chain,
                &stats,
                &mut intent,
                Some(backend_log),
                self.user(),
            )
        };
        if shown == 0 {
            return;
        }
        self.diagnostic_intent(&intent);
        saved.apply(&intent);
        if intent.ui_preferences_changed != 0 && intent.ui_preferences != stats.ui_preferences {
            self.ui_preferences
                .store(intent.ui_preferences, Ordering::Relaxed);
            let saved = unsafe {
                rsf_settings_store_write_layout(
                    self.ini.as_ptr(),
                    self.section.as_ptr(),
                    intent.ui_preferences,
                )
            };
            if saved != OK {
                self.log("RSF overlay: panel layout applied for this session; the save failed.");
            }
        }
        if !settings_changed(&intent) {
            return;
        }
        apply_settings_intent(&mut prefs, &intent);
        let applied = self.settings_apply(&prefs) == OK;
        if intent.sr_change_id != 0 && (intent.quality_changed != 0 || intent.enabled_changed != 0)
        {
            SR_CHANGE.set([
                intent.sr_change_id,
                if applied {
                    RSF_OVERLAY_SR_CHANGE_APPLIED
                } else {
                    RSF_OVERLAY_SR_CHANGE_REFUSED
                },
            ]);
        }
        if applied {
            PREFS.set(Some(prefs));
        } else {
            self.log("RSF overlay settings request refused; saved settings retained.");
        }
    }
}

// Service callbacks use the published host as their user pointer.
unsafe extern "C" fn process(user: *mut c_void, commands: Handle, pass: *const Pass) -> i32 {
    let host = host_from(user);
    let result = host.process(commands, pass);
    // A RECONFIGURE pass only plans and always keeps the engine's evaluation; the render plan line
    // reports it. The dispatch line follows evaluations.
    let planning =
        unsafe { checked(pass) }.is_some_and(|pass| pass.flags & RSF_GAME_RENDER_RECONFIGURE != 0);
    let mut s = host.lock();
    if !planning && result != s.last_dispatch {
        host.log(&format!(
            "Native renderer SR host dispatch result={result}; {}.",
            if result == 0 {
                "RSF output accepted"
            } else {
                "native evaluation retained"
            }
        ));
        s.last_dispatch = result;
    }
    result
}

// The last RECONFIGURE plan, as one snapshot. Disabled at its output extent when SR is off, the
// provider refused, or the settings changed since; a RECONFIGURE pass plans again.
unsafe extern "C" fn render_config(user: *mut c_void, output: *mut Config) -> c_int {
    if !unsafe { has_capacity(output) } {
        return 0;
    }
    let plan = host_from(user).lock().plan;
    unsafe { output.write(plan) };
    1
}

unsafe extern "C" fn submit(
    user: *mut c_void,
    queue: Handle,
    id: u64,
    count: u32,
    lists: *const Handle,
    begin: u32,
) {
    host_from(user).submit(queue, id, count, lists, begin != 0);
}

unsafe extern "C" fn observer_submit(
    user: *mut c_void,
    queue: Handle,
    id: u64,
    count: u32,
    lists: *const Handle,
    begin: u32,
) {
    let host = host_from(user);
    let lists_slice = if lists.is_null() || count == 0 {
        &[][..]
    } else {
        unsafe { std::slice::from_raw_parts(lists, count as usize) }
    };
    // Vendor initialization can submit its private lists while the renderer lock is held. Only
    // adapter recordings need retirement through this host.
    let tracked = host.observed_commands.iter().any(|entry| {
        let pointer = entry.load(Ordering::Acquire);
        !pointer.is_null() && lists_slice.contains(&pointer)
    });
    if tracked {
        host.submit(queue, id, count, lists, begin != 0);
    }
}

unsafe extern "C" fn observer_chain(user: *mut c_void, queue: Handle, _: Handle, _: Handle) {
    let host = host_from(user);
    let mut s = host.lock();
    s.overlay_queue = unsafe { retain_object(queue) };
    host.graphics_ready.store(true, Ordering::Release);
    host.log("Native graphics observer selected the adapter's window and presentation queue.");
}

unsafe extern "C" fn present(
    user: *mut c_void,
    swapchain: Handle,
    interval: u32,
    flags: u32,
    begin: u32,
) {
    host_from(user).present(swapchain, interval, flags, begin != 0);
}

unsafe extern "C" fn render_pass(
    user: *mut c_void,
    commands: Handle,
    pass: *const Pass,
    begin: u32,
) {
    let Some(pass) = (unsafe { checked(pass) }) else {
        return;
    };
    let host = host_from(user);
    if pass.role == RSF_GAME_RENDER_FINAL_SCENE && begin == 0 {
        host.scene(commands, pass);
    }
    if pass.role == RSF_GAME_RENDER_WINDOW && begin != 0 {
        host.window(pass);
    }
}

unsafe extern "C" fn cpu_event(_: *mut c_void, event: *const CpuEvent) {
    unsafe { leaf::fg_cpu(event) };
}

unsafe extern "C" fn process_latency(user: *mut c_void, event: *const LatencyEvent) -> i32 {
    let host = host_from(user);
    let Some(fact) = (unsafe { checked(event) }).filter(|fact| fact.session_id == host.session)
    else {
        return INVALID;
    };
    {
        let mut s = host.lock();
        host.poll(&mut s);
    }
    let result = if host.fg_installed() {
        unsafe { leaf::fg_latency(event) }
    } else {
        BACKEND_NOT_READY
    };
    if result == BACKEND_OK && host.latency_reports.fetch_add(1, Ordering::Relaxed) < 12 {
        host.log(&format!(
            "Native renderer latency boundary={} source={} thread={} owned=1.",
            fact.marker,
            fact.source_frame_id,
            unsafe { GetCurrentThreadId() }
        ));
    }
    result
}

unsafe extern "C" fn render_feedback(user: *mut c_void, event: *const Feedback) {
    let host = host_from(user);
    let Some(event) = (unsafe { checked(event) }).filter(|event| event.session_id == host.session)
    else {
        return;
    };
    let mut s = host.lock();
    s.renderer_reason = event.reason;
    s.feedback_tick = unsafe { leaf::tick() };
    if event.native_frame != 0 {
        s.native_frame = event.native_frame;
    }
}

// Admission and the immutable host description. Nothing is installed yet.
unsafe fn describe(setup: &Setup, services: &Services) -> Host {
    let ini = unsafe { wide_copy(setup.configuration_path) };
    let section = unsafe { wide_copy(setup.configuration_section) };
    let mut capture = vec![0u16; CAPTURE_PATH];
    let length = unsafe {
        GetPrivateProfileStringW(
            section.as_ptr(),
            w!("SRCaptureDirectory"),
            w!(""),
            capture.as_mut_ptr(),
            CAPTURE_PATH as u32,
            ini.as_ptr(),
        )
    } as usize;
    capture.truncate(length);
    let capture = rsf_game_sys::profile_text::decode(capture);
    let capture_enabled = !capture.is_empty();
    let graphics_diagnostics = unsafe {
        settings_store::rsf_settings_store_read_integer(
            ini.as_ptr(),
            section.as_ptr(),
            c"GraphicsDiagnostics".as_ptr(),
            0,
        )
    } != 0;
    let root = c_string(utf8(&unsafe { wide_copy(setup.runtime_directory) }));
    let text = |value: *const c_char| {
        if value.is_null() {
            CString::default()
        } else {
            unsafe { std::ffi::CStr::from_ptr(value) }.to_owned()
        }
    };
    let host = Host {
        state: Mutex::new(State::new()),
        ini,
        section,
        session: services.session_id,
        // The engine reports no spatial scaler of its own; sr12 serves Spatial (FSR1) itself.
        sr_choices: setup.sr_backend_choices,
        vendors: Vendors {
            paths: VendorPaths::new(&root),
            engine_type: setup.engine_type,
            application_id: setup.application_id,
            engine_version: text(setup.engine_version_utf8),
            project_id: text(setup.project_id_utf8),
        },
        window_filter: setup.accept_window,
        window_user: setup.user,
        logger: services.log,
        logger_user: services.user,
        engine_streamline: setup.presentation_owner == ENGINE_PRESENTATION,
        explicit: setup.presentation_owner == EXPLICIT_PRESENTATION,
        fg_installed: AtomicBool::new(false),
        observer: AtomicPtr::new(null_mut()),
        automatic_backend: AtomicU32::new(0),
        poisoned: AtomicBool::new(false),
        latency_reports: AtomicU32::new(0),
        observed_commands: [const { AtomicPtr::new(null_mut()) }; SLOTS],
        graphics_ready: AtomicBool::new(false),
        ui_preferences: AtomicU32::new(0),
    };
    {
        let mut state = host.lock();
        state.settings = host.read_settings_and_fg_mode().0;
        state.capture_enabled = capture_enabled;
        state.capture_directory = c_string(utf8(&capture));
        state.graphics_diagnostics = graphics_diagnostics;
    }
    host
}

// Installs the host's diagnostics, FG presentation or graphics observer. The host address is
// final: every callback receives it as its user.
fn install(host: &Host, setup: &Setup) -> i32 {
    if host.lock().graphics_diagnostics {
        let _ = leaf::diagnostics_enable(Some(backend_log), host.user());
    }
    if !host.engine_streamline {
        let mut fg: FgSetup = unsafe { std::mem::zeroed() };
        fg.struct_size = size_of::<FgSetup>() as u32;
        fg.backend = RSF_FG_BACKEND_AUTO;
        fg.max_generated_frames = u32::MAX;
        let vendors = &host.vendors;
        let paths = &vendors.paths;
        fg.runtime_directory_utf8 = paths.fidelityfx.as_ptr();
        fg.fsr3_directory_utf8 = paths.fidelityfx.as_ptr();
        fg.fsr4_directory_utf8 = paths.fidelityfx.as_ptr();
        fg.xess_directory_utf8 = paths.xess.as_ptr();
        fg.streamline_directory_utf8 = paths.streamline.as_ptr();
        fg.options = FgOptions {
            struct_size: size_of::<FgOptions>() as u32,
            mode: RSF_FG_OFF,
            generated_frames: 1,
            reflex_mode: RSF_REFLEX_ON,
            frame_limit_us: 0,
            debug: 0,
        };
        fg.depth_inverted = setup.depth_inverted;
        fg.units_to_meters = setup.units_to_meters;
        fg.runtime_switching = 1;
        fg.ui_mode = setup.ui_mode;
        fg.engine_type = vendors.engine_type;
        fg.engine_version_utf8 = vendors.engine_version.as_ptr();
        fg.project_id_utf8 = vendors.project_id.as_ptr();
        fg.log = Some(backend_log);
        fg.user = host.user();
        fg.accept_window = Some(accept_window);
        // Explicit installation prepares the presentation bridge and installs no DXGI detours;
        // the engine's creation call reaches it through rsf_render_host_create_swapchain.
        let installed = unsafe {
            if host.explicit {
                leaf::fg_install_explicit(&fg)
            } else {
                leaf::fg_install(&fg)
            }
        } == BACKEND_OK;
        host.fg_installed.store(installed, Ordering::Release);
    } else {
        let observed = ObserverSetup {
            struct_size: size_of::<ObserverSetup>() as u32,
            abi_version: 1,
            user: host.user(),
            accept_window: Some(accept_window),
            submit: Some(observer_submit),
            present: Some(present),
            swapchain: Some(observer_chain),
        };
        let mut observer = null_mut();
        if unsafe { leaf::observer_create(&observed, &mut observer) } != 0 {
            return NOT_READY;
        }
        host.observer.store(observer, Ordering::Release);
    }
    {
        let state = host.lock();
        if host.fg_installed() && state.capture_enabled {
            let _ = unsafe { leaf::fg_capture_outputs(state.capture_directory.as_ptr()) };
        }
    }
    host.log(if host.engine_streamline {
        "Engine presentation retained; SR borrows its existing graphics runtime."
    } else if host.explicit && host.fg_installed() {
        "Explicit FG presentation prepared without hooks; the engine creates its chain through the host."
    } else if host.explicit {
        "Explicit FG presentation refused; the engine creates and presents its own chain."
    } else if host.fg_installed() {
        "Shared FG presentation installed before graphics; generation starts Off."
    } else {
        "FG presentation interception refused; native presentation retained."
    });
    OK
}

unsafe fn create(setup: *const Setup, services: *mut Services) -> i32 {
    let Some(s) = (unsafe { checked(setup) }) else {
        return INVALID;
    };
    if s.configuration_path.is_null()
        || s.runtime_directory.is_null()
        || s.configuration_section.is_null()
        || unsafe { *s.configuration_section } == 0
        || s.engine_version_utf8.is_null()
        || s.presentation_owner > EXPLICIT_PRESENTATION
        || s.sr_backend_choices == 0
        || !unsafe { has_capacity(services) }
        || unsafe { (*services).session_id } == 0
    {
        return INVALID;
    }
    if s.abi_version != HOST_ABI_VERSION
        || unsafe { (*services).abi_version } != RSF_GAME_ABI_VERSION
    {
        return ABI_MISMATCH;
    }
    // Install may invoke the plugin's logger before the frontend is published.
    // A concurrent or reentrant create must stop before installing anything.
    let Ok(_creation) = CREATION.try_lock() else {
        return BUSY;
    };
    if !FRONTEND.load(Ordering::Acquire).is_null() {
        return BUSY;
    }
    let services = unsafe { &mut *services };
    let host = crate::allocate_handle(unsafe { describe(s, services) });
    if host.is_null() {
        return NOT_READY;
    }
    // Diagnostics and observer hooks may already name the host when installation is refused,
    // so a refused host is retained rather than freed.
    let result = install(unsafe { &*host }, s);
    if result != OK {
        return result;
    }
    services.process_upscale = Some(process);
    services.render_config = Some(render_config);
    services.submit = Some(submit);
    services.present = Some(present);
    services.render_pass = Some(render_pass);
    services.cpu_event = Some(cpu_event);
    services.process_latency = Some(process_latency);
    services.render_feedback = Some(render_feedback);
    services.user = host.cast();
    // The existing log callback keeps its original user argument through the runtime owner.
    services.log = Some(backend_log);
    FRONTEND.store(host, Ordering::Release);
    let owner = unsafe { &*host };
    let option = crate::sys::rsf_overlay_saved_option {
        label_utf8: c"SR and FG capture directory".as_ptr(),
        key_utf8: c"SRCaptureDirectory".as_ptr(),
        kind: crate::sys::RSF_OVERLAY_SAVED_TEXT,
        max_text_length: crate::sys::RSF_OVERLAY_SAVED_TEXT_LIMIT,
        ..Default::default()
    };
    let saved = crate::sys::rsf_overlay_saved_setup {
        struct_size: size_of::<crate::sys::rsf_overlay_saved_setup>() as u32,
        abi_version: crate::sys::RSF_OVERLAY_SAVED_OPTIONS_ABI_VERSION,
        configuration_path: owner.ini.as_ptr(),
        configuration_section: owner.section.as_ptr(),
        options: &option,
        option_count: 1,
        apply: Some(capture_directory_changed),
        user: host.cast(),
    };
    if unsafe { crate::overlay_saved::register_builtin(host.cast(), &saved) } != OK {
        owner.log("Could not register the capture directory control.");
    }
    OK
}

unsafe extern "C" fn capture_directory_changed(
    user: *mut c_void,
    _: u32,
    value: *const u16,
    length: u32,
) -> i32 {
    let Some(host) = published(user) else {
        return NOT_READY;
    };
    let units = unsafe { std::slice::from_raw_parts(value, length as usize) };
    let Ok(directory) = String::from_utf16(units) else {
        return INVALID;
    };
    host.set_capture_directory(directory)
}

impl Host {
    fn set_capture_directory(&self, directory: String) -> i32 {
        let Ok(directory) = CString::new(directory) else {
            return INVALID;
        };
        let Some(mut state) = self.try_lock() else {
            return BUSY;
        };
        if self.fg_installed() {
            let result = unsafe { leaf::fg_capture_outputs(directory.as_ptr()) };
            if result != OK {
                return result;
            }
        }
        state.capture_enabled = !directory.as_bytes().is_empty();
        state.capture_update = true;
        state.capture_directory = directory;
        OK
    }
}

#[cfg(not(test))]
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_render_host_create(setup: *const Setup, services: *mut Services) -> i32 {
    unsafe { create(setup, services) }
}

#[cfg(not(test))]
#[unsafe(no_mangle)]
extern "C" fn rsf_render_overlay_visible() -> u32 {
    crate::overlay_native12::rsf_overlay_native12_visible()
}

#[cfg(not(test))]
#[unsafe(no_mangle)]
extern "C" fn rsf_render_overlay_toggle() {
    crate::overlay_native12::rsf_overlay_native12_toggle();
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_render_host_graphics(user: *mut c_void, queue: Handle) -> i32 {
    match published(user) {
        Some(host) => unsafe { host.report_graphics(queue) },
        None => INVALID,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_render_host_device(user: *mut c_void, device: Handle) -> i32 {
    match published(user) {
        Some(host) => host.report_engine_object(device, true),
        None => NOT_READY,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_render_host_factory(user: *mut c_void, factory: Handle) -> i32 {
    match published(user) {
        Some(host) => host.report_engine_object(factory, false),
        None => NOT_READY,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_render_host_create_swapchain(
    user: *mut c_void,
    factory: Handle,
    queue: Handle,
    window: Handle,
    description: *const c_void,
    swapchain: *mut Handle,
) -> i32 {
    match published(user) {
        Some(host) => unsafe {
            host.create_swapchain(factory, queue, window, description, swapchain)
        },
        None => INVALID,
    }
}

impl Host {
    // The engine's presentation queue, reported by ENGINE and EXPLICIT hosts. OWNS retains the
    // queue from its detours and its first submission instead.
    unsafe fn report_graphics(&self, queue: Handle) -> i32 {
        if !(self.engine_streamline || self.explicit)
            || queue.is_null()
            || unsafe { leaf::queue_direct(queue) } == 0
        {
            return INVALID;
        }
        self.lock().overlay_queue = unsafe { retain_object(queue) };
        OK
    }

    // A device or factory report: ENGINE attaches its observer, EXPLICIT has nothing to attach.
    fn report_engine_object(&self, object: Handle, device: bool) -> i32 {
        if self.explicit {
            return if object.is_null() { INVALID } else { OK };
        }
        match self.observer.load(Ordering::Acquire) {
            observer if observer.is_null() => NOT_READY,
            observer if device => leaf::observer_device(observer, object),
            observer => leaf::observer_factory(observer, object),
        }
    }

    // The engine's own creation call in EXPLICIT presentation. The bridge creates the chain the
    // engine presents on; the host keeps the queue for its overlay and reports graphics ready.
    unsafe fn create_swapchain(
        &self,
        factory: Handle,
        queue: Handle,
        window: Handle,
        description: *const c_void,
        swapchain: *mut Handle,
    ) -> i32 {
        if swapchain.is_null() {
            return INVALID;
        }
        unsafe { swapchain.write(null_mut()) };
        if !self.explicit
            || factory.is_null()
            || queue.is_null()
            || window.is_null()
            || description.is_null()
            || unsafe { leaf::queue_direct(queue) } == 0
        {
            return INVALID;
        }
        if self.window_filter.is_some() && unsafe { accept_window(self.user(), window) } == 0 {
            return INVALID;
        }
        if !self.fg_installed() {
            return NOT_READY;
        }
        let result = unsafe {
            leaf::present_create_for_hwnd(factory, queue, window, description, swapchain)
        };
        if result < 0 {
            self.log(&format!(
                "Explicit presentation creation failed hr=0x{result:08x}."
            ));
            return result;
        }
        self.lock().overlay_queue = unsafe { retain_object(queue) };
        self.graphics_ready.store(true, Ordering::Release);
        self.log("Explicit presentation created the engine's chain on its window and queue.");
        result
    }
}

#[unsafe(no_mangle)]
extern "C" fn rsf_render_host_graphics_ready(user: *mut c_void) -> u32 {
    published(user).map_or(0, |host| {
        u32::from(host.graphics_ready.load(Ordering::Acquire))
    })
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_render_host_native_object(user: *mut c_void, object: Handle) -> Handle {
    match published(user) {
        Some(_) if !object.is_null() => unsafe { leaf::native_object(object) },
        _ => null_mut(),
    }
}

/// # Safety
/// `output` is null or readable for its leading `struct_size`.
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_render_status_get(output: *mut Status) -> i32 {
    if !unsafe { has_capacity(output) } {
        return INVALID;
    }
    if unsafe { (*output).abi_version } != RSF_RENDER_FRONTEND_ABI_VERSION {
        return ABI_MISMATCH;
    }
    let Some(host) = frontend() else {
        return NOT_READY;
    };
    match host.status_get() {
        Ok(status) => {
            unsafe { output.write(status) };
            OK
        }
        Err(result) => result,
    }
}

/// # Safety
/// `output` is null or readable for its leading `struct_size`.
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_render_settings_get(output: *mut Settings) -> i32 {
    if !unsafe { has_capacity(output) } {
        return INVALID;
    }
    if unsafe { (*output).abi_version } != RSF_RENDER_FRONTEND_ABI_VERSION {
        return ABI_MISMATCH;
    }
    // The adapter-retired entry serves the same settings when it is the published host.
    let settings = match (callback::settings_get(), frontend()) {
        (Some(settings), _) => Ok(settings),
        (None, Some(host)) => host.settings_get(),
        (None, None) => return NOT_READY,
    };
    match settings {
        Ok(settings) => {
            unsafe { output.write(settings) };
            OK
        }
        Err(result) => result,
    }
}

/// # Safety
/// `request` is null or readable for its leading `struct_size`.
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_render_settings_apply(request: *const Settings) -> i32 {
    let Some(request) = (unsafe { checked(request) }) else {
        return INVALID;
    };
    if request.abi_version != RSF_RENDER_FRONTEND_ABI_VERSION {
        return ABI_MISMATCH;
    }
    if let Some(result) = callback::settings_apply(request) {
        return result;
    }
    match frontend() {
        Some(host) => host.settings_apply(request),
        // Without a host a request is still checked, so its caller can keep it for the next one.
        None if callback::settings_acceptable(request) => NOT_READY,
        None => INVALID,
    }
}

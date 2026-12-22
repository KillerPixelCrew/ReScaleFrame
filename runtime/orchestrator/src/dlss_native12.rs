// SPDX-License-Identifier: MIT
//! DLSS SR on a native D3D12 device. A registration owns the Streamline session when no other
//! owner exists, borrows the D3D12 Streamline host's session when one is given, or borrows the
//! interposer the engine loaded; contexts share it. The record layouts are checked against the
//! vendor headers in the `dlss_sr_layout` test (`tests/dlss_sr_layout_facts.cpp`).
use rsf_game_sys::backend_result::{
    ABI_MISMATCH, FEATURE_FAILED, INIT_FAILED, INVALID_ARGUMENT, LOAD_FAILED, MISSING_ENTRY_POINT,
    NOT_READY, NOT_SUPPORTED, OK, WRONG_API,
};
pub(super) mod exports;
use rsf_game_sys::xm;

use crate::com_ref;
use crate::sdk_module::{SdkModule, wide_path};
use crate::streamline_sdk::{
    self as sdk, DlssOptimal, DlssOptions, DlssdOptions, Entries, FEATURE_COMMON, FEATURE_DLSS,
    FEATURE_DLSS_RR, LOG_LEVEL_DEFAULT, PREFERENCE_FRAME_TAGGING, PREFERENCE_MANUAL_HOOKING,
    PREFERENCES, Preferences, RENDER_API_D3D12, RESULT_OK, SDK_VERSION, TagRecords, viewport,
};
use crate::streamline_sr::{self as tag, Constants, Options, TagBatch, dimensions, dlss_mode};
use crate::sys::rsf_dlss_setup as Setup;
use crate::sys::rsf_sr12_rr_guides as Guides;
use crate::sys::{RSF_DLSS_ABI_VERSION, rsf_sr_frame as Frame};
use rsf_streamline_vk::sdk_api::{self, GetOptimalSettings, SetOptions};
use std::ffi::{CStr, c_void};
use std::ptr::{NonNull, null_mut};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU32, Ordering};
use windows::core::{IUnknown, Interface};
use windows_sys::Win32::System::LibraryLoader::{
    GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS, GetModuleFileNameW, GetModuleHandleExW,
};

type Handle = *mut c_void;
const QUALITY: u32 = 1;

/// Whether every core entry the registration calls was resolved.
fn has_core(entries: &Entries) -> bool {
    entries.init.is_some()
        && entries.set_d3d_device.is_some()
        && entries.is_feature_supported.is_some()
        && entries.get_feature_function.is_some()
        && entries.shutdown.is_some()
        && entries.get_new_frame_token.is_some()
        && entries.set_constants.is_some()
        && entries.set_tag_for_frame.is_some()
        && entries.evaluate_feature.is_some()
        && entries.free_resources.is_some()
}

/// Two feature functions of `feature`. A refusal or a null address is a missing entry point.
unsafe fn feature_pair(
    entries: &Entries,
    feature: u32,
    names: [&CStr; 2],
) -> Result<[Handle; 2], i32> {
    let get = entries.get_feature_function.ok_or(INIT_FAILED)?;
    let mut addresses = [null_mut(); 2];
    for (name, address) in names.into_iter().zip(&mut addresses) {
        if unsafe { get(feature, name.as_ptr(), address) } != RESULT_OK {
            return Err(MISSING_ENTRY_POINT);
        }
    }
    if addresses.iter().any(|address| address.is_null()) {
        Err(MISSING_ENTRY_POINT)
    } else {
        Ok(addresses)
    }
}

enum Route {
    Owned,
    Shared(NonNull<c_void>),
    BorrowedEngine,
    /// NGX itself, without Streamline (dlss_ngx12.rs).
    Ngx {
        reconstruction: bool,
    },
}

impl Route {
    /// The interposer and its entries: loaded here, borrowed from the host, or held from the
    /// engine's module.
    fn module(
        &self,
        device: Handle,
        setup: &Setup,
        interposer: &[u16],
        engine_module: Handle,
    ) -> Result<(Entries, Option<SdkModule>), i32> {
        let verified = |path: *const u16| {
            setup.require_signature == 0
                || unsafe { rsf_streamline_vk::admission::nvidia_signed(path) }
        };
        match *self {
            Self::Owned => {
                let log = crate::input_dump::Log::new(setup.log, setup.log_user);
                let lease = SdkModule::adopt_system(unsafe {
                    sdk::load_interposer(interposer.as_ptr(), setup.require_signature != 0, &log)
                })
                .ok_or(LOAD_FAILED)?;
                Ok((unsafe { Entries::resolve(lease.as_ptr()) }, Some(lease)))
            }
            Self::Shared(host) => {
                if !verified(interposer.as_ptr()) {
                    return Err(LOAD_FAILED);
                }
                let shared = unsafe { crate::streamline_host::shared(host.as_ptr().cast()) };
                let Some(shared) = shared.filter(|shared| shared.native_device == device) else {
                    return Err(WRONG_API);
                };
                if shared.module.is_null() {
                    return Err(LOAD_FAILED);
                }
                Ok((shared.entries, None))
            }
            // Never asked for an interposer.
            Self::Ngx { .. } => Err(INVALID_ARGUMENT),
            Self::BorrowedEngine => {
                let mut held = null_mut();
                if unsafe {
                    GetModuleHandleExW(
                        GET_MODULE_HANDLE_EX_FLAG_FROM_ADDRESS,
                        engine_module.cast(),
                        &mut held,
                    )
                } == 0
                {
                    return Err(LOAD_FAILED);
                }
                let lease = SdkModule::adopt_system(held).ok_or(LOAD_FAILED)?;
                if held != engine_module {
                    return Err(LOAD_FAILED);
                }
                let mut path = vec![0; 32768];
                let length =
                    unsafe { GetModuleFileNameW(held, path.as_mut_ptr(), path.len() as u32) };
                if length == 0 || length as usize >= path.len() || !verified(path.as_ptr()) {
                    return Err(LOAD_FAILED);
                }
                Ok((unsafe { Entries::resolve(held) }, Some(lease)))
            }
        }
    }
}

/// What slInit borrows from the registration through SDK shutdown.
struct InitStrings {
    application: sdk::ApplicationStrings,
    plugin_paths: Vec<*const u16>,
    features: Vec<u32>,
    _directories: Vec<Vec<u16>>,
}

pub(crate) fn has_plugin(directories: &[Vec<u16>], name: &str) -> bool {
    use std::os::windows::ffi::OsStringExt;
    directories.iter().any(|directory| {
        let text = directory.split(|&unit| unit == 0).next().unwrap_or(&[]);
        std::path::PathBuf::from(std::ffi::OsString::from_wide(text))
            .join(name)
            .is_file()
    })
}

/// The plugin directories of a setup, in search order.
unsafe fn plugin_directories(setup: &Setup) -> Option<Vec<Vec<u16>>> {
    unsafe { directory_list(setup.plugin_directory_utf8) }
}

/// Directories separated by semicolons, as wide paths.
pub(crate) unsafe fn directory_list(text: *const std::ffi::c_char) -> Option<Vec<Vec<u16>>> {
    if text.is_null() {
        return None;
    }
    let directories = unsafe { CStr::from_ptr(text) }
        .to_str()
        .ok()?
        .split(';')
        .filter(|directory| !directory.is_empty())
        .map(|directory| {
            let directory = std::ffi::CString::new(directory).ok()?;
            unsafe { wide_path(directory.as_ptr()) }
        })
        .collect::<Option<Vec<_>>>()?;
    (!directories.is_empty()).then_some(directories)
}

#[test]
fn plugin_directories_are_searched_in_the_order_given() {
    let list = |text: &CStr| {
        let setup = Setup {
            plugin_directory_utf8: text.as_ptr(),
            ..Default::default()
        };
        unsafe { plugin_directories(&setup) }.map(|directories| {
            directories
                .iter()
                .map(|path| String::from_utf16_lossy(path).replace('\0', ""))
                .collect::<Vec<_>>()
        })
    };
    assert_eq!(list(c"C:\\one").unwrap(), ["C:\\one"]);
    assert_eq!(list(c"C:\\b;;C:\\a;").unwrap(), ["C:\\b", "C:\\a"]);
    assert!(list(c";").is_none());
}

struct RegistrationResources {
    device: IUnknown,
    _module: Option<SdkModule>,
    _strings: Box<InitStrings>,
}

struct DeviceRegistration {
    entries: Entries,
    optimal: Option<GetOptimalSettings<DlssOptions, DlssOptimal>>,
    options: Option<SetOptions<DlssOptions>>,
    // Ray reconstruction, where its plugin is loaded and the adapter takes it.
    reconstruction: Option<SetOptions<DlssdOptions>>,
    // slHookPresent and slHookAfterPresent, resolved only on the owned route.
    present: Option<[Handle; 2]>,
    route: Route,
    initialized: bool,
    log: crate::input_dump::Log,
    // Each shared-token outcome below is logged once per registration.
    borrowed_newest: AtomicBool,
    no_frame: AtomicBool,
    resources: Option<RegistrationResources>,
}

// The registration is immutable once published, with a retained D3D12 device and module lease
// (or a host that the caller keeps live). Callers serialize SDK use and quiesce before teardown.
unsafe impl Send for DeviceRegistration {}
unsafe impl Sync for DeviceRegistration {}

impl DeviceRegistration {
    fn device(&self) -> Handle {
        self.resources
            .as_ref()
            .expect("live registration")
            .device
            .as_raw()
    }

    unsafe fn open(
        device: Handle,
        setup: &Setup,
        host: Handle,
        module: Handle,
    ) -> Result<Arc<Self>, i32> {
        let route = if let Some(host) = NonNull::new(host) {
            Route::Shared(host)
        } else if module.is_null() {
            Route::Owned
        } else {
            Route::BorrowedEngine
        };
        if matches!(route, Route::Owned) && sdk::interposer_loaded() {
            return Err(NOT_READY);
        }
        let interposer =
            unsafe { wide_path(setup.interposer_path_utf8) }.ok_or(INVALID_ARGUMENT)?;
        let directories = unsafe { plugin_directories(setup) }.ok_or(INVALID_ARGUMENT)?;
        let (entries, lease) = route.module(device, setup, &interposer, module)?;
        if !has_core(&entries) {
            return Err(MISSING_ENTRY_POINT);
        }
        // A plugin that is not there would fail the whole start of a Streamline of ours.
        let features = if has_plugin(&directories, "sl.dlss_d.dll") {
            vec![FEATURE_DLSS, FEATURE_DLSS_RR]
        } else {
            vec![FEATURE_DLSS]
        };
        let mut strings = Box::new(InitStrings {
            application: unsafe { sdk::ApplicationStrings::copy(setup) },
            plugin_paths: directories.iter().map(|path| path.as_ptr()).collect(),
            features,
            _directories: directories,
        });
        let num_plugin_paths = strings.plugin_paths.len() as u32;
        let plugin_paths = strings.plugin_paths.as_mut_ptr();
        let features = strings.features.as_ptr();
        let num_features = strings.features.len() as u32;
        let [engine_version, project] = strings.application.pointers();
        let owned = matches!(route, Route::Owned);
        let mut registration = Self {
            entries,
            optimal: None,
            options: None,
            reconstruction: None,
            present: None,
            route,
            initialized: false,
            log: crate::input_dump::Log::new(setup.log, setup.log_user),
            borrowed_newest: AtomicBool::new(false),
            no_frame: AtomicBool::new(false),
            resources: Some(RegistrationResources {
                device: unsafe { com_ref::retain(device) },
                _module: lease,
                _strings: strings,
            }),
        };
        if owned {
            let preferences = Preferences {
                base: PREFERENCES,
                log_level: LOG_LEVEL_DEFAULT,
                plugin_paths,
                num_plugin_paths,
                flags: PREFERENCE_MANUAL_HOOKING | PREFERENCE_FRAME_TAGGING,
                features,
                num_features,
                application_id: setup.application_id,
                engine: crate::streamline_policy::engine_type(setup.engine),
                engine_version,
                project,
                render_api: RENDER_API_D3D12,
                ..Default::default()
            };
            let init = entries.init.expect("core entry");
            if unsafe { init(&preferences, SDK_VERSION) } != RESULT_OK {
                return Err(INIT_FAILED);
            }
            registration.initialized = true;
            shut_down_at_exit(entries.shutdown.expect("core entry"));
            let set_device = entries.set_d3d_device.expect("core entry");
            if unsafe { set_device(device) } != RESULT_OK {
                return Err(INIT_FAILED);
            }
        }
        let mut luid = unsafe { crate::streamline_sr::d3d12_luid(device) };
        let adapter = sdk::adapter(&mut luid);
        let supported = entries.is_feature_supported.expect("core entry");
        let support = unsafe { supported(FEATURE_DLSS, &adapter) } as u32;
        if support == 0 {
            let [optimal, options] = unsafe {
                feature_pair(
                    &entries,
                    FEATURE_DLSS,
                    [c"slDLSSGetOptimalSettings", c"slDLSSSetOptions"],
                )
            }?;
            registration.optimal = unsafe { sdk_api::function(optimal) };
            registration.options = unsafe { sdk_api::function(options) };
            if unsafe { supported(FEATURE_DLSS_RR, &adapter) } == RESULT_OK {
                registration.reconstruction = unsafe {
                    feature_pair(
                        &entries,
                        FEATURE_DLSS_RR,
                        [c"slDLSSDSetOptions", c"slDLSSDGetState"],
                    )
                }
                .ok()
                .and_then(|[options, _]| unsafe { sdk_api::function(options) });
            }
            if owned {
                registration.present = Some(unsafe {
                    feature_pair(
                        &entries,
                        FEATURE_COMMON,
                        [c"slHookPresent", c"slHookAfterPresent"],
                    )
                }?);
            }
        }
        let log = registration.log;
        if support != 0 {
            log.say(&format!(
                "DLSS native D3D12 support query returned Streamline result {support}"
            ));
            return Err(NOT_SUPPORTED);
        }
        log.say("DLSS SR registered on the caller's native D3D12 device.");
        log.say(if registration.reconstruction.is_some() {
            "DLSS ray reconstruction is available."
        } else {
            "DLSS ray reconstruction is not available: its plugin is not loaded, or the adapter or driver does not take it."
        });
        Ok(Arc::new(registration))
    }

    /// On NGX alone: the models' folders are the setup's plugin directories.
    unsafe fn open_ngx(device: Handle, setup: &Setup) -> Result<Arc<Self>, i32> {
        let directories = unsafe { plugin_directories(setup) }.ok_or(INVALID_ARGUMENT)?;
        let log = crate::input_dump::Log::new(setup.log, setup.log_user);
        let reconstruction =
            unsafe { crate::dlss_ngx12::open(device, setup, directories.clone(), log) }?;
        log.say("DLSS SR registered on the caller's native D3D12 device, through NGX.");
        log.say(if reconstruction {
            "DLSS ray reconstruction is available."
        } else {
            "DLSS ray reconstruction is not available: its model is not there, or the adapter or driver does not take it."
        });
        Ok(Arc::new(Self {
            entries: Entries::default(),
            optimal: None,
            options: None,
            reconstruction: None,
            present: None,
            route: Route::Ngx { reconstruction },
            initialized: false,
            log,
            borrowed_newest: AtomicBool::new(false),
            no_frame: AtomicBool::new(false),
            resources: Some(RegistrationResources {
                device: unsafe { com_ref::retain(device) },
                _module: None,
                _strings: Box::new(InitStrings {
                    application: unsafe { sdk::ApplicationStrings::copy(setup) },
                    plugin_paths: Vec::new(),
                    features: Vec::new(),
                    _directories: directories,
                }),
            }),
        }))
    }

    fn reconstructs(&self) -> bool {
        match self.route {
            Route::Ngx { reconstruction } => reconstruction,
            _ => self.reconstruction.is_some(),
        }
    }

    unsafe fn present(&self, swapchain: Handle, interval: u32, flags: u32, begin: u32) -> i32 {
        match self.route {
            Route::Owned => {
                let Some(entries) = self.present else {
                    return FEATURE_FAILED;
                };
                if unsafe { sdk::hook_present(entries, swapchain, interval, flags, begin != 0) } {
                    OK
                } else {
                    FEATURE_FAILED
                }
            }
            Route::Shared(_) | Route::BorrowedEngine | Route::Ngx { .. } => OK,
        }
    }

    unsafe fn token(&self, frame_id: u64, engine_token: Handle) -> Result<NonNull<c_void>, i32> {
        let token = match self.route {
            Route::BorrowedEngine => engine_token,
            Route::Ngx { .. } => null_mut(),
            Route::Shared(host) => {
                match unsafe { crate::streamline_host::sr_token(host.as_ptr().cast(), frame_id) } {
                    Some(token) => {
                        if !token.own && !self.borrowed_newest.swap(true, Ordering::Relaxed) {
                            self.log.say(&format!(
                                "DLSS SR frame {frame_id} has no Streamline frame token of its own; \
                                 evaluating on the newest live frame token of the shared host."
                            ));
                        }
                        token.handle.as_ptr()
                    }
                    None => {
                        if !self.no_frame.swap(true, Ordering::Relaxed) {
                            self.log.say(
                                "DLSS SR refused on the shared Streamline host: it holds no live \
                                 frame token (no CPU frame has begun); native upscaling retained.",
                            );
                        }
                        null_mut()
                    }
                }
            }
            Route::Owned => {
                let token = self.entries.get_new_frame_token.expect("core entry");
                let mut frame = std::ptr::null();
                let index = frame_id as u32;
                if unsafe { token(&mut frame, &index) } != RESULT_OK {
                    return Err(FEATURE_FAILED);
                }
                frame.cast_mut()
            }
        };
        NonNull::new(token).ok_or(NOT_READY)
    }
}

/// slShutdown of the owned Streamline, until somebody has called it.
static OWNED_SHUTDOWN: std::sync::Mutex<Option<unsafe extern "C-unwind" fn() -> i32>> =
    std::sync::Mutex::new(None);

fn shut_down_owned() -> i32 {
    let shutdown = crate::sync::lock(&OWNED_SHUTDOWN).take();
    shutdown.map_or(RESULT_OK, |shutdown| unsafe { shutdown() })
}

/// A host that keeps its registration to the end of the process must not leave DLSS's features to
/// it: the model's destructors give their textures back through sl.common.dll, which has been torn
/// down before them, and the process ends in an access violation.
fn shut_down_at_exit(shutdown: unsafe extern "C-unwind" fn() -> i32) {
    extern "C" fn at_exit() {
        shut_down_owned();
    }
    unsafe extern "C" {
        fn atexit(callback: extern "C" fn()) -> i32;
    }
    static REGISTERED: std::sync::Once = std::sync::Once::new();
    *crate::sync::lock(&OWNED_SHUTDOWN) = Some(shutdown);
    REGISTERED.call_once(|| {
        unsafe { atexit(at_exit) };
    });
}

impl Drop for DeviceRegistration {
    fn drop(&mut self) {
        if self.initialized && shut_down_owned() != RESULT_OK {
            // Shutdown can fail after partial teardown. With a void public
            // destroy entry, retain the SDK and its dependencies for the process.
            std::mem::forget(self.resources.take());
        }
    }
}

pub(super) struct Registration(Arc<DeviceRegistration>);

// Viewports 0 and 1 can be used by generation or D3D11 SR on a shared host.
static NEXT_VIEWPORT: AtomicU32 = AtomicU32::new(2);

fn reserve_viewport(next: &AtomicU32) -> Option<u32> {
    next.fetch_update(Ordering::Relaxed, Ordering::Relaxed, |id| id.checked_add(1))
        .ok()
}

#[test]
fn independent_viewports_do_not_alias_or_wrap_to_reserved_ids() {
    let next = AtomicU32::new(2);
    assert_eq!(reserve_viewport(&next), Some(2));
    assert_eq!(reserve_viewport(&next), Some(3));
    next.store(u32::MAX - 1, Ordering::Relaxed);
    assert_eq!(reserve_viewport(&next), Some(u32::MAX - 1));
    assert_eq!(reserve_viewport(&next), None);
}

/// Ray reconstruction refused this many frames in a row is left alone for the context's life.
const RECONSTRUCTION_REFUSALS: u32 = 30;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u32)]
enum Technique {
    SuperResolution = 1,
    RayReconstruction = 2,
}

pub(crate) struct Context {
    registration: Arc<DeviceRegistration>,
    quality: AtomicU32,
    preset: u32,
    reconstruction_preset: AtomicU32,
    sdr: AtomicBool,
    viewport: u32,
    used_viewport: AtomicBool,
    // A viewport of its own: one frame may try both, and constants are given once for each.
    reconstruction_viewport: u32,
    used_reconstruction: AtomicBool,
    refusals: AtomicU32,
    // The technique of the last accepted evaluation, zero before the first.
    last: AtomicU32,
    /// Used by the NGX route only.
    ngx: crate::dlss_ngx12::Features,
}

impl Context {
    fn new(
        registration: Arc<DeviceRegistration>,
        preset: u32,
        [viewport, reconstruction_viewport]: [u32; 2],
    ) -> Self {
        Self {
            registration,
            quality: AtomicU32::new(QUALITY),
            preset,
            reconstruction_preset: AtomicU32::new(0),
            sdr: AtomicBool::new(false),
            viewport,
            used_viewport: AtomicBool::new(false),
            reconstruction_viewport,
            used_reconstruction: AtomicBool::new(false),
            refusals: AtomicU32::new(0),
            last: AtomicU32::new(0),
            ngx: Default::default(),
        }
    }

    /// Whether the history `technique` would go on with is another one's.
    fn switched(&self, technique: Technique) -> bool {
        switched(self.last.load(Ordering::Relaxed), technique)
    }

    pub(crate) fn reconstructed(&self) -> bool {
        self.last.load(Ordering::Relaxed) == Technique::RayReconstruction as u32
    }
}

fn switched(last: u32, technique: Technique) -> bool {
    last != 0 && last != technique as u32
}

#[test]
fn only_a_change_of_technique_ends_the_history() {
    use Technique::*;
    assert!(!switched(0, SuperResolution) && !switched(0, RayReconstruction));
    for (last, now, ends) in [
        (SuperResolution, SuperResolution, false),
        (SuperResolution, RayReconstruction, true),
        (RayReconstruction, RayReconstruction, false),
        (RayReconstruction, SuperResolution, true),
    ] {
        assert_eq!(switched(last as u32, now), ends, "{last:?} to {now:?}");
    }
}

impl Drop for Context {
    fn drop(&mut self) {
        if *self.used_viewport.get_mut() {
            let free = self
                .registration
                .entries
                .free_resources
                .expect("core entry");
            // Teardown has no way to report a failed release.
            let _ = unsafe { free(FEATURE_DLSS, &viewport(self.viewport)) };
        }
        if *self.used_reconstruction.get_mut() {
            let free = self
                .registration
                .entries
                .free_resources
                .expect("core entry");
            let _ = unsafe { free(FEATURE_DLSS_RR, &viewport(self.reconstruction_viewport)) };
        }
    }
}

fn publish_context(
    registration: Arc<DeviceRegistration>,
    preset: u32,
    out: &mut *mut Context,
) -> i32 {
    let viewports = [(); 2].map(|()| reserve_viewport(&NEXT_VIEWPORT));
    let [Some(viewport), Some(reconstruction)] = viewports else {
        return INIT_FAILED;
    };
    *out = crate::allocate_handle(Context::new(
        registration,
        preset,
        [viewport, reconstruction],
    ));
    if (*out).is_null() { INIT_FAILED } else { OK }
}

fn rsf_core_dlss_native12_create_registered(
    device: Handle,
    setup: &Setup,
    registration: &Registration,
    out: &mut *mut Context,
) -> i32 {
    if registration.0.device() != device {
        return INVALID_ARGUMENT;
    }
    if setup.abi_version != RSF_DLSS_ABI_VERSION {
        return ABI_MISMATCH;
    }
    publish_context(Arc::clone(&registration.0), setup.preset, out)
}

unsafe fn rsf_core_dlss_native12_plan(
    context: &Context,
    width: u32,
    height: u32,
    quality: u32,
    render_width: *mut u32,
    render_height: *mut u32,
) -> i32 {
    if matches!(context.registration.route, Route::Ngx { .. }) {
        return match crate::dlss_ngx12::plan(width, height, quality) {
            Ok((width, height)) => {
                unsafe {
                    render_width.write(width);
                    render_height.write(height);
                }
                context.quality.store(quality, Ordering::Relaxed);
                OK
            }
            Err(result) => result,
        };
    }
    let Some(optimal) = context.registration.optimal else {
        return FEATURE_FAILED;
    };
    let options = sdk::plan_options(&dimensions(quality, width, height));
    let mut settings = sdk::dlss_optimal();
    if unsafe { optimal(&options, &mut settings) } != RESULT_OK {
        return FEATURE_FAILED;
    }
    let (planned_width, planned_height) = (settings.width, settings.height);
    if planned_width == 0 || planned_height == 0 {
        return FEATURE_FAILED;
    }
    unsafe {
        render_width.write(planned_width);
        render_height.write(planned_height);
    }
    context.quality.store(quality, Ordering::Relaxed);
    OK
}

/// Inputs of one evaluation that only DLSS takes.
#[derive(Clone, Copy)]
pub(crate) struct Extras {
    /// Where the current colour is preferred to the history, over the render extent.
    pub(crate) bias: Handle,
    /// What ray reconstruction reads of the drawn surfaces, already checked.
    pub(crate) guides: Option<Guides>,
    /// The command slot of the list, whose earlier recordings have run.
    pub(crate) slot: u32,
}

impl Default for Extras {
    fn default() -> Self {
        Self {
            bias: null_mut(),
            guides: None,
            slot: 0,
        }
    }
}

unsafe fn rsf_core_dlss_native12_evaluate(
    context: &Context,
    list: Handle,
    frame: *const Frame,
    engine_token: Handle,
    extras: &Extras,
) -> i32 {
    let record = |technique| unsafe {
        record_feature(context, list, frame, engine_token, extras, technique, false)
    };
    let accepted = |technique| {
        context.last.store(technique as u32, Ordering::Relaxed);
        OK
    };
    if extras.guides.is_some()
        && context.registration.reconstructs()
        && !context.sdr.load(Ordering::Relaxed)
        && context.refusals.load(Ordering::Relaxed) < RECONSTRUCTION_REFUSALS
    {
        let result = record(Technique::RayReconstruction);
        if result == OK {
            context.refusals.store(0, Ordering::Relaxed);
            return accepted(Technique::RayReconstruction);
        }
        let refusals = context.refusals.fetch_add(1, Ordering::Relaxed) + 1;
        if refusals == 1 || refusals == RECONSTRUCTION_REFUSALS {
            context.registration.log.say(&format!(
                "DLSS ray reconstruction refused ({result}), {refusals} in a row; super resolution takes the frame{}.",
                if refusals == 1 { "" } else { " and every later one of this context" }
            ));
        }
    }
    match record(Technique::SuperResolution) {
        OK => accepted(Technique::SuperResolution),
        result => result,
    }
}

pub(super) unsafe fn allocate_private(
    context: *mut Context,
    list: Handle,
    frame: *const Frame,
) -> i32 {
    let context = unsafe { &*context };
    if !matches!(context.registration.route, Route::Owned) {
        return INVALID_ARGUMENT;
    }
    unsafe {
        record_feature(
            context,
            list,
            frame,
            null_mut(),
            &Extras::default(),
            Technique::SuperResolution,
            true,
        )
    }
}

unsafe fn record_feature(
    context: &Context,
    list: Handle,
    frame: *const Frame,
    engine_token: Handle,
    extras: &Extras,
    technique: Technique,
    allocate: bool,
) -> i32 {
    let registration = &context.registration;
    if !engine_token.is_null() && !matches!(registration.route, Route::BorrowedEngine) {
        return INVALID_ARGUMENT;
    }
    let validated = unsafe { crate::streamline_sr::validate_d3d12(registration.device(), frame) };
    if validated != OK {
        return validated;
    }
    let frame = unsafe { &*frame };
    if matches!(registration.route, Route::Ngx { .. }) {
        return context.ngx.evaluate(&crate::dlss_ngx12::Evaluation {
            list,
            frame,
            reset: frame.reset != 0 || context.switched(technique),
            quality: context.quality.load(Ordering::Relaxed),
            preset: context.preset,
            reconstruction_preset: context.reconstruction_preset.load(Ordering::Relaxed),
            sdr: context.sdr.load(Ordering::Relaxed),
            bias: extras.bias,
            guides: (technique == Technique::RayReconstruction)
                .then_some(extras.guides.as_ref())
                .flatten(),
            slot: extras.slot,
            log: registration.log,
        });
    }
    let record = unsafe { &*frame.record };
    // The plugin's allocation entry reads frame zero. This registration is private and
    // has never presented. Evaluation continues to use the actual source-frame token.
    let frame_id = if allocate { 0 } else { record.frame_id };
    let token = match unsafe { registration.token(frame_id, engine_token) } {
        Ok(token) => token.as_ptr().cast_const(),
        Err(result) => return result,
    };
    let entries = &registration.entries;
    let reconstruction = (technique == Technique::RayReconstruction)
        .then_some(extras.guides.as_ref())
        .flatten();
    let (feature, id, used) = match reconstruction {
        Some(_) => (
            FEATURE_DLSS_RR,
            context.reconstruction_viewport,
            &context.used_reconstruction,
        ),
        None => (FEATURE_DLSS, context.viewport, &context.used_viewport),
    };
    let viewport = viewport(id);
    let camera = &record.camera;
    // The determinant and inverse follow DirectXMath so the SR singularity gate keeps its numerics.
    let (inverted, determinant) = xm::inverse(&xm::load(&camera.clip_to_previous_clip));
    if !determinant.is_finite() || determinant.abs() < 1e-12 {
        return INVALID_ARGUMENT;
    }
    let constants = Constants {
        view_to_clip: camera.view_to_clip,
        clip_to_view: camera.clip_to_view,
        clip_to_previous: camera.clip_to_previous_clip,
        previous_to_clip: xm::flatten(&inverted),
        jitter: [frame.jitter_x, frame.jitter_y],
        motion_scale: [
            frame.motion_scale_x / record.render_width as f32,
            frame.motion_scale_y / record.render_height as f32,
        ],
        pinhole: [0.0; 2],
        position: std::array::from_fn(|i| camera.view_to_world[12 + i]),
        right: std::array::from_fn(|i| camera.view_to_world[i]),
        up: std::array::from_fn(|i| camera.view_to_world[4 + i]),
        forward: crate::streamline_policy::camera_forward(
            &camera.view_to_world,
            &camera.view_to_clip,
            -1.0,
        ),
        near_plane: camera.near_plane,
        far_plane: camera.far_plane,
        fov: camera.vertical_fov_radians,
        aspect: record.output_width as f32 / record.output_height as f32,
        invalid_motion: f32::MAX,
        depth_inverted: u8::from(camera.depth_inverted != 0),
        camera_motion: 1,
        motion_3d: 0,
        reset: u8::from(frame.reset != 0 || context.switched(technique)),
    };
    // The record's motionVectorsJittered stays eFalse: the evaluation path supplies unjittered vectors.
    let constants = sdk::constants(&constants);
    let set_constants = entries.set_constants.expect("core entry");
    if unsafe { set_constants(&constants, token, &viewport) } != RESULT_OK {
        return FEATURE_FAILED;
    }
    // From the first feature options call onward, this context can have SDK viewport state.
    used.store(true, Ordering::Relaxed);
    let sdr = context.sdr.load(Ordering::Relaxed);
    let options = Options {
        mode: dlss_mode(context.quality.load(Ordering::Relaxed)),
        width: record.output_width,
        height: record.output_height,
        hdr: (!sdr).into(),
        auto_exposure: (!sdr && frame.exposure.resource.is_null()).into(),
        alpha: 0,
        preset: context.preset,
        pre_exposure: frame.pre_exposure,
    };
    let options = options.payload();
    let set = if let Some(guides) = reconstruction {
        registration.reconstruction.map(|set| {
            let preset = context.reconstruction_preset.load(Ordering::Relaxed);
            let views = [camera.world_to_view, camera.view_to_world];
            let options =
                sdk::reconstruction_options(&options, preset, guides.roughness.is_null(), views);
            unsafe { set(&viewport, &options) }
        })
    } else {
        registration
            .options
            .map(|set| unsafe { set(&viewport, &sdk::options(&options)) })
    };
    if set != Some(RESULT_OK) {
        return FEATURE_FAILED;
    }
    let mut tags = TagRecords::new();
    let mut batch = TagBatch::d3d12(frame, record);
    let render = [record.render_width, record.render_height];
    batch.push(extras.bias, tag::BIAS_CURRENT_COLOR, render);
    if let Some(guides) = reconstruction {
        let normals = if guides.roughness.is_null() {
            tag::NORMAL_ROUGHNESS
        } else {
            tag::NORMALS
        };
        for (texture, kind) in [
            (guides.diffuse_albedo, tag::ALBEDO),
            (guides.specular_albedo, tag::SPECULAR_ALBEDO),
            (guides.normals, normals),
            (guides.roughness, tag::ROUGHNESS),
            (guides.specular_hit_distance, tag::SPECULAR_HIT_DISTANCE),
            (guides.specular_motion, tag::SPECULAR_MOTION),
        ] {
            batch.push(texture, kind, render);
        }
    }
    if !allocate {
        batch.lifecycle = tag::VALID_UNTIL_EVALUATE;
    }
    tags.fill(&batch);
    if allocate {
        // The allocation entry takes no inputs: it finds its tags by frame and viewport.
        let (tags, count) = tags.tags();
        let set_tags = entries.set_tag_for_frame.expect("core entry");
        if unsafe { set_tags(token, &viewport, tags, count, list) } != RESULT_OK {
            return FEATURE_FAILED;
        }
        let Some(preallocate) = entries.allocate_resources else {
            return MISSING_ENTRY_POINT;
        };
        return if unsafe { preallocate(list, FEATURE_DLSS, &viewport) } == RESULT_OK {
            OK
        } else {
            FEATURE_FAILED
        };
    }
    let (inputs, count) = tags.inputs(&raw const viewport.base);
    let evaluate = entries.evaluate_feature.expect("core entry");
    if unsafe { evaluate(feature, token, inputs.as_ptr(), count, list) } == RESULT_OK {
        OK
    } else {
        FEATURE_FAILED
    }
}

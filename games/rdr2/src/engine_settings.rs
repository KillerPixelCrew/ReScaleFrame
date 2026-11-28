// SPDX-License-Identifier: MIT
//! Engine settings ownership for `ReScaleFrame.RDR2.asi`. The game's own DLSS or FSR2 selection is
//! the input carrier for RSF's SR adapter, so the settings collection is pinned to an active
//! carrier, the native marker mode stays on, and a saved refresh rate stays storable. RSF's quality
//! preference is polled once per game frame from the game plugin's frame hook (`rsf_rdr2_asi_frame`)
//! and applied through the engine's own graphics reconfiguration, inside the settings manager's own
//! lock. The SR plan the core makes for the selected backend (`rsf_rdr2_asi_render_plan`) replaces
//! the engine's render dimensions. RSF settings and other graphics settings are never changed here.
use crate::asi;
use crate::discovery::{self, Site, rva};
use crate::layout::asi::{collection, manager};
use crate::platform::{self, trampoline};
use crate::runtime_worker::log as write_log;
use rsf_minhook_sys::{MH_ApplyQueued, MH_OK, MH_QueueEnableHook};
use std::ffi::c_void;
use std::ptr;
use std::sync::atomic::{AtomicBool, AtomicPtr, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use windows_sys::Win32::System::Threading::GetCurrentThreadId;

pub(crate) const NVIDIA: u32 = 0x10de;
/// DLSS renderer modes per RSF quality (Native, Quality, Balanced, Performance, Ultra Performance).
/// RAGE has no DLAA mode; Native keeps the Quality carrier and replaces its dimensions.
const DLSS_MODES: [u32; 5] = [2, 2, 1, 0, 3];
/// Displayed DLSS selector indices for the measured active capability list.
const DLSS_INDICES: [u32; 5] = [2, 2, 3, 4, 5];
/// RAGE maps only FSR2 modes 1 to 3 to the SDK; Native and Ultra Performance keep an active
/// carrier and override its dimension producer instead.
const FSR_MODES: [u32; 5] = [1, 1, 2, 3, 3];
const DLSS_DISABLED: u32 = 5;
const NATIVE_MARKERS: u32 = 1;
const QUALITY_LIMIT: u32 = 4;
const DEFAULT_QUALITY: u32 = 2;
/// RAGE saves the refresh rational clamped to this value.
pub(crate) const REFRESH_LIMIT: u32 = 262_144;
use crate::layout::d3d::MAX_EXTENT;

/// The index in an active DLSS capability list whose mode serves `quality`.
pub(crate) fn dlss_choice(modes: &[u32], quality: u32) -> Option<u32> {
    if modes.is_empty() || modes.len() > manager::DLSS_CHOICE_LIMIT {
        return None;
    }
    let wanted = *DLSS_MODES.get(quality as usize)?;
    modes
        .iter()
        .position(|&mode| mode == wanted)
        .map(|index| index as u32)
}

fn get(bytes: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        bytes[offset],
        bytes[offset + 1],
        bytes[offset + 2],
        bytes[offset + 3],
    ])
}

fn put(bytes: &mut [u8], offset: usize, value: u32) {
    bytes[offset..offset + 4].copy_from_slice(&value.to_le_bytes());
}

/// Pins the native input carrier and marker pump of an exact 1491.50 collection. Only dlssIndex,
/// dlssQuality, fsr2Index and the Reflex marker mode change.
pub(crate) fn pin(bytes: &mut [u8], vendor: u32, quality: u32) -> bool {
    if bytes.len() < collection::BYTES || quality > QUALITY_LIMIT {
        return false;
    }
    let version = u16::from_le_bytes([bytes[collection::VERSION], bytes[collection::VERSION + 1]]);
    if !collection::VERSIONS.contains(&version) {
        return false;
    }
    let quality = quality as usize;
    let nvidia = vendor == NVIDIA;
    // dlssIndex is the displayed selector; dlssQuality is the renderer's actual mode
    // (Balanced 1, disabled 5). Both sides of that conversion are pinned.
    put(
        bytes,
        collection::DLSS,
        if nvidia { DLSS_INDICES[quality] } else { 0 },
    );
    put(
        bytes,
        collection::DLSS_QUALITY,
        if nvidia {
            DLSS_MODES[quality]
        } else {
            DLSS_DISABLED
        },
    );
    put(
        bytes,
        collection::FSR,
        if nvidia { 0 } else { FSR_MODES[quality] },
    );
    put(bytes, collection::REFLEX, NATIVE_MARKERS);
    true
}

/// RAGE saves the refresh rational clamped to 262144, so a panel mode such as 31550000/262912
/// (120.002 Hz) comes back as 262144/262144 and boots at the first listed mode. The game matches a
/// centihertz rational to the real mode, so that is stored instead. A value already clamped takes
/// the desktop refresh.
pub(crate) fn storable_refresh(
    numerator: &mut u32,
    denominator: &mut u32,
    desktop_hz: u32,
) -> bool {
    if *numerator == REFRESH_LIMIT && *denominator == REFRESH_LIMIT {
        if desktop_hz == 0 || desktop_hz > 1000 {
            return false;
        }
        *numerator = desktop_hz * 100;
        *denominator = 100;
        return true;
    }
    if *denominator == 0 || (*numerator <= REFRESH_LIMIT && *denominator <= REFRESH_LIMIT) {
        return false;
    }
    let centihertz =
        (u64::from(*numerator) * 100 + u64::from(*denominator / 2)) / u64::from(*denominator);
    if centihertz == 0 || centihertz > u64::from(REFRESH_LIMIT) {
        return false;
    }
    *numerator = centihertz as u32;
    *denominator = 100;
    true
}

type CopyFn = unsafe extern "C" fn(*mut c_void, *const c_void) -> *mut c_void;
type MethodFn = unsafe extern "C" fn(*mut c_void);
type OptimalFn = unsafe extern "C" fn(*const u32, *mut c_void);
type DimensionsFn = unsafe extern "C" fn(*mut u32, *mut u32, u32, u32, u32);
type RefreshFn = unsafe extern "C" fn();

static ORIGINAL_COPY: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static ORIGINAL_LOAD: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static ORIGINAL_APPLY: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static ORIGINAL_OPTIMAL: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static ORIGINAL_DIMENSIONS: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static ORIGINAL_REFRESH: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());
static ORIGINAL_RECONFIGURE: AtomicPtr<c_void> = AtomicPtr::new(ptr::null_mut());

static IMAGE: AtomicUsize = AtomicUsize::new(0);
/// Low 32 bits: RSF quality. High 32 bits: native selector index in the active capability list.
static SELECTION: AtomicU64 = AtomicU64::new(((u32::MAX as u64) << 32) | DEFAULT_QUALITY as u64);
/// High 32 bits: DXGI adapter index. Low 32 bits: its vendor, 0 when unavailable.
static ADAPTER: AtomicU64 = AtomicU64::new(u64::MAX);
static OVERRIDES: AtomicU32 = AtomicU32::new(0);
static FAILURES: AtomicU32 = AtomicU32::new(0);
static REFRESH_FIXES: AtomicU32 = AtomicU32::new(0);
static INSTALLED: AtomicBool = AtomicBool::new(false);
/// Set once by the first quality tick that pinned the pending owner.
static PENDING_INITIALIZED: AtomicBool = AtomicBool::new(false);
/// Set once the worker opened the ASI log; hooks run under the loader lock before that.
static LOGGING: AtomicBool = AtomicBool::new(false);

/// The RSF quality the engine's input carrier is pinned to.
pub(crate) fn requested_quality() -> u32 {
    SELECTION.load(Ordering::SeqCst) as u32
}

fn log(message: &str) {
    if LOGGING.load(Ordering::Acquire) {
        write_log(message);
    }
}

fn logging() -> bool {
    LOGGING.load(Ordering::Acquire)
}

/// # Safety
/// `address` is readable for four bytes.
unsafe fn word(address: *const u8) -> u32 {
    unsafe { address.cast::<u32>().read_unaligned() }
}

fn adapter_vendor(cache: &AtomicU64, index: u32, detect: impl FnOnce(u32) -> u32) -> u32 {
    let cached = cache.load(Ordering::SeqCst);
    if index == (cached >> 32) as u32 && cached as u32 != 0 {
        return cached as u32;
    }
    let vendor = detect(index);
    if vendor != 0 {
        cache.store(
            (u64::from(index) << 32) | u64::from(vendor),
            Ordering::SeqCst,
        );
    }
    vendor
}

type Collection = [u8; collection::BYTES];

fn snapshot(object: *mut u8) -> Option<Collection> {
    let mut current = [0; collection::BYTES];
    if !platform::read_bytes(object as usize, &mut current) {
        return None;
    }
    let version = u16::from_le_bytes([
        current[collection::VERSION],
        current[collection::VERSION + 1],
    ]);
    collection::VERSIONS.contains(&version).then_some(current)
}

fn collection_vendor(current: &Collection) -> u32 {
    adapter_vendor(
        &ADAPTER,
        get(current, collection::VIDEO_ADAPTER),
        |index| unsafe { asi::adapter_vendor(index) },
    )
}

/// Enforces the carrier on a collection the engine handed to a verified settings method.
///
/// # Safety
/// `object` points at a live settings collection of at least `collection::BYTES`.
unsafe fn own(object: *mut u8) {
    let Some(current) = snapshot(object) else {
        FAILURES.fetch_add(1, Ordering::SeqCst);
        return;
    };
    let vendor = collection_vendor(&current);
    let selection = SELECTION.load(Ordering::SeqCst);
    let Some(expected) = plan_collection(current, vendor, selection) else {
        FAILURES.fetch_add(1, Ordering::SeqCst);
        return;
    };
    unsafe { apply_collection(object, &current, &expected, vendor) };
}

fn plan_collection(mut expected: Collection, vendor: u32, selection: u64) -> Option<Collection> {
    // Native DLSS and FSR2 are input carriers for the same RSF renderer adapter.
    if !pin(&mut expected, vendor, selection as u32) {
        return None;
    }
    let native_index = (selection >> 32) as u32;
    if vendor == NVIDIA && native_index != u32::MAX {
        put(&mut expected, collection::DLSS, native_index);
    }
    Some(expected)
}

/// The snapshot and requested quality were validated before any engine writes.
unsafe fn apply_collection(
    object: *mut u8,
    current: &Collection,
    expected: &Collection,
    vendor: u32,
) {
    let (dlss, mode, fsr) = (
        get(expected, collection::DLSS),
        get(expected, collection::DLSS_QUALITY),
        get(expected, collection::FSR),
    );
    let (old_dlss, old_mode, old_fsr, old_reflex) = (
        get(current, collection::DLSS),
        get(current, collection::DLSS_QUALITY),
        get(current, collection::FSR),
        get(current, collection::REFLEX),
    );
    let changed =
        old_dlss != dlss || old_mode != mode || old_fsr != fsr || old_reflex != NATIVE_MARKERS;
    for offset in [
        collection::DLSS,
        collection::DLSS_QUALITY,
        collection::FSR,
        collection::REFLEX,
    ] {
        unsafe { ptr::copy_nonoverlapping(expected.as_ptr().add(offset), object.add(offset), 4) };
    }
    let mut numerator = get(current, collection::REFRESH_NUMERATOR);
    let mut denominator = get(current, collection::REFRESH_DENOMINATOR);
    let (old_numerator, old_denominator) = (numerator, denominator);
    let desktop_hz = unsafe { asi::desktop_refresh() };
    if storable_refresh(&mut numerator, &mut denominator, desktop_hz) {
        unsafe {
            object
                .add(collection::REFRESH_NUMERATOR)
                .cast::<u32>()
                .write_unaligned(numerator);
            object
                .add(collection::REFRESH_DENOMINATOR)
                .cast::<u32>()
                .write_unaligned(denominator);
        }
        if REFRESH_FIXES.fetch_add(1, Ordering::SeqCst) < 16 {
            log(&format!(
                "RDR2 refresh rate stored as {numerator}/{denominator} (was {old_numerator}/{old_denominator}, desktop {desktop_hz} Hz) so the saved mode survives RAGE's 262144 limit."
            ));
        }
    }
    if changed && OVERRIDES.fetch_add(1, Ordering::SeqCst) < 32 {
        log(&format!(
            "RDR2 input carrier enforced: vendor={vendor:x} DLSS={old_dlss}->{dlss} quality={old_mode}->{mode} FSR2={old_fsr}->{fsr} native_marker_mode={old_reflex}->1; RSF settings unchanged."
        ));
    }
}

unsafe extern "C" fn copy(destination: *mut c_void, source: *const c_void) -> *mut c_void {
    let Some(native) = (unsafe { trampoline::<CopyFn>(&ORIGINAL_COPY) }) else {
        return destination;
    };
    let result = unsafe { native(destination, source) };
    unsafe { own(destination.cast()) };
    result
}

unsafe extern "C" fn load(owner: *mut c_void) {
    if let Some(native) = unsafe { trampoline::<MethodFn>(&ORIGINAL_LOAD) } {
        unsafe { native(owner) };
    }
    unsafe { own(owner.cast::<u8>().add(manager::OWNER_COLLECTION)) };
}

unsafe extern "C" fn apply(owner: *mut c_void) {
    unsafe { own(owner.cast::<u8>().add(manager::OWNER_COLLECTION)) };
    if let Some(native) = unsafe { trampoline::<MethodFn>(&ORIGINAL_APPLY) } {
        unsafe { native(owner) };
    }
}

unsafe extern "C" fn optimal(output: *const u32, result: *mut c_void) {
    if let Some(native) = unsafe { trampoline::<OptimalFn>(&ORIGINAL_OPTIMAL) } {
        unsafe { native(output, result) };
    }
    // RAGE has no DLAA mode. Keep its active Quality carrier, but supply native dimensions at
    // the producer used by allocations and NGX feature setup. Table: output[2], then five optimal,
    // five minimum and five maximum pairs.
    let (width, height) = unsafe { (output.read(), output.add(1).read()) };
    if width == 0 || height == 0 || width > MAX_EXTENT || height > MAX_EXTENT {
        return;
    }
    // The core's plan for the selected backend, else Native's 1:1 at quality 0.
    let render = match accepted_plan([width, height]) {
        Some(render) => render,
        None if requested_quality() == 0 => [width, height],
        None => return,
    };
    let pair = pair_bytes(render);
    for offset in (8..0x80).step_by(8) {
        unsafe { ptr::copy_nonoverlapping(pair.as_ptr(), result.cast::<u8>().add(offset), 8) };
    }
}

fn pair_bytes([width, height]: [u32; 2]) -> [u8; 8] {
    let mut pair = [0; 8];
    pair[..4].copy_from_slice(&width.to_le_bytes());
    pair[4..].copy_from_slice(&height.to_le_bytes());
    pair
}

unsafe extern "C" fn fsr_dimensions(
    width: *mut u32,
    height: *mut u32,
    output_width: u32,
    output_height: u32,
    mode: u32,
) {
    if let Some(native) = unsafe { trampoline::<DimensionsFn>(&ORIGINAL_DIMENSIONS) } {
        unsafe { native(width, height, output_width, output_height, mode) };
    }
    let quality = requested_quality();
    if output_width == 0
        || output_height == 0
        || output_width > MAX_EXTENT
        || output_height > MAX_EXTENT
    {
        return;
    }
    let size = match (accepted_plan([output_width, output_height]), quality) {
        (Some([width, height]), _) => (width, height),
        (None, 0) => (output_width, output_height),
        (None, 4) => (output_width / 3, output_height / 3),
        _ => return,
    };
    unsafe {
        width.write(size.0);
        height.write(size.1);
    }
}

unsafe extern "C" fn refresh_dimensions() {
    if let Some(native) = unsafe { trampoline::<RefreshFn>(&ORIGINAL_REFRESH) } {
        unsafe { native() };
    }
    if !logging() {
        return;
    }
    let image = IMAGE.load(Ordering::Acquire) as *const u8;
    let (input, output) = unsafe {
        (
            image.add(rva(Site::RenderInput)),
            image.add(rva(Site::RenderOutput)),
        )
    };
    let thread = unsafe { GetCurrentThreadId() };
    let message = unsafe {
        format!(
            "RDR2 renderer dimensions refreshed: quality={} input={}x{} output={}x{} thread={thread}.",
            requested_quality(),
            word(input),
            word(input.add(4)),
            word(output),
            word(output.add(4)),
        )
    };
    log(&message);
}

/// Pins the pending graphics owner, which native Apply copies from manager+b8. The renderer reads
/// manager+8, and a change to the active collection is overwritten at reset.
///
/// # Safety
/// `manager_object` is the engine's live settings manager.
unsafe fn pin_pending(manager_object: *mut c_void, quality: u32) -> bool {
    let image = IMAGE.load(Ordering::Acquire);
    let ids = [manager::GRAPHICS_ID];
    let (active, pending) = unsafe {
        (
            asi::engine_owner(image + rva(Site::Owner), manager_object).cast::<u8>(),
            asi::engine_find(
                image + rva(Site::Find),
                manager_object,
                ids.as_ptr(),
                ids.len() as u64,
                manager_object
                    .cast::<u8>()
                    .add(manager::PENDING_SCRATCH)
                    .cast(),
            )
            .cast::<u8>(),
        )
    };
    if active.is_null() || pending.is_null() || active == pending {
        return false;
    }
    let first = unsafe { pending.add(manager::OWNER_COLLECTION) };
    let second = unsafe { pending.add(manager::PENDING_SECOND_COLLECTION) };
    let (Some(first_values), Some(second_values)) = (snapshot(first), snapshot(second)) else {
        return false;
    };
    let first_vendor = collection_vendor(&first_values);
    let second_vendor = if get(&first_values, collection::VIDEO_ADAPTER)
        == get(&second_values, collection::VIDEO_ADAPTER)
    {
        first_vendor
    } else {
        collection_vendor(&second_values)
    };
    let mut native_index = u32::MAX;
    if first_vendor == NVIDIA || second_vendor == NVIDIA {
        let count = unsafe { word(active.add(manager::DLSS_CHOICE_COUNT)) } as usize;
        if count == 0 || count > manager::DLSS_CHOICE_LIMIT {
            return false;
        }
        let choices: Vec<u32> = (0..count)
            .map(|index| unsafe { word(active.add(manager::DLSS_CHOICES + index * 4)) })
            .collect();
        let Some(index) = dlss_choice(&choices, quality) else {
            return false;
        };
        native_index = index;
    }
    let selection = (u64::from(native_index) << 32) | u64::from(quality);
    let (Some(first_plan), Some(second_plan)) = (
        plan_collection(first_values, first_vendor, selection),
        plan_collection(second_values, second_vendor, selection),
    ) else {
        return false;
    };
    unsafe {
        apply_collection(first, &first_values, &first_plan, first_vendor);
        apply_collection(second, &second_values, &second_plan, second_vendor);
    }
    SELECTION.store(selection, Ordering::SeqCst);
    true
}

unsafe extern "C" fn reconfigure(manager_object: *mut c_void) {
    // Also covers stock Apply: native Off or another native quality cannot replace the RSF
    // carrier when the game consumes its pending settings.
    if !unsafe { pin_pending(manager_object, requested_quality()) } {
        FAILURES.fetch_add(1, Ordering::SeqCst);
    }
    if let Some(native) = unsafe { trampoline::<MethodFn>(&ORIGINAL_RECONFIGURE) } {
        unsafe { native(manager_object) };
    }
}

struct Hook {
    site: Site,
    detour: *const c_void,
    original: &'static AtomicPtr<c_void>,
}

/// Installs the seven settings hooks after decryption, before native settings load, at their
/// discovered sites.
/// Every entry and engine function is checked first; any refusal leaves no hook behind.
pub(crate) fn install(configured_quality: u32) -> bool {
    if INSTALLED.load(Ordering::SeqCst) {
        return true;
    }
    let quality = if configured_quality <= QUALITY_LIMIT {
        configured_quality
    } else {
        DEFAULT_QUALITY
    };
    SELECTION.store(
        ((u32::MAX as u64) << 32) | u64::from(quality),
        Ordering::SeqCst,
    );
    let image = unsafe { platform::main_module() };
    IMAGE.store(image, Ordering::Release);
    if discovery::admit().is_err() {
        return false;
    }
    let hooks = [
        Hook {
            site: Site::Copy,
            detour: copy as *const c_void,
            original: &ORIGINAL_COPY,
        },
        Hook {
            site: Site::Load,
            detour: load as *const c_void,
            original: &ORIGINAL_LOAD,
        },
        Hook {
            site: Site::Apply,
            detour: apply as *const c_void,
            original: &ORIGINAL_APPLY,
        },
        Hook {
            site: Site::Optimal,
            detour: optimal as *const c_void,
            original: &ORIGINAL_OPTIMAL,
        },
        Hook {
            site: Site::FsrDimensions,
            detour: fsr_dimensions as *const c_void,
            original: &ORIGINAL_DIMENSIONS,
        },
        Hook {
            site: Site::RefreshDimensions,
            detour: refresh_dimensions as *const c_void,
            original: &ORIGINAL_REFRESH,
        },
        Hook {
            site: Site::Reconfigure,
            detour: reconfigure as *const c_void,
            original: &ORIGINAL_RECONFIGURE,
        },
    ];
    // The hooked entries and the engine functions the quality request calls.
    if !hooks
        .iter()
        .map(|hook| hook.site)
        .chain([Site::Manager, Site::Owner, Site::Find])
        .all(|site| discovery::verify(image, site))
    {
        return false;
    }
    if !unsafe { platform::hook_initialize() } {
        return false;
    }
    let remove = |hooks: &[Hook]| {
        for hook in hooks {
            platform::remove(image + rva(hook.site));
        }
    };
    for (created, hook) in hooks.iter().enumerate() {
        if !platform::create(image + rva(hook.site), hook.detour, hook.original) {
            remove(&hooks[..created]);
            return false;
        }
    }
    if hooks
        .iter()
        .any(|hook| unsafe { MH_QueueEnableHook((image + rva(hook.site)) as _) } != MH_OK)
    {
        remove(&hooks[..]);
        return false;
    }
    let installed = unsafe { MH_ApplyQueued() } == MH_OK;
    if !installed {
        for hook in &hooks {
            platform::disable(image + rva(hook.site));
        }
        remove(&hooks[..]);
    }
    INSTALLED.store(installed, Ordering::SeqCst);
    installed
}

/// A render extent the core planned for an output extent.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) output: [u32; 2],
    pub(crate) render: [u32; 2],
}

/// A plan must be published unchanged this long before it replaces the engine's dimensions, so a
/// plan read in the frame before the core noticed a settings change never resizes the game.
const PLAN_SETTLE_MS: u64 = 500;

/// The core's plans as the game plugin publishes them each frame, and the one the dimension hooks
/// apply.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Plans {
    candidate: Option<Plan>,
    since: u64,
    accepted: Option<Plan>,
}

impl Plans {
    pub(crate) const fn new() -> Self {
        Self {
            candidate: None,
            since: 0,
            accepted: None,
        }
    }

    pub(crate) fn publish(&mut self, plan: Option<Plan>, now: u64) {
        if self.candidate != plan {
            self.candidate = plan;
            self.since = now;
        }
    }

    /// A settled candidate that needs no reallocation is accepted here. True when one does: a plan
    /// for the engine's output whose render extent the engine does not use, or a withdrawn plan
    /// that the engine was using. That candidate is accepted by [`Self::accept`] once the engine's
    /// reconfiguration is requested, and offered again until then.
    pub(crate) fn settle(&mut self, now: u64, (input, output): ([u32; 2], [u32; 2])) -> bool {
        if self.candidate == self.accepted || now.wrapping_sub(self.since) < PLAN_SETTLE_MS {
            return false;
        }
        let reallocate = match (self.candidate, self.accepted) {
            (Some(plan), _) => plan.output == output && plan.render != input,
            (None, previous) => previous.is_some_and(|plan| plan.render == input),
        };
        if !reallocate {
            self.accept();
        }
        reallocate
    }

    pub(crate) fn accept(&mut self) {
        self.accepted = self.candidate;
    }

    /// A quality change: the engine's own table serves the new quality until the core plans it.
    pub(crate) fn withdraw(&mut self) {
        *self = Self::new();
    }

    pub(crate) fn for_output(&self, output: [u32; 2]) -> Option<[u32; 2]> {
        self.accepted
            .filter(|plan| plan.output == output)
            .map(|plan| plan.render)
    }
}

static PLANS: std::sync::Mutex<Plans> = std::sync::Mutex::new(Plans::new());

fn accepted_plan(output: [u32; 2]) -> Option<[u32; 2]> {
    platform::lock(&PLANS).for_output(output)
}

/// `rsf_render_settings_get` of the Runtime the ASI started.
static SETTINGS_GET: AtomicUsize = AtomicUsize::new(0);
static LAST_POLL: AtomicU64 = AtomicU64::new(0);
const POLL_MS: u64 = 250;
/// Set once the refusal that keeps quality changes off has been logged.
static QUALITY_REFUSED: AtomicBool = AtomicBool::new(false);

type GetSettings = unsafe extern "C" fn(*mut crate::sys::rsf_render_settings) -> i32;

/// The Runtime whose saved SR quality the frame tick follows.
#[cfg(windows)]
pub(crate) fn follow_runtime(runtime: windows_sys::Win32::Foundation::HMODULE) {
    let get = unsafe {
        rsf_game_sys::win32::typed_export::<GetSettings>(runtime, c"rsf_render_settings_get")
    };
    SETTINGS_GET.store(get.map_or(0, |get| get as usize), Ordering::SeqCst);
    if get.is_none() {
        refuse_quality("this Runtime has no rsf_render_settings_get");
    }
}

fn refuse_quality(reason: &str) {
    if !QUALITY_REFUSED.swap(true, Ordering::SeqCst) {
        log(&format!(
            "RDR2 SR quality and backend plans cannot change while the game runs: {reason}. \
             The engine keeps SRQuality={} from startup.",
            requested_quality()
        ));
    }
}

fn saved_quality() -> Option<u32> {
    let get = SETTINGS_GET.load(Ordering::SeqCst);
    if get == 0 {
        return None;
    }
    let get = unsafe { std::mem::transmute::<usize, GetSettings>(get) };
    let mut preferences: crate::sys::rsf_render_settings = unsafe { std::mem::zeroed() };
    preferences.struct_size = size_of::<crate::sys::rsf_render_settings>() as u32;
    preferences.abi_version = crate::sys::RSF_RENDER_FRONTEND_ABI_VERSION;
    (unsafe { get(&mut preferences) } == crate::OK).then_some(preferences.sr_quality)
}

/// The engine's current render input and output extents.
fn engine_extents() -> ([u32; 2], [u32; 2]) {
    let image = IMAGE.load(Ordering::Acquire) as *const u8;
    unsafe {
        let input = image.add(rva(Site::RenderInput));
        let output = image.add(rva(Site::RenderOutput));
        (
            [word(input), word(input.add(4))],
            [word(output), word(output.add(4))],
        )
    }
}

/// The game's own frame, through the game plugin's frame hook: follows RSF's saved quality and the
/// core's plan. Polled every 250 ms.
#[cfg(windows)]
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rdr2_asi_frame() {
    if !INSTALLED.load(Ordering::SeqCst) {
        return;
    }
    let now = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    if now.wrapping_sub(LAST_POLL.load(Ordering::Relaxed)) < POLL_MS {
        return;
    }
    LAST_POLL.store(now, Ordering::Relaxed);
    let Some(quality) = saved_quality().filter(|&quality| quality <= QUALITY_LIMIT) else {
        return;
    };
    unsafe { frame_tick(quality, now) };
}

/// The core's plan for `output` (render 0x0 withdraws it), published by the game plugin each frame
/// it evaluates SR.
#[cfg(windows)]
#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rdr2_asi_render_plan(
    output_width: u32,
    output_height: u32,
    render_width: u32,
    render_height: u32,
) {
    let output = [output_width, output_height];
    let render = [render_width, render_height];
    let valid = output
        .iter()
        .all(|&value| (1..=MAX_EXTENT).contains(&value))
        && render
            .iter()
            .zip(&output)
            .all(|(&render, &output)| (1..=output).contains(&render));
    let plan = valid.then_some(Plan { output, render });
    let now = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount64() };
    platform::lock(&PLANS).publish(plan, now);
}

/// Applies a quality change or a settled plan inside the settings manager's own lock, the
/// CRITICAL_SECTION its per-frame tick (+2c8976c) holds around the same stage machine. A busy lock
/// is retried on a later frame rather than waited for.
#[cfg(windows)]
unsafe fn frame_tick(quality: u32, now: u64) {
    use windows_sys::Win32::System::Threading::{
        CRITICAL_SECTION, LeaveCriticalSection, TryEnterCriticalSection,
    };
    let image = IMAGE.load(Ordering::Acquire);
    if !discovery::verify(image, Site::SettingsTick) {
        refuse_quality("site 'settings tick' was not found, so the manager's lock is unknown");
        return;
    }
    let manager_object = unsafe { asi::engine_manager(image + rva(Site::Manager)) };
    if manager_object.is_null() {
        return;
    }
    let lock = unsafe { manager_object.cast::<u8>().add(manager::LOCK) };
    // DebugInfo is zero until the engine initialized the section.
    if unsafe { lock.cast::<usize>().read() } == 0 {
        return;
    }
    let lock = lock.cast::<CRITICAL_SECTION>();
    if unsafe { TryEnterCriticalSection(lock) } == 0 {
        return;
    }
    unsafe { apply_frame(manager_object, quality, now) };
    unsafe { LeaveCriticalSection(lock) };
}

/// What one frame tick asks of the engine.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    /// Nothing changed, or the stage machine is busy: retried on a later frame.
    Wait,
    /// Pin the pending owner once; startup already allocated the selected input size.
    Pin,
    /// Pin and request the engine's graphics reconfiguration.
    Reconfigure,
}

/// Stages that own the manager until they complete: the game's own apply of pending settings
/// (+2c66508) refuses stages 0, 1, 2, 4, 5, 6 and 8 (`bt 0x177`), and the reconfiguration itself
/// returns at stage 9. Its tick leaves the machine at stage 10 when a request has completed.
pub(crate) fn busy(stage: u32) -> bool {
    const APPLY_REFUSES: u32 = 0x177;
    stage == 9 || (stage <= 8 && APPLY_REFUSES & (1 << stage) != 0)
}

pub(crate) fn request(stage: u32, pinned: bool, quality_changed: bool, plan_due: bool) -> Request {
    if busy(stage) {
        Request::Wait
    } else if quality_changed || plan_due {
        Request::Reconfigure
    } else if !pinned {
        Request::Pin
    } else {
        Request::Wait
    }
}

/// # Safety
/// Holds the manager's lock; `manager_object` is the live settings manager.
unsafe fn apply_frame(manager_object: *mut c_void, quality: u32, now: u64) {
    let stage = unsafe { word(manager_object.cast::<u8>().add(manager::STAGE)) };
    let quality_changed = requested_quality() != quality;
    let plan_due = !busy(stage) && {
        let mut plans = platform::lock(&PLANS);
        if quality_changed {
            plans.withdraw();
            false
        } else {
            plans.settle(now, engine_extents())
        }
    };
    let pinned = PENDING_INITIALIZED.load(Ordering::SeqCst);
    let action = request(stage, pinned, quality_changed, plan_due);
    if action == Request::Wait || !unsafe { pin_pending(manager_object, quality) } {
        return;
    }
    PENDING_INITIALIZED.store(true, Ordering::SeqCst);
    if action == Request::Pin {
        return;
    }
    // The dimension hooks serve the plan from the reset requested next.
    if plan_due {
        platform::lock(&PLANS).accept();
    }
    // Enter the native graphics reconfiguration state 9, as the manager's own tick does at stage
    // 8. This calls the concrete manager's +60 method (+23b570), which requests the renderer's
    // synchronized reset through its +188 method (+266dd1c). Settings notifications alone
    // (+2c7d190) do not request this reset and leave old allocations in use. The engine completes
    // state 9 and refreshes dimensions at its own safe point, through the dimension hooks.
    if let Some(native) = unsafe { trampoline::<MethodFn>(&ORIGINAL_RECONFIGURE) } {
        unsafe { native(manager_object) };
    }
    if logging() {
        let after = unsafe { word(manager_object.cast::<u8>().add(manager::STAGE)) };
        let plan = platform::lock(&PLANS).accepted;
        log(&format!(
            "RDR2 quality request={quality} plan={}: pending owner updated, manager={:016X} stage={stage}->{after}; native graphics reconfiguration requested.",
            plan.map_or_else(
                || "engine table".to_owned(),
                |plan| format!("{}x{}", plan.render[0], plan.render[1])
            ),
            manager_object as usize
        ));
    }
}

/// Calls an export of `ReScaleFrame.RDR2.asi` from the game plugin, which links this same archive
/// with its own statics: the ASI owns the engine settings hooks.
#[cfg(windows)]
fn asi_export<F: Copy>(name: &std::ffi::CStr) -> Option<F> {
    let module = unsafe {
        windows_sys::Win32::System::LibraryLoader::GetModuleHandleW(discovery::ASI_MODULE)
    };
    unsafe { rsf_game_sys::win32::typed_export::<F>(module, name) }
}

/// The game's frame, from the game plugin's frame hook.
#[cfg(windows)]
pub(crate) fn plugin_frame() {
    type FrameFn = unsafe extern "C" fn();
    static FRAME: std::sync::OnceLock<Option<FrameFn>> = std::sync::OnceLock::new();
    if let Some(frame) = *FRAME.get_or_init(|| asi_export(c"rsf_rdr2_asi_frame")) {
        unsafe { frame() };
    }
}

/// The core's plan for `output`, or its withdrawal, from the game plugin.
#[cfg(windows)]
pub(crate) fn plugin_plan(output: [u32; 2], render: Option<[u32; 2]>) {
    type PlanFn = unsafe extern "C" fn(u32, u32, u32, u32);
    static PLAN: std::sync::OnceLock<Option<PlanFn>> = std::sync::OnceLock::new();
    if let Some(publish) = *PLAN.get_or_init(|| asi_export(c"rsf_rdr2_asi_render_plan")) {
        let [width, height] = render.unwrap_or([0, 0]);
        unsafe { publish(output[0], output[1], width, height) };
    }
}

/// Announces the ownership state and opens the log for later engine-settings messages.
pub(crate) fn report() {
    LOGGING.store(true, Ordering::Release);
    let cached = ADAPTER.load(Ordering::SeqCst);
    log(&format!(
        "RDR2 engine settings ownership {}: copy+{:x}/load+{:x}/apply+{:x}; adapter={} vendor={:x} overrides={} refused={}; RSF overlay owns SR/latency.",
        if INSTALLED.load(Ordering::SeqCst) {
            "armed"
        } else {
            "REFUSED"
        },
        rva(Site::Copy),
        rva(Site::Load),
        rva(Site::Apply),
        (cached >> 32) as u32,
        cached as u32,
        OVERRIDES.load(Ordering::SeqCst),
        FAILURES.load(Ordering::SeqCst),
    ));
}

#[cfg(test)]
mod tests;

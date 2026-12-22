// SPDX-License-Identifier: MIT
//! The context of `rescaleframe/ray_reconstruction_d3d12.h`: it asks the vendors' libraries once,
//! decides every frame as a whole, and runs a separate provider.
use super::passes::{self, Constants, Passes};
use super::{
    Ask, Capabilities, Capability, Decision, PROVIDERS, Settings, decide, fsr, input_names,
    provider,
};
use crate::d3d12_host::{adapter_desc, borrow, owned_by, software};
use crate::input_dump::Log;
use crate::settings_store::{read_saved_number, wide, write_saved_text};
use crate::sr_session::{checked, has_capacity};
use crate::sync::lock;
use crate::sys::*;
use rsf_game_sys::backend_result::{
    ABI_MISMATCH, FEATURE_FAILED, INVALID_ARGUMENT, NOT_READY, OK, STALE_RESOURCES,
};
use rsf_game_sys::camera_math::inverse_4x4;
use rsf_game_sys::{RSF_GAME_CAMERA_ABI_VERSION, rsf_camera_frame};
use std::ffi::{CString, c_void};
use std::sync::{Arc, Mutex};
use windows::Win32::Graphics::Direct3D12::*;
use windows::core::Interface;

type Handle = *mut c_void;
const NVIDIA: u32 = 0x10de;
const AMD: u32 = 0x1002;
const SLOTS: u32 = RSF_SR12_COMMAND_SLOTS;
/// Farther than anything drawn, in metres, for a projection without a far plane.
const NO_FAR_PLANE: f32 = 1.0e7;
/// How far the exposure may leave that of the history's first frame before the history goes.
const EXPOSURE_RANGE: f32 = 64.0;
/// Saved settings of FSR Ray Regeneration are whole thousandths.
const SAVED_PARTS: f32 = 1000.0;
const NOT_SAVED: i32 = i32::MIN;

const FSR_KEYS: [&str; RSF_RR_FSR_VALUES as usize] = [
    "FSRRayRegenerationNormalStrength",
    "FSRRayRegenerationStabilityBias",
    "FSRRayRegenerationMaxRadiance",
    "FSRRayRegenerationRadianceClip",
    "FSRRayRegenerationKernelRelaxation",
    "FSRRayRegenerationDisocclusionThreshold",
];
const CHOICE_KEY: &str = "RayReconstruction";
const PRESET_KEY: &str = "DLSSRayReconstructionModel";
const JITTER_KEY: &str = "FSRRayRegenerationSampleJitter";

/// Where the settings are kept.
struct Store {
    path: Vec<u16>,
    section: Vec<u16>,
}

impl Store {
    fn read(&self, key: &str) -> Option<i32> {
        let value = read_saved_number(&self.path, &self.section, &wide(key), NOT_SAVED);
        (value != NOT_SAVED).then_some(value)
    }

    fn load(&self, defaults: Settings) -> Settings {
        let mut options = defaults.write();
        let take = |key: &str, to: &mut u32, valid: &dyn Fn(u32) -> bool| {
            if let Some(value) = self.read(key).and_then(|value| u32::try_from(value).ok())
                && valid(value)
            {
                *to = value;
            }
        };
        take(CHOICE_KEY, &mut options.choice, &|value| {
            value < RSF_RR_CHOICES
        });
        take(PRESET_KEY, &mut options.dlss_preset, &super::preset_valid);
        take(JITTER_KEY, &mut options.fsr_jitter_as_in_sample, &|value| {
            value < 2
        });
        for ((key, to), value) in FSR_KEYS
            .iter()
            .zip(&mut options.fsr)
            .zip(&super::FSR_VALUES)
        {
            if let Some(saved) = self.read(key) {
                let saved = saved as f32 / SAVED_PARTS;
                if (value.range[0]..=value.range[1]).contains(&saved) {
                    *to = saved;
                }
            }
        }
        Settings::read(&options).unwrap_or(defaults)
    }

    fn save(&self, settings: &Settings) -> bool {
        let write = |key: &str, value: Option<i32>| {
            let text: Option<Vec<u16>> = value.map(|it| it.to_string().encode_utf16().collect());
            write_saved_text(&self.path, &self.section, &wide(key), text.as_deref()) == OK
        };
        let mut whole = write(CHOICE_KEY, Some(settings.choice as i32));
        whole &= write(PRESET_KEY, Some(settings.dlss_preset as i32));
        whole &= write(
            JITTER_KEY,
            Some(i32::from(settings.fsr_jitter_as_in_sample)),
        );
        for (key, value) in FSR_KEYS.iter().zip(settings.fsr) {
            whole &= write(key, value.map(|it| (it * SAVED_PARTS).round() as i32));
        }
        whole
    }
}

/// A separate provider at work. Dropped once everything recorded with it has run.
struct Separate {
    context: fsr::Context,
    passes: Passes,
    signals: u32,
    history: Option<History>,
    /// The next number AMD gets for a frame.
    index: u32,
}

#[derive(Clone, Copy)]
struct History {
    frame: u64,
    render: [u32; 2],
    /// The pre-exposure its radiance is kept in.
    exposure: f32,
    jitter: [f32; 2],
}

/// Something that lists on their way may still use: goes when each of its slots was used again.
struct Retired {
    slots: u32,
    _what: Separate,
}

struct Latched {
    frame: u64,
    render: [u32; 2],
    decision: Decision,
    history_reset: bool,
    text: CString,
}

struct State {
    // Contexts go before the library they came from.
    separate: Option<Separate>,
    separate_slots: u32,
    retired: Vec<Retired>,
    library: Option<fsr::Library>,
    settings: Settings,
    failed: u32,
    latched: Option<Latched>,
    last: u32,
    denoised: Option<u64>,
    /// AMD's defaults, known once a context was made.
    fsr_defaults: Option<[f32; RSF_RR_FSR_VALUES as usize]>,
    said: Option<(u32, u32, u32)>,
}

/// The context, shared with the overlay.
pub(crate) struct Shared {
    device: ID3D12Device,
    max: [u32; 2],
    sdr: bool,
    validate: bool,
    log: Log,
    store: Option<Store>,
    pub(super) capabilities: Capabilities,
    texts: [CString; PROVIDERS.len()],
    state: Mutex<State>,
}

// The device is free-threaded; everything else is immutable or behind the lock.
unsafe impl Send for Shared {}
unsafe impl Sync for Shared {}

/// The opaque `rsf_rr12` of the interface.
pub(crate) struct Owner(pub(crate) Arc<Shared>);

fn c_text(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

fn dlss_capability(vendor: u32, rtx: bool, registration: Handle) -> Capability {
    let name = "DLSS Ray Reconstruction";
    if vendor != NVIDIA || !rtx {
        return Capability::no(
            RSF_RR_REASON_CARD,
            format!("{name} needs an NVIDIA RTX card."),
        );
    }
    if registration.is_null() {
        return Capability::no(
            RSF_RR_REASON_RUNTIME_MISSING,
            format!("{name}: DLSS is not there, or did not start."),
        );
    }
    let supported = unsafe {
        crate::dlss_native12::exports::rsf_core_sr12_dlss_rr_supported(registration.cast())
    };
    if supported == 0 {
        return Capability::no(
            RSF_RR_REASON_REFUSED,
            format!("{name}: nvngx_dlssd.dll is not there, or the driver does not take it."),
        );
    }
    Capability::there(format!("{name} can run."))
}

unsafe fn copy_wide(text: *const u16) -> Option<Vec<u16>> {
    if text.is_null() {
        return None;
    }
    let length = (0..32_768).find(|&at| unsafe { *text.add(at) } == 0)?;
    (length != 0).then(|| unsafe { std::slice::from_raw_parts(text, length + 1) }.to_vec())
}

unsafe fn create(setup: *const rsf_rr12_setup) -> Result<Owner, i32> {
    let setup = unsafe { checked(setup) }.ok_or(INVALID_ARGUMENT)?;
    if setup.abi_version != RSF_RR12_ABI_VERSION {
        return Err(ABI_MISMATCH);
    }
    let paths = [setup.configuration_path, setup.configuration_section];
    let [path, section] = paths.map(|text| unsafe { copy_wide(text.cast()) });
    let defaults = if setup.defaults.is_null() {
        Settings::default()
    } else {
        unsafe { checked(setup.defaults) }
            .and_then(Settings::read)
            .ok_or(INVALID_ARGUMENT)?
    };
    if setup.device.is_null()
        || setup.max_render_width == 0
        || setup.max_render_height == 0
        || path.is_some() != section.is_some()
        || paths[0].is_null() != path.is_none()
    {
        return Err(INVALID_ARGUMENT);
    }
    let log = Log::new(setup.log, setup.user);
    let device = unsafe { borrow::<ID3D12Device>(&setup.device) }.clone();
    let desc = adapter_desc(&device).ok_or(NOT_READY)?;
    let vendor = if software(&desc) { 0 } else { desc.VendorId };
    let rtx = crate::sr_choices::rtx_name(&desc.Description);
    let dlss = dlss_capability(vendor, rtx, setup.dlss_registration);
    let (library, fsr) = fsr::Library::open(
        setup.fidelityfx_directory_utf8,
        setup.device,
        vendor == AMD,
        setup.validate != 0,
        log,
    );
    let capabilities = [dlss, fsr];
    for capability in &capabilities {
        log.say(&capability.text);
    }
    let store = path
        .zip(section)
        .map(|(path, section)| Store { path, section });
    let settings = store
        .as_ref()
        .map_or(defaults, |store| store.load(defaults));
    Ok(Owner(Arc::new(Shared::from(Parts {
        device,
        max: [setup.max_render_width, setup.max_render_height],
        sdr: setup.input_sdr != 0,
        validate: setup.validate != 0,
        log,
        store,
        capabilities,
        library,
        settings,
    }))))
}

/// The textures of a frame by the input they are.
fn textures(frame: &rsf_rr12_frame) -> [(u32, Handle); 12] {
    let within = |flag: u32, own: Handle, other: Handle| {
        if frame.flags & flag != 0 { other } else { own }
    };
    let roughness = if frame.roughness.is_null() {
        frame.normals
    } else {
        frame.roughness
    };
    [
        (RSF_RR_INPUT_DEPTH, frame.depth),
        (RSF_RR_INPUT_MOTION, frame.motion),
        (RSF_RR_INPUT_NORMALS, frame.normals),
        (RSF_RR_INPUT_ROUGHNESS, roughness),
        (RSF_RR_INPUT_DIFFUSE_ALBEDO, frame.diffuse_albedo),
        (RSF_RR_INPUT_SPECULAR_ALBEDO, frame.specular_albedo),
        (RSF_RR_INPUT_DIFFUSE, frame.diffuse),
        (RSF_RR_INPUT_SPECULAR, frame.specular),
        (
            RSF_RR_INPUT_DIFFUSE_DISTANCE,
            within(
                RSF_RR12_DIFFUSE_DISTANCE_IN_ALPHA,
                frame.diffuse_distance,
                frame.diffuse,
            ),
        ),
        (
            RSF_RR_INPUT_SPECULAR_DISTANCE,
            within(
                RSF_RR12_SPECULAR_DISTANCE_IN_ALPHA,
                frame.specular_distance,
                frame.specular,
            ),
        ),
        (RSF_RR_INPUT_SPECULAR_MOTION, frame.specular_motion),
        (RSF_RR_INPUT_TRANSPARENCY, frame.transparency),
    ]
}

fn positive_or_one(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        1.0
    }
}

/// How AMD wants the camera, in metres.
struct Camera {
    view: [f32; 16],
    projection: [f32; 16],
    /// None: the last frame's transform is of no use, as after a cut.
    delta: Option<[f32; 3]>,
    depth_bound: f32,
}

/// The place of the last frame's camera in this frame's view space. Whatever the last projection
/// was, that camera is where its clip space has x, y and w zero.
fn previous_camera(camera: &rsf_camera_frame) -> Option<[f32; 3]> {
    let to_current = inverse_4x4(&camera.clip_to_previous_clip.map(f64::from))?;
    let from_clip = inverse_4x4(&camera.view_to_clip.map(f64::from))?;
    let clip: [f64; 4] = std::array::from_fn(|column| to_current[8 + column]);
    let view: [f64; 4] = std::array::from_fn(|column| {
        (0..4)
            .map(|row| clip[row] * from_clip[row * 4 + column])
            .sum()
    });
    let place: [f32; 3] = std::array::from_fn(|axis| (view[axis] / view[3]) as f32);
    place.iter().all(|value| value.is_finite()).then_some(place)
}

impl Camera {
    fn of(camera: &rsf_camera_frame, metres: f32) -> Option<Self> {
        let projection = &camera.view_to_clip;
        let whole = |matrix: &[f32; 16]| matrix.iter().all(|value| value.is_finite());
        // Perspective only: w is the depth.
        if !whole(projection)
            || !whole(&camera.world_to_view)
            || !whole(&camera.view_to_world)
            || projection[11] == 0.0
            || projection[15] != 0.0
        {
            return None;
        }
        // Lengths in metres on both sides: the translation of the view, and that of the projection,
        // which keeps every point's place in clip space.
        let scaled = |matrix: &[f32; 16], columns: std::ops::Range<usize>| {
            let mut scaled = *matrix;
            for value in &mut scaled[columns] {
                *value *= metres;
            }
            scaled
        };
        let to_world = &camera.view_to_world;
        let delta = previous_camera(camera).map(|before| {
            std::array::from_fn(|axis| {
                (0..3)
                    .map(|row| before[row] * to_world[row * 4 + axis])
                    .sum::<f32>()
                    * metres
            })
        });
        let far = camera.far_plane;
        Some(Self {
            view: scaled(&camera.world_to_view, 12..15),
            projection: scaled(projection, 12..16),
            delta,
            depth_bound: if far.is_finite() && far > camera.near_plane {
                // The sky is drawn on the far plane itself.
                (far * metres * 0.9999).min(NO_FAR_PLANE)
            } else {
                NO_FAR_PLANE
            },
        })
    }
}

/// Everything a context starts with.
pub(super) struct Parts {
    pub(super) device: ID3D12Device,
    pub(super) max: [u32; 2],
    pub(super) sdr: bool,
    pub(super) validate: bool,
    pub(super) log: Log,
    store: Option<Store>,
    pub(super) capabilities: Capabilities,
    pub(super) library: Option<fsr::Library>,
    pub(super) settings: Settings,
}

impl Parts {
    #[cfg(test)]
    pub(super) fn stored(mut self, path: &[u16], section: &str) -> Self {
        let store = Store {
            path: path.to_vec(),
            section: wide(section),
        };
        self.settings = store.load(self.settings);
        self.store = Some(store);
        self
    }

    #[cfg(test)]
    pub(super) fn bare(device: ID3D12Device, max: [u32; 2], capabilities: Capabilities) -> Self {
        Self {
            device,
            max,
            sdr: false,
            validate: false,
            log: Log::new(None, std::ptr::null_mut()),
            store: None,
            capabilities,
            library: None,
            settings: Settings::default(),
        }
    }
}

impl From<Parts> for Shared {
    fn from(parts: Parts) -> Self {
        Self {
            device: parts.device,
            max: parts.max,
            sdr: parts.sdr,
            validate: parts.validate,
            log: parts.log,
            store: parts.store,
            texts: parts.capabilities.each_ref().map(|it| c_text(&it.text)),
            capabilities: parts.capabilities,
            state: Mutex::new(State {
                separate: None,
                separate_slots: 0,
                retired: Vec::new(),
                library: parts.library,
                settings: parts.settings,
                failed: 0,
                latched: None,
                last: RSF_RR_OFF,
                denoised: None,
                fsr_defaults: None,
                said: None,
            }),
        }
    }
}

impl State {
    /// Everything recorded with `slot` has run, so what waited for that alone can go.
    fn slot_reused(&mut self, slot: u32) {
        for retired in &mut self.retired {
            retired.slots &= !(1 << slot);
        }
        self.retired.retain(|retired| retired.slots != 0);
    }

    fn retire(&mut self) {
        let slots = std::mem::take(&mut self.separate_slots);
        if let Some(separate) = self.separate.take()
            && slots != 0
        {
            self.retired.push(Retired {
                slots,
                _what: separate,
            });
        }
    }

    fn fail(&mut self, provider: u32) {
        self.failed |= 1 << provider;
    }
}

impl Shared {
    fn decide(&self, state: &State, request: &rsf_rr12_request) -> Decision {
        let ask = Ask {
            choice: state.settings.choice,
            sr_backend: request.sr_backend,
            offered: request.inputs,
            sdr: self.sdr,
        };
        decide(&ask, &self.capabilities, state.failed)
    }

    /// The separate provider for these signals, made if it is not there.
    fn separate(&self, state: &mut State, signals: u32) -> Result<(), String> {
        if state
            .separate
            .as_ref()
            .is_some_and(|it| it.signals == signals)
        {
            return Ok(());
        }
        state.retire();
        let library = state
            .library
            .as_ref()
            .ok_or("AMD's library is not loaded")?;
        let passes = Passes::create(&self.device, self.max, signals)
            .ok_or("the device refused a texture or a pipeline")?;
        let device = self.device.as_raw();
        let context = fsr::Context::create(library, device, self.max, signals, self.validate)
            .map_err(|result| format!("AMD's library made no context: {result}"))?;
        state.fsr_defaults = Some(context.defaults());
        state.separate = Some(Separate {
            context,
            passes,
            signals,
            history: None,
            index: 0,
        });
        Ok(())
    }

    pub(super) fn begin(&self, request: &rsf_rr12_request) -> Result<rsf_rr12_decision, i32> {
        let render = [request.render_width, request.render_height];
        if render.contains(&0) {
            return Err(INVALID_ARGUMENT);
        }
        if render[0] > self.max[0] || render[1] > self.max[1] {
            return Err(STALE_RESOURCES);
        }
        let mut guard = lock(&self.state);
        let state = &mut *guard;
        if let Some(latched) = state
            .latched
            .as_ref()
            .filter(|it| it.frame == request.frame)
        {
            return Ok(latched.answer());
        }
        let mut decision = self.decide(state, request);
        if decision.provider == RSF_RR_FSR
            && let Err(why) = self.separate(state, decision.raw_signals)
        {
            self.log
                .say(&format!("FSR Ray Regeneration did not start: {why}."));
            state.fail(RSF_RR_FSR);
            decision = self.decide(state, request);
        }
        if decision.kind != RSF_RR_KIND_SEPARATE {
            state.retire();
        }
        let history_reset = decision.provider != state.last;
        state.last = decision.provider;
        let said = Some((decision.provider, decision.reason, decision.missing));
        if state.said != said {
            state.said = said;
            self.log
                .say(&format!("Ray reconstruction: {}", decision.text));
        }
        let text = c_text(&decision.text);
        let latched = state.latched.insert(Latched {
            frame: request.frame,
            render,
            decision,
            history_reset,
            text,
        });
        Ok(latched.answer())
    }

    /// The description of a texture that covers `extent` on this device, or none.
    fn covering(&self, texture: Handle, extent: [u32; 2]) -> Option<D3D12_RESOURCE_DESC> {
        let texture = unsafe { ID3D12Resource::from_raw_borrowed(&texture) }?;
        let desc = unsafe { texture.GetDesc() };
        (owned_by(texture, self.device.as_raw())
            && desc.Dimension == D3D12_RESOURCE_DIMENSION_TEXTURE2D
            && desc.DepthOrArraySize == 1
            && desc.SampleDesc.Count == 1
            && desc.Width >= u64::from(extent[0])
            && desc.Height >= extent[1])
            .then_some(desc)
    }

    fn writable(&self, texture: Handle, extent: [u32; 2]) -> bool {
        let Some(desc) = self.covering(texture, extent) else {
            return false;
        };
        let mut support = D3D12_FEATURE_DATA_FORMAT_SUPPORT {
            Format: crate::d3d11_output_platform::srv_format(desc.Format),
            ..Default::default()
        };
        let asked = unsafe {
            self.device.CheckFeatureSupport(
                D3D12_FEATURE_FORMAT_SUPPORT,
                (&raw mut support).cast(),
                size_of_val(&support) as u32,
            )
        };
        asked.is_ok()
            && desc
                .Flags
                .contains(D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS)
            && support
                .Support2
                .contains(D3D12_FORMAT_SUPPORT2_UAV_TYPED_STORE)
    }

    /// Whether everything the decision reads is there, and says what is not.
    fn complete(&self, frame: &rsf_rr12_frame, latched: &Latched) -> bool {
        let absent = textures(frame)
            .into_iter()
            .filter(|&(input, texture)| {
                latched.decision.inputs & input != 0
                    && self.covering(texture, latched.render).is_none()
            })
            .fold(0, |absent, (input, _)| absent | input);
        if absent != 0 {
            self.log.say(&format!(
                "Ray reconstruction of frame {} was promised inputs that are not there, too small \
                 or another device's: {}.",
                frame.frame,
                input_names(absent)
            ));
        }
        absent == 0
    }

    fn camera<'a>(
        &self,
        frame: &'a rsf_rr12_frame,
        render: [u32; 2],
    ) -> Option<&'a rsf_camera_frame> {
        let camera = unsafe { checked(frame.camera) }?;
        (camera.abi_version == RSF_GAME_CAMERA_ABI_VERSION
            && [camera.render_width, camera.render_height] == render)
            .then_some(camera)
    }

    pub(super) fn denoise(&self, list: Handle, frame: &rsf_rr12_frame, slot: u32) -> i32 {
        let mut guard = lock(&self.state);
        let state = &mut *guard;
        let latched = state
            .latched
            .as_ref()
            .filter(|it| it.frame == frame.frame && it.decision.kind == RSF_RR_KIND_SEPARATE);
        if latched.is_none() || state.denoised == Some(frame.frame) {
            self.log.say(&format!(
                "Ray reconstruction of frame {} was asked for without a decision for it, or twice.",
                frame.frame
            ));
            return NOT_READY;
        }
        state.slot_reused(slot);
        let result = self.denoise_latched(state, list, frame, slot);
        match result {
            Ok(()) => {
                state.denoised = Some(frame.frame);
                OK
            }
            Err(result) => {
                state.fail(RSF_RR_FSR);
                self.log.say(&format!(
                    "FSR Ray Regeneration did not take frame {}: {result}. The game's own denoiser \
                     runs from the next frame on.",
                    frame.frame
                ));
                result
            }
        }
    }

    fn denoise_latched(
        &self,
        state: &mut State,
        list: Handle,
        frame: &rsf_rr12_frame,
        slot: u32,
    ) -> Result<(), i32> {
        let (Some(latched), Some(separate)) = (&state.latched, &mut state.separate) else {
            return Err(NOT_READY);
        };
        let render = latched.render;
        let commands: &ID3D12GraphicsCommandList = unsafe { borrow(&list) };
        if !owned_by(commands, self.device.as_raw()) || !self.complete(frame, latched) {
            return Err(INVALID_ARGUMENT);
        }
        let outputs = [
            (RSF_RR_INPUT_DIFFUSE, frame.diffuse_output, frame.diffuse),
            (RSF_RR_INPUT_SPECULAR, frame.specular_output, frame.specular),
        ];
        for (signal, output, input) in outputs {
            if separate.signals & signal != 0 && (output == input || !self.writable(output, render))
            {
                self.log.say(&format!(
                    "Ray reconstruction has no texture to write the {} to.",
                    input_names(signal)
                ));
                return Err(INVALID_ARGUMENT);
            }
        }
        let metres = positive_or_one(frame.view_space_to_meters);
        let camera = self.camera(frame, render).ok_or(INVALID_ARGUMENT)?;
        let converted = Camera::of(camera, metres).ok_or(INVALID_ARGUMENT)?;
        let exposure = positive_or_one(frame.pre_exposure);
        let history = separate.history.filter(|history| {
            let range = history.exposure / exposure;
            frame.flags & RSF_RR12_RESET == 0
                && converted.delta.is_some()
                && history.frame.wrapping_add(1) == frame.frame
                && history.render == render
                && (1.0 / EXPOSURE_RANGE..=EXPOSURE_RANGE).contains(&range)
        });
        // AMD knows no exposure: its history stays in the unit of its first frame.
        let kept = history.map_or(exposure, |history| history.exposure);
        let projection = &camera.view_to_clip;
        let jitter = camera.jitter_pixels;
        let mut flags = 0;
        for (set, flag) in [
            (
                separate.signals & RSF_RR_INPUT_DIFFUSE != 0,
                passes::HAS_DIFFUSE,
            ),
            (
                separate.signals & RSF_RR_INPUT_SPECULAR != 0,
                passes::HAS_SPECULAR,
            ),
            (
                frame.flags & RSF_RR12_DIFFUSE_HAS_ALBEDO != 0,
                passes::DIFFUSE_HAS_ALBEDO,
            ),
            (
                frame.flags & RSF_RR12_SPECULAR_HAS_ALBEDO != 0,
                passes::SPECULAR_HAS_ALBEDO,
            ),
            (
                frame.flags & RSF_RR12_DIFFUSE_DISTANCE_IN_ALPHA != 0,
                passes::DIFFUSE_DISTANCE_IN_ALPHA,
            ),
            (
                frame.flags & RSF_RR12_SPECULAR_DISTANCE_IN_ALPHA != 0,
                passes::SPECULAR_DISTANCE_IN_ALPHA,
            ),
            (frame.roughness.is_null(), passes::ROUGHNESS_IN_NORMALS),
            (
                latched.decision.inputs & RSF_RR_INPUT_TRANSPARENCY != 0,
                passes::TRANSPARENCY,
            ),
            (frame.motion_camera_included != 0, passes::MOTION_WHOLE),
            (camera.motion_jittered != 0, passes::MOTION_JITTERED),
            (
                latched.decision.inputs & RSF_RR_INPUT_MOTION_DEPTH != 0,
                passes::MOTION_DEPTH,
            ),
            (history.is_some(), passes::HISTORY),
        ] {
            flags |= if set { flag } else { 0 };
        }
        let before = history.map_or(camera.previous_jitter_pixels, |history| history.jitter);
        let constants = Constants {
            clip_to_previous: camera.clip_to_previous_clip,
            extent: render,
            motion_to_uv: frame.motion_to_uv.map(|scale| -scale),
            jitter,
            jitter_change: [before[0] - jitter[0], before[1] - jitter[1]],
            projection: [
                projection[10],
                projection[14],
                projection[11],
                projection[15],
            ],
            metres,
            depth_bound: converted.depth_bound,
            radiance_in: kept / exposure,
            radiance_out: exposure / kept,
            flags,
            unused: [0; 3],
        };
        separate.context.configure(&state.settings);
        // From here on the list uses it.
        state.separate_slots |= 1 << slot;
        separate
            .passes
            .prepare(commands, slot as usize, frame, &constants)
            .ok_or(FEATURE_FAILED)?;
        let [diffuse_albedo, specular_albedo] = separate.passes.albedos();
        let sample = state.settings.fsr_jitter_as_in_sample;
        separate.index = separate.index.wrapping_add(1);
        let done = separate.context.dispatch(&fsr::Dispatch {
            list,
            linear_depth: separate.passes.linear_depth(),
            motion: separate.passes.motion(),
            normals: separate.passes.normals(),
            specular_albedo,
            diffuse_albedo,
            signals: separate.passes.radiance(),
            jitter: if sample {
                [
                    2.0 * jitter[0] / render[0] as f32,
                    -2.0 * jitter[1] / render[1] as f32,
                ]
            } else {
                jitter
            },
            camera_delta: converted
                .delta
                .filter(|_| history.is_some())
                .unwrap_or_default(),
            view: &converted.view,
            projection: &converted.projection,
            depth_bound: converted.depth_bound,
            render,
            index: separate.index,
            reset: history.is_none(),
        });
        if let Err(result) = done {
            separate.passes.give_back(commands, false);
            self.log
                .say(&format!("AMD's library refused the frame: {result}"));
            return Err(FEATURE_FAILED);
        }
        separate
            .passes
            .finish(commands, slot as usize, frame, render);
        separate.history = Some(History {
            frame: frame.frame,
            render,
            exposure: kept,
            jitter,
        });
        Ok(())
    }

    /// What the upscaling context does with a frame that carries this context: the guides and the
    /// model of a joint provider, or none for its own work.
    pub(crate) fn upscale(
        &self,
        frame: &rsf_rr12_frame,
        native_frame: u64,
        slot: u32,
        dlss: bool,
    ) -> Result<Option<(rsf_sr12_rr_guides, u32)>, i32> {
        let mut state = lock(&self.state);
        state.slot_reused(slot);
        let latched = state
            .latched
            .as_ref()
            .filter(|it| it.frame == native_frame && frame.frame == native_frame);
        let Some(latched) = latched else {
            self.log.say(&format!(
                "Frame {native_frame} reached the upscaler without rsf_rr12_begin_frame."
            ));
            return Err(NOT_READY);
        };
        match latched.decision.kind {
            RSF_RR_KIND_JOINT => {}
            RSF_RR_KIND_SEPARATE => {
                // Its failure was said, and the next frame is the game's own denoiser's.
                return Ok(None);
            }
            _ => return Ok(None),
        }
        if !dlss {
            self.log.say(&format!(
                "Frame {native_frame} was decided for DLSS Ray Reconstruction and reached another \
                 upscaler: the decision's sr_backend was not followed."
            ));
            return Err(INVALID_ARGUMENT);
        }
        if !self.complete(frame, latched) {
            state.fail(RSF_RR_DLSS);
            return Err(INVALID_ARGUMENT);
        }
        let optional = |input: u32, texture: Handle| {
            if latched.decision.inputs & input != 0 {
                texture
            } else {
                std::ptr::null_mut()
            }
        };
        let guides = rsf_sr12_rr_guides {
            struct_size: size_of::<rsf_sr12_rr_guides>() as u32,
            diffuse_albedo: frame.diffuse_albedo,
            specular_albedo: frame.specular_albedo,
            normals: frame.normals,
            roughness: frame.roughness,
            // NGX reads the first channel, so only a texture of its own will do.
            specular_hit_distance: optional(
                RSF_RR_INPUT_SPECULAR_DISTANCE,
                frame.specular_distance,
            ),
            specular_motion: optional(RSF_RR_INPUT_SPECULAR_MOTION, frame.specular_motion),
        };
        Ok(Some((guides, state.settings.dlss_preset)))
    }

    /// Whether the joint provider took the frame it was given. One refusal ends it: the frame came
    /// with raw rays, and the next one has to come with the game's own denoiser.
    pub(crate) fn upscaled(&self, reconstructed: bool) {
        if !reconstructed {
            self.log.say(
                "DLSS Ray Reconstruction did not take the frame. The game's own denoiser runs from \
                 the next frame on.",
            );
            lock(&self.state).fail(RSF_RR_DLSS);
        }
    }

    pub(crate) fn settings(&self) -> Settings {
        lock(&self.state).settings
    }

    pub(crate) fn set_settings(&self, settings: Settings) {
        let mut state = lock(&self.state);
        state.failed = 0;
        state.settings = settings;
        drop(state);
        if let Some(store) = &self.store
            && !store.save(&settings)
        {
            self.log.say(
                "The ray reconstruction settings could not be saved; they hold until the end.",
            );
        }
    }

    /// What the overlay shows: the settings, the last frame's decision and AMD's defaults.
    pub(super) fn shown(&self) -> Shown {
        let state = lock(&self.state);
        Shown {
            settings: state.settings,
            provider: state
                .latched
                .as_ref()
                .map_or(RSF_RR_OFF, |it| it.decision.provider),
            text: state
                .latched
                .as_ref()
                .map(|it| it.text.clone())
                .unwrap_or_default(),
            fsr_defaults: state.fsr_defaults.filter(|_| state.separate.is_some()),
        }
    }

    pub(super) fn capability_text(&self, index: usize) -> &CString {
        &self.texts[index]
    }

    #[cfg(test)]
    pub(super) fn retired(&self) -> usize {
        lock(&self.state).retired.len()
    }
}

pub(super) struct Shown {
    pub(super) settings: Settings,
    pub(super) provider: u32,
    pub(super) text: CString,
    pub(super) fsr_defaults: Option<[f32; RSF_RR_FSR_VALUES as usize]>,
}

impl Latched {
    fn answer(&self) -> rsf_rr12_decision {
        let decision = &self.decision;
        rsf_rr12_decision {
            struct_size: size_of::<rsf_rr12_decision>() as u32,
            provider: decision.provider,
            kind: decision.kind,
            reason: decision.reason,
            raw_signals: decision.raw_signals,
            denoise: u32::from(decision.kind == RSF_RR_KIND_SEPARATE),
            sr_backend: decision.sr_backend,
            inputs: decision.inputs,
            missing: decision.missing,
            history_reset: u32::from(self.history_reset),
            text_utf8: self.text.as_ptr(),
        }
    }
}

/// The context behind the interface's opaque pointer.
pub(crate) unsafe fn shared<'a>(context: *const rsf_rr12) -> Option<&'a Shared> {
    unsafe { context.cast::<Owner>().as_ref() }.map(|owner| &*owner.0)
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rr12_create(setup: *const rsf_rr12_setup, out: *mut *mut rsf_rr12) -> i32 {
    let Some(out) = (unsafe { out.as_mut() }) else {
        return INVALID_ARGUMENT;
    };
    *out = std::ptr::null_mut();
    match unsafe { create(setup) } {
        Ok(owner) => {
            super::panel::show(&owner.0);
            *out = Box::into_raw(Box::new(owner)).cast();
            OK
        }
        Err(result) => result,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rr12_destroy(context: *mut rsf_rr12) {
    if !context.is_null() {
        drop(unsafe { Box::from_raw(context.cast::<Owner>()) });
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rr12_begin_frame(
    context: *mut rsf_rr12,
    request: *const rsf_rr12_request,
    decision: *mut rsf_rr12_decision,
) -> i32 {
    let (Some(context), Some(request)) = (unsafe { shared(context) }, unsafe { checked(request) })
    else {
        return INVALID_ARGUMENT;
    };
    if !unsafe { has_capacity(decision) } {
        return INVALID_ARGUMENT;
    }
    match context.begin(request) {
        Ok(answer) => {
            unsafe { decision.write(answer) };
            OK
        }
        Err(result) => result,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rr12_denoise(
    context: *mut rsf_rr12,
    list: Handle,
    frame: *const rsf_rr12_frame,
    slot: u32,
) -> i32 {
    match (unsafe { shared(context) }, unsafe { checked(frame) }) {
        (Some(context), Some(frame)) if !list.is_null() && slot < SLOTS => {
            context.denoise(list, frame, slot)
        }
        _ => INVALID_ARGUMENT,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rr12_get_options(
    context: *const rsf_rr12,
    options: *mut rsf_rr12_options,
) -> i32 {
    match unsafe { shared(context) } {
        Some(context) if unsafe { has_capacity(options) } => {
            unsafe { options.write(context.settings().write()) };
            OK
        }
        _ => INVALID_ARGUMENT,
    }
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rr12_set_options(
    context: *mut rsf_rr12,
    options: *const rsf_rr12_options,
) -> i32 {
    let settings = unsafe { checked(options) }.and_then(Settings::read);
    let (Some(context), Some(settings)) = (unsafe { shared(context) }, settings) else {
        return INVALID_ARGUMENT;
    };
    context.set_settings(settings);
    OK
}

#[unsafe(no_mangle)]
unsafe extern "C" fn rsf_rr12_get_provider(
    context: *const rsf_rr12,
    id: u32,
    out: *mut rsf_rr12_provider,
) -> i32 {
    let (Some(context), Some(which)) = (unsafe { shared(context) }, provider(id)) else {
        return INVALID_ARGUMENT;
    };
    if !unsafe { has_capacity(out) } {
        return INVALID_ARGUMENT;
    }
    let index = PROVIDERS.iter().position(|it| it.id == id).unwrap_or(0);
    let (required, optional) = which.contract();
    unsafe {
        out.write(rsf_rr12_provider {
            struct_size: size_of::<rsf_rr12_provider>() as u32,
            kind: which.kind,
            reason: context.capabilities[index].reason,
            required,
            optional,
            name_utf8: which.name.as_ptr(),
            text_utf8: context.texts[index].as_ptr(),
        });
    }
    OK
}

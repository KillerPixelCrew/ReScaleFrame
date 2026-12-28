// SPDX-License-Identifier: MIT
//! What a ray reconstruction context is under every graphics interface: the settings and where they
//! are kept, what each vendor's library said, and the decision that holds for one whole frame. It
//! holds nothing of a device, so the overlay may keep it longer than the engine keeps the context.
use super::{Ask, Capabilities, Decision, PROVIDERS, Settings, decide, provider};
use crate::input_dump::Log;
use crate::settings_store::{read_saved_number, wide, write_saved_text};
use crate::sr_session::checked;
use crate::sync::lock;
use crate::sys::*;
use rsf_game_sys::backend_result::{INVALID_ARGUMENT, OK, STALE_RESOURCES};
use std::ffi::{CStr, CString};
use std::sync::Mutex;

type FsrDefaults = [f32; RSF_RR_FSR_VALUES as usize];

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

unsafe fn copy_wide(text: *const u16) -> Option<Vec<u16>> {
    if text.is_null() {
        return None;
    }
    let length = (0..32_768).find(|&at| unsafe { *text.add(at) } == 0)?;
    (length != 0).then(|| unsafe { std::slice::from_raw_parts(text, length + 1) }.to_vec())
}

/// Where the settings are kept.
pub(super) struct Store {
    path: Vec<u16>,
    section: Vec<u16>,
}

impl Store {
    /// The file and section, if both are named, and the settings to begin with.
    pub(super) unsafe fn open(
        path: *const u16,
        section: *const u16,
        defaults: *const rsf_rr_options,
    ) -> Result<(Option<Self>, Settings), i32> {
        let defaults = if defaults.is_null() {
            Settings::default()
        } else {
            unsafe { checked(defaults) }
                .and_then(Settings::read)
                .ok_or(INVALID_ARGUMENT)?
        };
        let texts = [path, section].map(|text| unsafe { copy_wide(text) });
        let store = match texts {
            [Some(path), Some(section)] => Some(Self { path, section }),
            [None, None] if path.is_null() => None,
            _ => return Err(INVALID_ARGUMENT),
        };
        let settings = store
            .as_ref()
            .map_or(defaults, |store| store.load(defaults));
        Ok((store, settings))
    }

    #[cfg(test)]
    pub(super) fn at(path: &[u16], section: &str) -> Self {
        Self {
            path: path.to_vec(),
            section: wide(section),
        }
    }

    fn read(&self, key: &str) -> Option<i32> {
        let value = read_saved_number(&self.path, &self.section, &wide(key), NOT_SAVED);
        (value != NOT_SAVED).then_some(value)
    }

    pub(super) fn load(&self, defaults: Settings) -> Settings {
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

pub(super) fn c_text(text: &str) -> CString {
    CString::new(text.replace('\0', "")).unwrap_or_default()
}

pub(super) fn positive_or_one(value: f32) -> f32 {
    if value.is_finite() && value > 0.0 {
        value
    } else {
        1.0
    }
}

/// The extent has to be one the context was made for.
pub(super) fn within(request: &rsf_rr_request, max: [u32; 2]) -> Result<(), i32> {
    let render = [request.render_width, request.render_height];
    if render.contains(&0) {
        return Err(INVALID_ARGUMENT);
    }
    if render[0] > max[0] || render[1] > max[1] {
        return Err(STALE_RESOURCES);
    }
    Ok(())
}

struct Latched {
    frame: u64,
    render: [u32; 2],
    decision: Decision,
    history_reset: bool,
    text: CString,
}

impl Latched {
    fn answer(&self) -> rsf_rr_decision {
        let decision = &self.decision;
        rsf_rr_decision {
            struct_size: size_of::<rsf_rr_decision>() as u32,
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

/// What was decided for a frame, for the calls that carry it out.
#[derive(Clone, Copy)]
pub(super) struct Latch {
    pub(super) render: [u32; 2],
    pub(super) kind: u32,
    pub(super) inputs: u32,
}

struct Book {
    settings: Settings,
    /// A bit for each provider that failed while running.
    failed: u32,
    latched: Option<Latched>,
    last: u32,
    said: Option<(u32, u32, u32)>,
    /// AMD's defaults, while its provider runs.
    fsr_defaults: Option<FsrDefaults>,
}

pub(crate) struct Common {
    sdr: bool,
    log: Log,
    store: Option<Store>,
    pub(super) capabilities: Capabilities,
    texts: [CString; PROVIDERS.len()],
    book: Mutex<Book>,
}

/// What the overlay shows.
pub(super) struct Shown {
    pub(super) settings: Settings,
    pub(super) provider: u32,
    pub(super) text: CString,
    pub(super) fsr_defaults: Option<FsrDefaults>,
}

impl Common {
    /// Says in the log what each vendor's library answered.
    pub(super) fn new(
        sdr: bool,
        log: Log,
        store: Option<Store>,
        capabilities: Capabilities,
        settings: Settings,
    ) -> Self {
        for capability in &capabilities {
            log.say(&capability.text);
        }
        Self {
            sdr,
            log,
            store,
            texts: capabilities.each_ref().map(|it| c_text(&it.text)),
            capabilities,
            book: Mutex::new(Book {
                settings,
                failed: 0,
                latched: None,
                last: RSF_RR_OFF,
                said: None,
                fsr_defaults: None,
            }),
        }
    }

    pub(super) fn decide(&self, request: &rsf_rr_request) -> Decision {
        self.decide_by(request, &self.capabilities)
    }

    /// Decides by other capabilities than the device's, where a frame has a hindrance of its own.
    pub(super) fn decide_by(
        &self,
        request: &rsf_rr_request,
        capabilities: &Capabilities,
    ) -> Decision {
        let book = lock(&self.book);
        let ask = Ask {
            choice: book.settings.choice,
            sr_backend: request.sr_backend,
            offered: request.inputs,
            sdr: self.sdr,
        };
        decide(&ask, capabilities, book.failed)
    }

    /// The answer a frame already has.
    pub(super) fn decided(&self, frame: u64) -> Option<rsf_rr_decision> {
        let book = lock(&self.book);
        let latched = book.latched.as_ref().filter(|it| it.frame == frame);
        latched.map(Latched::answer)
    }

    /// Holds a decision for the whole frame, and says it where it differs from the last one.
    pub(super) fn latch(&self, request: &rsf_rr_request, decision: Decision) -> rsf_rr_decision {
        let mut book = lock(&self.book);
        let history_reset = decision.provider != book.last;
        book.last = decision.provider;
        let said = Some((decision.provider, decision.reason, decision.missing));
        if book.said != said {
            book.said = said;
            self.log
                .say(&format!("Ray reconstruction: {}", decision.text));
        }
        let text = c_text(&decision.text);
        let latched = book.latched.insert(Latched {
            frame: request.frame,
            render: [request.render_width, request.render_height],
            decision,
            history_reset,
            text,
        });
        latched.answer()
    }

    pub(super) fn latched(&self, frame: u64) -> Option<Latch> {
        let book = lock(&self.book);
        let latched = book.latched.as_ref().filter(|it| it.frame == frame)?;
        Some(Latch {
            render: latched.render,
            kind: latched.decision.kind,
            inputs: latched.decision.inputs,
        })
    }

    /// Leaves a provider alone until it is chosen again.
    pub(super) fn fail(&self, provider: u32) {
        lock(&self.book).failed |= 1 << provider;
    }

    pub(super) fn set_fsr_defaults(&self, defaults: Option<FsrDefaults>) {
        lock(&self.book).fsr_defaults = defaults;
    }

    pub(super) fn settings(&self) -> Settings {
        lock(&self.book).settings
    }

    pub(super) fn set_settings(&self, settings: Settings) {
        let mut book = lock(&self.book);
        book.failed = 0;
        book.settings = settings;
        drop(book);
        if let Some(store) = &self.store
            && !store.save(&settings)
        {
            self.log.say(
                "The ray reconstruction settings could not be saved; they hold until the end.",
            );
        }
    }

    pub(super) fn shown(&self) -> Shown {
        let book = lock(&self.book);
        let latched = book.latched.as_ref();
        Shown {
            settings: book.settings,
            provider: latched.map_or(RSF_RR_OFF, |it| it.decision.provider),
            text: latched.map(|it| it.text.clone()).unwrap_or_default(),
            fsr_defaults: book.fsr_defaults,
        }
    }

    pub(super) fn capability_text(&self, index: usize) -> &CStr {
        &self.texts[index]
    }

    /// One provider for the interface; none for a number there is not.
    pub(super) fn provider(&self, id: u32) -> Option<rsf_rr_provider> {
        let which = provider(id)?;
        let index = PROVIDERS.iter().position(|it| it.id == id)?;
        let (required, optional) = which.contract();
        Some(rsf_rr_provider {
            struct_size: size_of::<rsf_rr_provider>() as u32,
            kind: which.kind,
            reason: self.capabilities[index].reason,
            required,
            optional,
            name_utf8: which.name.as_ptr(),
            text_utf8: self.texts[index].as_ptr(),
        })
    }
}

// SPDX-License-Identifier: MIT
//! Ray reconstruction behind `rescaleframe/ray_reconstruction_d3d12.h` and
//! `rescaleframe/ray_reconstruction_vulkan.h`: which provider takes a frame, what it needs of the
//! engine and why one is not there, by one decision for both. `common` holds that decision, the
//! settings and what the overlay shows.
//!
//! On Direct3D 12 the context is in `owner`, FSR Ray Regeneration in `fsr` and its input and output
//! passes in `passes`; DLSS Ray Reconstruction is evaluated by the upscaling context (sr12.rs), whose
//! place it takes. On Vulkan the context is in `vulkan` and DLSS Ray Reconstruction in `ngx_vk`.
use crate::sys::*;

mod common;
mod fsr;
#[allow(clippy::useless_transmute)]
mod fsr_abi;
mod ngx_vk;
mod owner;
mod panel;
mod passes;
#[cfg(test)]
mod tests;
mod vulkan;
#[cfg(test)]
mod vulkan_tests;

pub(crate) use owner::{Shared, shared};
pub(crate) use panel::Panel;

/// A provider and what it asks for.
pub(crate) struct Provider {
    pub(crate) id: u32,
    pub(crate) kind: u32,
    pub(crate) name: &'static std::ffi::CStr,
    required: u32,
    optional: u32,
    /// What each radiance signal needs, once it is offered.
    signals: [(u32, u32); 2],
}

const SURFACE: u32 = RSF_RR_INPUT_NORMALS
    | RSF_RR_INPUT_ROUGHNESS
    | RSF_RR_INPUT_DEPTH
    | RSF_RR_INPUT_MOTION
    | RSF_RR_INPUT_CAMERA;
pub(crate) const RADIANCE: u32 = RSF_RR_INPUT_DIFFUSE | RSF_RR_INPUT_SPECULAR;

/// In the order automatic prefers them. Each runs on another maker's cards, so at most one of
/// these can be had on a device.
pub(crate) const PROVIDERS: [Provider; 2] = [
    Provider {
        id: RSF_RR_DLSS,
        kind: RSF_RR_KIND_JOINT,
        name: c"DLSS Ray Reconstruction",
        required: SURFACE
            | RSF_RR_INPUT_COLOR
            | RSF_RR_INPUT_DIFFUSE_ALBEDO
            | RSF_RR_INPUT_SPECULAR_ALBEDO,
        optional: RSF_RR_INPUT_SPECULAR_DISTANCE | RSF_RR_INPUT_SPECULAR_MOTION,
        signals: [(0, 0); 2],
    },
    Provider {
        id: RSF_RR_FSR,
        kind: RSF_RR_KIND_SEPARATE,
        name: c"FSR Ray Regeneration",
        required: SURFACE,
        optional: RSF_RR_INPUT_TRANSPARENCY | RSF_RR_INPUT_MOTION_DEPTH,
        signals: [
            (
                RSF_RR_INPUT_DIFFUSE,
                RSF_RR_INPUT_DIFFUSE_ALBEDO | RSF_RR_INPUT_DIFFUSE_DISTANCE,
            ),
            (
                RSF_RR_INPUT_SPECULAR,
                RSF_RR_INPUT_SPECULAR_ALBEDO | RSF_RR_INPUT_SPECULAR_DISTANCE,
            ),
        ],
    },
];

pub(crate) fn provider(id: u32) -> Option<&'static Provider> {
    PROVIDERS.iter().find(|provider| provider.id == id)
}

impl Provider {
    /// What it cannot do without, given what is offered.
    fn needs(&self, offered: u32) -> u32 {
        if self.kind != RSF_RR_KIND_SEPARATE {
            return self.required;
        }
        if offered & RADIANCE == 0 {
            return self.required | RADIANCE;
        }
        self.signals
            .iter()
            .filter(|(signal, _)| offered & signal != 0)
            .fold(self.required, |needs, (signal, with)| needs | signal | with)
    }

    /// The table for an engine that has not offered anything yet.
    fn contract(&self) -> (u32, u32) {
        let with = self
            .signals
            .iter()
            .fold(0, |all, (signal, with)| all | signal | with);
        (self.required, self.optional | with)
    }
}

/// The inputs' names, for the refusal of a provider that lacks some.
const INPUT_NAMES: [(u32, &str); 15] = [
    (RSF_RR_INPUT_COLOR, "noisy colour"),
    (RSF_RR_INPUT_DIFFUSE, "diffuse radiance"),
    (RSF_RR_INPUT_SPECULAR, "specular radiance"),
    (RSF_RR_INPUT_DIFFUSE_DISTANCE, "diffuse hit distance"),
    (RSF_RR_INPUT_SPECULAR_DISTANCE, "specular hit distance"),
    (RSF_RR_INPUT_NORMALS, "normals"),
    (RSF_RR_INPUT_ROUGHNESS, "roughness"),
    (RSF_RR_INPUT_DEPTH, "depth"),
    (RSF_RR_INPUT_MOTION, "motion"),
    (RSF_RR_INPUT_CAMERA, "camera"),
    (RSF_RR_INPUT_DIFFUSE_ALBEDO, "diffuse albedo"),
    (RSF_RR_INPUT_SPECULAR_ALBEDO, "specular albedo"),
    (RSF_RR_INPUT_SPECULAR_MOTION, "specular motion"),
    (RSF_RR_INPUT_TRANSPARENCY, "transparency mask"),
    (RSF_RR_INPUT_MOTION_DEPTH, "motion of depth"),
];

pub(crate) fn input_names(bits: u32) -> String {
    let names: Vec<_> = INPUT_NAMES
        .iter()
        .filter(|(bit, _)| bits & bit != 0)
        .map(|(_, name)| *name)
        .collect();
    names.join(", ")
}

/// What a vendor's library said of this device, once, in reasons and words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Capability {
    pub(crate) reason: u32,
    pub(crate) text: String,
}

impl Capability {
    pub(crate) fn there(text: impl Into<String>) -> Self {
        Self {
            reason: RSF_RR_REASON_NONE,
            text: text.into(),
        }
    }

    pub(crate) fn no(reason: u32, text: impl Into<String>) -> Self {
        Self {
            reason,
            text: text.into(),
        }
    }
}

/// By the providers' order.
pub(crate) type Capabilities = [Capability; PROVIDERS.len()];

pub(crate) struct Ask {
    pub(crate) choice: u32,
    pub(crate) sr_backend: u32,
    pub(crate) offered: u32,
    pub(crate) sdr: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Decision {
    pub(crate) provider: u32,
    pub(crate) kind: u32,
    pub(crate) reason: u32,
    pub(crate) raw_signals: u32,
    pub(crate) sr_backend: u32,
    pub(crate) inputs: u32,
    pub(crate) missing: u32,
    pub(crate) text: String,
}

impl Decision {
    fn none(ask: &Ask, reason: u32, missing: u32, text: String) -> Self {
        Self {
            provider: RSF_RR_OFF,
            kind: RSF_RR_KIND_NONE,
            reason,
            raw_signals: 0,
            sr_backend: ask.sr_backend,
            inputs: 0,
            missing,
            text,
        }
    }
}

/// What keeps `provider` from this frame. `automatic` keeps the chosen upscaler.
fn refusal(
    provider: &Provider,
    capability: &Capability,
    failed: bool,
    ask: &Ask,
    automatic: bool,
) -> Option<Decision> {
    let name = provider.name.to_string_lossy();
    let no = |reason, missing, text| Some(Decision::none(ask, reason, missing, text));
    if capability.reason != RSF_RR_REASON_NONE {
        return no(capability.reason, 0, capability.text.clone());
    }
    if failed {
        return no(
            RSF_RR_REASON_FAILED,
            0,
            format!("{name} failed while running and is left alone until it is chosen again."),
        );
    }
    let joint = provider.kind == RSF_RR_KIND_JOINT;
    if joint && ask.sdr {
        return no(
            RSF_RR_REASON_SDR,
            0,
            format!("{name} needs the scene before tone mapping."),
        );
    }
    let missing = provider.needs(ask.offered) & !ask.offered;
    if missing != 0 {
        return no(
            RSF_RR_REASON_INPUTS,
            missing,
            format!(
                "{name} needs what the game does not hand in: {}.",
                input_names(missing)
            ),
        );
    }
    if joint && automatic && ![RSF_SR_DLSS, RSF_SR_AUTO].contains(&ask.sr_backend) {
        return no(
            RSF_RR_REASON_UPSCALER,
            0,
            format!("{name} upscales too. Choose DLSS as the upscaler, or choose it here by name."),
        );
    }
    None
}

fn taken(provider: &Provider, ask: &Ask) -> Decision {
    let joint = provider.kind == RSF_RR_KIND_JOINT;
    let needs = provider.needs(ask.offered);
    Decision {
        provider: provider.id,
        kind: provider.kind,
        reason: RSF_RR_REASON_NONE,
        raw_signals: if joint {
            RADIANCE
        } else {
            ask.offered & RADIANCE
        },
        sr_backend: if joint { RSF_SR_DLSS } else { ask.sr_backend },
        inputs: needs | (provider.optional & ask.offered),
        missing: 0,
        text: format!("{} runs.", provider.name.to_string_lossy()),
    }
}

/// How near a provider came, for automatic's reason: what the player or the engine can change
/// counts before what the card cannot do.
fn nearness(reason: u32) -> u32 {
    match reason {
        RSF_RR_REASON_UPSCALER => 6,
        RSF_RR_REASON_FAILED => 5,
        RSF_RR_REASON_SDR => 4,
        RSF_RR_REASON_INPUTS => 3,
        RSF_RR_REASON_RUNTIME_MISSING => 2,
        RSF_RR_REASON_REFUSED => 1,
        _ => 0,
    }
}

pub(crate) const NO_PROVIDER: &str = "This card has no ray reconstruction of its maker's: DLSS Ray \
     Reconstruction needs an NVIDIA RTX card, FSR Ray Regeneration an AMD Radeon RX 9000 or later.";

/// Decides one frame. `failed` holds a bit for each provider that failed while running.
pub(crate) fn decide(ask: &Ask, capabilities: &Capabilities, failed: u32) -> Decision {
    let refused = |index: usize, automatic: bool| {
        let provider = &PROVIDERS[index];
        let failed = failed & (1 << provider.id) != 0;
        refusal(provider, &capabilities[index], failed, ask, automatic)
    };
    let mut decision = match ask.choice {
        RSF_RR_OFF => Decision::none(
            ask,
            RSF_RR_REASON_OFF,
            0,
            "Ray reconstruction is off.".to_owned(),
        ),
        RSF_RR_AUTO => {
            let mut nearest: Option<Decision> = None;
            for (index, provider) in PROVIDERS.iter().enumerate() {
                let Some(no) = refused(index, true) else {
                    return taken(provider, ask);
                };
                if nearest
                    .as_ref()
                    .is_none_or(|other| nearness(no.reason) > nearness(other.reason))
                {
                    nearest = Some(no);
                }
            }
            nearest
                .filter(|no| nearness(no.reason) != 0)
                .unwrap_or_else(|| {
                    let mut text = NO_PROVIDER.to_owned();
                    for other in capabilities
                        .iter()
                        .filter(|it| it.reason == RSF_RR_REASON_API)
                    {
                        text.push(' ');
                        text.push_str(&other.text);
                    }
                    Decision::none(ask, RSF_RR_REASON_NO_PROVIDER, 0, text)
                })
        }
        named => {
            let index = PROVIDERS.iter().position(|provider| provider.id == named);
            // Options with another number are not accepted, so the choice names one.
            let index = index.unwrap_or(0);
            match refused(index, false) {
                None => return taken(&PROVIDERS[index], ask),
                Some(no) => no,
            }
        }
    };
    decision.text.push_str(" The game's own denoiser runs.");
    decision
}

/// The settings of all providers, as `rsf_rr_options` has them.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Settings {
    pub(crate) choice: u32,
    pub(crate) dlss_preset: u32,
    /// `None`: AMD's default.
    pub(crate) fsr: [Option<f32>; RSF_RR_FSR_VALUES as usize],
    pub(crate) fsr_jitter_as_in_sample: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            choice: RSF_RR_AUTO,
            dlss_preset: 0,
            fsr: [None; RSF_RR_FSR_VALUES as usize],
            fsr_jitter_as_in_sample: false,
        }
    }
}

/// A value of FSR Ray Regeneration: its name, the range AMD's sample gives it, the overlay's step
/// and the number a stored whole one is divided by.
pub(crate) struct FsrValue {
    pub(crate) label: &'static std::ffi::CStr,
    pub(crate) range: [f32; 2],
    pub(crate) step: i32,
    pub(crate) divisor: u32,
}

pub(crate) const FSR_VALUES: [FsrValue; RSF_RR_FSR_VALUES as usize] = [
    FsrValue {
        label: c"FSR: weight of normals",
        range: [0.0, 1.0],
        step: 5,
        divisor: 100,
    },
    FsrValue {
        label: c"FSR: stability over response",
        range: [0.0, 1.0],
        step: 5,
        divisor: 100,
    },
    FsrValue {
        label: c"FSR: largest radiance",
        range: [0.0, 65504.0],
        step: 500,
        divisor: 1,
    },
    FsrValue {
        label: c"FSR: radiance clip (deviations)",
        range: [0.0, 65504.0],
        step: 10,
        divisor: 10,
    },
    FsrValue {
        label: c"FSR: kernel relaxation",
        range: [0.0, 1.0],
        step: 5,
        divisor: 100,
    },
    FsrValue {
        label: c"FSR: disocclusion threshold",
        range: [0.01, 0.05],
        step: 1,
        divisor: 1000,
    },
];

pub(crate) fn preset_valid(preset: u32) -> bool {
    preset == 0 || (4..=6).contains(&preset)
}

impl Settings {
    pub(crate) fn read(options: &rsf_rr_options) -> Option<Self> {
        if options.choice >= RSF_RR_CHOICES || !preset_valid(options.dlss_preset) {
            return None;
        }
        let mut settings = Self {
            choice: options.choice,
            dlss_preset: options.dlss_preset,
            fsr: [None; RSF_RR_FSR_VALUES as usize],
            fsr_jitter_as_in_sample: options.fsr_jitter_as_in_sample != 0,
        };
        for ((to, &from), value) in settings.fsr.iter_mut().zip(&options.fsr).zip(&FSR_VALUES) {
            if from.is_finite() && from >= 0.0 {
                if !(value.range[0]..=value.range[1]).contains(&from) {
                    return None;
                }
                *to = Some(from);
            }
        }
        Some(settings)
    }

    pub(crate) fn write(&self) -> rsf_rr_options {
        rsf_rr_options {
            struct_size: size_of::<rsf_rr_options>() as u32,
            choice: self.choice,
            dlss_preset: self.dlss_preset,
            fsr: self.fsr.map(|value| value.unwrap_or(-1.0)),
            fsr_jitter_as_in_sample: u32::from(self.fsr_jitter_as_in_sample),
        }
    }
}

// SPDX-License-Identifier: MIT
//! Ray reconstruction in the shared overlay. Every host's panel gets it here, by way of
//! `overlay_saved::Frame`, once an engine has made a context: without traced rays there is nothing
//! to reconstruct, and nothing is shown.
use super::common::{Common, Shown};
use super::{FSR_VALUES, PROVIDERS, Settings, preset_valid};
use crate::sync::lock;
use crate::sys::*;
use std::sync::{Arc, Mutex, Weak};

static CONTEXTS: Mutex<Vec<Weak<Common>>> = Mutex::new(Vec::new());

/// The row behind AMD's values: the jitter's unit, and back to AMD's defaults.
const JITTER_ROW: usize = FSR_VALUES.len();
const DEFAULTS_ROW: usize = JITTER_ROW + 1;

pub(super) fn show(context: &Arc<Common>) {
    let mut contexts = lock(&CONTEXTS);
    contexts.retain(|context| context.strong_count() != 0);
    contexts.push(Arc::downgrade(context));
}

/// One frame of the panel. Holds what the panel's record points to.
pub(crate) struct Panel {
    contexts: Vec<Arc<Common>>,
    shown: Option<Shown>,
    rows: Vec<rsf_overlay_host_option>,
}

fn whole(value: f32, divisor: u32) -> i32 {
    (value * divisor as f32).round() as i32
}

fn rows(settings: &Settings, defaults: &[f32]) -> Vec<rsf_overlay_host_option> {
    let mut rows: Vec<_> = FSR_VALUES
        .iter()
        .zip(settings.fsr.iter().zip(defaults))
        .map(|(value, (set, default))| rsf_overlay_host_option {
            label: value.label.as_ptr(),
            kind: RSF_OVERLAY_HOST_OPTION_NUMBER,
            value: whole(set.unwrap_or(*default), value.divisor),
            minimum: whole(value.range[0], value.divisor),
            maximum: whole(value.range[1], value.divisor),
            step: value.step,
            divisor: value.divisor,
            ..Default::default()
        })
        .collect();
    let toggle = |label: &'static std::ffi::CStr, on: bool| rsf_overlay_host_option {
        label: label.as_ptr(),
        kind: RSF_OVERLAY_HOST_OPTION_TOGGLE,
        value: i32::from(on),
        maximum: 1,
        step: 1,
        divisor: 1,
        ..Default::default()
    };
    rows.push(toggle(
        c"FSR: jitter as AMD's sample gives it",
        settings.fsr_jitter_as_in_sample,
    ));
    rows.push(toggle(
        c"FSR: AMD's defaults",
        settings.fsr.iter().all(Option::is_none) && !settings.fsr_jitter_as_in_sample,
    ));
    rows
}

/// The settings after the user set `row` to `value`; none for a row there is not.
fn edited(mut settings: Settings, row: usize, value: i32) -> Option<Settings> {
    match row {
        JITTER_ROW => settings.fsr_jitter_as_in_sample = value != 0,
        DEFAULTS_ROW => {
            // Switched off, it changes nothing: the values say what differs.
            if value != 0 {
                settings.fsr = Default::default();
                settings.fsr_jitter_as_in_sample = false;
            }
        }
        _ => {
            let known = FSR_VALUES.get(row)?;
            let value = value as f32 / known.divisor as f32;
            *settings.fsr.get_mut(row)? = Some(value.clamp(known.range[0], known.range[1]));
        }
    }
    Some(settings)
}

impl Panel {
    pub(crate) fn new() -> Self {
        let contexts: Vec<_> = lock(&CONTEXTS).iter().filter_map(Weak::upgrade).collect();
        Self::of(contexts)
    }

    pub(super) fn of(contexts: Vec<Arc<Common>>) -> Self {
        // The newest one speaks; settings go to all.
        let shown = contexts.last().map(|context| context.shown());
        let rows = shown
            .as_ref()
            .and_then(|shown| Some(rows(&shown.settings, &shown.fsr_defaults?)))
            .unwrap_or_default();
        Self {
            contexts,
            shown,
            rows,
        }
    }

    pub(crate) fn attach(&self, stats: &mut rsf_overlay_stats) {
        let (Some(context), Some(shown)) = (self.contexts.last(), &self.shown) else {
            return;
        };
        stats.rr_choices = (1 << RSF_RR_OFF) | (1 << RSF_RR_AUTO);
        stats.rr_offered = stats.rr_choices;
        for (index, provider) in PROVIDERS.iter().enumerate() {
            stats.rr_choices |= 1 << provider.id;
            if context.capabilities[index].reason == RSF_RR_REASON_NONE {
                stats.rr_offered |= 1 << provider.id;
            }
            stats.rr_reasons[provider.id as usize] = context.capability_text(index).as_ptr();
        }
        stats.rr_requested = shown.settings.choice;
        stats.rr_effective = shown.provider;
        stats.rr_status = shown.text.as_ptr();
        stats.rr_dlss_preset = shown.settings.dlss_preset;
        stats.rr_option_count = self.rows.len() as u32;
        stats.rr_options = self.rows.as_ptr();
    }

    pub(crate) fn apply(&self, intent: &rsf_overlay_intent) {
        let Some(shown) = &self.shown else {
            return;
        };
        let mut settings = shown.settings;
        if intent.rr_changed != 0 && intent.rr_choice < RSF_RR_CHOICES {
            settings.choice = intent.rr_choice;
        }
        if intent.rr_dlss_preset_changed != 0 && preset_valid(intent.rr_dlss_preset) {
            settings.dlss_preset = intent.rr_dlss_preset;
        }
        if intent.rr_option_changed != 0
            && let Some(edited) = edited(
                settings,
                intent.rr_option_index as usize,
                intent.rr_option_value,
            )
        {
            settings = edited;
        }
        // Choosing the same provider again tries one that failed.
        if settings != shown.settings || intent.rr_changed != 0 {
            for context in &self.contexts {
                context.set_settings(settings);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_edits_its_own_value_and_the_last_one_gives_amds_defaults_back() {
        let start = Settings::default();
        let bias = edited(start, 1, 35).unwrap();
        assert_eq!(bias.fsr[1], Some(0.35));
        assert_eq!(bias.fsr.iter().flatten().count(), 1);
        assert_eq!(edited(bias, 5, 900).unwrap().fsr[5], Some(0.05));
        assert!(edited(bias, JITTER_ROW, 1).unwrap().fsr_jitter_as_in_sample);
        assert_eq!(edited(bias, DEFAULTS_ROW, 1), Some(start));
        assert_eq!(edited(bias, DEFAULTS_ROW, 0), Some(bias));
        assert_eq!(edited(bias, DEFAULTS_ROW + 1, 1), None);
    }

    #[test]
    fn the_rows_show_amds_value_where_none_is_set() {
        let defaults = [0.5, 0.25, 65504.0, 8.0, 1.0, 0.02];
        let settings = edited(Settings::default(), 0, 70).unwrap();
        let rows = rows(&settings, &defaults);
        let values: Vec<_> = rows.iter().map(|row| row.value).collect();
        assert_eq!(values, [70, 25, 65504, 80, 100, 20, 0, 0]);
        assert_eq!(rows.len(), DEFAULTS_ROW + 1);
    }
}

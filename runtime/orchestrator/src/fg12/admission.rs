// SPDX-License-Identifier: MIT
//! The fact a D3D12 FG Present lacks when it is not prepared, named for the log. Every source
//! frame needs all of them in this order: the integration's window pass, the SR inputs captured
//! for that frame, their submission, a free input slot and an accepted CPU frame.

#[derive(Clone, Copy)]
pub(super) struct Facts {
    /// A window pass named the source frame this buffer shows.
    pub(super) window: bool,
    /// Depth and motion were captured for that source frame and view.
    pub(super) inputs: bool,
    /// The command list that captured them was executed.
    pub(super) submitted: bool,
    /// No provider still uses the input slot.
    pub(super) idle: bool,
    /// The physical list and buffer of this Present.
    pub(super) present: bool,
    /// Why the CPU frame is not accepted, if it is not.
    pub(super) cpu: Option<&'static str>,
}

/// The first missing fact, or None when the frame is prepared.
pub(super) fn missing(facts: &Facts) -> Option<&'static str> {
    if !facts.window {
        Some("window")
    } else if !facts.inputs {
        Some("inputs")
    } else if !facts.submitted {
        Some("submission")
    } else if !facts.idle {
        Some("slot-busy")
    } else if !facts.present {
        Some("present-buffer")
    } else {
        facts.cpu
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READY: Facts = Facts {
        window: true,
        inputs: true,
        submitted: true,
        idle: true,
        present: true,
        cpu: None,
    };

    #[test]
    fn a_prepared_frame_lacks_nothing() {
        assert_eq!(missing(&READY), None);
    }

    #[test]
    fn the_first_missing_fact_is_named() {
        // No window pass reached the core: nothing about the frame is known yet.
        let no_window = Facts {
            window: false,
            inputs: false,
            cpu: Some("cpu-begin"),
            ..READY
        };
        assert_eq!(missing(&no_window), Some("window"));
        assert_eq!(
            missing(&Facts {
                inputs: false,
                ..READY
            }),
            Some("inputs")
        );
        assert_eq!(
            missing(&Facts {
                submitted: false,
                ..READY
            }),
            Some("submission")
        );
        assert_eq!(
            missing(&Facts {
                idle: false,
                ..READY
            }),
            Some("slot-busy")
        );
        assert_eq!(
            missing(&Facts {
                present: false,
                ..READY
            }),
            Some("present-buffer")
        );
        assert_eq!(
            missing(&Facts {
                cpu: Some("cpu-unpaced"),
                ..READY
            }),
            Some("cpu-unpaced")
        );
    }
}

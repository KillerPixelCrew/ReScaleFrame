// SPDX-License-Identifier: MIT
//! FSR1's render planning, one table for every graphics API that serves the Runtime's EASU pass
//! (the D3D11 SR pipeline and the D3D12 SR path).

/// FSR1's published render scale per quality: native, quality, balanced, performance, ultra
/// performance, ultra quality.
pub(crate) const RATIOS: [f32; 6] = [1.0, 1.5, 1.7, 2.0, 3.0, 1.3];

/// The render extent FSR1 plans for `output` at `quality`; an unknown quality plans native.
pub(crate) fn plan(output: [u32; 2], quality: u32) -> [u32; 2] {
    let ratio = RATIOS.get(quality as usize).copied().unwrap_or(1.0);
    output.map(|extent| ((extent as f32 / ratio) as u32).max(1))
}

/// The once-per-context report that an FSR1 frame arrived jittered. FSR1 has no history and
/// samples without a jitter offset, so a jittered input shows as a shaking image: the
/// integration still jitters although its plan says not to (`rsf_game_render_config::jitters`).
pub(crate) fn jittered_input(
    spatial: bool,
    jitter: [f32; 2],
    reported: &mut bool,
) -> Option<String> {
    if !spatial || jitter == [0.0; 2] || *reported {
        return None;
    }
    *reported = true;
    Some(format!(
        "FSR1 input is jittered ({:.3},{:.3} px): the integration still jitters its camera while \
         FSR1 is selected; the image will shake until it stops",
        jitter[0], jitter[1]
    ))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_jittered_fsr1_input_is_reported_once() {
        let mut reported = false;
        assert!(super::jittered_input(true, [0.0; 2], &mut reported).is_none());
        assert!(super::jittered_input(false, [0.25, 0.0], &mut reported).is_none());
        assert!(!reported);
        let line = super::jittered_input(true, [0.25, -0.5], &mut reported).unwrap();
        assert!(
            line.starts_with("FSR1 input is jittered (0.250,-0.500 px)"),
            "{line}"
        );
        assert!(super::jittered_input(true, [0.25, -0.5], &mut reported).is_none());
    }

    #[test]
    fn fsr1_plans_its_published_ratios() {
        assert_eq!(super::plan([3840, 2160], 0), [3840, 2160]);
        assert_eq!(super::plan([3840, 2160], 1), [2560, 1440]);
        assert_eq!(super::plan([1280, 720], 2), [752, 423]);
        assert_eq!(super::plan([3840, 2160], 3), [1920, 1080]);
        assert_eq!(super::plan([3840, 2160], 4), [1280, 720]);
        assert_eq!(super::plan([1, 1], 4), [1, 1]);
        assert_eq!(super::plan([1300, 1300], 5), [1000, 1000]);
    }
}

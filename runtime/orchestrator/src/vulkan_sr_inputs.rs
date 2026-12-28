// SPDX-License-Identifier: MIT
//! What a host fixes for a whole Vulkan upscaling context (`rsf_srvk_engine_inputs` in
//! native_sr_vulkan.h): the input extent it draws by itself, held against the range the maker allows,
//! and whether the maker works by the host's exposure.
use crate::input_dump::Log;
use crate::sr_session::has_capacity;
use crate::sys::{
    RSF_SRVK_ENGINE_INPUTS_ABI_VERSION, rsf_srvk_engine_inputs as Wire, rsf_srvk_frame,
};
use crate::vulkan_sr::{R32_FLOAT, SHADER_READ, valid_image};
use rsf_game_sys::backend_result::{ABI_MISMATCH, INVALID_ARGUMENT, NOT_SUPPORTED};

/// `RSF_QUALITY_ULTRA_PERFORMANCE`, the smallest input a maker plans.
pub(crate) const ULTRA_PERFORMANCE: u32 = 4;

/// What a maker takes for one output size and quality, both ends included.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Range {
    pub(crate) planned: [u32; 2],
    pub(crate) minimum: [u32; 2],
    pub(crate) maximum: [u32; 2],
}

impl Range {
    /// A library that names no range, or one its own plan is not in, takes its plan alone. NVIDIA's
    /// older ones do not name it.
    pub(crate) fn of(planned: [u32; 2], minimum: [u32; 2], maximum: [u32; 2]) -> Self {
        let range = Self {
            planned,
            minimum,
            maximum,
        };
        if minimum.contains(&0) || !range.takes(planned) {
            return Self {
                planned,
                minimum: planned,
                maximum: planned,
            };
        }
        range
    }

    pub(crate) fn takes(&self, size: [u32; 2]) -> bool {
        (0..2).all(|axis| (self.minimum[axis]..=self.maximum[axis]).contains(&size[axis]))
    }

    /// The refusal of a size, with both numbers.
    pub(crate) fn refusal(&self, who: &str, size: [u32; 2]) -> String {
        let [width, height] = size;
        let ([low, low_height], [high, high_height]) = (self.minimum, self.maximum);
        format!(
            "{who} takes {low}x{low_height} to {high}x{high_height} for this output and quality, \
             not the engine's {width}x{height}"
        )
    }
}

/// What a host asked for, and the range once a provider named it.
#[derive(Default)]
pub(crate) struct EngineInputs {
    wanted: Option<[u32; 2]>,
    /// The host reads the range, so a provider that has to ask for it does.
    pub(crate) asked: bool,
    log: Log,
    range: Option<Range>,
    /// Every frame has the host's exposure, and the provider works by it.
    pub(crate) external_exposure: bool,
}

impl EngineInputs {
    pub(crate) unsafe fn read(wire: *const Wire) -> Result<Self, i32> {
        if !unsafe { has_capacity(wire) } {
            return Err(INVALID_ARGUMENT);
        }
        let wire = unsafe { &*wire };
        if wire.abi_version != RSF_SRVK_ENGINE_INPUTS_ABI_VERSION {
            return Err(ABI_MISMATCH);
        }
        let wanted = match [wire.width, wire.height] {
            [0, 0] => None,
            size if size.contains(&0) => return Err(INVALID_ARGUMENT),
            size => Some(size),
        };
        Ok(Self {
            wanted,
            asked: true,
            log: Log::new(wire.log, wire.log_user),
            range: None,
            external_exposure: wire.external_exposure != 0,
        })
    }

    /// Tells the host that a provider has no use for its exposure.
    pub(crate) fn exposure_unused(&self, who: &str) {
        if self.external_exposure {
            self.log.say(&format!(
                "{who} reads no exposure: the engine's is left out, and its pre-exposure counts."
            ));
        }
    }

    /// The host's size, zero for the plan.
    pub(crate) fn wanted(&self) -> [u32; 2] {
        self.wanted.unwrap_or_default()
    }

    /// The size to work with: the host's if the range has it, else the plan.
    pub(crate) fn settle(&mut self, who: &str, range: Range) -> Result<[u32; 2], i32> {
        self.range = Some(range);
        let Some(size) = self.wanted else {
            return Ok(range.planned);
        };
        if range.takes(size) {
            return Ok(size);
        }
        self.log.say(&format!(
            "Input extent refused: {}.",
            range.refusal(who, size)
        ));
        Err(NOT_SUPPORTED)
    }

    /// Writes the range, zero where no provider named one, and the size that was taken.
    pub(crate) unsafe fn write(&self, wire: *mut Wire, taken: Option<[u32; 2]>) {
        let wire = unsafe { &mut *wire };
        let range = self.range.unwrap_or(Range {
            planned: [0; 2],
            minimum: [0; 2],
            maximum: [0; 2],
        });
        [wire.planned_width, wire.planned_height] = range.planned;
        [wire.min_width, wire.min_height] = range.minimum;
        [wire.max_width, wire.max_height] = range.maximum;
        if let Some(size) = taken {
            [wire.width, wire.height] = size;
        }
    }
}

/// Whether a frame has the exposure its context was made for. What is wrong is said to its log.
pub(crate) fn exposure_there(frame: &rsf_srvk_frame, device: *mut std::ffi::c_void) -> bool {
    let exposure = &frame.exposure;
    let there = valid_image(exposure, device, [1; 2], SHADER_READ, &[R32_FLOAT])
        && exposure.copy_source != 0;
    if !there {
        Log::new(frame.log, frame.log_user).say(
            "The frame has no exposure its context was made for: a readable 1x1 R32_SFLOAT with \
             copy_source.",
        );
    }
    there
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use std::ffi::{CStr, c_char, c_void};

    /// Keeps what a log was told, in a `String` behind its user pointer.
    pub(crate) unsafe extern "C" fn note(user: *mut c_void, message: *const c_char) {
        let said = unsafe { &mut *user.cast::<String>() };
        said.push_str(&unsafe { CStr::from_ptr(message) }.to_string_lossy());
        said.push('\n');
    }

    pub(crate) fn wire(width: u32, height: u32, said: &mut String) -> Wire {
        Wire {
            struct_size: size_of::<Wire>() as u32,
            abi_version: RSF_SRVK_ENGINE_INPUTS_ABI_VERSION,
            width,
            height,
            log: Some(note),
            log_user: std::ptr::from_mut(said).cast(),
            ..Default::default()
        }
    }

    const PERFORMANCE: Range = Range {
        planned: [1920, 1080],
        minimum: [1920, 1080],
        maximum: [3840, 2160],
    };

    #[test]
    fn a_height_in_tiles_is_taken_and_no_wish_is_the_plan() {
        let mut said = String::new();
        for (asked, taken) in [([1920, 1088], [1920, 1088]), ([0, 0], [1920, 1080])] {
            let mut wire = wire(asked[0], asked[1], &mut said);
            let mut extent = unsafe { EngineInputs::read(&wire) }.unwrap();
            let size = extent.settle("DLSS", PERFORMANCE).unwrap();
            assert_eq!(size, taken);
            unsafe { extent.write(&mut wire, Some(size)) };
            assert_eq!([wire.width, wire.height], taken);
            assert_eq!([wire.planned_width, wire.planned_height], [1920, 1080]);
            assert_eq!([wire.max_width, wire.max_height], [3840, 2160]);
        }
        assert_eq!(said, "");
    }

    #[test]
    fn a_size_outside_is_refused_with_both_numbers_and_the_range_comes_back() {
        for size in [[1904, 1080], [1920, 1072], [3856, 2160]] {
            let mut said = String::new();
            let mut wire = wire(size[0], size[1], &mut said);
            let mut extent = unsafe { EngineInputs::read(&wire) }.unwrap();
            assert_eq!(extent.settle("DLSS", PERFORMANCE), Err(NOT_SUPPORTED));
            unsafe { extent.write(&mut wire, None) };
            assert_eq!([wire.width, wire.height], size);
            assert_eq!([wire.min_width, wire.min_height], [1920, 1080]);
            assert!(said.contains("1920x1080 to 3840x2160"), "{said}");
            assert!(said.contains(&format!("{}x{}", size[0], size[1])), "{said}");
        }
    }

    #[test]
    fn a_library_without_a_range_takes_its_plan_alone() {
        let plan = [1920, 1080];
        for (low, high) in [
            ([0, 0], [0, 0]),
            ([0, 0], [3840, 2160]),
            ([2000, 1], [9, 9]),
        ] {
            let range = Range::of(plan, low, high);
            assert_eq!((range.minimum, range.maximum), (plan, plan));
            assert!(range.takes(plan) && !range.takes([1920, 1088]));
        }
    }

    #[test]
    fn half_a_size_a_short_record_and_another_version_are_refused() {
        let mut said = String::new();
        let whole = wire(1920, 1088, &mut said);
        let read = |wire: Wire| unsafe { EngineInputs::read(&wire) }.err();
        assert_eq!(read(whole), None);
        assert_eq!(read(Wire { height: 0, ..whole }), Some(INVALID_ARGUMENT));
        let struct_size = whole.struct_size - 1;
        assert_eq!(
            read(Wire {
                struct_size,
                ..whole
            }),
            Some(INVALID_ARGUMENT)
        );
        assert_eq!(
            read(Wire {
                abi_version: 9,
                ..whole
            }),
            Some(ABI_MISMATCH)
        );
    }
}

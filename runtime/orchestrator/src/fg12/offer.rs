// SPDX-License-Identifier: MIT
//! Which maker's frame generation this PC can run, and why not. Pure: files, adapter and what the
//! presentation bridge reported come in as facts, so a host needs no file name, no card rule and
//! no provider number of its own.
use crate::sys::{
    RSF_FG_BACKEND_DLSS as DLSS, RSF_FG_BACKEND_FSR3 as FSR3, RSF_FG_BACKEND_FSR4 as FSR4,
    RSF_FG_BACKEND_XESS as XESS, RSF_FG12_MAKER_AMD as AMD, RSF_FG12_MAKER_INTEL as INTEL,
    RSF_FG12_MAKER_NVIDIA as NVIDIA, RSF_FG12_OFFER_ADAPTER as ADAPTER,
    RSF_FG12_OFFER_FILES as FILES, RSF_FG12_OFFER_READY as READY,
    RSF_FG12_OFFER_REFUSED as REFUSED,
};

const NVIDIA_VENDOR: u32 = 0x10de;

/// The files a maker's provider loads, from the directories its setup names.
pub(super) fn files(maker: u32) -> &'static [&'static str] {
    match maker {
        NVIDIA => &[
            "sl.interposer.dll",
            "sl.common.dll",
            "sl.dlss_g.dll",
            "sl.reflex.dll",
            "sl.pcl.dll",
            "nvngx_dlssg.dll",
        ],
        AMD => &[
            "amd_fidelityfx_loader_dx12.dll",
            "amd_fidelityfx_framegeneration_dx12.dll",
        ],
        INTEL => &["libxess_fg.dll", "libxell.dll"],
        _ => &[],
    }
}

/// The provider that serves `maker` among the bridge's `choices` (bit n for provider n); before
/// there is a bridge every implemented one counts.
pub(super) fn backend(maker: u32, choices: Option<u32>) -> Option<u32> {
    let served = |id: u32| choices.is_none_or(|choices| choices & (1 << id) != 0);
    match maker {
        NVIDIA => Some(DLSS),
        // FSR 4 is offered only where this adapter runs it.
        AMD if choices.is_some() && served(FSR4) => Some(FSR4),
        AMD => Some(FSR3),
        INTEL => Some(XESS),
        _ => None,
    }
    .filter(|&id| served(id))
}

pub(super) fn maker(backend: u32) -> u32 {
    match backend {
        DLSS => NVIDIA,
        FSR3 | FSR4 => AMD,
        XESS => INTEL,
        _ => 0,
    }
}

#[derive(Clone, Copy)]
pub(super) struct Facts {
    /// Every file of [`files`] is there.
    pub(super) files: bool,
    /// The adapter's PCI vendor, zero when it is not known.
    pub(super) vendor: u32,
    /// The bridge's providers, once a swapchain exists.
    pub(super) choices: Option<u32>,
    /// The bridge holds the vendor host that NVIDIA's provider needs.
    pub(super) host: bool,
}

/// What stands against `maker`, the first reason a player can do something about.
pub(super) fn state(maker: u32, facts: Facts) -> u32 {
    if maker == NVIDIA && facts.vendor != 0 && facts.vendor != NVIDIA_VENDOR {
        ADAPTER
    } else if !facts.files {
        FILES
    } else if facts.choices.is_some()
        && (backend(maker, facts.choices).is_none() || maker == NVIDIA && !facts.host)
    {
        REFUSED
    } else {
        READY
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: u32 = 1 | 1 << DLSS | 1 << FSR3 | 1 << FSR4 | 1 << XESS;
    const FRESH: Facts = Facts {
        files: true,
        vendor: NVIDIA_VENDOR,
        choices: None,
        host: false,
    };

    #[test]
    fn the_adapter_comes_before_the_files_and_both_before_the_bridge() {
        let amd = Facts {
            vendor: 0x1002,
            files: false,
            ..FRESH
        };
        assert_eq!(state(NVIDIA, amd), ADAPTER);
        assert_eq!(state(AMD, amd), FILES);
        let unknown = Facts { vendor: 0, ..FRESH };
        assert_eq!(state(NVIDIA, unknown), READY);
        for maker in [NVIDIA, AMD, INTEL] {
            assert_eq!(state(maker, FRESH), READY);
        }
    }

    #[test]
    fn a_bridge_without_the_vendor_host_refuses_nvidia_alone() {
        let made = Facts {
            choices: Some(ALL),
            ..FRESH
        };
        assert_eq!(state(NVIDIA, made), REFUSED);
        assert_eq!(state(AMD, made), READY);
        assert_eq!(state(NVIDIA, Facts { host: true, ..made }), READY);
        let less = Facts {
            choices: Some(ALL & !(1 << XESS)),
            ..made
        };
        assert_eq!(state(INTEL, less), REFUSED);
    }

    #[test]
    fn amds_newest_is_taken_only_where_the_adapter_runs_it() {
        assert_eq!(backend(AMD, None), Some(FSR3));
        assert_eq!(backend(AMD, Some(ALL)), Some(FSR4));
        assert_eq!(backend(AMD, Some(ALL & !(1 << FSR4))), Some(FSR3));
        assert_eq!(backend(99, None), None);
        for id in [DLSS, FSR3, FSR4, XESS] {
            assert_ne!(maker(id), 0);
        }
        assert_eq!(maker(0), 0);
        assert!([NVIDIA, AMD, INTEL].iter().all(|m| !files(*m).is_empty()));
    }
}

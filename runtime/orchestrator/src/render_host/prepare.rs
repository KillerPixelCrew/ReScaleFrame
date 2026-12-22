// SPDX-License-Identifier: MIT
//! An sr12 context prepared off the engine's recording thread, for both D3D12 hosts.
//!
//! An FSR or XeSS session builds its vendor pipelines at its first dispatch (FSR4: 33 s on a cold
//! driver cache). Created on the recording thread, that build lands in the first evaluate on the
//! engine's command list and stalls the game. A preparation creates the context on a worker and
//! warms it with one throwaway dispatch on a queue of its own (sr12 warm-up), then the host
//! adopts it at a pass of its choosing (sr_prepare.rs). The D3D12 device is free-threaded; the
//! worker touches nothing of the engine's but its device.
//!
//! The worker never calls the host's sink: both hosts' log callbacks queue their lines while a
//! preparation runs (sr_prepare::defer), and `settle` passes them on.
use super::{Handle, SrSetup};
use crate::copy_c_string;
use crate::sr_prepare::{Preparation, Spawn, defer};
use crate::sys::RSF_SR_DLSS;
use rsf_game_sys::sampling::backend_jitters;
use rsf_game_sys::{rsf_camera_frame, rsf_game_render_pass};
use std::ffi::CString;
use std::ptr::null_mut;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Instant;
use windows::core::{IUnknown, Interface};

/// A context being prepared: the hosts' own result for it, never returned to an engine.
pub(super) const PENDING: i32 = 1;

/// The calls a preparation makes: the host's own leaves, so that each host's tests keep theirs.
pub(super) struct Leaves {
    pub(super) spawn: Spawn,
    pub(super) create: fn(*const SrSetup, *mut Handle) -> i32,
    pub(super) build_dlss: fn(*const SrSetup, *mut Handle) -> i32,
    pub(super) warm_up: fn(Handle) -> i32,
    pub(super) destroy: fn(Handle),
    pub(super) allocate: fn(Handle, &rsf_camera_frame, u64) -> i32,
    pub(super) register: fn(&SrSetup, &mut Handle) -> i32,
}

#[derive(Default)]
pub(super) struct Standby {
    private: Mutex<Option<Registration>>,
    candidates: AtomicUsize,
    published: OnceLock<usize>,
}

struct Registration(Handle);
// Only the worker holding Standby's lock initializes or queries the unpublished registration.
// After publication it stays with the host until all viewport references retire.
unsafe impl Send for Registration {}

impl Drop for Registration {
    fn drop(&mut self) {
        #[cfg(not(test))]
        drop(unsafe { Box::from_raw(self.0.cast::<crate::dlss_native12::Registration>()) });
    }
}

impl Standby {
    pub(super) fn handle(&self) -> Handle {
        self.published.get().copied().unwrap_or(0) as Handle
    }

    fn build(
        &self,
        setup: &mut SrSetup,
        leaves: &Leaves,
        out: &mut Handle,
        view: Option<&(rsf_camera_frame, u64)>,
    ) -> i32 {
        let mut owner = crate::sync::lock(&self.private);
        if self.published.get().is_some() {
            return rsf_game_sys::backend_result::NOT_READY;
        }
        if owner.is_none() {
            let mut handle = null_mut();
            let result = (leaves.register)(setup, &mut handle);
            if result != 0 {
                return result;
            }
            if handle.is_null() {
                return rsf_game_sys::backend_result::INIT_FAILED;
            }
            *owner = Some(Registration(handle));
        }
        setup.abi_version = 2;
        setup.dlss_registration = owner.as_ref().unwrap().0;
        let result = (leaves.create)(setup, out);
        if result != 0 {
            return result;
        }
        if let Some((camera, source)) = view {
            let allocated = (leaves.allocate)(*out, camera, *source);
            if allocated != 0 {
                (leaves.destroy)(std::mem::replace(out, null_mut()));
                return allocated;
            }
            defer(b"DLSS viewport preallocated on its private D3D12 queue");
        }
        self.candidates.fetch_add(1, Ordering::Release);
        0
    }

    fn publish(&self) -> bool {
        let Ok(owner) = self.private.try_lock() else {
            return false;
        };
        let Some(owner) = &*owner else {
            return false;
        };
        // Every superseded preallocated viewport must have been freed before live SDK calls
        // resume. A later worker will observe publication under the same registration lock.
        if self.candidates.load(Ordering::Acquire) != 1 {
            return false;
        }
        self.published.get_or_init(|| owner.0 as usize);
        true
    }
}

// Preserve null optional strings and the exact SDK metadata across the worker handoff.
struct Cold {
    standby: Arc<Standby>,
    setup: super::DlssSetup,
    strings: [Option<CString>; 5],
    view: Option<(rsf_camera_frame, u64)>,
}

impl Cold {
    fn new(standby: &Arc<Standby>, setup: super::DlssSetup, pass: &rsf_game_render_pass) -> Self {
        let strings = [
            setup.interposer_path_utf8,
            setup.plugin_directory_utf8,
            setup.log_directory_utf8,
            setup.engine_version_utf8,
            setup.project_id_utf8,
        ]
        .map(|s| (!s.is_null()).then(|| unsafe { std::ffi::CStr::from_ptr(s) }.to_owned()));
        Self {
            standby: standby.clone(),
            setup,
            strings,
            view: (pass.camera_valid != 0
                && pass.source_frame_id != 0
                && pass.camera.struct_size as usize == size_of::<rsf_camera_frame>())
            .then_some((pass.camera, pass.source_frame_id)),
        }
    }

    fn build(&self, setup: &mut SrSetup, leaves: &Leaves, out: &mut Handle) -> i32 {
        setup.dlss = self.setup;
        [
            setup.dlss.interposer_path_utf8,
            setup.dlss.plugin_directory_utf8,
            setup.dlss.log_directory_utf8,
            setup.dlss.engine_version_utf8,
            setup.dlss.project_id_utf8,
        ] = self
            .strings
            .each_ref()
            .map(|s| s.as_ref().map_or(std::ptr::null(), |s| s.as_ptr()));
        self.standby.build(setup, leaves, out, self.view.as_ref())
    }
}

/// Vendor contexts with resources prepared off the recording thread.
/// DLSS keeps its viewport on the graphics owner through adoption.
pub(super) fn prepared(backend: u32) -> bool {
    backend_jitters(backend)
}

/// What a preparation built, or its refusal. Whoever holds it last destroys the context.
pub(super) struct Staged {
    pub(super) result: i32,
    context: Handle,
    cold_owner: Option<(Arc<Standby>, Spawn)>,
    destroy: fn(Handle),
}

// SAFETY: one thread at a time uses the context: the worker that builds it, then the holder.
unsafe impl Send for Staged {}

impl Staged {
    pub(super) fn into_context(mut self) -> Handle {
        std::mem::replace(&mut self.context, null_mut())
    }
}

impl Drop for Staged {
    fn drop(&mut self) {
        if !self.context.is_null() {
            if self
                .cold_owner
                .as_ref()
                .is_some_and(|(standby, _)| standby.published.get().is_none())
            {
                let (standby, spawn) = self.cold_owner.take().unwrap();
                let (handle, destroy) = (self.context as usize, self.destroy);
                // Superseding a ready candidate can run Drop on the render thread while
                // another worker holds the SDK. Retire it under the same preparation facility.
                drop(Preparation::start(spawn, move || {
                    let _guard = crate::sync::lock(&standby.private);
                    destroy(handle as Handle);
                    standby.candidates.fetch_sub(1, Ordering::Release);
                }));
                return;
            }
            (self.destroy)(self.context);
        }
        if let Some((standby, _)) = &self.cold_owner {
            standby.candidates.fetch_sub(1, Ordering::Release);
        }
    }
}

// The setup with its own copies of the vendor directories: the worker may outlive the host's.
struct Recipe {
    setup: SrSetup,
    device: IUnknown,
    directories: [CString; 4],
    cold: Option<Cold>,
}

// SAFETY: the device is free-threaded, the strings are owned here, and the log callback queues
// on a worker instead of reaching the host (see the module comment).
unsafe impl Send for Recipe {}

impl Recipe {
    // Runs on the worker: creates the context from the owned setup and warms it.
    fn build(
        self,
        create: fn(*const SrSetup, *mut Handle) -> i32,
        leaves: &'static Leaves,
    ) -> Staged {
        let Recipe {
            mut setup,
            device,
            directories,
            cold,
        } = self;
        setup.device = device.as_raw();
        [
            setup.fsr2_directory_utf8,
            setup.fsr3_directory_utf8,
            setup.fsr4_directory_utf8,
            setup.xess_directory_utf8,
        ] = std::array::from_fn(|i| directories[i].as_ptr());
        let backend = setup.backend;
        let started = Instant::now();
        let mut context = null_mut();
        let result = if let Some(cold) = &cold {
            cold.build(&mut setup, leaves, &mut context)
        } else {
            create(&setup, &mut context)
        };
        let staged = Staged {
            result,
            context: if result == 0 { context } else { null_mut() },
            cold_owner: cold
                .filter(|_| result == 0)
                .map(|cold| (cold.standby, leaves.spawn)),
            destroy: leaves.destroy,
        };
        if result == 0 && backend != RSF_SR_DLSS && (leaves.warm_up)(staged.context) != 0 {
            defer(
                format!("SR backend {backend} warm-up dispatch failed; its first frame may build the pipelines instead")
                    .as_bytes(),
            );
        }
        defer(
            format!(
                "SR backend {backend} context prepared in {:.0} ms (result {result})",
                started.elapsed().as_secs_f64() * 1000.0
            )
            .as_bytes(),
        );
        staged
    }
}

/// The context being prepared for `key`, at most one per host.
pub(super) struct Pending<K> {
    pub(super) key: K,
    preparation: Preparation<Staged>,
    dlss: Option<crate::sr12::DlssPlan>,
    cold: Option<Arc<Standby>>,
}

impl<K> Pending<K> {
    pub(super) fn start(
        key: K,
        setup: &SrSetup,
        leaves: &'static Leaves,
        standby: &Arc<Standby>,
        pass: &rsf_game_render_pass,
    ) -> Self {
        let directories = [
            setup.fsr2_directory_utf8,
            setup.fsr3_directory_utf8,
            setup.fsr4_directory_utf8,
            setup.xess_directory_utf8,
        ]
        .map(|text| unsafe { copy_c_string(text, c"") });
        let mut setup = *setup;
        let mut cold = None;
        if setup.backend == RSF_SR_DLSS
            && setup.streamline_host.is_null()
            && setup.dlss_registration.is_null()
        {
            setup.dlss_registration = standby.handle();
            if setup.dlss_registration.is_null() {
                cold = Some(Cold::new(standby, setup.dlss, pass));
            } else {
                setup.abi_version = 2;
            }
        }
        let dlss = if setup.backend == RSF_SR_DLSS && cold.is_none() {
            match begin_dlss(&setup) {
                Ok(plan) => plan,
                Err(result) => {
                    let destroy = leaves.destroy;
                    return Self {
                        key,
                        dlss: None,
                        cold: None,
                        preparation: Preparation::start(crate::sr_prepare::inline, move || {
                            Staged {
                                result,
                                context: null_mut(),
                                cold_owner: None,
                                destroy,
                            }
                        }),
                    };
                }
            }
        } else {
            None
        };
        if setup.engine_input_extents == 0
            && let Some(plan) = &dlss
        {
            (setup.render_width, setup.render_height) = plan.extent;
        }
        let create = if setup.backend == RSF_SR_DLSS {
            leaves.build_dlss
        } else {
            leaves.create
        };
        let device = unsafe { crate::com_ref::retain(setup.device) };
        // A session reads none of DLSS's setup, and the host's Streamline objects stay its own.
        setup.dlss = unsafe { std::mem::zeroed() };
        setup.streamline_host = null_mut();
        setup.dlss_registration = null_mut();
        let private = cold.as_ref().map(|cold| cold.standby.clone());
        let recipe = Recipe {
            setup,
            directories,
            device,
            cold,
        };
        let preparation = Preparation::start(leaves.spawn, move || recipe.build(create, leaves));
        Self {
            key,
            preparation,
            dlss,
            cold: private,
        }
    }

    pub(super) fn finished(&self) -> bool {
        self.preparation.finished()
    }

    /// Flush worker diagnostics without consuming the result while the GPU is draining.
    pub(super) fn log(&self, say: impl Fn(&[u8])) {
        for line in self.preparation.lines() {
            say(&line);
        }
    }

    pub(super) fn settle(&mut self, say: impl Fn(&[u8])) -> Option<Staged> {
        // Taken first: a finished worker queued every line before it stored its result.
        if let Some(standby) = &self.cold
            && self.preparation.inspect(|s| s.result == 0) == Some(true)
            && !standby.publish()
        {
            return None;
        }
        let finished = self.preparation.take();
        self.log(say);
        if let Some(staged) = &finished
            && staged.result == 0
            && let Some(plan) = self.dlss.take()
        {
            unsafe { plan.attach(staged.context.cast()) };
        }
        finished
    }
}

#[cfg(not(test))]
fn begin_dlss(setup: &SrSetup) -> Result<Option<crate::sr12::DlssPlan>, i32> {
    unsafe { crate::sr12::DlssPlan::begin(setup).map(Some) }
}

#[cfg(test)]
fn begin_dlss(_: &SrSetup) -> Result<Option<crate::sr12::DlssPlan>, i32> {
    Ok(None)
}

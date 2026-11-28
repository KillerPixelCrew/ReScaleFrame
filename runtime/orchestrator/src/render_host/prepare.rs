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
use crate::sys::{RSF_SR_FSR2, RSF_SR_XESS};
use std::ffi::CString;
use std::ptr::null_mut;
use std::time::Instant;

/// A context being prepared: the hosts' own result for it, never returned to an engine.
pub(super) const PENDING: i32 = 1;

/// The calls a preparation makes: the host's own leaves, so that each host's tests keep theirs.
pub(super) struct Leaves {
    pub(super) spawn: Spawn,
    pub(super) create: fn(*const SrSetup, *mut Handle) -> i32,
    pub(super) warm_up: fn(Handle) -> i32,
    pub(super) destroy: fn(Handle),
}

/// The backends prepared off the recording thread: the FSR and XeSS sessions. DLSS, FSR1 and
/// backend zero have no first-dispatch build and are created in the call.
pub(super) fn prepared(backend: u32) -> bool {
    (RSF_SR_FSR2..=RSF_SR_XESS).contains(&backend)
}

/// What a preparation built, or its refusal. Whoever holds it last destroys the context.
pub(super) struct Staged {
    pub(super) result: i32,
    context: Handle,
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
            (self.destroy)(self.context);
        }
    }
}

// The setup with its own copies of the vendor directories: the worker may outlive the host's.
struct Recipe {
    setup: SrSetup,
    directories: [CString; 4],
}

// SAFETY: the device is free-threaded, the strings are owned here, and the log callback queues
// on a worker instead of reaching the host (see the module comment).
unsafe impl Send for Recipe {}

impl Recipe {
    // Runs on the worker: creates the context from the owned setup and warms it.
    fn build(
        self,
        create: fn(*const SrSetup, *mut Handle) -> i32,
        warm_up: fn(Handle) -> i32,
        destroy: fn(Handle),
    ) -> Staged {
        let Recipe {
            mut setup,
            directories,
        } = self;
        [
            setup.fsr2_directory_utf8,
            setup.fsr3_directory_utf8,
            setup.fsr4_directory_utf8,
            setup.xess_directory_utf8,
        ] = std::array::from_fn(|i| directories[i].as_ptr());
        let backend = setup.backend;
        let started = Instant::now();
        let mut context = null_mut();
        let result = create(&setup, &mut context);
        let staged = Staged {
            result,
            context: if result == 0 { context } else { null_mut() },
            destroy,
        };
        if result == 0 && warm_up(staged.context) != 0 {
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
}

impl<K> Pending<K> {
    pub(super) fn start(key: K, setup: &SrSetup, leaves: &Leaves) -> Self {
        let directories = [
            setup.fsr2_directory_utf8,
            setup.fsr3_directory_utf8,
            setup.fsr4_directory_utf8,
            setup.xess_directory_utf8,
        ]
        .map(|text| unsafe { copy_c_string(text, c"") });
        let mut setup = *setup;
        // A session reads none of DLSS's setup, and the host's Streamline objects stay its own.
        setup.dlss = unsafe { std::mem::zeroed() };
        setup.streamline_host = null_mut();
        setup.dlss_registration = null_mut();
        let recipe = Recipe { setup, directories };
        let (create, warm_up, destroy) = (leaves.create, leaves.warm_up, leaves.destroy);
        let preparation =
            Preparation::start(leaves.spawn, move || recipe.build(create, warm_up, destroy));
        Self { key, preparation }
    }

    pub(super) fn finished(&self) -> bool {
        self.preparation.finished()
    }

    /// The result once the worker has finished, taken once; the lines it logged go to `say`.
    pub(super) fn settle(&self, say: impl Fn(&[u8])) -> Option<Staged> {
        // Taken first: a finished worker queued every line before it stored its result.
        let finished = self.preparation.take();
        for line in self.preparation.lines() {
            say(&line);
        }
        finished
    }
}

// SPDX-License-Identifier: AGPL-3.0-only
//! Cancellation shared by foreground conversion and speculative prefetch.
//! A cancelled job never publishes a result.
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
};
#[derive(Clone, Default, Debug)]
pub struct Cancellation(Arc<AtomicBool>);
impl Cancellation {
    pub fn cancel(&self) {
        self.0.store(true, Ordering::Release);
    }
    pub fn is_cancelled(&self) -> bool {
        self.0.load(Ordering::Acquire)
    }
    pub fn check(&self) -> crate::Result<()> {
        if self.is_cancelled() {
            Err("Transcription annulée".into())
        } else {
            Ok(())
        }
    }
}

//! When frames reached the screen (KMS with fenced presentation, the R36H port): the moment of
//! each one's page flip, in order, for the game to move the world by the display's clock.
//!
//! Every frame handed to the presenting thread is noted once, a frame that could not be shown
//! too, so whoever counts the frames it draws knows how many are still on their way.

use alloc::{collections::VecDeque, vec::Vec};
use std::{
    sync::{Condvar, Mutex, MutexGuard},
    time::{Duration, Instant},
};

/// Kept while nobody takes them.
const KEPT: usize = 64;

static SHOWN: Mutex<VecDeque<Instant>> = Mutex::new(VecDeque::new());
static CHANGED: Condvar = Condvar::new();

fn lock() -> MutexGuard<'static, VecDeque<Instant>> {
    SHOWN.lock().unwrap_or_else(|e| e.into_inner())
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub(super) fn note(at: Instant) {
    let mut shown = lock();
    if shown.len() == KEPT {
        shown.pop_front();
    }
    shown.push_back(at);
    drop(shown);
    CHANGED.notify_all();
}

/// The frames shown since the last call, oldest first, waiting up to `wait` for one.
pub fn take_shown(out: &mut Vec<Instant>, wait: Duration) {
    let mut shown = lock();
    if shown.is_empty() && !wait.is_zero() {
        shown = CHANGED
            .wait_timeout_while(shown, wait, |s| s.is_empty())
            .unwrap_or_else(|e| e.into_inner())
            .0;
    }
    out.extend(shown.drain(..));
}

//! R36H port: mobs far from every player think less often, like Paper's entity activation
//! range, so the integrated server fits a 4-core handheld. Off unless `HORIZON_MOB_ACTIVATION`
//! is set to `near,mid,mid_every,far_every,monster_near` (blocks, blocks, ticks, ticks, blocks):
//! within `near` blocks of a player a mob ticks every tick, up to `mid` every `mid_every` ticks,
//! beyond that every `far_every` ticks; monsters tick every tick up to `monster_near` so chasers
//! keep their speed. A mob that was just hurt, burns or falls always ticks. Each mob's skipped
//! ticks are staggered by its id so the work spreads over the ticks.

use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};

#[derive(Clone, Copy)]
struct Rules {
    near2: f64,
    mid2: f64,
    mid_every: u64,
    far_every: u64,
    monster_near2: f64,
}

fn rules() -> Option<Rules> {
    static RULES: OnceLock<Option<Rules>> = OnceLock::new();
    *RULES.get_or_init(|| {
        let value = std::env::var("HORIZON_MOB_ACTIVATION").ok()?;
        let n: Vec<f64> = value.split(',').filter_map(|v| v.trim().parse().ok()).collect();
        let [near, mid, mid_every, far_every, monster_near] = n[..] else {
            log::warn!("HORIZON_MOB_ACTIVATION={value}: expected near,mid,mid_every,far_every,monster_near");
            return None;
        };
        let rules = Rules {
            near2: near * near,
            mid2: mid * mid,
            mid_every: (mid_every as u64).max(1),
            far_every: (far_every as u64).max(1),
            monster_near2: monster_near * monster_near,
        };
        log::info!(
            "Horizon: mob activation range on: every tick within {near} blocks ({monster_near} for \
             monsters), every {} ticks up to {mid}, every {} beyond",
            rules.mid_every,
            rules.far_every
        );
        Some(rules)
    })
}

static TICK: AtomicU64 = AtomicU64::new(0);
static SKIPPED: AtomicU64 = AtomicU64::new(0);
static SEEN: AtomicU64 = AtomicU64::new(0);

thread_local! {
    /// The mobs that sat out this thread's last mob pass, until the next one begins.
    static SAT_OUT: std::cell::RefCell<horizon_client::fast_hash::FxHashSet<u32>> =
        std::cell::RefCell::default();
    /// The mobs that sat out this thread's last mob pass, until their states are described.
    static ASLEEP: std::cell::RefCell<horizon_client::fast_hash::FxHashSet<u32>> =
        std::cell::RefCell::default();
}

/// `HORIZON_MOB_STATE_REUSE=1`: what the players are told of a mob that sat out the tick is kept
/// from the tick before instead of built again.
fn reuse_states() -> bool {
    static REUSE: OnceLock<bool> = OnceLock::new();
    *REUSE.get_or_init(|| std::env::var("HORIZON_MOB_STATE_REUSE").is_ok_and(|v| v == "1"))
}

/// Whether the mob sat out the tick's mob pass, so nothing it does itself changed it.
pub(in crate::game) fn asleep(id: u32) -> bool {
    ASLEEP.with_borrow(|asleep| asleep.contains(&id))
}

/// The mobs that sat out the last pass: they stand where it left them, so whether they are on
/// something to climb, which only others' pushes ask of them, is as it was. Empty when off.
pub(super) fn sat_out() -> horizon_client::fast_hash::FxHashSet<u32> {
    SAT_OUT.take()
}

/// Gives `sat_out`'s set back, empty, for the next pass to fill.
pub(super) fn give_back_sat_out(mut set: horizon_client::fast_hash::FxHashSet<u32>) {
    set.clear();
    SAT_OUT.set(set);
}

/// The states of the tick are described: what changes from here on is for the next pass to tell.
pub(in crate::game) fn wake_all() {
    ASLEEP.with_borrow_mut(|asleep| asleep.clear());
}

/// A new mob pass: advances the tick the staggering counts from, and logs how many mob ticks
/// were skipped every 30 s.
pub(super) fn begin_pass() {
    if rules().is_none() {
        return;
    }
    wake_all();
    SAT_OUT.with_borrow_mut(|set| set.clear());
    let tick = TICK.fetch_add(1, Ordering::Relaxed) + 1;
    if tick % 600 == 0 {
        let skipped = SKIPPED.swap(0, Ordering::Relaxed);
        let seen = SEEN.swap(0, Ordering::Relaxed).max(1);
        log::info!(
            "Horizon: mob activation: {skipped} of {seen} mob ticks skipped over 30 s ({:.0}%)",
            skipped as f64 * 100.0 / seen as f64
        );
    }
}

/// Whether this mob sits out this tick: `nearest2` is its squared distance to the nearest
/// player (`None`: no player in the level, so it ticks as far away).
pub(super) fn skip(m: &horizon_client::mobs::Mob, nearest2: Option<f64>) -> bool {
    let Some(r) = rules() else {
        return false;
    };
    SEEN.fetch_add(1, Ordering::Relaxed);
    let d2 = nearest2.unwrap_or(f64::INFINITY);
    if d2 <= r.near2 || (m.hostile() && d2 <= r.monster_near2) {
        return false;
    }
    // A dead mob's body counts its 20 ticks down at the usual pace.
    if !m.alive() || m.hurt_time > 0 || m.fire_ticks > 0 || m.fall_distance > 0.0 {
        return false;
    }
    let every = if d2 <= r.mid2 { r.mid_every } else { r.far_every };
    let tick = TICK.load(Ordering::Relaxed);
    let skip = (tick + u64::from(m.id)) % every != 0;
    if skip {
        SAT_OUT.with_borrow_mut(|set| set.insert(m.id));
        if reuse_states() {
            ASLEEP.with_borrow_mut(|asleep| asleep.insert(m.id));
        }
        SKIPPED.fetch_add(1, Ordering::Relaxed);
    }
    skip
}

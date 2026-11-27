//! The fixed simulation tick (spec section 1.1).
//!
//! Every frame the clock counts how many whole ticks have elapsed and runs exactly
//! that many, carrying the remainder. After a stall of more than 10 pending ticks
//! (loading, a debugger) it resets to "now" and runs a single tick.

use crate::DT;

/// More pending ticks than this resets the clock and runs one tick.
pub const MAX_PENDING_TICKS: u32 = 10;

#[derive(Clone, Debug, Default)]
pub struct TickClock {
    /// Seconds accumulated but not yet consumed by a tick.
    pending: f64,
    /// Ticks run since start.
    pub ticks: u64,
}

impl TickClock {
    pub fn new() -> TickClock {
        TickClock::default()
    }

    /// Add `frame_seconds` of real time; returns how many ticks to run now.
    pub fn advance(&mut self, frame_seconds: f64) -> u32 {
        self.pending += frame_seconds.max(0.0);
        let dt = f64::from(DT);
        let whole = (self.pending / dt).floor();
        if whole > f64::from(MAX_PENDING_TICKS) {
            self.pending = 0.0;
            self.ticks += 1;
            return 1;
        }
        self.pending -= whole * dt;
        self.ticks += whole as u64;
        whole as u32
    }

    /// Fraction of a tick elapsed since the last one (0..1), for render interpolation.
    pub fn alpha(&self) -> f32 {
        (self.pending / f64::from(DT)) as f32
    }

    /// Simulation time in seconds (`ticks / 30`).
    pub fn time(&self) -> f64 {
        self.ticks as f64 * f64::from(DT)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn runs_whole_ticks_and_carries_the_rest() {
        let mut c = TickClock::new();
        assert_eq!(c.advance(0.010), 0);
        assert_eq!(c.advance(0.030), 1); // 40 ms total: one tick, 6.7 ms left
        assert_eq!(c.advance(0.065), 2); // 71.7 ms pending: two ticks
        assert_eq!(c.ticks, 3);
        assert!(c.alpha() >= 0.0 && c.alpha() < 1.0);
    }

    #[test]
    fn a_long_stall_runs_one_tick() {
        let mut c = TickClock::new();
        assert_eq!(c.advance(2.0), 1);
        assert_eq!(c.alpha(), 0.0);
        assert_eq!(c.advance(10.0 / 30.0 + 1e-6), 10); // exactly 10 pending is allowed
    }
}

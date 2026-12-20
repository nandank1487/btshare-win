//! Exponential-backoff retry scheduler for auto-reconnecting Bluetooth A2DP.
//!
//! Keeps idle CPU usage near zero while recovering cleanly from out-of-range
//! phones, Bluetooth resets, and laptop sleep/hibernate cycles.

use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct ReconnectBackoff {
    initial: Duration,
    max: Duration,
    attempts: u32,
    next_attempt_at: Option<Instant>,
}

impl ReconnectBackoff {
    /// Creates a backoff schedule with default intervals (2s -> 4s -> 8s -> 16s -> 30s cap).
    pub fn default_schedule() -> Self {
        Self::new(Duration::from_secs(2), Duration::from_secs(30))
    }

    pub fn new(initial: Duration, max: Duration) -> Self {
        Self {
            initial,
            max: max.max(initial),
            attempts: 0,
            next_attempt_at: None,
        }
    }

    /// Computes the next retry delay without mutating state.
    pub fn delay_for_attempt(&self, attempt_index: u32) -> Duration {
        let multiplier = 1u32.checked_shl(attempt_index.min(16)).unwrap_or(u32::MAX);
        self.initial.saturating_mul(multiplier).min(self.max)
    }

    /// Schedules the next retry starting from `now`.
    pub fn schedule_next(&mut self, now: Instant) -> Duration {
        let delay = self.delay_for_attempt(self.attempts);
        self.attempts = self.attempts.saturating_add(1);
        self.next_attempt_at = Some(now + delay);
        delay
    }

    /// Returns `true` when a scheduled retry is due at `now`.
    pub fn is_due(&self, now: Instant) -> bool {
        match self.next_attempt_at {
            Some(target) => now >= target,
            None => false,
        }
    }

    /// Clears the schedule immediately (e.g., on successful connection or manual disconnect).
    pub fn reset(&mut self) {
        self.attempts = 0;
        self.next_attempt_at = None;
    }

    /// Forces an immediate retry on the next tick (e.g., after wake from sleep).
    pub fn trigger_now(&mut self, now: Instant) {
        self.attempts = 0;
        self.next_attempt_at = Some(now);
    }

    pub fn attempts(&self) -> u32 {
        self.attempts
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn backoff_doubles_and_caps() {
        let base = Instant::now();
        let mut backoff = ReconnectBackoff::new(Duration::from_secs(2), Duration::from_secs(10));

        assert_eq!(backoff.schedule_next(base), Duration::from_secs(2));
        assert_eq!(backoff.schedule_next(base), Duration::from_secs(4));
        assert_eq!(backoff.schedule_next(base), Duration::from_secs(8));
        assert_eq!(backoff.schedule_next(base), Duration::from_secs(10));
        assert_eq!(backoff.schedule_next(base), Duration::from_secs(10));
        assert_eq!(backoff.attempts(), 5);
    }

    #[test]
    fn due_and_reset_work_as_expected() {
        let t0 = Instant::now();
        let mut backoff = ReconnectBackoff::new(Duration::from_secs(5), Duration::from_secs(30));

        assert!(!backoff.is_due(t0));
        backoff.schedule_next(t0);
        assert!(!backoff.is_due(t0 + Duration::from_secs(4)));
        assert!(backoff.is_due(t0 + Duration::from_secs(5)));

        backoff.reset();
        assert!(!backoff.is_due(t0 + Duration::from_secs(60)));
        assert_eq!(backoff.attempts(), 0);
    }

    #[test]
    fn trigger_now_fires_immediately() {
        let t0 = Instant::now();
        let mut backoff = ReconnectBackoff::default_schedule();
        backoff.schedule_next(t0);
        backoff.schedule_next(t0);
        assert!(backoff.attempts() > 0);

        backoff.trigger_now(t0);
        assert_eq!(backoff.attempts(), 0);
        assert!(backoff.is_due(t0));
    }
}

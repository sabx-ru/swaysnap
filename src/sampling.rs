//! Motion-driven sampling. An edge candidate retains the old periodic checks.
use std::time::{Duration, Instant};

pub const INTERVAL: Duration = Duration::from_millis(60);
// Allow the compositor's independent input context to update window geometry.
const MOTION_SETTLE: Duration = Duration::from_millis(20);

pub struct Sampling {
    next: Option<Instant>,
    earliest: Instant,
    motion: bool,
}
impl Sampling {
    pub fn new(now: Instant) -> Self {
        Self { next: None, earliest: now + INTERVAL, motion: false }
    }
    pub fn deadline(&self) -> Option<Instant> { self.next }
    pub fn motion(&mut self, now: Instant) {
        self.motion = true;
        if self.next.is_none() {
            self.next = Some(self.earliest.max(now + MOTION_SETTLE));
        }
    }
    pub fn due(&self, now: Instant) -> bool {
        self.next.is_some_and(|at| now >= at)
    }
    pub fn sampled(&mut self, now: Instant, edge: bool) {
        self.earliest = now + INTERVAL;
        // One trailing sample after the most recent motion protects against
        // a compositor update racing the broker. No endless polling off-edge.
        self.next = (edge || self.motion).then_some(self.earliest);
        self.motion = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn ms(t: Instant, n: u64) -> Instant { t + Duration::from_millis(n) }
    #[test] fn stationary_press_never_polls() {
        let t = Instant::now(); let s = Sampling::new(t);
        assert_eq!(s.deadline(), None); assert!(!s.due(ms(t, 20_000)));
    }
    #[test] fn motion_coalesces_and_has_one_trailing_sample() {
        let t = Instant::now(); let mut s = Sampling::new(t);
        s.motion(ms(t, 1)); s.motion(ms(t, 10)); s.motion(ms(t, 59));
        assert_eq!(s.deadline(), Some(ms(t, 60)));
        assert!(!s.due(ms(t, 59))); assert!(s.due(ms(t, 60)));
        s.sampled(ms(t, 62), false);
        assert_eq!(s.deadline(), Some(ms(t, 122)));
        s.sampled(ms(t, 123), false); assert_eq!(s.deadline(), None);
    }
    #[test] fn edge_keeps_sampling_until_lost() {
        let t = Instant::now(); let mut s = Sampling::new(t);
        s.motion(t); s.sampled(ms(t,60), true);
        for n in [120,180,240,300,360,420,480] {
            assert!(s.due(ms(t,n))); s.sampled(ms(t,n), true);
        }
        s.sampled(ms(t,540), false); assert_eq!(s.deadline(), None);
    }
    #[test] fn late_motion_waits_for_compositor_and_does_not_starve() {
        let t = Instant::now(); let mut s = Sampling::new(t);
        s.motion(ms(t, 1000)); s.motion(ms(t, 1019));
        assert_eq!(s.deadline(), Some(ms(t,1020)));
        s.sampled(ms(t,1022),false); s.motion(ms(t,1050));
        assert_eq!(s.deadline(),Some(ms(t,1082)));
        s.sampled(ms(t,1082),false); assert_eq!(s.deadline(),Some(ms(t,1142)));
    }
}

//! Sampled, monotonic edge activation. Never arm from time spent after release.
use std::time::{Duration, Instant};

// At the ordinary 60 ms cadence, a much longer gap means we have lost
// evidence of a continuous hold. Fail closed rather than count a stalled IPC.
const MAX_SAMPLE_GAP: Duration = Duration::from_millis(250);

struct Candidate<K> {
    key: K,
    since: Instant,
    last: Instant,
    armed: bool,
}
pub struct Dwell<K> {
    delay: Duration,
    candidate: Option<Candidate<K>>,
    continuous: fn(&K, &K) -> bool,
}
#[derive(Default)]
pub struct Change {
    pub reset: bool,
    pub entered: bool,
    pub armed: bool,
    pub switched: bool,
}
impl<K: Eq> Dwell<K> {
    pub fn new(delay: Duration, continuous: fn(&K, &K) -> bool) -> Self {
        Self { delay, candidate: None, continuous }
    }
    pub fn observe(&mut self, key: Option<K>, now: Instant) -> Change {
        let mut change = Change::default();
        if self.candidate.as_ref().is_some_and(|c| {
            !key.as_ref().is_some_and(|k| (self.continuous)(&c.key, k))
                || now.saturating_duration_since(c.last) > MAX_SAMPLE_GAP
        }) {
            self.candidate = None;
            change.reset = true;
        }
        let Some(key) = key else { return change };
        if let Some(c) = self.candidate.as_mut() {
            // Retain the timer and activation, but always replace the exact
            // target. Release must match the most recent sampled zone.
            change.switched = c.armed && c.key != key;
            c.key = key;
            c.last = now;
        } else {
            self.candidate = Some(Candidate { key, since: now, last: now, armed: false });
            change.entered = true;
        }
        let c = self.candidate.as_mut().unwrap();
        if !c.armed && now.saturating_duration_since(c.since) >= self.delay {
            c.armed = true;
            change.armed = true;
        }
        change
    }
    // Only a previous sample can arm an edge. Release cannot complete a hold.
    pub fn armed(&self, now: Instant) -> Option<&K> {
        self.candidate.as_ref()
            .filter(|c| c.armed && now.saturating_duration_since(c.last) <= MAX_SAMPLE_GAP)
            .map(|c| &c.key)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn ms(start: Instant, n: u64) -> Instant { start + Duration::from_millis(n) }
    fn exact<K: Eq>(a: &K, b: &K) -> bool { a == b }
    // (output, edge, subzone); production continuity is tested in main.rs.
    fn same_edge(a: &(u8,u8,u8), b: &(u8,u8,u8)) -> bool {
        (a.0, a.1) == (b.0, b.1)
    }
    #[test]
    fn waits_until_sample_at_400ms() {
        let t = Instant::now();
        let mut d = Dwell::new(Duration::from_millis(400), exact);
        assert!(d.observe(Some("left"), t).entered);
        for n in [60,120,180,240,300,360,399] {
            assert!(!d.observe(Some("left"), ms(t,n)).armed);
        }
        assert_eq!(d.armed(ms(t,400)), None);
        assert!(d.observe(Some("left"), ms(t,400)).armed);
        assert_eq!(d.armed(ms(t,410)), Some(&"left"));
        assert!(!d.observe(Some("left"), ms(t,460)).armed);
    }
    #[test]
    fn armed_edge_switches_targets_immediately_in_both_directions() {
        let t = Instant::now();
        for edge in [0,1] {
            let mut d = Dwell::new(Duration::from_millis(400), same_edge);
            for n in [0,100,200,300,400] { d.observe(Some((0,edge,0)), ms(t,n)); }
            for (n,zone) in [(410,1),(420,2),(430,1),(440,0)] {
                let key = (0,edge,zone);
                let c = d.observe(Some(key), ms(t,n));
                assert!(c.switched && !c.reset && !c.entered && !c.armed);
                assert_eq!(d.armed(ms(t,n)), Some(&key));
            }
        }
    }
    #[test]
    fn movement_along_edge_before_activation_keeps_initial_timer() {
        let t = Instant::now();
        let mut d = Dwell::new(Duration::from_millis(400), same_edge);
        for (n,zone) in [(0,0),(100,0),(200,1),(300,2),(399,1)] {
            let c = d.observe(Some((0,0,zone)), ms(t,n));
            assert!(!c.armed && !c.reset);
        }
        assert_eq!(d.armed(ms(t,399)), None);
        assert!(d.observe(Some((0,0,2)), ms(t,400)).armed);
        assert_eq!(d.armed(ms(t,400)), Some(&(0,0,2)));
    }
    #[test]
    fn output_or_disconnected_edge_change_restarts_timer() {
        let t = Instant::now();
        let mut d = Dwell::new(Duration::from_millis(400), same_edge);
        for n in [0,100,200,300,400] { d.observe(Some((0,0,0)), ms(t,n)); }
        assert!(d.armed(ms(t,400)).is_some());
        let c = d.observe(Some((1,0,0)), ms(t,410));
        assert!(c.reset && c.entered && !c.armed && !c.switched);
        for n in [510,610,710,809] { d.observe(Some((1,0,1)), ms(t,n)); }
        assert!(d.armed(ms(t,809)).is_none());
        assert!(d.observe(Some((1,0,2)), ms(t,810)).armed);
        let c = d.observe(Some((1,1,0)), ms(t,820));
        assert!(c.reset && c.entered && !c.armed);
    }
    #[test]
    fn leaving_edge_cancels_even_an_armed_hold() {
        let t = Instant::now();
        let mut d = Dwell::new(Duration::from_millis(400), exact);
        for n in [0,100,200,300,400] { d.observe(Some(1), ms(t,n)); }
        assert!(d.observe(None, ms(t,410)).reset);
        assert_eq!(d.armed(ms(t,420)), None);
        assert!(d.observe(Some(1), ms(t,430)).entered);
        assert_eq!(d.armed(ms(t,440)), None);
    }
    #[test]
    fn stale_sample_cannot_arm_or_commit() {
        let t = Instant::now();
        let mut d = Dwell::new(Duration::from_millis(400), exact);
        d.observe(Some(1), t);
        let c = d.observe(Some(1), ms(t,500));
        assert!(c.reset && c.entered && !c.armed);
        for n in [600,700,800,900] { d.observe(Some(1), ms(t,n)); }
        assert!(d.armed(ms(t,900)).is_some());
        assert!(d.armed(ms(t,1151)).is_none());
        let c = d.observe(Some(1), ms(t,1200));
        assert!(c.reset && c.entered && !c.armed);
    }
    #[test]
    fn zero_delay_arms_on_first_sample() {
        let t = Instant::now();
        let mut d = Dwell::new(Duration::ZERO, exact);
        assert!(d.observe(Some(1), t).armed);
        assert_eq!(d.armed(t), Some(&1));
    }
}

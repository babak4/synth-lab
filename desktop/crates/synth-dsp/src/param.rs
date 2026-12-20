//! `SmoothedParam`: the `AudioParam` automation timeline (plan R2.1).
//!
//! Supports the Web Audio calls the JS engine uses: `setValueAtTime`, `linearRampToValueAtTime`,
//! `exponentialRampToValueAtTime`, `setTargetAtTime` and `cancelScheduledValues`, with the spec's
//! formulas, so code ported from `src/audio/` keeps its timing. Times are audio-clock seconds.
//!
//! Events live in a fixed-capacity array, so scheduling and rendering never allocate. Events that
//! have started are folded into the base curve by [`SmoothedParam::prune`] (called by
//! [`SmoothedParam::fill`] at the end of every block), which keeps the list short.
//!
//! One difference from the spec: a ramp that follows a `setTargetAtTime` starts from the target
//! curve's value at the ramp's previous event time, that is the `setTargetAtTime` start. The JS
//! engine never schedules a ramp straight after a target event, so this has not mattered.

/// Most pending events per parameter. Scheduling beyond this drops the event (debug builds assert).
pub const MAX_EVENTS: usize = 32;

/// One automation event.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Automation {
    /// Jump to `value` at `time`.
    Set { time: f64, value: f64 },
    /// Ramp linearly from the previous event to `value`, arriving at `time`.
    Linear { time: f64, value: f64 },
    /// Ramp exponentially from the previous event to `value`, arriving at `time`.
    Exponential { time: f64, value: f64 },
    /// From `time`, approach `target` with time constant `tau` seconds.
    Target { time: f64, target: f64, tau: f64 },
}

impl Automation {
    pub fn time(&self) -> f64 {
        match *self {
            Automation::Set { time, .. }
            | Automation::Linear { time, .. }
            | Automation::Exponential { time, .. }
            | Automation::Target { time, .. } => time,
        }
    }
}

/// An automatable value, evaluated per sample.
#[derive(Debug, Clone)]
pub struct SmoothedParam {
    /// The curve before the first pending event: what the already-applied events left.
    base: Base,
    events: [Automation; MAX_EVENTS],
    len: usize,
}

impl SmoothedParam {
    pub fn new(value: f64) -> Self {
        Self { base: Base::hold(value), events: [Automation::Set { time: 0.0, value }; MAX_EVENTS], len: 0 }
    }

    /// Pending events, oldest first.
    pub fn events(&self) -> &[Automation] {
        &self.events[..self.len]
    }

    /// Drop every event and hold `value` (the `AudioParam.value` setter).
    pub fn set_value(&mut self, value: f64) {
        self.base = Base::hold(value);
        self.len = 0;
    }

    pub fn set_value_at_time(&mut self, value: f64, time: f64) {
        self.insert(Automation::Set { time, value });
    }

    pub fn linear_ramp_to_value_at_time(&mut self, value: f64, time: f64) {
        self.insert(Automation::Linear { time, value });
    }

    pub fn exponential_ramp_to_value_at_time(&mut self, value: f64, time: f64) {
        self.insert(Automation::Exponential { time, value });
    }

    pub fn set_target_at_time(&mut self, target: f64, time: f64, tau: f64) {
        self.insert(Automation::Target { time, target, tau });
    }

    /// Remove every event at or after `time`.
    pub fn cancel_scheduled_values(&mut self, time: f64) {
        while self.len > 0 && self.events[self.len - 1].time() >= time {
            self.len -= 1;
        }
    }

    /// Insert keeping time order; an event at the same time as an existing one goes after it
    /// (the spec's ordering for equal times).
    fn insert(&mut self, ev: Automation) {
        debug_assert!(self.len < MAX_EVENTS, "SmoothedParam: too many pending events");
        if self.len == MAX_EVENTS {
            return;
        }
        let t = ev.time();
        let mut i = self.len;
        while i > 0 && self.events[i - 1].time() > t {
            self.events[i] = self.events[i - 1];
            i -= 1;
        }
        self.events[i] = ev;
        self.len += 1;
    }

    /// The parameter's value at audio time `t`.
    pub fn value_at(&self, t: f64) -> f64 {
        // The curve so far: last settled (time, value), and an active target curve if any.
        let Base { mut prev_time, mut prev_value, mut target } = self.base;
        for ev in self.events() {
            match *ev {
                Automation::Set { time, value } => {
                    if t < time {
                        break;
                    }
                    prev_time = time;
                    prev_value = value;
                    target = None;
                }
                Automation::Target { time, target: to, tau } => {
                    if t < time {
                        break;
                    }
                    let from = match target {
                        Some(tg) => target_value(tg, time),
                        None => prev_value,
                    };
                    prev_time = time;
                    prev_value = from;
                    target = Some((time, from, to, tau));
                }
                Automation::Linear { time, value } | Automation::Exponential { time, value } => {
                    let v0 = match target {
                        Some(tg) => target_value(tg, prev_time),
                        None => prev_value,
                    };
                    if t < time {
                        let span = time - prev_time;
                        if span <= 0.0 {
                            return value;
                        }
                        let f = ((t - prev_time) / span).clamp(0.0, 1.0);
                        return if matches!(ev, Automation::Linear { .. }) {
                            v0 + (value - v0) * f
                        } else if v0 == 0.0 || value == 0.0 || v0.signum() != value.signum() {
                            v0
                        } else {
                            v0 * (value / v0).powf(f)
                        };
                    }
                    prev_time = time;
                    prev_value = value;
                    target = None;
                }
            }
        }
        match target {
            Some(tg) => target_value(tg, t),
            None => prev_value,
        }
    }

    /// Apply every event that has started by `t` to the base curve and drop it. Values at or
    /// after `t` are unchanged; earlier ones are no longer available.
    pub fn prune(&mut self, t: f64) {
        let mut n = 0;
        while n < self.len && self.events[n].time() <= t {
            n += 1;
        }
        if n == 0 {
            return;
        }
        let Base { mut prev_time, mut prev_value, mut target } = self.base;
        for ev in &self.events[..n] {
            match *ev {
                Automation::Set { time, value }
                | Automation::Linear { time, value }
                | Automation::Exponential { time, value } => {
                    prev_time = time;
                    prev_value = value;
                    target = None;
                }
                Automation::Target { time, target: to, tau } => {
                    let from = target.map_or(prev_value, |tg| target_value(tg, time));
                    prev_time = time;
                    prev_value = from;
                    target = Some((time, from, to, tau));
                }
            }
        }
        self.base = Base { prev_time, prev_value, target };
        self.events.copy_within(n..self.len, 0);
        self.len -= n;
    }

    /// Write the value for each sample `t0 + i * dt` into `out`, then prune.
    pub fn fill(&mut self, out: &mut [f32], t0: f64, dt: f64) {
        if self.len == 0 {
            if self.base.target.is_none() {
                out.fill(self.base.prev_value as f32);
                return;
            }
            for (i, o) in out.iter_mut().enumerate() {
                *o = self.value_at(t0 + i as f64 * dt) as f32;
            }
            return;
        }
        for (i, o) in out.iter_mut().enumerate() {
            *o = self.value_at(t0 + i as f64 * dt) as f32;
        }
        self.prune(t0 + out.len() as f64 * dt);
    }

    /// True when the value cannot change after `t` (no pending events, or all settled).
    pub fn is_constant_after(&self, t: f64) -> bool {
        self.base.target.is_none()
            && self.events().iter().all(|e| e.time() <= t && !matches!(e, Automation::Target { .. }))
    }
}

/// The state of the curve after the events applied so far.
#[derive(Debug, Clone, Copy)]
struct Base {
    prev_time: f64,
    prev_value: f64,
    /// An active target curve: (start time, start value, target, tau).
    target: Option<(f64, f64, f64, f64)>,
}

impl Base {
    fn hold(value: f64) -> Self {
        Self { prev_time: 0.0, prev_value: value, target: None }
    }
}

fn target_value((start, from, to, tau): (f64, f64, f64, f64), t: f64) -> f64 {
    if tau <= 0.0 {
        return to;
    }
    to + (from - to) * (-(t - start) / tau).exp()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f64, b: f64) -> bool {
        (a - b).abs() < 1e-9
    }

    #[test]
    fn holds_the_start_value_without_events() {
        let p = SmoothedParam::new(0.25);
        assert_eq!(p.value_at(0.0), 0.25);
        assert_eq!(p.value_at(10.0), 0.25);
    }

    #[test]
    fn linear_ramp_starts_at_the_previous_event() {
        let mut p = SmoothedParam::new(0.0);
        p.set_value_at_time(1.0, 1.0);
        p.linear_ramp_to_value_at_time(3.0, 2.0);
        assert!(close(p.value_at(0.5), 0.0));
        assert!(close(p.value_at(1.0), 1.0));
        assert!(close(p.value_at(1.5), 2.0));
        assert!(close(p.value_at(5.0), 3.0));
    }

    #[test]
    fn exponential_ramp_follows_the_spec_and_holds_on_zero() {
        let mut p = SmoothedParam::new(1.0);
        p.exponential_ramp_to_value_at_time(4.0, 2.0);
        assert!(close(p.value_at(1.0), 2.0));
        let mut z = SmoothedParam::new(0.0);
        z.exponential_ramp_to_value_at_time(1.0, 1.0);
        assert_eq!(z.value_at(0.5), 0.0);
        assert_eq!(z.value_at(1.0), 1.0);
    }

    #[test]
    fn target_approaches_with_the_time_constant() {
        let mut p = SmoothedParam::new(1.0);
        p.set_target_at_time(0.0, 1.0, 0.5);
        assert!(close(p.value_at(1.0), 1.0));
        assert!(close(p.value_at(1.5), (-1.0f64).exp()));
    }

    #[test]
    fn cancel_removes_later_events() {
        let mut p = SmoothedParam::new(0.0);
        p.linear_ramp_to_value_at_time(1.0, 1.0);
        p.set_value_at_time(5.0, 2.0);
        p.cancel_scheduled_values(1.5);
        assert_eq!(p.events().len(), 1);
        assert!(close(p.value_at(3.0), 1.0));
    }

    #[test]
    fn prune_keeps_the_curve_identical() {
        let mut p = SmoothedParam::new(0.0);
        p.set_value_at_time(1.0, 0.1);
        p.linear_ramp_to_value_at_time(2.0, 0.3);
        p.exponential_ramp_to_value_at_time(4.0, 0.5);
        p.set_target_at_time(0.0, 0.6, 0.1);
        let before: Vec<f64> = (0..100).map(|i| p.value_at(0.55 + f64::from(i) * 0.01)).collect();
        p.prune(0.55);
        assert_eq!(p.events().len(), 1);
        let after: Vec<f64> = (0..100).map(|i| p.value_at(0.55 + f64::from(i) * 0.01)).collect();
        for (a, b) in before.iter().zip(&after) {
            assert!((a - b).abs() < 1e-9, "{a} vs {b}");
        }
    }

    #[test]
    fn repeated_targets_never_fill_the_event_list() {
        let mut p = SmoothedParam::new(0.0);
        let mut out = [0.0f32; 128];
        for i in 0..1000u32 {
            let t0 = f64::from(i) * 128.0 / 48000.0;
            p.set_target_at_time(f64::from(i % 2), t0, 0.005);
            p.fill(&mut out, t0, 1.0 / 48000.0);
        }
        assert_eq!(p.events(), []);
        assert!(out.iter().all(|v| v.is_finite()));
    }

    #[test]
    fn fill_writes_one_value_per_sample() {
        let mut p = SmoothedParam::new(0.0);
        p.linear_ramp_to_value_at_time(1.0, 1.0);
        let mut out = [0.0f32; 4];
        p.fill(&mut out, 0.0, 0.25);
        assert_eq!(out, [0.0, 0.25, 0.5, 0.75]);
    }
}

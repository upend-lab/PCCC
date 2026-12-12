use rand::rngs::SmallRng;
use rand::{Rng, SeedableRng};
use thiserror::Error;

#[derive(Debug, Error)]
#[error("{0}")]
pub struct JitterError(pub String);

#[derive(Debug, Clone)]
pub struct SmoothJitter {
    radius: (f64, f64),
    interval: f64,
    tau: f64,
    last: f64,
    rng: SmallRng,
    target: (f64, f64),
    remaining: f64,
    filtered: (f64, f64),
    offset: (f64, f64),
}

impl SmoothJitter {
    pub const MAX_STEP: f64 = 0.05;

    pub fn new(x: f64, y: f64, amount: f64, hz: f64, now: f64) -> Result<Self, JitterError> {
        Self::with_rng(x, y, amount, hz, now, SmallRng::from_rng(&mut rand::rng()))
    }

    pub fn with_seed(
        x: f64,
        y: f64,
        amount: f64,
        hz: f64,
        now: f64,
        seed: u64,
    ) -> Result<Self, JitterError> {
        Self::with_rng(x, y, amount, hz, now, SmallRng::seed_from_u64(seed))
    }

    fn with_rng(
        x: f64,
        y: f64,
        amount: f64,
        hz: f64,
        now: f64,
        rng: SmallRng,
    ) -> Result<Self, JitterError> {
        if ![x, y, amount, hz, now].into_iter().all(f64::is_finite) {
            return Err(JitterError("jitter parameters must be finite".into()));
        }
        if !(0.0..=1.0).contains(&x)
            || !(0.0..=1.0).contains(&y)
            || !(0.0..=0.2).contains(&amount)
            || !(1.0..=60.0).contains(&hz)
        {
            return Err(JitterError("jitter parameters out of range".into()));
        }
        let radius = (amount.min(x).min(1.0 - x), amount.min(y).min(1.0 - y));
        let interval = 1.0 / hz;
        let tau = (0.45 / hz).max(0.03);
        let mut instance = Self {
            radius,
            interval,
            tau,
            last: now,
            rng,
            target: (0.0, 0.0),
            remaining: 0.0,
            filtered: (0.0, 0.0),
            offset: (0.0, 0.0),
        };
        instance.retarget();
        Ok(instance)
    }

    fn triangular_symmetric(&mut self, radius: f64) -> f64 {
        if radius <= 0.0 {
            return 0.0;
        }
        let u: f64 = self.rng.random_range(0.0..1.0);
        if u < 0.5 {
            -radius + radius * (2.0 * u).sqrt()
        } else {
            radius - radius * (2.0 * (1.0 - u)).sqrt()
        }
    }

    fn retarget(&mut self) {
        self.target = (
            self.triangular_symmetric(self.radius.0),
            self.triangular_symmetric(self.radius.1),
        );
        self.remaining = self.interval * self.rng.random_range(0.75..=1.25);
    }

    pub fn sample(&mut self, now: f64) -> Result<(f64, f64), JitterError> {
        if !now.is_finite() {
            return Err(JitterError("jitter time must be finite".into()));
        }
        if now <= self.last {
            return Ok(self.offset);
        }
        let mut elapsed = (now - self.last).min(Self::MAX_STEP);
        self.last = now;
        while elapsed > 0.0 {
            let dt = elapsed.min(self.remaining);
            let a = dt / self.tau;
            let decay = (-a).exp();
            let next_fx = self.target.0 + (self.filtered.0 - self.target.0) * decay;
            let next_fy = self.target.1 + (self.filtered.1 - self.target.1) * decay;
            let next_ox = self.target.0
                + ((self.offset.0 - self.target.0) + (self.filtered.0 - self.target.0) * a) * decay;
            let next_oy = self.target.1
                + ((self.offset.1 - self.target.1) + (self.filtered.1 - self.target.1) * a) * decay;
            self.filtered = (next_fx, next_fy);
            self.offset = (next_ox, next_oy);
            elapsed -= dt;
            self.remaining -= dt;
            if self.remaining <= 1e-12 {
                self.retarget();
            }
        }
        Ok(self.offset)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_bounded_and_edge_clamped() {
        let mut jitter = SmoothJitter::with_seed(0.002, 0.5, 0.01, 10.0, 0.0, 42).unwrap();
        for i in 1..=200 {
            let (dx, dy) = jitter.sample(i as f64 * 0.016).unwrap();
            assert!(dx.abs() <= 0.002 + 1e-12);
            assert!(dy.abs() <= 0.01 + 1e-12);
        }
    }
}

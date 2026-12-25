use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct Quota {
    pub rate: f64,
    pub burst: f64,
}

#[derive(Debug, Clone, Copy)]
pub struct TokenBucket {
    tokens: f64,
    updated: Instant,
}

impl TokenBucket {
    pub fn full(quota: Quota, now: Instant) -> Self {
        Self {
            tokens: quota.burst,
            updated: now,
        }
    }

    pub fn take(&mut self, quota: Quota, now: Instant) -> Result<(), Duration> {
        self.tokens = self.level(quota, now);
        self.updated = self.updated.max(now);
        if self.tokens >= 1.0 {
            self.tokens -= 1.0;
            return Ok(());
        }
        Err(Duration::from_secs_f64((1.0 - self.tokens) / quota.rate))
    }

    pub fn level(&self, quota: Quota, now: Instant) -> f64 {
        let elapsed = now.saturating_duration_since(self.updated).as_secs_f64();
        (self.tokens + elapsed * quota.rate).min(quota.burst)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const QUOTA: Quota = Quota {
        rate: 2.0,
        burst: 3.0,
    };

    #[test]
    fn spends_the_burst_then_refills_at_the_rate() {
        let start = Instant::now();
        let mut bucket = TokenBucket::full(QUOTA, start);
        for _ in 0..3 {
            assert!(bucket.take(QUOTA, start).is_ok());
        }
        assert_eq!(bucket.take(QUOTA, start), Err(Duration::from_millis(500)));
        assert!(
            bucket
                .take(QUOTA, start + Duration::from_millis(500))
                .is_ok()
        );
        assert!(
            bucket
                .take(QUOTA, start + Duration::from_millis(501))
                .is_err()
        );
    }

    #[test]
    fn never_holds_more_than_the_burst() {
        let start = Instant::now();
        let mut bucket = TokenBucket::full(QUOTA, start);
        let later = start + Duration::from_secs(3600);
        let granted = (0..10)
            .filter(|_| bucket.take(QUOTA, later).is_ok())
            .count();
        assert_eq!(granted, 3);
    }

    #[test]
    fn a_clock_that_steps_back_grants_nothing() {
        let start = Instant::now() + Duration::from_secs(10);
        let mut bucket = TokenBucket::full(QUOTA, start);
        while bucket.take(QUOTA, start).is_ok() {}
        let earlier = start - Duration::from_secs(5);
        assert!(bucket.take(QUOTA, earlier).is_err());
        assert!(bucket.take(QUOTA, start).is_err());
    }
}

use crate::{guard::Lease, metrics::Metrics};
use bytes::{Buf, Bytes};
use hyper::body::{Body, Frame, Incoming, SizeHint};
use pin_project_lite::pin_project;
use std::{
    pin::Pin,
    sync::{
        Arc, Mutex, OnceLock, PoisonError,
        atomic::{AtomicBool, Ordering::Relaxed},
    },
    task::{Context, Poll, ready},
    time::Duration,
};
use thiserror::Error;
use tokio::time::{Instant, Sleep, sleep, sleep_until};

pub type BoxError = Box<dyn std::error::Error + Send + Sync>;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Error)]
pub enum BodyFault {
    #[error("the body arrived too slowly")]
    TooSlow,
    #[error("the body is larger than allowed")]
    TooLarge,
}

#[derive(Debug, Clone, Copy)]
pub struct Pace {
    pub idle: Duration,
    pub grace: Duration,
    pub min_rate: u32,
}

struct Pacer {
    pace: Pace,
    received: u64,
    waited: Duration,
    waiting_since: Option<Instant>,
    timer: Option<Pin<Box<Sleep>>>,
}

impl Pacer {
    fn new(pace: Pace) -> Self {
        Self {
            pace,
            received: 0,
            waited: Duration::ZERO,
            waiting_since: None,
            timer: None,
        }
    }

    fn progress(&mut self, bytes: usize) {
        if let Some(since) = self.waiting_since.take() {
            self.waited += since.elapsed();
        }
        self.received += bytes as u64;
    }

    fn patience(&self) -> Duration {
        if self.pace.min_rate == 0 {
            return self.pace.idle;
        }
        let earned = Duration::from_secs_f64(self.received as f64 / f64::from(self.pace.min_rate));
        let allowance = self.pace.grace.max(earned);
        self.pace.idle.min(allowance.saturating_sub(self.waited))
    }

    fn poll_expired(&mut self, cx: &mut Context<'_>) -> Poll<()> {
        if self.waiting_since.is_none() {
            let now = Instant::now();
            let deadline = now + self.patience();
            self.waiting_since = Some(now);
            match &mut self.timer {
                Some(timer) => timer.as_mut().reset(deadline),
                None => self.timer = Some(Box::pin(sleep_until(deadline))),
            }
        }
        match &mut self.timer {
            Some(timer) => timer.as_mut().poll(cx),
            None => Poll::Pending,
        }
    }
}

pub struct Upload {
    last_activity: Mutex<Instant>,
    waiting_for_client: AtomicBool,
    fault: OnceLock<BodyFault>,
}

impl Upload {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            last_activity: Mutex::new(Instant::now()),
            waiting_for_client: AtomicBool::new(false),
            fault: OnceLock::new(),
        })
    }

    pub fn fault(&self) -> Option<BodyFault> {
        self.fault.get().copied()
    }

    pub async fn upstream_silent_for(&self, limit: Duration) {
        loop {
            let quiet = self.last_activity().elapsed();
            if quiet < limit {
                sleep(limit - quiet).await;
            } else if self.waiting_for_client.load(Relaxed) {
                sleep(limit).await;
            } else {
                return;
            }
        }
    }

    fn last_activity(&self) -> Instant {
        *self
            .last_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    fn touch(&self) {
        *self
            .last_activity
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Instant::now();
        self.waiting_for_client.store(false, Relaxed);
    }
}

pin_project! {
    pub struct RequestBody {
        #[pin]
        inner: Incoming,
        pacer: Pacer,
        limit: u64,
        upload: Arc<Upload>,
        metrics: Arc<Metrics>,
    }

    impl PinnedDrop for RequestBody {
        fn drop(this: Pin<&mut Self>) {
            this.upload.touch();
        }
    }
}

impl RequestBody {
    pub fn new(
        inner: Incoming,
        pace: Pace,
        limit: u64,
        upload: Arc<Upload>,
        metrics: Arc<Metrics>,
    ) -> Self {
        Self {
            inner,
            pacer: Pacer::new(pace),
            limit,
            upload,
            metrics,
        }
    }
}

impl Body for RequestBody {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = self.project();
        if let Some(fault) = this.upload.fault() {
            return Poll::Ready(Some(Err(fault.into())));
        }
        let fail = |fault: BodyFault| {
            let _ = this.upload.fault.set(fault);
            Poll::Ready(Some(Err(fault.into())))
        };
        let Poll::Ready(next) = this.inner.poll_frame(cx) else {
            this.upload.waiting_for_client.store(true, Relaxed);
            ready!(this.pacer.poll_expired(cx));
            return fail(BodyFault::TooSlow);
        };
        this.upload.touch();
        if let Some(Ok(frame)) = &next {
            let size = frame.data_ref().map_or(0, Buf::remaining);
            this.pacer.progress(size);
            this.metrics.bytes_received.fetch_add(size as u64, Relaxed);
            if this.pacer.received > *this.limit {
                return fail(BodyFault::TooLarge);
            }
        }
        Poll::Ready(next.map(|frame| frame.map_err(Into::into)))
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

pin_project! {
    pub struct ResponseBody {
        #[pin]
        inner: Incoming,
        pacer: Pacer,
        metrics: Arc<Metrics>,
        _lease: Lease,
    }
}

impl ResponseBody {
    pub fn new(inner: Incoming, idle: Duration, metrics: Arc<Metrics>, lease: Lease) -> Self {
        Self {
            inner,
            pacer: Pacer::new(Pace {
                idle,
                grace: idle,
                min_rate: 0,
            }),
            metrics,
            _lease: lease,
        }
    }
}

impl Body for ResponseBody {
    type Data = Bytes;
    type Error = BoxError;

    fn poll_frame(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, BoxError>>> {
        let this = self.project();
        let Poll::Ready(next) = this.inner.poll_frame(cx) else {
            ready!(this.pacer.poll_expired(cx));
            return Poll::Ready(Some(Err("the upstream stopped sending".into())));
        };
        if let Some(Ok(frame)) = &next {
            let size = frame.data_ref().map_or(0, Buf::remaining);
            this.pacer.progress(size);
            this.metrics.bytes_sent.fetch_add(size as u64, Relaxed);
        }
        Poll::Ready(next.map(|frame| frame.map_err(Into::into)))
    }

    fn is_end_stream(&self) -> bool {
        self.inner.is_end_stream()
    }

    fn size_hint(&self) -> SizeHint {
        self.inner.size_hint()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pacer(waited: u64, received: u64) -> Pacer {
        let mut pacer = Pacer::new(Pace {
            idle: Duration::from_secs(15),
            grace: Duration::from_secs(10),
            min_rate: 100,
        });
        pacer.waited = Duration::from_secs(waited);
        pacer.received = received;
        pacer
    }

    #[test]
    fn patience_starts_with_the_grace_period() {
        assert_eq!(pacer(0, 0).patience(), Duration::from_secs(10));
        assert_eq!(pacer(4, 0).patience(), Duration::from_secs(6));
        assert_eq!(pacer(12, 0).patience(), Duration::ZERO);
    }

    #[test]
    fn received_bytes_earn_more_time_up_to_the_idle_limit() {
        assert_eq!(pacer(12, 1500).patience(), Duration::from_secs(3));
        assert_eq!(pacer(12, 1_000_000).patience(), Duration::from_secs(15));
    }

    #[test]
    fn dripping_bytes_does_not_buy_time() {
        assert!(pacer(10, 10).patience().is_zero());
    }

    #[test]
    fn without_a_minimum_rate_only_idle_time_counts() {
        let mut pacer = pacer(500, 1);
        pacer.pace.min_rate = 0;
        assert_eq!(pacer.patience(), Duration::from_secs(15));
    }
}

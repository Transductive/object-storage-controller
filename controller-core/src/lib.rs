//! Periodic execution for object storage controllers.

pub mod telemetry;

use std::{
    future::Future,
    time::{Duration, Instant},
};

use opentelemetry::metrics::{Counter, Histogram, Meter};
use tokio::time::{MissedTickBehavior, interval};
use tokio_util::sync::CancellationToken;

/// Runs one action immediately and schedules later runs at a fixed interval.
/// Runs never overlap. After a slow run, elapsed ticks do not accumulate.
pub struct PeriodicExecutor {
    period: Duration,
    metrics: Option<ExecutorMetrics>,
}

struct ExecutorMetrics {
    completed: Counter<u64>,
    duration: Histogram<f64>,
}

impl PeriodicExecutor {
    pub fn new(period: Duration) -> Option<Self> {
        (!period.is_zero()).then_some(Self {
            period,
            metrics: None,
        })
    }

    pub fn with_metrics(mut self, meter: &Meter) -> Self {
        self.metrics = Some(ExecutorMetrics {
            completed: meter.u64_counter("controller.poll.completed").build(),
            duration: meter
                .f64_histogram("controller.poll.duration")
                .with_unit("s")
                .with_boundaries(vec![
                    0.05, 0.1, 0.25, 0.5, 1., 2.5, 5., 15., 30., 60., 120., 300.,
                ])
                .build(),
        });
        self
    }

    /// Stops admitting runs when cancelled and lets any active action finish.
    pub async fn run<Fut>(self, stop: &CancellationToken, mut action: impl FnMut() -> Fut + Send)
    where
        Fut: Future<Output = ()> + Send,
    {
        let mut ticks = interval(self.period);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Skip);
        loop {
            tokio::select! {
                biased;
                _ = stop.cancelled() => return,
                _ = ticks.tick() => {}
            }
            let started = Instant::now();
            action().await;
            if let Some(metrics) = &self.metrics {
                metrics.completed.add(1, &[]);
                metrics
                    .duration
                    .record(started.elapsed().as_secs_f64(), &[]);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Arc;
    use tokio::{
        sync::{Semaphore, mpsc},
        time::{Instant, advance},
    };

    #[test]
    fn rejects_zero_period() {
        assert!(PeriodicExecutor::new(Duration::ZERO).is_none());
    }

    #[tokio::test(start_paused = true)]
    async fn starts_immediately_and_skips_missed_ticks_without_overlapping() {
        let executor = PeriodicExecutor::new(Duration::from_secs(5)).unwrap();
        let stop = CancellationToken::new();
        let (started, mut runs) = mpsc::unbounded_channel();
        let resume = Arc::new(Semaphore::new(0));
        let task = tokio::spawn({
            let stop = stop.clone();
            let resume = resume.clone();
            async move {
                executor
                    .run(&stop, || async {
                        started.send(Instant::now()).unwrap();
                        resume.acquire().await.unwrap().forget();
                    })
                    .await;
            }
        });

        let first = runs.recv().await.unwrap();
        advance(Duration::from_secs(16)).await;
        assert!(runs.try_recv().is_err());
        resume.add_permits(1);
        assert_eq!(runs.recv().await.unwrap() - first, Duration::from_secs(16));
        resume.add_permits(1);
        tokio::task::yield_now().await;
        advance(Duration::from_secs(1)).await;
        assert!(runs.try_recv().is_err());

        advance(Duration::from_secs(3)).await;
        assert_eq!(runs.recv().await.unwrap() - first, Duration::from_secs(20));
        stop.cancel();
        tokio::task::yield_now().await;
        assert!(!task.is_finished());
        resume.add_permits(1);
        task.await.unwrap();
        assert!(runs.try_recv().is_err());
    }
}

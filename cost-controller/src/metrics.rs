use std::time::Duration;

use opentelemetry::{
    KeyValue,
    metrics::{Counter, Gauge, Histogram, Meter},
};

use crate::wire::BucketStatus;

pub struct CostMetrics {
    polls: Counter<u64>,
    duration: Histogram<f64>,
    estimate: Gauge<f64>,
    estimate_available: Gauge<u64>,
    limit: Gauge<f64>,
    limit_reached: Gauge<u64>,
    observation_time: Gauge<f64>,
    hourly_requests: Gauge<u64>,
    hourly_end: Gauge<u64>,
    hourly_available: Gauge<u64>,
}

impl CostMetrics {
    pub fn new(meter: &Meter) -> Self {
        Self {
            polls: meter.u64_counter("r2.cost.bucket.polls").build(),
            duration: meter
                .f64_histogram("r2.cost.bucket.poll.duration")
                .with_unit("s")
                .with_boundaries(vec![0.05, 0.1, 0.25, 0.5, 1., 2.5, 5., 15., 30., 60., 120.])
                .build(),
            estimate: meter
                .f64_gauge("r2.cost.estimate.usd")
                .with_description("Last usable gross month-to-date estimate in USD")
                .build(),
            estimate_available: meter.u64_gauge("r2.cost.estimate.available").build(),
            limit: meter
                .f64_gauge("r2.cost.limit.usd")
                .with_description("Configured month-to-date estimate limit in USD")
                .build(),
            limit_reached: meter.u64_gauge("r2.cost.limit.reached").build(),
            observation_time: meter
                .f64_gauge("r2.cost.estimate.observed_at")
                .with_unit("s")
                .with_description("Unix time of last usable estimate")
                .build(),
            hourly_requests: meter
                .u64_gauge("r2.bucket.hourly.requests")
                .with_description(
                    "Successful R2 operations reported by Cloudflare in the latest closed hour",
                )
                .build(),
            hourly_end: meter
                .u64_gauge("r2.bucket.hourly.end")
                .with_unit("s")
                .with_description("Unix end of the reported R2 request hour")
                .build(),
            hourly_available: meter.u64_gauge("r2.bucket.hourly.available").build(),
        }
    }

    pub fn record(&self, status: &BucketStatus, duration: Duration) {
        let bucket = KeyValue::new("bucket", status.name.clone());
        self.polls.add(
            1,
            &[
                bucket.clone(),
                KeyValue::new("evaluation", status.evaluation.clone()),
                KeyValue::new("enforcement", status.enforcement.clone()),
            ],
        );
        let attrs = &[bucket];
        let hourly = status
            .hourly_operations
            .as_ref()
            .filter(|_| status.hourly_operations_error.is_none());
        self.hourly_available
            .record(u64::from(hourly.is_some()), attrs);
        if let Some(window) = hourly {
            self.hourly_end
                .record(window.end_unix_seconds as u64, attrs);
            for row in window
                .counts
                .iter()
                .filter(|row| row.hour_unix_seconds + 3600 == window.end_unix_seconds)
            {
                self.hourly_requests.record(
                    row.requests,
                    &[
                        attrs[0].clone(),
                        KeyValue::new("operation", row.operation.clone()),
                    ],
                );
            }
        }
        self.duration.record(duration.as_secs_f64(), attrs);
        if let Some(limit) = status.limit_usd_micros {
            self.limit.record(limit as f64 / 1_000_000.0, attrs);
        }
        let usable = status.usage.as_ref().filter(|sample| sample.fresh);
        self.estimate_available
            .record(u64::from(usable.is_some()), attrs);
        if let Some(sample) = usable {
            self.estimate
                .record(sample.gross_estimate_usd_micros as f64 / 1_000_000.0, attrs);
            if status.limit_usd_micros.is_some() {
                self.limit_reached
                    .record(u64::from(status.evaluation == "limit_reached"), attrs);
            }
            if let Ok(observed_at) = chrono::DateTime::parse_from_rfc3339(&sample.period_end) {
                self.observation_time
                    .record(observed_at.timestamp_millis() as f64 / 1000.0, attrs);
            }
        }
    }
}

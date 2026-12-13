use std::{collections::BTreeMap, sync::Arc, time::Instant};

use chrono::{DateTime, Utc};
use tokio::sync::RwLock;
use tokio_util::sync::CancellationToken;
use tracing::{debug, info, warn};

use crate::{
    billing::estimate,
    cloudflare::Cloudflare,
    config::{Action, Bucket, Config},
    hourly,
    metrics::CostMetrics,
    wire::BucketStatus,
};

pub type Snapshots = Arc<RwLock<BTreeMap<String, BucketStatus>>>;

pub fn snapshots(config: &Config) -> Snapshots {
    let records = config
        .buckets
        .iter()
        .map(|bucket| (bucket.name.clone(), initial_status(bucket)))
        .collect();
    Arc::new(RwLock::new(records))
}

pub async fn poll(
    config: &Config,
    cloudflare: &Cloudflare,
    snapshots: &Snapshots,
    stop: &CancellationToken,
    metrics: &CostMetrics,
) {
    for bucket in &config.buckets {
        if stop.is_cancelled() {
            break;
        }
        let started = Instant::now();
        let now = Utc::now();
        let previous = snapshots
            .read()
            .await
            .get(&bucket.name)
            .and_then(|entry| entry.hourly_operations.clone());
        let end = hourly::end_of_window(now);
        let (mut next, hourly) = tokio::join!(refresh(cloudflare, config, bucket, now), async {
            if previous
                .as_ref()
                .is_some_and(|window| window.end_unix_seconds == end)
            {
                return Ok(None);
            }
            cloudflare
                .hourly_operations(&bucket.name, end)
                .await
                .map(Some)
        });
        match hourly {
            Ok(window) => next.hourly_operations = window.or(previous),
            Err(error) => {
                warn!(bucket = %bucket.name, %error, "R2 hourly operations unavailable");
                next.hourly_operations = previous;
                next.hourly_operations_error = Some(error.to_string());
            }
        }
        metrics.record(&next, started.elapsed());
        debug!(bucket = %bucket.name, evaluation = %next.evaluation, enforcement = %next.enforcement, "R2 cost poll finished");
        snapshots.write().await.insert(bucket.name.clone(), next);
    }
}

fn initial_status(bucket: &Bucket) -> BucketStatus {
    BucketStatus {
        name: bucket.name.clone(),
        action: bucket.action.as_str().into(),
        limit_usd_micros: bucket.limit_usd_micros,
        evaluation: "pending".into(),
        enforcement: "not_required".into(),
        ..Default::default()
    }
}

pub async fn refresh(
    cloudflare: &Cloudflare,
    config: &Config,
    bucket: &Bucket,
    now: DateTime<Utc>,
) -> BucketStatus {
    let mut snapshot = initial_status(bucket);
    snapshot.checked_at = Some(now.to_rfc3339());
    let (analytics, access) = tokio::join!(
        cloudflare.usage(&bucket.name, now),
        cloudflare.public_access(&bucket.name)
    );
    match analytics.and_then(|data| {
        estimate(
            data,
            now,
            config.max_storage_sample_age_seconds,
            config.pricing,
        )
    }) {
        Ok(usage) => {
            snapshot.evaluation = if !usage.fresh {
                "unavailable"
            } else {
                match bucket.limit_usd_micros {
                    None => "no_limit",
                    Some(limit) if usage.gross_estimate_usd_micros >= limit => "limit_reached",
                    Some(_) => "below_limit",
                }
            }
            .into();
            if !usage.fresh {
                snapshot.usage_error = Some("R2 storage samples are stale".into());
            }
            snapshot.usage = Some(usage);
        }
        Err(error) => {
            warn!(bucket = %bucket.name, %error, "R2 usage unavailable");
            snapshot.evaluation = "unavailable".into();
            snapshot.usage_error = Some(error.to_string());
        }
    }
    match access {
        Ok(access) => snapshot.public_access = Some(access),
        Err(error) => {
            warn!(bucket = %bucket.name, %error, "R2 public access unavailable");
            snapshot.access_error = Some(error.to_string());
        }
    }
    if bucket.action == Action::MonitorOnly
        || matches!(snapshot.evaluation.as_str(), "below_limit" | "no_limit")
    {
        return snapshot;
    }
    let Some(access) = snapshot
        .public_access
        .as_ref()
        .filter(|_| snapshot.evaluation == "limit_reached")
    else {
        snapshot.enforcement = "blocked".into();
        return snapshot;
    };
    if !access.has_public_domain() {
        snapshot.enforcement = "already_disabled".into();
        return snapshot;
    }
    if !cloudflare.can_attempt_write() {
        snapshot.enforcement = "blocked".into();
        snapshot.access_error = Some(
            "set CLOUDFLARE_R2_WRITE_TOKEN with R2 Storage Write to enforce the cutoff".into(),
        );
        warn!(bucket = %bucket.name, "R2 budget reached while cutoff credentials are unavailable");
        return snapshot;
    }

    let result = cloudflare.disable_public_access(&bucket.name, access).await;
    match cloudflare.public_access(&bucket.name).await {
        Ok(access) if !access.has_public_domain() => {
            info!(bucket = %bucket.name, "disabled R2 public domain access at the configured limit");
            snapshot.public_access = Some(access);
            snapshot.enforcement = "disabled".into();
        }
        access => {
            if let Err(error) = &result {
                warn!(bucket = %bucket.name, %error, "R2 public domain update failed");
            }
            snapshot.access_error = Some(match &access {
                Ok(_) => result.err().map_or_else(
                    || "one or more public domains remain enabled".into(),
                    |error| error.to_string(),
                ),
                Err(error) => error.to_string(),
            });
            snapshot.public_access = access.ok();
            snapshot.enforcement = "failed".into();
        }
    }
    snapshot
}

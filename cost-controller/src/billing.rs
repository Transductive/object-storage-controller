use std::collections::BTreeMap;

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Datelike, TimeDelta, Utc};
use serde::Deserialize;

use crate::{config::Pricing, wire::UsageEstimate};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Analytics {
    pub r2_operations_adaptive_groups: Vec<OperationRow>,
    pub r2_storage_adaptive_groups: Vec<StorageRow>,
}

#[derive(Deserialize)]
pub struct OperationRow {
    dimensions: OperationDimensions,
    sum: OperationSum,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct OperationDimensions {
    action_type: String,
}

#[derive(Deserialize)]
struct OperationSum {
    requests: u64,
}

#[derive(Deserialize)]
pub struct StorageRow {
    dimensions: StorageDimensions,
    max: StorageMax,
}

#[derive(Deserialize)]
struct StorageDimensions {
    datetime: DateTime<Utc>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StorageMax {
    payload_size: u64,
    metadata_size: u64,
}

pub fn month_start(now: DateTime<Utc>) -> DateTime<Utc> {
    now.date_naive()
        .with_day(1)
        .and_then(|day| day.and_hms_opt(0, 0, 0))
        .expect("valid first day of the current UTC month")
        .and_utc()
}

pub fn estimate(
    analytics: Analytics,
    now: DateTime<Utc>,
    max_sample_age_seconds: u32,
    pricing: Pricing,
) -> Result<UsageEstimate> {
    let start = month_start(now);
    let mut daily_peaks = BTreeMap::<_, u128>::new();
    let mut newest = None;
    for row in analytics.r2_storage_adaptive_groups {
        let time = row.dimensions.datetime;
        ensure!(
            time >= start && time <= now,
            "storage sample outside requested window"
        );
        newest = newest.max(Some(time));
        let bytes = u128::from(row.max.payload_size) + u128::from(row.max.metadata_size);
        let peak = daily_peaks.entry(time.date_naive()).or_default();
        *peak = (*peak).max(bytes);
    }
    let newest = newest.context("no storage samples for this month")?;
    let [mut class_a, mut class_b, mut other] = [0_u64; 3];
    for row in analytics.r2_operations_adaptive_groups {
        let operation = row.dimensions.action_type.to_ascii_lowercase();
        let aggregate = match operation.as_str() {
            "listbuckets"
            | "putbucket"
            | "listobjects"
            | "listobjectsv2"
            | "putobject"
            | "copyobject"
            | "completemultipartupload"
            | "createmultipartupload"
            | "lifecyclestoragetiertransition"
            | "listmultipartuploads"
            | "uploadpart"
            | "uploadpartcopy"
            | "listparts"
            | "putbucketencryption"
            | "putbucketcors"
            | "putbucketlifecycleconfiguration" => &mut class_a,
            "headbucket"
            | "headobject"
            | "getobject"
            | "usagesummary"
            | "getbucketencryption"
            | "getbucketlocation"
            | "getbucketcors"
            | "getbucketlifecycleconfiguration" => &mut class_b,
            "deleteobject" | "deleteobjects" | "deletebucket" | "abortmultipartupload" => continue,
            _ => &mut other,
        };
        *aggregate = aggregate
            .checked_add(row.sum.requests)
            .context("request count overflow")?;
    }

    let storage_cost = cost(
        daily_peaks.values().sum(),
        pricing.storage_gb_month_usd_micros,
        30 * 1_000_000_000,
    )?;
    let class_a_cost = cost(
        u128::from(class_a),
        pricing.class_a_million_usd_micros,
        1_000_000,
    )?;
    let class_b_cost = cost(
        u128::from(class_b),
        pricing.class_b_million_usd_micros,
        1_000_000,
    )?;
    let gross_estimate = storage_cost
        .checked_add(class_a_cost)
        .and_then(|total| total.checked_add(class_b_cost))
        .context("cost overflow")?;
    Ok(UsageEstimate {
        period_start: start.to_rfc3339(),
        period_end: now.to_rfc3339(),
        latest_storage_sample: newest.to_rfc3339(),
        fresh: now - newest <= TimeDelta::seconds(i64::from(max_sample_age_seconds)),
        storage_days_observed: daily_peaks.len().try_into()?,
        class_a_requests: class_a,
        class_b_requests: class_b,
        unclassified_requests: other,
        storage_usd_micros: storage_cost,
        class_a_usd_micros: class_a_cost,
        class_b_usd_micros: class_b_cost,
        gross_estimate_usd_micros: gross_estimate,
    })
}

fn cost(usage: u128, rate: u64, unit: u128) -> Result<u64> {
    usage
        .checked_mul(u128::from(rate))
        .context("cost overflow")?
        .div_ceil(unit)
        .try_into()
        .context("cost does not fit in USD micros")
}

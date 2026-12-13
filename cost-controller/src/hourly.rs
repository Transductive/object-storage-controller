use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use serde::Deserialize;
use std::collections::BTreeMap;

use crate::wire::{HourlyOperation, HourlyOperations};

const HOUR: i64 = 3600;
const HISTORY_HOURS: i64 = 48;
const ANALYTICS_DELAY_SECONDS: i64 = 600;
const OPERATIONS: [&str; 4] = ["GetObject", "HeadObject", "ListObjects", "PutObject"];

#[derive(Deserialize)]
pub struct Row {
    dimensions: Dimensions,
    sum: Sum,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Dimensions {
    datetime_hour: DateTime<Utc>,
    action_type: String,
}

#[derive(Deserialize)]
struct Sum {
    requests: u64,
}

pub fn end_of_window(now: DateTime<Utc>) -> i64 {
    (now.timestamp() - ANALYTICS_DELAY_SECONDS).div_euclid(HOUR) * HOUR
}

pub fn start_of_window(end: i64) -> i64 {
    end - HISTORY_HOURS * HOUR
}

pub fn collect(rows: Vec<Row>, end: i64) -> Result<HourlyOperations> {
    let start = start_of_window(end);
    let mut totals = BTreeMap::<_, u64>::new();
    for row in rows {
        let hour = row.dimensions.datetime_hour.timestamp();
        ensure!(
            hour % HOUR == 0 && (start..end).contains(&hour),
            "hourly operations sample outside the requested window"
        );
        let action = match row.dimensions.action_type.to_ascii_lowercase().as_str() {
            "getobject" => "GetObject",
            "headobject" => "HeadObject",
            "listobjects" | "listobjectsv1" | "listobjectsv2" => "ListObjects",
            "putobject" => "PutObject",
            _ => continue,
        };
        let count = totals.entry((hour, action)).or_default();
        *count = count
            .checked_add(row.sum.requests)
            .context("hourly operations count overflow")?;
    }
    let counts = (start..end)
        .step_by(HOUR as usize)
        .flat_map(|hour| OPERATIONS.into_iter().map(move |action| (hour, action)))
        .map(|(hour, action)| HourlyOperation {
            hour_unix_seconds: hour,
            operation: action.into(),
            requests: totals.get(&(hour, action)).copied().unwrap_or(0),
        })
        .collect();
    Ok(HourlyOperations {
        start_unix_seconds: start,
        end_unix_seconds: end,
        counts,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn aggregates_list_aliases_and_fills_empty_hours() -> Result<()> {
        let now = "2026-12-13T22:09:00Z".parse::<DateTime<Utc>>()?;
        let end = end_of_window(now);
        let hour = DateTime::from_timestamp(end - HOUR, 0)
            .unwrap()
            .to_rfc3339();
        let row = |operation, requests| {
            json!({
                "dimensions": {"datetimeHour": hour, "actionType": operation}, "sum": {"requests": requests}
            })
        };
        let data = collect(
            serde_json::from_value(json!([
                row("ListObjects", 2),
                row("ListObjectsV2", 3),
                row("HeadObject", 1),
                row("DeleteObject", 12)
            ]))?,
            end,
        )?;
        assert_eq!(data.counts.len(), 48 * 4);
        let last = &data.counts[data.counts.len() - 4..];
        assert_eq!(
            last.iter().map(|row| row.requests).collect::<Vec<_>>(),
            [0, 1, 5, 0]
        );
        assert!(data.counts.iter().all(|row| row.hour_unix_seconds < end));
        Ok(())
    }
}

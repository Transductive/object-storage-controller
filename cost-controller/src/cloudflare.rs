use std::time::{Duration, Instant};

use anyhow::{Context, Result, ensure};
use chrono::{DateTime, Utc};
use opentelemetry::{
    KeyValue,
    metrics::{Counter, Histogram, Meter},
};
use reqwest::{Client, Method, RequestBuilder, Url, header::HeaderValue, redirect::Policy};
use serde::{Deserialize, de::DeserializeOwned};
use serde_json::json;

use crate::{
    billing::{Analytics, month_start},
    hourly,
    wire::{CustomDomain, HourlyOperations, PublicAccess},
};

const BASE: &str = "https://api.cloudflare.com/client/v4/";
const ROW_LIMIT: usize = 10_000;

const USAGE_QUERY: &str = r#"
query BucketUsage($account: string!, $bucket: string!, $start: Time!, $end: Time!) {
  viewer {
    accounts(filter: { accountTag: $account }) {
      r2OperationsAdaptiveGroups(limit: 10000, filter: {
        bucketName: $bucket, datetime_geq: $start, datetime_leq: $end, actionStatus: "success"
      }) {
        dimensions { actionType }
        sum { requests }
      }
      r2StorageAdaptiveGroups(limit: 10000, filter: {
        bucketName: $bucket, datetime_geq: $start, datetime_leq: $end
      }, orderBy: [datetime_DESC]) {
        dimensions { datetime }
        max { payloadSize metadataSize }
      }
    }
  }
}
"#;

const HOURLY_QUERY: &str = r#"
query BucketHourlyOperations($account: string!, $bucket: string!, $start: Time!, $end: Time!) {
  viewer {
    accounts(filter: { accountTag: $account }) {
      r2OperationsAdaptiveGroups(limit: 10000, filter: {
        bucketName: $bucket, datetime_geq: $start, datetime_lt: $end, actionStatus: "success"
      }) {
        dimensions { datetimeHour actionType }
        sum { requests }
      }
    }
  }
}
"#;

pub struct Cloudflare {
    client: Client,
    base: Url,
    account: String,
    read: HeaderValue,
    write: Option<HeaderValue>,
    metrics: Option<CloudflareMetrics>,
}

struct CloudflareMetrics {
    requests: Counter<u64>,
    duration: Histogram<f64>,
}

#[derive(Deserialize)]
struct GraphqlResponse<T> {
    data: Option<GraphqlData<T>>,
    errors: Option<Vec<serde::de::IgnoredAny>>,
}

#[derive(Deserialize)]
struct GraphqlData<T> {
    viewer: Viewer<T>,
}

#[derive(Deserialize)]
struct Viewer<T> {
    accounts: Vec<T>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HourlyAnalytics {
    r2_operations_adaptive_groups: Vec<hourly::Row>,
}

#[derive(Deserialize)]
struct CfResponse<T> {
    success: bool,
    result: Option<T>,
}

#[derive(Deserialize)]
struct ManagedDomain {
    enabled: bool,
}

#[derive(Deserialize)]
struct CustomDomains {
    domains: Vec<CustomDomain>,
}

impl Cloudflare {
    pub fn from_env(account: String, has_actions: bool) -> Result<Self> {
        let token = std::env::var("CLOUDFLARE_API_TOKEN")
            .context("set CLOUDFLARE_API_TOKEN to a Cloudflare API bearer token")?;
        let mut client = Self::new(BASE.parse()?, account, &token, None)?;
        if has_actions {
            client.write = match std::env::var("CLOUDFLARE_R2_WRITE_TOKEN") {
                Ok(value) => authorization(&value).ok(),
                Err(_) => None,
            };
            if client.write.is_none() {
                tracing::warn!(
                    "CLOUDFLARE_R2_WRITE_TOKEN is missing or invalid. R2 usage monitoring remains available"
                );
            }
        }
        Ok(client)
    }

    pub(crate) fn new(base: Url, account: String, read: &str, write: Option<&str>) -> Result<Self> {
        let client = Client::builder()
            .timeout(Duration::from_secs(15))
            .connect_timeout(Duration::from_secs(5))
            .redirect(Policy::none())
            .build()?;
        Ok(Self {
            client,
            base,
            account,
            read: authorization(read)?,
            write: write.map(authorization).transpose()?,
            metrics: None,
        })
    }

    pub fn can_attempt_write(&self) -> bool {
        self.write.is_some()
    }

    pub fn with_metrics(mut self, meter: &Meter) -> Self {
        self.metrics = Some(CloudflareMetrics {
            requests: meter.u64_counter("r2.cloudflare.requests").build(),
            duration: meter
                .f64_histogram("r2.cloudflare.request.duration")
                .with_unit("s")
                .with_boundaries(vec![0.05, 0.1, 0.25, 0.5, 1., 2.5, 5., 10., 15.])
                .build(),
        });
        self
    }

    pub async fn usage(&self, bucket: &str, now: DateTime<Utc>) -> Result<Analytics> {
        let account: Analytics = self
            .analytics("analytics", USAGE_QUERY, bucket, month_start(now), now)
            .await?;
        ensure!(
            account.r2_operations_adaptive_groups.len() < ROW_LIMIT
                && account.r2_storage_adaptive_groups.len() < ROW_LIMIT,
            "R2 analytics reached its row limit"
        );
        Ok(account)
    }

    pub async fn hourly_operations(&self, bucket: &str, end: i64) -> Result<HourlyOperations> {
        let timestamp = |value| DateTime::from_timestamp(value, 0).context("invalid hourly window");
        let account: HourlyAnalytics = self
            .analytics(
                "analytics.hourly",
                HOURLY_QUERY,
                bucket,
                timestamp(hourly::start_of_window(end))?,
                timestamp(end)?,
            )
            .await?;
        ensure!(
            account.r2_operations_adaptive_groups.len() < ROW_LIMIT,
            "hourly R2 analytics reached its row limit"
        );
        hourly::collect(account.r2_operations_adaptive_groups, end)
    }

    async fn analytics<T: DeserializeOwned>(
        &self,
        operation: &'static str,
        query: &str,
        bucket: &str,
        start: DateTime<Utc>,
        end: DateTime<Utc>,
    ) -> Result<T> {
        let request = self
            .client
            .post(self.base.join("graphql")?)
            .header(reqwest::header::AUTHORIZATION, &self.read)
            .json(&json!({ "query": query, "variables": {
                "account": self.account, "bucket": bucket, "start": start.to_rfc3339(),
                "end": end.to_rfc3339(),
            } }));
        let response = self
            .send(operation, request)
            .await
            .context("could not query R2 analytics")?;
        let response: GraphqlResponse<T> = decode(response).await?;
        ensure!(
            response.errors.is_none_or(|errors| errors.is_empty()),
            "R2 analytics rejected the query"
        );
        let mut accounts = response
            .data
            .context("R2 analytics returned no data")?
            .viewer
            .accounts;
        ensure!(
            accounts.len() == 1,
            "R2 analytics did not return the configured account"
        );
        Ok(accounts.pop().expect("exactly one analytics account"))
    }

    pub async fn public_access(&self, bucket: &str) -> Result<PublicAccess> {
        let (managed, custom) = tokio::try_join!(
            self.domain_request::<ManagedDomain>(Method::GET, bucket, &["managed"], "managed.read"),
            self.domain_request::<CustomDomains>(Method::GET, bucket, &["custom"], "custom.read"),
        )?;
        let mut custom_domains = custom.domains;
        custom_domains.sort_by(|left, right| left.domain.cmp(&right.domain));
        Ok(PublicAccess {
            managed_enabled: managed.enabled,
            custom_domains,
        })
    }

    pub async fn disable_public_access(&self, bucket: &str, access: &PublicAccess) -> Result<()> {
        let mut failure = None;
        if access.managed_enabled {
            failure = self
                .domain_request::<serde::de::IgnoredAny>(
                    Method::PUT,
                    bucket,
                    &["managed"],
                    "managed.disable",
                )
                .await
                .err();
        }
        for domain in access.custom_domains.iter().filter(|domain| domain.enabled) {
            if let Err(error) = self
                .domain_request::<serde::de::IgnoredAny>(
                    Method::PUT,
                    bucket,
                    &["custom", &domain.domain],
                    "custom.disable",
                )
                .await
            {
                failure.get_or_insert(error);
            }
        }
        failure.map_or(Ok(()), Err)
    }

    async fn domain_request<T: DeserializeOwned>(
        &self,
        method: Method,
        bucket: &str,
        tail: &[&str],
        operation: &'static str,
    ) -> Result<T> {
        let mut url = self.base.clone();
        url.path_segments_mut()
            .expect("Cloudflare API has a hierarchical URL")
            .pop_if_empty()
            .extend([
                "accounts",
                &self.account,
                "r2",
                "buckets",
                bucket,
                "domains",
            ])
            .extend(tail);
        let request = if method == Method::PUT {
            self.client
                .put(url)
                .header(
                    reqwest::header::AUTHORIZATION,
                    self.write
                        .as_ref()
                        .context("R2 write credentials are unavailable")?,
                )
                .json(&json!({ "enabled": false }))
        } else {
            self.client
                .get(url)
                .header(reqwest::header::AUTHORIZATION, &self.read)
        };
        let result = self
            .send(operation, request)
            .await
            .context("could not reach the R2 domain API")?;
        let status = result.status();
        if method == Method::PUT && matches!(status.as_u16(), 401 | 403) {
            anyhow::bail!(
                "Cloudflare returned HTTP {status} for R2 {operation}. Check Workers R2 Storage Write on CLOUDFLARE_R2_WRITE_TOKEN"
            );
        }
        let response: CfResponse<T> = decode(result)
            .await
            .with_context(|| format!("R2 {operation} failed"))?;
        ensure!(
            response.success,
            "Cloudflare rejected the R2 domain request"
        );
        response.result.context("R2 domain response had no result")
    }

    async fn send(
        &self,
        operation: &'static str,
        request: RequestBuilder,
    ) -> Result<reqwest::Response, reqwest::Error> {
        let started = Instant::now();
        let result = request.send().await;
        if let Some(metrics) = &self.metrics {
            let status = result
                .as_ref()
                .map_or(0, |response| i64::from(response.status().as_u16()));
            let labels = &[
                KeyValue::new("operation", operation),
                KeyValue::new("http.response.status_code", status),
            ];
            metrics.requests.add(1, labels);
            metrics
                .duration
                .record(started.elapsed().as_secs_f64(), labels);
        }
        result
    }
}

fn authorization(token: &str) -> Result<HeaderValue> {
    let token = token.trim();
    ensure!(
        !token.is_empty() && !token.bytes().any(|byte| byte.is_ascii_whitespace()),
        "invalid Cloudflare API token"
    );
    let mut value = HeaderValue::from_str(&format!("Bearer {token}"))
        .context("invalid Cloudflare API token")?;
    value.set_sensitive(true);
    Ok(value)
}

async fn decode<T: DeserializeOwned>(response: reqwest::Response) -> Result<T> {
    ensure!(
        response.status().is_success(),
        "Cloudflare returned HTTP {}",
        response.status()
    );
    response
        .json()
        .await
        .context("invalid Cloudflare JSON response")
}

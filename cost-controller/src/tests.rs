use std::{
    sync::{Arc, Mutex},
    time::Duration,
};

use anyhow::{Context, Result};
use axum::{
    Json, Router,
    extract::{Path, State},
    http::{HeaderMap, Method, StatusCode},
    response::{IntoResponse, Response},
    routing::{any, post},
};
use chrono::{DateTime, Utc};
use object_storage_controller::{PeriodicExecutor, telemetry::Telemetry};
use serde_json::{Value, json};
use tokio::{net::TcpListener, sync::mpsc};
use tokio_util::sync::CancellationToken;

use crate::{
    api,
    cloudflare::Cloudflare,
    config::{Action, Config},
    metrics::CostMetrics,
    poller,
    wire::{
        BucketStatus, GetBucketRequest, HourlyOperation, HourlyOperations, ListBucketsRequest,
        UsageEstimate, r2_controller_client::R2ControllerClient,
    },
};

const EXAMPLE: &str = include_str!("../controller.example.toml");
const BUCKET: &str = "example-catalog";

struct MockR2 {
    managed_enabled: bool,
    custom_enabled: bool,
    fail_custom_once: bool,
    stale: bool,
    analytics_rejected: bool,
    writes_denied: bool,
    writes: Vec<String>,
}

type Mock = Arc<Mutex<MockR2>>;

fn now() -> DateTime<Utc> {
    "2026-12-13T12:00:00Z".parse().unwrap()
}

#[test]
fn config_requires_a_positive_limit_for_actions_and_rejects_duplicates() -> Result<()> {
    assert!(!Config::parse(EXAMPLE)?.has_actions());
    let enforcement = EXAMPLE.replace("monitor_only", "disable_public_access");
    assert!(Config::parse(&enforcement)?.has_actions());
    assert!(Config::parse(&enforcement.replace("limit_usd_micros = 25000000", "")).is_err());
    assert!(Config::parse(&EXAMPLE.replace("25000000", "0")).is_err());
    assert!(Config::parse(&format!("{EXAMPLE}\n[[buckets]]\nname = \"{BUCKET}\"\n")).is_err());
    Ok(())
}

#[tokio::test]
async fn integrates_scoped_analytics_and_resumes_partial_cutoffs() -> Result<()> {
    let mut config = Config::parse(EXAMPLE)?;
    let mock = Arc::new(Mutex::new(MockR2 {
        managed_enabled: true,
        custom_enabled: true,
        fail_custom_once: true,
        stale: false,
        analytics_rejected: false,
        writes_denied: false,
        writes: Vec::new(),
    }));
    let server = Router::new()
        .route("/client/v4/graphql", post(analytics))
        .route(
            "/client/v4/accounts/{account}/r2/buckets/{bucket}/domains/{*path}",
            any(domains),
        )
        .with_state(mock.clone());
    let (address, task) = serve(server).await?;
    let cloudflare = Cloudflare::new(
        format!("http://{address}/client/v4/").parse()?,
        config.account_id.clone(),
        "read",
        Some("write"),
    )?;

    config.buckets[0].limit_usd_micros = Some(4_862_000);
    let snapshot = poller::refresh(&cloudflare, &config, &config.buckets[0], now()).await;
    assert_eq!(snapshot.evaluation, "limit_reached");
    assert_eq!(snapshot.enforcement, "not_required");
    let usage = snapshot.usage.unwrap();
    assert_eq!(usage.gross_estimate_usd_micros, 4_862_000);
    assert_eq!(usage.storage_days_observed, 2);
    assert_eq!(usage.storage_usd_micros, 2000);
    assert_eq!(usage.unclassified_requests, 17);
    assert!(mock.lock().unwrap().writes.is_empty());

    config.buckets[0].action = Action::DisablePublicAccess;
    let read_only = Cloudflare::new(
        format!("http://{address}/client/v4/").parse()?,
        config.account_id.clone(),
        "read",
        None,
    )?;
    let snapshot = poller::refresh(&read_only, &config, &config.buckets[0], now()).await;
    assert_eq!(snapshot.evaluation, "limit_reached");
    assert_eq!(snapshot.enforcement, "blocked");
    assert!(snapshot.public_access.unwrap().has_public_domain());
    assert!(mock.lock().unwrap().writes.is_empty());

    mock.lock().unwrap().writes_denied = true;
    let snapshot = poller::refresh(&cloudflare, &config, &config.buckets[0], now()).await;
    assert_eq!(snapshot.enforcement, "failed");
    assert!(
        snapshot
            .access_error
            .unwrap()
            .contains("Workers R2 Storage Write")
    );
    assert!(snapshot.public_access.unwrap().has_public_domain());
    assert!(mock.lock().unwrap().writes.is_empty());
    mock.lock().unwrap().writes_denied = false;

    mock.lock().unwrap().stale = true;
    let snapshot = poller::refresh(&cloudflare, &config, &config.buckets[0], now()).await;
    assert_eq!(snapshot.enforcement, "blocked");
    assert!(!snapshot.usage.unwrap().fresh);
    assert!(mock.lock().unwrap().writes.is_empty());
    mock.lock().unwrap().stale = false;
    mock.lock().unwrap().analytics_rejected = true;
    let snapshot = poller::refresh(&cloudflare, &config, &config.buckets[0], now()).await;
    assert_eq!(snapshot.enforcement, "blocked");
    assert!(snapshot.usage.is_none());
    assert!(mock.lock().unwrap().writes.is_empty());
    mock.lock().unwrap().analytics_rejected = false;

    let snapshot = poller::refresh(&cloudflare, &config, &config.buckets[0], now()).await;
    assert_eq!(snapshot.enforcement, "failed");
    assert!(snapshot.public_access.unwrap().has_public_domain());
    let snapshot = poller::refresh(&cloudflare, &config, &config.buckets[0], now()).await;
    assert_eq!(snapshot.enforcement, "disabled");
    assert!(!snapshot.public_access.unwrap().has_public_domain());
    let snapshot = poller::refresh(&cloudflare, &config, &config.buckets[0], now()).await;
    assert_eq!(snapshot.enforcement, "already_disabled");
    assert_eq!(
        mock.lock().unwrap().writes,
        [
            "managed",
            "custom/assets.example.org",
            "custom/assets.example.org"
        ]
    );
    task.abort();
    Ok(())
}

#[tokio::test]
async fn rest_and_grpc_read_the_same_records_and_hide_unconfigured_buckets() -> Result<()> {
    let config = Config::parse(EXAMPLE)?;
    let (address, task) = serve(api::router(poller::snapshots(&config), None)).await?;
    let base = format!("http://{address}");
    let http = reqwest::Client::new();
    let rest: Value = http
        .get(format!("{base}/v1/buckets"))
        .send()
        .await?
        .error_for_status()?
        .json()
        .await?;
    assert_eq!(rest["buckets"][0]["evaluation"], "pending");
    assert!(rest["buckets"][0]["checked_at"].is_null());
    assert_eq!(
        http.get(format!("{base}/v1/buckets/unconfigured"))
            .send()
            .await?
            .status(),
        StatusCode::NOT_FOUND
    );
    assert_eq!(
        http.post(format!("{base}/v1/buckets/{BUCKET}"))
            .send()
            .await?
            .status(),
        StatusCode::METHOD_NOT_ALLOWED
    );
    assert!(
        http.get(format!("{base}/openapi.yaml"))
            .send()
            .await?
            .error_for_status()?
            .text()
            .await?
            .contains("/v1/buckets/{name}")
    );
    let mut grpc = R2ControllerClient::connect(base).await?;
    let buckets = grpc.list_buckets(ListBucketsRequest {}).await?.into_inner();
    assert_eq!(serde_json::to_value(&buckets)?, rest);
    assert_eq!(
        grpc.get_bucket(GetBucketRequest {
            name: BUCKET.into()
        })
        .await?
        .into_inner(),
        buckets.buckets[0]
    );
    assert_eq!(
        grpc.get_bucket(GetBucketRequest {
            name: "unconfigured".into()
        })
        .await
        .unwrap_err()
        .code(),
        tonic::Code::NotFound
    );
    task.abort();
    Ok(())
}

async fn serve(router: Router) -> Result<(std::net::SocketAddr, tokio::task::JoinHandle<()>)> {
    let socket = TcpListener::bind("127.0.0.1:0").await?;
    let address = socket.local_addr()?;
    let task = tokio::spawn(async { axum::serve(socket, router).await.unwrap() });
    Ok((address, task))
}

async fn analytics(
    State(mock): State<Mock>,
    headers: HeaderMap,
    Json(request): Json<Value>,
) -> Json<Value> {
    assert_eq!(headers["authorization"], "Bearer read");
    assert_eq!(request["variables"]["bucket"], BUCKET);
    assert_eq!(
        request["variables"]["account"],
        "00000000000000000000000000000000"
    );
    assert_eq!(request["variables"]["start"], "2026-12-01T00:00:00+00:00");
    assert!(
        request["query"]
            .as_str()
            .unwrap()
            .contains("actionStatus: \"success\"")
    );
    let state = mock.lock().unwrap();
    let latest = if state.stale {
        "2026-12-13T08:00:00Z"
    } else {
        "2026-12-13T11:55:00Z"
    };
    let operation = |name, requests| json!({ "dimensions": { "actionType": name }, "sum": { "requests": requests } });
    let storage = |when, bytes| json!({ "dimensions": { "datetime": when }, "max": { "payloadSize": bytes, "metadataSize": 0 } });
    let mut response = json!({"data":{"viewer":{"accounts":[{
        "r2OperationsAdaptiveGroups": [operation("PutObject", 1_000_000), operation("GetObject", 1_000_000), operation("FutureAction", 17), operation("DeleteObject", 500)],
        "r2StorageAdaptiveGroups": [storage("2026-12-12T10:00:00Z", 1_000_000_000_i64), storage("2026-12-12T12:00:00Z", 2_000_000_000), storage(latest, 2_000_000_000)],
    }]}}});
    if state.analytics_rejected {
        response["errors"] = json!([{"message": "partial result"}]);
    }
    Json(response)
}

async fn domains(
    State(mock): State<Mock>,
    Path((account, bucket, path)): Path<(String, String, String)>,
    method: Method,
    headers: HeaderMap,
    body: axum::body::Bytes,
) -> Response {
    assert_eq!(account, "00000000000000000000000000000000");
    assert_eq!(bucket, BUCKET);
    let mut state = mock.lock().unwrap();
    let result = match (method, path.as_str()) {
        (Method::GET, "managed") => json!({"enabled": state.managed_enabled}),
        (Method::GET, "custom") => json!({"domains": [
            {"domain":"assets.example.org", "enabled": state.custom_enabled},
            {"domain":"disabled.example.org", "enabled": false},
        ]}),
        (Method::PUT, "managed" | "custom/assets.example.org") => {
            assert_eq!(headers["authorization"], "Bearer write");
            assert_eq!(
                serde_json::from_slice::<Value>(&body).unwrap(),
                json!({"enabled":false})
            );
            if state.writes_denied {
                return StatusCode::FORBIDDEN.into_response();
            }
            state.writes.push(path.clone());
            if path == "managed" {
                state.managed_enabled = false;
            } else if std::mem::take(&mut state.fail_custom_once) {
                return StatusCode::BAD_GATEWAY.into_response();
            } else {
                state.custom_enabled = false;
            }
            return Json(json!({"success":true,"result":{"enabled":false}})).into_response();
        }
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    assert_eq!(headers["authorization"], "Bearer read");
    Json(json!({"success":true,"result":result})).into_response()
}

#[tokio::test]
async fn one_poll_is_visible_to_prometheus_and_otlp() -> Result<()> {
    let (sent, mut received) = mpsc::unbounded_channel();
    let collector = Router::new().route(
        "/v1/metrics",
        post(move |headers: HeaderMap, body: axum::body::Bytes| {
            let sent = sent.clone();
            async move {
                sent.send((headers, body)).unwrap();
                StatusCode::OK
            }
        }),
    );
    let (collector, collector_task) = serve(collector).await?;
    let mut config = Config::parse(EXAMPLE)?;
    config.telemetry.otlp.enabled = Some(true);
    config.telemetry.otlp.endpoint = Some(format!("http://{collector}/v1/metrics"));
    let settings = config.telemetry.resolve()?;
    let telemetry = tokio::task::spawn_blocking(move || {
        Telemetry::new(settings, "r2-cost-controller-test", "0.1.0")
    })
    .await??;
    let meter = telemetry.meter("r2-cost-controller-test");
    let cost = CostMetrics::new(&meter);
    let stop = CancellationToken::new();
    PeriodicExecutor::new(Duration::from_secs(60))
        .unwrap()
        .with_metrics(&meter)
        .run(&stop, || async {
            cost.record(
                &BucketStatus {
                    name: BUCKET.into(),
                    evaluation: "below_limit".into(),
                    enforcement: "not_required".into(),
                    usage: Some(UsageEstimate {
                        fresh: true,
                        gross_estimate_usd_micros: 1_250_000,
                        period_end: now().to_rfc3339(),
                        ..Default::default()
                    }),
                    hourly_operations: Some(HourlyOperations {
                        end_unix_seconds: 7200,
                        counts: vec![HourlyOperation {
                            hour_unix_seconds: 3600,
                            operation: "GetObject".into(),
                            requests: 23,
                        }],
                        ..Default::default()
                    }),
                    ..Default::default()
                },
                Duration::from_millis(25),
            );
            stop.cancel();
        })
        .await;

    let (api_address, api_task) =
        serve(api::router(poller::snapshots(&config), Some(&telemetry))).await?;
    let client = reqwest::Client::new();
    client
        .get(format!("http://{api_address}/v1/buckets/{BUCKET}"))
        .send()
        .await?
        .error_for_status()?;
    let response = client
        .get(format!("http://{api_address}/metrics"))
        .send()
        .await?
        .error_for_status()?;
    assert!(
        response.headers()["content-type"]
            .to_str()?
            .starts_with("text/plain")
    );
    let scrape = response.text().await?;
    for metric in [
        "r2_cost_bucket_polls_total",
        "r2_cost_estimate_available",
        "controller_poll_completed_total",
        "process_uptime_seconds",
        "controller_api_requests_total",
        "r2_bucket_hourly_requests",
    ] {
        assert!(scrape.contains(metric), "missing {metric}");
    }
    assert!(
        scrape
            .lines()
            .any(|line| line.starts_with("r2_cost_estimate_usd{") && line.ends_with(" 1.25"))
    );
    assert!(
        scrape
            .lines()
            .any(|line| line.starts_with("r2_bucket_hourly_requests{")
                && line.contains("operation=\"GetObject\"")
                && line.ends_with(" 23"))
    );

    tokio::task::spawn_blocking(move || {
        telemetry.flush()?;
        telemetry.shutdown()
    })
    .await??;
    let (headers, body) = tokio::time::timeout(Duration::from_secs(5), received.recv())
        .await?
        .context("missing OTLP push")?;
    assert_eq!(headers["content-type"], "application/x-protobuf");
    let wire = String::from_utf8_lossy(&body);
    assert!(wire.contains("r2.cost.estimate.usd") && wire.contains("controller.poll.completed"));
    api_task.abort();
    collector_task.abort();
    Ok(())
}

use std::time::Instant;

use axum::{
    Json, Router,
    extract::{Path, Request as HttpRequest, State},
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use object_storage_controller::telemetry::Telemetry;
use opentelemetry::KeyValue;
use tonic::{Request, Response as GrpcResponse, Status, service::Routes};

use crate::{
    poller::Snapshots,
    wire::{
        BucketStatus, GetBucketRequest, ListBucketsRequest, ListBucketsResponse,
        r2_controller_server::{R2Controller, R2ControllerServer},
    },
};

#[derive(Clone)]
struct ReadApi {
    snapshots: Snapshots,
}

impl ReadApi {
    async fn list(&self) -> ListBucketsResponse {
        ListBucketsResponse {
            buckets: self.snapshots.read().await.values().cloned().collect(),
        }
    }

    async fn bucket(&self, name: &str) -> Option<BucketStatus> {
        self.snapshots.read().await.get(name).cloned()
    }
}

#[tonic::async_trait]
impl R2Controller for ReadApi {
    async fn list_buckets(
        &self,
        _: Request<ListBucketsRequest>,
    ) -> Result<GrpcResponse<ListBucketsResponse>, Status> {
        Ok(GrpcResponse::new(self.list().await))
    }

    async fn get_bucket(
        &self,
        request: Request<GetBucketRequest>,
    ) -> Result<GrpcResponse<BucketStatus>, Status> {
        self.bucket(&request.into_inner().name)
            .await
            .map(GrpcResponse::new)
            .ok_or_else(|| Status::not_found("bucket not configured"))
    }
}

pub fn router(snapshots: Snapshots, telemetry: Option<&Telemetry>) -> Router {
    let api = ReadApi { snapshots };
    let grpc = Routes::new(R2ControllerServer::new(api.clone()).max_decoding_message_size(4096))
        .into_axum_router();
    let mut router = Router::new()
        .route("/healthz", get(|| async { StatusCode::NO_CONTENT }))
        .route(
            "/openapi.yaml",
            get(|| async {
                (
                    [(header::CONTENT_TYPE, "application/yaml")],
                    include_str!("../openapi.yaml"),
                )
            }),
        )
        .route(
            "/v1/buckets",
            get(|State(api): State<ReadApi>| async move { Json(api.list().await) }),
        )
        .route("/v1/buckets/{name}", get(bucket))
        .with_state(api)
        .merge(grpc);
    if let Some(telemetry) = telemetry {
        let meter = telemetry.meter("r2-cost-controller");
        let requests = meter.u64_counter("controller.api.requests").build();
        let duration = meter
            .f64_histogram("http.server.request.duration")
            .with_unit("s")
            .with_boundaries(vec![
                0.001, 0.005, 0.01, 0.025, 0.05, 0.1, 0.25, 0.5, 1., 2.5, 5.,
            ])
            .build();
        router = router.layer(axum::middleware::from_fn(
            move |request: HttpRequest, next: axum::middleware::Next| {
                let requests = requests.clone();
                let duration = duration.clone();
                async move {
                    let route = match request.uri().path() {
                        "/v1/buckets" => "/v1/buckets",
                        path if path.starts_with("/v1/buckets/") => "/v1/buckets/{name}",
                        "/transductive.r2controller.v1.R2Controller/ListBuckets" => {
                            "grpc.ListBuckets"
                        }
                        "/transductive.r2controller.v1.R2Controller/GetBucket" => "grpc.GetBucket",
                        _ => return next.run(request).await,
                    };
                    let started = Instant::now();
                    let response = next.run(request).await;
                    let labels = &[
                        KeyValue::new("http.route", route),
                        KeyValue::new(
                            "http.response.status_code",
                            i64::from(response.status().as_u16()),
                        ),
                    ];
                    requests.add(1, labels);
                    duration.record(started.elapsed().as_secs_f64(), labels);
                    response
                }
            },
        ));
        if let Some(exporter) = telemetry.prometheus() {
            router = router.route(
                "/metrics",
                get(move || async move {
                    match tokio::task::spawn_blocking(move || exporter.scrape()).await {
                        Ok(Ok((content_type, body))) => {
                            ([(header::CONTENT_TYPE, content_type)], body).into_response()
                        }
                        _ => (
                            StatusCode::INTERNAL_SERVER_ERROR,
                            "metrics collection failed",
                        )
                            .into_response(),
                    }
                }),
            );
        }
    }
    router.layer(axum::middleware::map_response(
        |mut response: Response| async move {
            response.headers_mut().insert(
                header::CACHE_CONTROL,
                header::HeaderValue::from_static("no-store"),
            );
            response
        },
    ))
}

async fn bucket(State(api): State<ReadApi>, Path(name): Path<String>) -> Response {
    match api.bucket(&name).await {
        Some(bucket) => Json(bucket).into_response(),
        None => (
            StatusCode::NOT_FOUND,
            Json(serde_json::json!({"error":"bucket not configured"})),
        )
            .into_response(),
    }
}

# Contributing

## Pull requests

Open a pull request against `main` for every change. Direct pushes are blocked.
Resolve review conversations and keep your branch current. The `Build checks`
job checks the change classification. Documentation-only changes skip compilation.
Site changes have separate static checks. Other changes must pass on Linux,
Windows and macOS.

[@MarquisC](https://github.com/MarquisC) reviews changes as the code owner.
Only @MarquisC can override review or CI requirements on a pull request.
Merges use squash.

Report vulnerabilities through the [private reporting process](SECURITY.md).

## Develop locally

Run `mise install` from the repository root to install the pinned Rust toolchain. Use the same checks as GitHub Actions before opening a pull request.

```sh
mise run lint
mise run build
mise run test
```

The shared executor runs its first pass immediately, then runs one pass at a time, skips missed ticks, and lets an active pass finish during shutdown. The Cloudflare R2 controller supplies the bucket policies, credentials, rates, and read API.

## Run the R2 cost controller

Copy [controller.example.toml](cost-controller/controller.example.toml) to `controller.toml`. Set your Cloudflare account ID, Standard-tier rates and bucket names. The example monitors one bucket and reports whether the configured limit has been reached.

On Windows, native builds require the Visual C++ Build Tools. The Docker build also runs on Docker Desktop with Linux containers.

```sh
cargo run --locked -p cost-controller -- --config controller.toml --check-config
cargo run --locked -p cost-controller -- --config controller.toml
```

Provide `CLOUDFLARE_API_TOKEN` through the environment or your deployment’s secret store. Give it Account Analytics Read and Workers R2 Storage Read for the target account. To enforce a cutoff, provide `CLOUDFLARE_R2_WRITE_TOKEN` with Workers R2 Storage Write. Cutoffs with a missing write token are blocked. If Cloudflare rejects a write, the controller logs the error, exposes the enforcement result, and continues polling and serving snapshots. The controller only queries and acts on configured buckets.

The first poll starts immediately. By default, subsequent polls run every five minutes. REST and gRPC share port `8096` and bind to loopback by default. Keep the read API on a private network if you bind to a non-loopback address.

```sh
curl http://127.0.0.1:8096/v1/buckets/example-catalog
grpcurl -plaintext -import-path cost-controller/proto -proto r2_controller.proto \
  -d '{"name":"example-catalog"}' 127.0.0.1:8096 transductive.r2controller.v1.R2Controller/GetBucket
```

The [REST OpenAPI specification](cost-controller/openapi.yaml) is also served at `/openapi.yaml`. The [protobuf contract](cost-controller/proto/r2_controller.proto) defines the matching gRPC methods. Read requests return the last poll’s snapshot. An unconfigured bucket receives HTTP 404 or gRPC `NOT_FOUND`.

## Smoke test

Run `--check-config` first to validate TOML and the effective telemetry settings without network calls. With the read token in the environment, run:

```sh
cargo run --locked -p cost-controller -- --config controller.toml --smoke
```

The smoke test checks R2 Analytics and public-domain reads separately for every configured bucket. It identifies a missing or invalid token, incorrect account or bucket, denied reads, and stale or missing storage samples. It exits with a nonzero status if any check fails. The smoke test only loads the read token, even for buckets with a configured cutoff.

On Windows with Docker Desktop, [build the local image](#build-with-docker), then pass the token from a masked PowerShell prompt.

```powershell
$configPath = (Resolve-Path controller.toml).Path
$env:CLOUDFLARE_API_TOKEN = Read-Host -MaskInput 'Cloudflare read token'
try {
    docker run --rm --env CLOUDFLARE_API_TOKEN --mount "type=bind,source=$configPath,target=/config/controller.toml,readonly" r2-cost-controller:local --config /config/controller.toml --smoke
} finally {
    Remove-Item Env:CLOUDFLARE_API_TOKEN
}
```

## Observability

The controller uses one OpenTelemetry meter provider for both delivery methods. Prometheus scrapes `GET /metrics` on the read API when `telemetry.prometheus = true`. To push to an OTLP HTTP/protobuf receiver, set `telemetry.otlp.enabled = true` and set `telemetry.otlp.endpoint` to the metrics URL, such as `http://collector:4318/v1/metrics`. The controller also accepts `OTEL_EXPORTER_OTLP_METRICS_ENDPOINT` as a full metrics URL or appends `/v1/metrics` to `OTEL_EXPORTER_OTLP_ENDPOINT`. Standard OTLP headers can be provided in the environment. An explicit `enabled = false` disables push.

- The shared executor records completed polls and elapsed time. Process instruments report resident memory, CPU time and uptime. The read API and Cloudflare client report request counts, durations and status codes.
- The cost controller records a poll for each bucket with its evaluation and enforcement result. It publishes the cost estimate, configured limit, limit state, and estimate availability. Use `r2_cost_estimate_available` and `r2_cost_estimate_observed_at_seconds` to distinguish a current reading from the last usable estimate.
- Logs are structured JSON. Set `RUST_LOG=debug` for each bucket’s poll result. Usage failures, permission errors, and cutoff outcomes are logged at their normal levels. Metrics and poll logs use operation names and status codes in place of raw request metadata.

Use `curl http://127.0.0.1:8096/metrics` during a local run to verify pull. If you scrape and push into the same storage backend, configure distinct collection pipelines or choose one reader for ingestion to avoid counting the same service twice. [OTLP configuration](https://opentelemetry.io/docs/specs/otel/protocol/exporter/)

## How the limit works

The limit is a month-to-date **gross Standard-tier estimate** in USD millionths over a UTC calendar month. `$25.00` is `25000000`. Storage uses the observed daily peaks divided by 30 days, and requests use successful Class A and Class B operation counts. The estimate uses your configured rates. Account free allowances, invoice rounding, tax, negotiated rates, delayed usage, and some billable failures can change the amount Cloudflare invoices. Unclassified operations are reported separately. Use Standard-only buckets for this model. [R2 metrics](https://developers.cloudflare.com/r2/platform/metrics-analytics/) · [R2 pricing](https://developers.cloudflare.com/r2/pricing/)

- `monitor_only` reports the estimate and limit status.
- `disable_public_access` disables the bucket’s managed `r2.dev` URL and all enabled custom domains bound directly to that bucket when its fresh estimate meets or exceeds the limit. It verifies the resulting settings and retries any remaining enabled domains on the next usable poll. A failed analytics query or stale storage sample blocks enforcement.

The controller leaves Cloudflare's authenticated S3 access, Workers bindings, proxies, existing copies, and other access paths outside the direct R2 domain configuration. Cache invalidation and external gateways have their own controls. Restore public access in Cloudflare after addressing the budget. A bucket that remains over budget can be disabled again on the next poll. [Public bucket access](https://developers.cloudflare.com/r2/buckets/public-buckets/)

## Build with Docker

Keep the TOML and API tokens in the deployment configuration. Set `listen = "0.0.0.0:8096"` when a private container network needs to reach the controller.

```sh
docker build -t r2-cost-controller:local -f cost-controller/Dockerfile .
docker build --target check -f cost-controller/Dockerfile .
```

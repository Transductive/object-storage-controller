# Observability

Start with `r2_cost_estimate_available` and `r2_cost_estimate_observed_at_seconds`.
A previously reported cost may outlive the poll that produced it. Check
freshness before treating a value below the limit as current.

## Metrics and Logs

The controller uses one OpenTelemetry meter provider for both delivery methods. Prometheus scrapes `GET /metrics` on the read API when `telemetry.prometheus = true`. To push to an OTLP HTTP/protobuf receiver, set `telemetry.otlp.enabled = true` and set `telemetry.otlp.endpoint` to the metrics URL, such as `http://collector:4318/v1/metrics`. The controller also accepts `OTEL_EXPORTER_OTLP_METRICS_ENDPOINT` as a full metrics URL or appends `/v1/metrics` to `OTEL_EXPORTER_OTLP_ENDPOINT`. Standard OTLP headers can be provided in the environment. An explicit `enabled = false` disables push.

- The shared executor records completed polls and elapsed time. Process instruments report resident memory, CPU time and uptime. The read API and Cloudflare client report request counts, durations and status codes.
- The cost controller records a poll for each bucket with its evaluation and enforcement result. It publishes the cost estimate, configured limit, limit state, and estimate availability.
- Logs are structured JSON. Set `RUST_LOG=debug` for each bucket’s poll result. Usage failures, permission errors, and cutoff outcomes are logged at their normal levels. Metrics and poll logs use operation names and status codes in place of raw request metadata.

Use `curl http://127.0.0.1:8096/metrics` during a local run to verify pull. If you scrape and push into the same storage backend, configure distinct collection pipelines or choose one reader for ingestion to avoid counting the same service twice. [OTLP configuration](https://opentelemetry.io/docs/specs/otel/protocol/exporter/)

---

Previous · [Deployment](deployment.md)   |   [Contents](../README.md)

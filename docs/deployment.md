# Deployment

Start in the repository root. Use the [monitor-only policy](budgets.md)
until you have checked the bucket names, rates and snapshots. The example
configuration uses a placeholder account ID.

## Configure a bucket

Copy [controller.example.toml](../cost-controller/controller.example.toml) to `controller.toml`. Set your Cloudflare account ID, Standard-tier rates and bucket names. The example monitors one bucket and reports whether the configured limit has been reached.

Provide `CLOUDFLARE_API_TOKEN` through the environment or your deployment’s secret store. Give it Account Analytics Read and Workers R2 Storage Read for the target account. To enforce a cutoff, provide `CLOUDFLARE_R2_WRITE_TOKEN` with Workers R2 Storage Write. Cutoffs with a missing write token are blocked. If Cloudflare rejects a write, the controller logs the error, exposes the enforcement result, and continues polling and serving snapshots. The controller only queries and acts on configured buckets.

## Validate the configuration

```sh
cargo run --locked -p cost-controller -- --config controller.toml --check-config
```

This checks TOML and telemetry settings without contacting Cloudflare.
See [local setup](../CONTRIBUTING.md#develop-locally) for the Rust toolchain.

## Smoke test

Run the smoke test with the read token in the environment.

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

## Run the R2 cost controller

```sh
cargo run --locked -p cost-controller -- --config controller.toml
```

The first poll starts immediately. By default, subsequent polls run every five minutes. REST and gRPC share port `8096` and bind to loopback by default. Keep the read API on a private network if you bind to a non-loopback address.

```sh
curl http://127.0.0.1:8096/v1/buckets/example-catalog
grpcurl -plaintext -import-path cost-controller/proto -proto r2_controller.proto \
  -d '{"name":"example-catalog"}' 127.0.0.1:8096 transductive.r2controller.v1.R2Controller/GetBucket
```

The [REST OpenAPI specification](../cost-controller/openapi.yaml) is also served at `/openapi.yaml`. The [protobuf contract](../cost-controller/proto/r2_controller.proto) defines the matching gRPC methods. Read requests return the last poll’s snapshot. An unconfigured bucket receives HTTP 404 or gRPC `NOT_FOUND`.

## Build with Docker

Keep the TOML and API tokens in the deployment configuration. Set `listen = "0.0.0.0:8096"` when a private container network needs to reach the controller.

```sh
docker build -t r2-cost-controller:local -f cost-controller/Dockerfile .
docker build --target check -f cost-controller/Dockerfile .
```

## Edge images

The [image workflow](https://github.com/transductive/object-storage-controller/actions/workflows/publish-cost-controller.yml) builds the current `main` commit on demand for Linux AMD64 and publishes `ghcr.io/transductive/cost-controller:sha-<commit>`. Pin deployments to the image digest reported by the workflow.

---

Previous · [Estimates and policies](budgets.md)   |   [Contents](../README.md)   |   Next · [Observability](observability.md)

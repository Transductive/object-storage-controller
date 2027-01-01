# Object Storage Controller

The controller runs a scheduled task against object storage. The first pass
starts immediately. If a pass takes longer than the interval, the executor
skips missed ticks and lets the current pass finish.

## Cloudflare R2

The [R2 cost controller](cost-controller/) estimates the cost of each configured
Standard-tier bucket for the current UTC month. REST and gRPC return the last
poll's snapshot. Reading a snapshot does not trigger a Cloudflare request.

The bucket policy determines what happens when the estimate reaches the limit.

| Policy | What happens at the limit |
| --- | --- |
| `monitor_only` | The snapshot reports that the bucket reached its limit. Access stays unchanged. |
| `disable_public_access` | With fresh data and a write token, the controller disables the bucket's `r2.dev` URL and direct custom domains. |

The estimate can differ from the invoice. A cutoff leaves other paths,
including Workers and authenticated S3 requests, available. Costs can continue
to accrue.

## Operator guide

1. [Estimates and policies](docs/budgets.md). Read the calculation and the limits of enforcement.
2. [Deployment](docs/deployment.md). Configure a bucket, check read access and start the controller.
3. [Observability](docs/observability.md). Check sample freshness, poll failures and enforcement results.

[REST API](cost-controller/openapi.yaml) · [gRPC API](cost-controller/proto/r2_controller.proto) · [Project site](https://transductive.github.io/object-storage-controller/) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [MIT license](LICENSE)

# Object Storage Controller

Object Storage Controller explores when a storage policy can act on usage
data that arrives periodically. A decision to restrict access depends on
both the measured usage and how recently it was observed.

The Rust framework runs scheduled checks on storage buckets. We use
Cloudflare R2 budgets to study how a controller can detect a limit,
apply a policy and verify the resulting access settings.

## Cloudflare R2

The [R2 cost controller](cost-controller/) estimates the cost of each configured
Standard-tier bucket for the current UTC month. The [REST](cost-controller/openapi.yaml)
and [gRPC](cost-controller/proto/r2_controller.proto) APIs return the last poll's
snapshot. Reading a snapshot does not trigger a Cloudflare request.
If the analytics query fails or the storage sample is stale, the controller
defers enforcement until it has a usable estimate.

| Policy | What happens at the limit |
| --- | --- |
| `monitor_only` | The snapshot reports that the bucket reached its limit. Access stays unchanged. |
| `disable_public_access` | With fresh data and a write token, the controller disables the bucket's `r2.dev` URL and direct custom domains. |

The estimate can differ from the invoice. A cutoff leaves other paths,
including Workers and authenticated S3 requests, available. Costs can continue
to accrue.

## Operator Guide

1. [Estimates and policies](docs/budgets.md). Read the calculation and the limits of enforcement.
2. [Deployment](docs/deployment.md). Configure a bucket, check read access and start the controller.
3. [Observability](docs/observability.md). Check sample freshness, poll failures and enforcement results.

[Transductive OSS](https://transductive.github.io/) · [Project site](https://transductive.github.io/object-storage-controller/) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [MIT license](LICENSE)

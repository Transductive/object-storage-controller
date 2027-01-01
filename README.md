# Object Storage Controller

Object Storage Controller helps you manage storage costs with policies
you define for each bucket. You set a monthly budget and choose what
the controller should do when estimated costs reach it.

The controller pulls usage data from the storage provider on a schedule.
It uses your rates to estimate storage and request costs, then evaluates
each bucket's policy.

## Cloudflare R2

The [R2 cost controller](cost-controller/) supports Standard-tier buckets.
The [example configuration](cost-controller/controller.example.toml)
checks `example-catalog` every five minutes against a $25 budget for the
current UTC month. It uses the `monitor_only` policy.

| Policy | What happens at the limit |
| --- | --- |
| `monitor_only` | The snapshot reports that the bucket reached its limit. Access stays unchanged. |
| `disable_public_access` | With fresh data and a write token, the controller disables the bucket's `r2.dev` URL and direct custom domains, then verifies the change. |

If the analytics query fails or the storage sample is stale, the controller
defers enforcement. The estimate can differ from the invoice. Storage,
Workers and authenticated S3 requests can still incur costs after a cutoff.

The [REST](cost-controller/openapi.yaml) and [gRPC](cost-controller/proto/r2_controller.proto)
APIs serve the latest snapshot without making another request to Cloudflare.

## Operator Guide

1. [Estimates and policies](docs/budgets.md). Read the calculation and the limits of enforcement.
2. [Deployment](docs/deployment.md). Configure a bucket, check read access and start the controller.
3. [Observability](docs/observability.md). Check sample freshness, poll failures and enforcement results.

[Transductive OSS](https://transductive.github.io/) · [Project site](https://transductive.github.io/object-storage-controller/) · [Contributing](CONTRIBUTING.md) · [Security](SECURITY.md) · [MIT license](LICENSE)

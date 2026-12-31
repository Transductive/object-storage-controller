# Object Storage Controller

[![Build](https://github.com/transductive/object-storage-controller/actions/workflows/ci.yml/badge.svg?branch=main)](https://github.com/transductive/object-storage-controller/actions/workflows/ci.yml)

A Rust framework for scheduled actions against object storage. The [Cloudflare R2 cost controller](cost-controller/) estimates month-to-date costs for configured buckets, monitors budgets, and can disable direct public access when a limit is reached.

- [REST/OpenAPI](cost-controller/openapi.yaml) and [gRPC](cost-controller/proto/r2_controller.proto) expose the latest poll.
- [Contributing](CONTRIBUTING.md) covers development, configuration, smoke tests, and observability.

## Edge images

The [image workflow](https://github.com/transductive/object-storage-controller/actions/workflows/publish-cost-controller.yml) builds the current `main` commit on demand for Linux AMD64 and publishes `ghcr.io/transductive/cost-controller:sha-<commit>`. Pin deployments to the image digest reported by the workflow.

[Project site](https://transductive.github.io/object-storage-controller/) · [MIT License](LICENSE)

# Estimates and Policies

The [example configuration](../cost-controller/controller.example.toml) sets
`limit_usd_micros = 25000000` for `example-catalog`. That is a limit of 25 USD.
At a fresh estimate of 26 USD, the example records that the bucket is over budget
and leaves access unchanged because it uses `monitor_only`.

## How the Limit Works

The limit is a month-to-date **gross Standard-tier estimate** in USD millionths over a UTC calendar month. Storage uses the observed daily peaks divided by 30 days, and requests use successful Class A and Class B operation counts. The estimate uses your configured rates. Account free allowances, invoice rounding, tax, negotiated rates, delayed usage, and some billable failures can change the amount Cloudflare invoices. Unclassified operations are reported separately. Use Standard-only buckets for this model. [R2 metrics](https://developers.cloudflare.com/r2/platform/metrics-analytics/) · [R2 pricing](https://developers.cloudflare.com/r2/pricing/)

## When a Limit Is Reached

- `monitor_only` reports the estimate and limit status.
- `disable_public_access` disables the bucket’s managed `r2.dev` URL and all enabled custom domains bound directly to that bucket when its fresh estimate meets or exceeds the limit. It verifies the resulting settings and retries any remaining enabled domains on the next usable poll. A failed analytics query or stale storage sample blocks enforcement.

## Restoring Access

The controller leaves Cloudflare's authenticated S3 access, Workers bindings, proxies, existing copies, and other access paths outside the direct R2 domain configuration. Cache invalidation and external gateways have their own controls. Restore public access in Cloudflare after addressing the budget. A bucket that remains over budget can be disabled again on the next poll. [Public bucket access](https://developers.cloudflare.com/r2/buckets/public-buckets/)

---

[Contents](../README.md)   |   Next · [Deployment](deployment.md)

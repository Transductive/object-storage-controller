# Contributing to Object Storage Controller

## Develop locally

On Windows, install the Visual C++ Build Tools for native builds. The Docker build uses Linux containers.

Run `mise install` from the repository root to install the pinned Rust toolchain. Use the same checks as GitHub Actions before opening a pull request.

```sh
mise run lint
mise run build
mise run test
```

The shared executor runs its first pass immediately, then runs one pass at a time, skips missed ticks, and lets an active pass finish during shutdown. The Cloudflare R2 controller supplies the bucket policies, credentials, rates, and read API.

For a controller change, start with [local configuration validation](docs/deployment.md#validate-the-configuration).
The [read-only smoke test](docs/deployment.md#smoke-test) requires a Cloudflare
read token. Keep credentials and account details out of changes and logs.
See the [operator guide](README.md#operator-guide) for deployment and policies.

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

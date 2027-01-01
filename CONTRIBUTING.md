# Contributing to Object Storage Controller

## Develop Locally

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

## Debugging in RustRover

Inspect a policy before it reaches the Cloudflare client. This test parses local TOML and needs no API tokens.

1. Open the repository root in RustRover so Cargo loads both workspace members. Select the Rust version in [mise.toml](mise.toml).
2. In [config.rs](cost-controller/src/config.rs), set a breakpoint on `config.validate()?;` inside `Config::parse`.
3. Open **Run → Edit Configurations**, add a [Cargo configuration](https://www.jetbrains.com/help/rust/performing-tests.html) and set the working directory to the repository root. Paste the following line into **Command**. RustRover supplies the `cargo` executable.

```text
test --locked -p cost-controller --bin cost-controller config_requires_a_positive_limit_for_actions_and_rejects_duplicates
```

Choose **Debug** on that configuration. Inspect `config.buckets[0].action`. The first call uses `MonitorOnly`. Resume once to see `DisablePublicAccess` in the next configuration. Subsequent calls test invalid limits and duplicate buckets.

## Pull Requests

Open a pull request against `main` for every change. Direct pushes are blocked.
Resolve review conversations and keep your branch current. The `Build checks`
job checks the change classification. Documentation-only changes skip compilation.
Site changes have separate static checks. Other changes must pass on Linux,
Windows and macOS.

[@MarquisC](https://github.com/MarquisC) reviews changes as the code owner.
Only @MarquisC can override review or CI requirements on a pull request.
Merges use squash.

Report vulnerabilities through the [private reporting process](SECURITY.md).

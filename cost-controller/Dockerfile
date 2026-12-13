# syntax=docker/dockerfile:1
FROM rust:1.100.1-slim-bookworm AS source
WORKDIR /source
COPY Cargo.toml Cargo.lock ./
COPY controller-core ./controller-core
COPY cost-controller ./cost-controller

FROM source AS build
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/source/target \
    cargo build --locked --release -p cost-controller && cp target/release/cost-controller /usr/local/bin/

FROM source AS check
RUN --mount=type=cache,target=/usr/local/cargo/registry \
    --mount=type=cache,target=/source/target \
    cargo test --locked --workspace

FROM debian:bookworm-slim
RUN apt-get update && apt-get install -y --no-install-recommends ca-certificates && rm -rf /var/lib/apt/lists/*
COPY --from=build /usr/local/bin/cost-controller /usr/local/bin/cost-controller
USER 65532:65532
EXPOSE 8096
ENTRYPOINT ["cost-controller"]
CMD ["--config", "/etc/r2-controller/controller.toml"]

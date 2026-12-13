mod api;
mod billing;
mod cloudflare;
mod config;
mod hourly;
mod metrics;
mod poller;
mod smoke;

mod wire {
    tonic::include_proto!("transductive.r2controller.v1");

    impl PublicAccess {
        pub fn has_public_domain(&self) -> bool {
            self.managed_enabled || self.custom_domains.iter().any(|domain| domain.enabled)
        }
    }
}

#[cfg(test)]
mod tests;

use std::{path::PathBuf, time::Duration};

use anyhow::{Context, Result};
use clap::Parser;
use object_storage_controller::{PeriodicExecutor, telemetry::Telemetry};
use tokio::net::TcpListener;
use tokio_util::sync::CancellationToken;

use crate::{cloudflare::Cloudflare, config::Config};

#[derive(Parser)]
#[command(
    version,
    about = "Monitor Cloudflare R2 usage and enforce configured public-access cutoffs"
)]
struct Args {
    #[arg(long, default_value = "controller.toml")]
    config: PathBuf,
    /// Validate the TOML and exit without contacting Cloudflare.
    #[arg(long, conflicts_with = "smoke")]
    check_config: bool,
    /// Check configured buckets and credentials with read-only Cloudflare calls, then exit.
    #[arg(long)]
    smoke: bool,
}

#[tokio::main]
async fn main() -> Result<()> {
    tracing_subscriber::fmt()
        .json()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env().unwrap_or_else(|_| "info".into()),
        )
        .init();
    let args = Args::parse();
    let config = Config::load(&args.config)?;
    let telemetry_settings = config.telemetry.resolve()?;
    if args.check_config {
        println!(
            "Configuration valid for {} bucket(s). Prometheus pull: {}. OTLP push: {}.",
            config.buckets.len(),
            telemetry_settings.prometheus,
            telemetry_settings.pushes_metrics(),
        );
        return Ok(());
    }
    if args.smoke {
        return smoke::run(&config).await;
    }

    let cloudflare = Cloudflare::from_env(config.account_id.clone(), config.has_actions())?;
    let listener = TcpListener::bind(config.listen)
        .await
        .context("could not bind the read API")?;
    let pull = telemetry_settings.prometheus;
    let push = telemetry_settings.pushes_metrics();
    let telemetry = tokio::task::spawn_blocking(move || {
        Telemetry::new(
            telemetry_settings,
            "r2-cost-controller",
            env!("CARGO_PKG_VERSION"),
        )
    })
    .await
    .context("failed to start telemetry worker")??;
    let meter = telemetry.meter("r2-cost-controller");
    let cloudflare = cloudflare.with_metrics(&meter);
    let cost_metrics = metrics::CostMetrics::new(&meter);
    let snapshots = poller::snapshots(&config);
    let app = api::router(snapshots.clone(), Some(&telemetry));
    let executor = PeriodicExecutor::new(Duration::from_secs(u64::from(config.poll_seconds)))
        .context("poll_seconds must be positive")?
        .with_metrics(&meter);
    let stop = CancellationToken::new();
    tracing::info!(address = %listener.local_addr()?, buckets = config.buckets.len(), prometheus = pull, otlp_metrics = push, "R2 REST and gRPC read APIs listening");
    let shutdown_signal = stop.clone();
    let http = async {
        let result = axum::serve(listener, app)
            .with_graceful_shutdown(async move {
                shutdown().await;
                shutdown_signal.cancel();
            })
            .await;
        stop.cancel();
        result
    };
    let poll = executor.run(&stop, || {
        poller::poll(&config, &cloudflare, &snapshots, &stop, &cost_metrics)
    });
    let (http, ()) = tokio::join!(http, poll);
    match tokio::task::spawn_blocking(move || telemetry.shutdown()).await {
        Ok(Ok(())) => {}
        Ok(Err(error)) => tracing::warn!(%error, "could not flush metric exporters on shutdown"),
        Err(error) => tracing::warn!(%error, "metric shutdown task failed"),
    }
    http.context("read API failed")
}

async fn shutdown() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())
    {
        tokio::select! { _ = tokio::signal::ctrl_c() => (), _ = term.recv() => () }
        return;
    }
    if let Err(error) = tokio::signal::ctrl_c().await {
        tracing::warn!(%error, "could not listen for Ctrl+C");
    }
}

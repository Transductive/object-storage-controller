//! Shared OpenTelemetry readers and process instruments for controllers.
use std::{
    env,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use anyhow::{Context, Result, ensure};
use opentelemetry::{
    KeyValue,
    metrics::{Meter, MeterProvider, ObservableCounter, ObservableGauge},
};
use opentelemetry_otlp::{MetricExporter, Protocol, WithExportConfig};
use opentelemetry_sdk::{
    Resource,
    metrics::{PeriodicReader, SdkMeterProvider},
};
use prometheus::{Encoder, Registry, TextEncoder};
use serde::Deserialize;
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};
use url::Url;

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TelemetryConfig {
    pub prometheus: bool,
    pub otlp: OtlpConfig,
}

impl Default for TelemetryConfig {
    fn default() -> Self {
        Self {
            prometheus: true,
            otlp: OtlpConfig::default(),
        }
    }
}

#[derive(Debug, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OtlpConfig {
    pub enabled: Option<bool>,
    pub endpoint: Option<String>,
    pub interval_seconds: u32,
    pub timeout_seconds: u32,
}

impl Default for OtlpConfig {
    fn default() -> Self {
        Self {
            enabled: None,
            endpoint: None,
            interval_seconds: 30,
            timeout_seconds: 5,
        }
    }
}

pub struct TelemetrySettings {
    pub prometheus: bool,
    push: Option<PushSettings>,
}

struct PushSettings {
    endpoint: Url,
    interval: Duration,
    timeout: Duration,
}

impl TelemetrySettings {
    pub fn pushes_metrics(&self) -> bool {
        self.push.is_some()
    }
}

impl TelemetryConfig {
    pub fn resolve(&self) -> Result<TelemetrySettings> {
        let metrics_endpoint = env::var("OTEL_EXPORTER_OTLP_METRICS_ENDPOINT")
            .ok()
            .filter(|value| !value.trim().is_empty());
        let base_endpoint = env::var("OTEL_EXPORTER_OTLP_ENDPOINT")
            .ok()
            .filter(|value| !value.trim().is_empty());
        self.resolve_with(metrics_endpoint.as_deref(), base_endpoint.as_deref())
    }

    fn resolve_with(
        &self,
        metrics_endpoint: Option<&str>,
        base_endpoint: Option<&str>,
    ) -> Result<TelemetrySettings> {
        let endpoint = self.otlp.endpoint.as_deref().or(metrics_endpoint);
        let push = if self
            .otlp
            .enabled
            .unwrap_or(endpoint.is_some() || base_endpoint.is_some())
        {
            ensure!(
                self.otlp.interval_seconds > 0,
                "telemetry.otlp.interval_seconds must be positive"
            );
            ensure!(
                self.otlp.timeout_seconds > 0,
                "telemetry.otlp.timeout_seconds must be positive"
            );
            let endpoint = match (endpoint, base_endpoint) {
                (Some(endpoint), _) => parse_endpoint(endpoint)?,
                (None, Some(base)) => {
                    let mut url = parse_endpoint(base)?;
                    url.path_segments_mut()
                        .expect("HTTP URL has path segments")
                        .pop_if_empty()
                        .extend(["v1", "metrics"]);
                    url
                }
                (None, None) => anyhow::bail!(
                    "set telemetry.otlp.endpoint or OTEL_EXPORTER_OTLP_METRICS_ENDPOINT for metric push"
                ),
            };
            Some(PushSettings {
                endpoint,
                interval: Duration::from_secs(u64::from(self.otlp.interval_seconds)),
                timeout: Duration::from_secs(u64::from(self.otlp.timeout_seconds)),
            })
        } else {
            None
        };
        Ok(TelemetrySettings {
            prometheus: self.prometheus,
            push,
        })
    }
}

fn parse_endpoint(input: &str) -> Result<Url> {
    let url = Url::parse(input).context("invalid OTLP metrics URL")?;
    ensure!(
        matches!(url.scheme(), "http" | "https")
            && url.host_str().is_some()
            && url.username().is_empty()
            && url.password().is_none()
            && url.fragment().is_none()
            && url.query().is_none(),
        "OTLP metrics endpoint must be an HTTP(S) URL without credentials, query, or fragment"
    );
    Ok(url)
}

pub struct Telemetry {
    provider: SdkMeterProvider,
    pull: Option<PrometheusMetrics>,
    _process: ProcessMetrics,
}

#[derive(Clone)]
pub struct PrometheusMetrics(Registry);

impl PrometheusMetrics {
    pub fn scrape(&self) -> Result<(String, Vec<u8>)> {
        let encoder = TextEncoder::new();
        let mut body = Vec::new();
        encoder.encode(&self.0.gather(), &mut body)?;
        Ok((encoder.format_type().to_owned(), body))
    }
}

impl Telemetry {
    pub fn new(
        settings: TelemetrySettings,
        service_name: &'static str,
        version: &'static str,
    ) -> Result<Self> {
        let service_name = env::var("OTEL_SERVICE_NAME").unwrap_or_else(|_| service_name.into());
        let resource = Resource::builder()
            .with_service_name(service_name)
            .with_attribute(KeyValue::new("service.version", version))
            .build();
        let mut builder = SdkMeterProvider::builder().with_resource(resource);
        let pull = if settings.prometheus {
            let registry = Registry::new();
            let reader = opentelemetry_prometheus::exporter()
                .with_registry(registry.clone())
                .scope_info_enabled(false)
                .build()?;
            builder = builder.with_reader(reader);
            Some(PrometheusMetrics(registry))
        } else {
            None
        };
        if let Some(push) = settings.push {
            let exporter = MetricExporter::builder()
                .with_http()
                .with_protocol(Protocol::HttpBinary)
                .with_endpoint(push.endpoint.to_string())
                .with_timeout(push.timeout)
                .build()?;
            builder = builder.with_reader(
                PeriodicReader::builder(exporter)
                    .with_interval(push.interval)
                    .build(),
            );
        }
        let provider = builder.build();
        let process = ProcessMetrics::new(&provider.meter("object-storage-controller"));
        Ok(Self {
            provider,
            pull,
            _process: process,
        })
    }

    pub fn meter(&self, scope: &'static str) -> Meter {
        self.provider.meter(scope)
    }

    pub fn prometheus(&self) -> Option<PrometheusMetrics> {
        self.pull.clone()
    }

    pub fn flush(&self) -> Result<()> {
        self.provider.force_flush()?;
        Ok(())
    }

    pub fn shutdown(self) -> Result<()> {
        self.provider.shutdown()?;
        Ok(())
    }
}

struct ProcessMetrics {
    _memory: ObservableGauge<u64>,
    _cpu: ObservableCounter<f64>,
    _uptime: ObservableGauge<f64>,
}

struct ProcessSample {
    system: Option<System>,
    pid: Pid,
    last_refresh: Option<Instant>,
}

impl ProcessSample {
    fn read(&mut self) -> Option<(u64, f64)> {
        let system = self.system.as_mut()?;
        if self
            .last_refresh
            .is_none_or(|last| last.elapsed() >= Duration::from_secs(1))
        {
            let _ = system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[self.pid]),
                true,
                ProcessRefreshKind::nothing().with_memory().with_cpu(),
            );
            self.last_refresh = Some(Instant::now());
        }
        system.process(self.pid).map(|process| {
            (
                process.memory(),
                process.accumulated_cpu_time() as f64 / 1000.0,
            )
        })
    }
}

impl ProcessMetrics {
    fn new(meter: &Meter) -> Self {
        let system = Arc::new(Mutex::new(ProcessSample {
            system: System::new().ok(),
            pid: Pid::from_u32(std::process::id()),
            last_refresh: None,
        }));
        let memory = system.clone();
        let started = Instant::now();
        Self {
            _memory: meter
                .u64_observable_gauge("process.memory.usage")
                .with_unit("By")
                .with_callback(move |observer| {
                    if let Some((memory, _)) =
                        memory.lock().ok().and_then(|mut process| process.read())
                    {
                        observer.observe(memory, &[]);
                    }
                })
                .build(),
            _cpu: meter
                .f64_observable_counter("process.cpu.time")
                .with_unit("s")
                .with_callback(move |observer| {
                    if let Some((_, cpu)) =
                        system.lock().ok().and_then(|mut process| process.read())
                    {
                        observer.observe(cpu, &[]);
                    }
                })
                .build(),
            _uptime: meter
                .f64_observable_gauge("process.uptime")
                .with_unit("s")
                .with_callback(move |observer| {
                    observer.observe(started.elapsed().as_secs_f64(), &[])
                })
                .build(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pull_and_push_can_be_configured_independently() -> Result<()> {
        let mut config = TelemetryConfig::default();
        let settings = config.resolve_with(None, None)?;
        assert!(settings.prometheus && !settings.pushes_metrics());
        config.prometheus = false;
        let settings = config.resolve_with(None, Some("http://localhost:4318/collector"))?;
        assert!(!settings.prometheus);
        assert_eq!(
            settings.push.unwrap().endpoint.as_str(),
            "http://localhost:4318/collector/v1/metrics"
        );
        let settings = config.resolve_with(
            Some("https://collector.test/custom"),
            Some("http://localhost:4318"),
        )?;
        assert_eq!(
            settings.push.unwrap().endpoint.as_str(),
            "https://collector.test/custom"
        );
        config.otlp.enabled = Some(true);
        assert!(config.resolve_with(None, None).is_err());
        assert!(
            config
                .resolve_with(Some("http://user:secret@localhost:4318/v1/metrics"), None)
                .is_err()
        );
        Ok(())
    }
}

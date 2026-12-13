use std::{collections::BTreeSet, net::SocketAddr, path::Path};

use anyhow::{Context, Result, ensure};
use object_storage_controller::telemetry::TelemetryConfig;
use serde::Deserialize;

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub account_id: String,
    #[serde(default = "default_listen")]
    pub listen: SocketAddr,
    #[serde(default = "default_poll_interval")]
    pub poll_seconds: u32,
    #[serde(default = "default_sample_age")]
    pub max_storage_sample_age_seconds: u32,
    #[serde(default)]
    pub telemetry: TelemetryConfig,
    pub pricing: Pricing,
    pub buckets: Vec<Bucket>,
}

#[derive(Clone, Copy, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pricing {
    pub storage_gb_month_usd_micros: u64,
    pub class_a_million_usd_micros: u64,
    pub class_b_million_usd_micros: u64,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Bucket {
    pub name: String,
    #[serde(default)]
    pub action: Action,
    pub limit_usd_micros: Option<u64>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    #[default]
    MonitorOnly,
    DisablePublicAccess,
}

impl Action {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::MonitorOnly => "monitor_only",
            Self::DisablePublicAccess => "disable_public_access",
        }
    }
}

impl Config {
    pub fn load(path: &Path) -> Result<Self> {
        let input = std::fs::read_to_string(path)
            .with_context(|| format!("could not read config {}", path.display()))?;
        Self::parse(&input)
    }

    pub fn parse(input: &str) -> Result<Self> {
        let config: Self = toml::from_str(input).context("invalid controller TOML")?;
        config.validate()?;
        Ok(config)
    }

    pub fn has_actions(&self) -> bool {
        self.buckets
            .iter()
            .any(|bucket| bucket.action == Action::DisablePublicAccess)
    }

    fn validate(&self) -> Result<()> {
        ensure!(
            self.account_id.len() == 32 && self.account_id.bytes().all(|c| c.is_ascii_hexdigit()),
            "account_id must be a Cloudflare account ID"
        );
        ensure!(self.poll_seconds > 0, "poll_seconds must be positive");
        ensure!(
            self.max_storage_sample_age_seconds > 0,
            "max_storage_sample_age_seconds must be positive"
        );
        ensure!(
            self.pricing.storage_gb_month_usd_micros > 0
                && self.pricing.class_a_million_usd_micros > 0
                && self.pricing.class_b_million_usd_micros > 0,
            "all configured prices must be positive"
        );
        ensure!(!self.buckets.is_empty(), "configure at least one bucket");
        let mut names = BTreeSet::new();
        for bucket in &self.buckets {
            let name = &bucket.name;
            let valid = |c: u8| c.is_ascii_lowercase() || c.is_ascii_digit();
            ensure!(
                (3..=63).contains(&name.len())
                    && name.bytes().all(|c| valid(c) || c == b'-')
                    && name.as_bytes().first().is_some_and(|c| valid(*c))
                    && name.as_bytes().last().is_some_and(|c| valid(*c)),
                "invalid R2 bucket name {name:?}"
            );
            ensure!(names.insert(name), "duplicate bucket {name}");
            ensure!(
                bucket.limit_usd_micros != Some(0),
                "limit for {name} must be positive"
            );
            ensure!(
                bucket.action != Action::DisablePublicAccess || bucket.limit_usd_micros.is_some(),
                "disable_public_access for {name} requires limit_usd_micros"
            );
        }
        Ok(())
    }
}

fn default_listen() -> SocketAddr {
    SocketAddr::from(([127, 0, 0, 1], 8096))
}

fn default_poll_interval() -> u32 {
    300
}

fn default_sample_age() -> u32 {
    3600
}

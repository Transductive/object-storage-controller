use anyhow::{Result, ensure};
use chrono::Utc;

use crate::{billing::estimate, cloudflare::Cloudflare, config::Config};

/// Exercise the configured read endpoints without ever constructing a write credential.
pub async fn run(config: &Config) -> Result<()> {
    let cloudflare = Cloudflare::from_env(config.account_id.clone(), false)?;
    let mut failures = 0;
    for bucket in &config.buckets {
        let now = Utc::now();
        let (analytics, public) = tokio::join!(
            cloudflare.usage(&bucket.name, now),
            cloudflare.public_access(&bucket.name)
        );
        match analytics {
            Ok(data) => {
                println!("{} analytics: OK", bucket.name);
                match estimate(
                    data,
                    now,
                    config.max_storage_sample_age_seconds,
                    config.pricing,
                ) {
                    Ok(usage) if usage.fresh => println!(
                        "{} estimate: ${:.6} USD gross month-to-date ({} storage sample days)",
                        bucket.name,
                        usage.gross_estimate_usd_micros as f64 / 1_000_000.0,
                        usage.storage_days_observed
                    ),
                    Ok(usage) => {
                        failures += 1;
                        eprintln!(
                            "{} estimate: STALE. Latest storage sample {}; max_storage_sample_age_seconds={}",
                            bucket.name,
                            usage.latest_storage_sample,
                            config.max_storage_sample_age_seconds
                        );
                    }
                    Err(error) => {
                        failures += 1;
                        eprintln!(
                            "{} estimate: {error}. Check recent bucket usage and the configured name",
                            bucket.name
                        );
                    }
                }
            }
            Err(error) => {
                failures += 1;
                eprintln!(
                    "{} analytics: {error:#}. Check the account ID and Account Analytics Read on CLOUDFLARE_API_TOKEN",
                    bucket.name
                );
            }
        }
        match public {
            Ok(access) => println!(
                "{} domains: OK (r2.dev enabled: {}, attached custom domains: {})",
                bucket.name,
                access.managed_enabled,
                access.custom_domains.len()
            ),
            Err(error) => {
                failures += 1;
                eprintln!(
                    "{} domains: {error:#}. Check the exact bucket name and Workers R2 Storage Read on CLOUDFLARE_API_TOKEN",
                    bucket.name
                );
            }
        }
    }
    ensure!(failures == 0, "R2 read smoke failed on {failures} check(s)");
    Ok(())
}

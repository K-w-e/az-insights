//! Azure CLI integration: tokens, current user and subscriptions of the local login.

use crate::model::Subscription;
use anyhow::{Context, Result, bail};
use serde::Deserialize;
use std::process::Stdio;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

pub const ARM_RESOURCE: &str = "https://management.azure.com/";
pub const INSIGHTS_RESOURCE: &str = "https://api.applicationinsights.io";

#[derive(Debug, Clone)]
pub struct CliToken {
    pub token: String,
    pub expires_at: SystemTime,
}

impl CliToken {
    pub fn is_fresh(&self) -> bool {
        self.expires_at > SystemTime::now() + Duration::from_secs(120)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RawToken {
    access_token: String,
    #[serde(rename = "expires_on")]
    expires_on_epoch: Option<u64>,
}

async fn run_az(args: &[&str]) -> Result<Vec<u8>> {
    let out = tokio::process::Command::new("az")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .output()
        .await
        .context("could not execute `az` (is Azure CLI installed and on PATH?)")?;
    if !out.status.success() {
        let err = String::from_utf8_lossy(&out.stderr);
        let first = err
            .lines()
            .find(|l| !l.trim().is_empty())
            .unwrap_or("unknown error");
        bail!("az {}: {}", args.first().unwrap_or(&""), first.trim());
    }
    Ok(out.stdout)
}

pub async fn get_access_token(resource: &str, tenant: Option<&str>) -> Result<CliToken> {
    let mut args = vec![
        "account",
        "get-access-token",
        "--resource",
        resource,
        "-o",
        "json",
    ];
    if let Some(t) = tenant.filter(|t| !t.is_empty()) {
        args.extend(["--tenant", t]);
    }
    let raw: RawToken = serde_json::from_slice(&run_az(&args).await?)
        .context("invalid output from `az account get-access-token`")?;
    let expires_at = raw
        .expires_on_epoch
        .map(|e| UNIX_EPOCH + Duration::from_secs(e))
        .unwrap_or_else(|| SystemTime::now() + Duration::from_secs(5 * 60));
    Ok(CliToken {
        token: raw.access_token,
        expires_at,
    })
}

/// User principal of the active `az login` session.
pub async fn current_user() -> Result<String> {
    let v: serde_json::Value =
        serde_json::from_slice(&run_az(&["account", "show", "-o", "json"]).await?)?;
    Ok(v["user"]["name"].as_str().unwrap_or("unknown").to_string())
}

/// Enabled subscriptions known to the local Azure CLI (all logged-in tenants).
pub async fn list_subscriptions() -> Result<Vec<Subscription>> {
    let v: serde_json::Value =
        serde_json::from_slice(&run_az(&["account", "list", "-o", "json"]).await?)
            .context("invalid output from `az account list`")?;
    let mut subs: Vec<Subscription> = v
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .filter(|s| s["state"].as_str().is_none_or(|st| st == "Enabled"))
        .map(|s| Subscription {
            id: s["id"].as_str().unwrap_or_default().to_string(),
            name: s["name"].as_str().unwrap_or_default().to_string(),
            tenant_id: s["tenantId"].as_str().unwrap_or_default().to_string(),
        })
        .filter(|s| !s.id.is_empty())
        .collect();
    subs.sort_by_key(|s| s.name.to_lowercase());
    subs.dedup_by(|a, b| a.id == b.id);
    Ok(subs)
}

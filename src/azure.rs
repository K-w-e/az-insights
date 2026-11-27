//! REST calls: ARM discovery of Application Insights components and the
//! Application Insights query API.

use crate::model::{AppInsights, Column, QueryResult, Subscription};
use anyhow::{Result, anyhow, bail};
use serde_json::{Value, json};

const ARM: &str = "https://management.azure.com";
const QUERY_API: &str = "https://api.applicationinsights.io/v1/apps";

/// Endpoint override (`AZ_INSIGHTS_ARM_URL` / `AZ_INSIGHTS_QUERY_URL`), used for
/// offline demos and tests against a local mock. Defaults to the Azure endpoints.
fn endpoint(var: &str, default: &str) -> String {
    std::env::var(var)
        .ok()
        .filter(|v| !v.is_empty())
        .map(|v| v.trim_end_matches('/').to_string())
        .unwrap_or_else(|| default.to_string())
}

async fn read_json(resp: reqwest::Response, what: &str) -> Result<Value> {
    let status = resp.status();
    let body = resp.text().await?;
    if !status.is_success() {
        let v: Value = serde_json::from_str(&body).unwrap_or(Value::Null);
        bail!("{what} HTTP {}: {}", status.as_u16(), error_message(&v, &body));
    }
    Ok(serde_json::from_str(&body)?)
}

/// Build a readable message from an Azure error payload, following the
/// nested `innererror` chain (the deepest one carries the KQL details).
pub fn error_message(v: &Value, fallback: &str) -> String {
    let err = &v["error"];
    if err.is_null() {
        return fallback.chars().take(300).collect();
    }
    let mut parts: Vec<String> = Vec::new();
    if let Some(code) = err["code"].as_str() {
        parts.push(format!("[{code}]"));
    }
    if let Some(m) = err["message"].as_str() {
        parts.push(m.to_string());
    }
    let mut inner = &err["innererror"];
    let mut deepest: Option<&str> = None;
    while !inner.is_null() {
        if let Some(m) = inner["message"].as_str() {
            deepest = Some(m);
        }
        inner = &inner["innererror"];
    }
    if let Some(d) = deepest {
        parts.push(format!("— {d}"));
    }
    parts.join(" ")
}

pub async fn list_components(
    http: &reqwest::Client,
    token: &str,
    sub: &Subscription,
) -> Result<Vec<AppInsights>> {
    let arm = endpoint("AZ_INSIGHTS_ARM_URL", ARM);
    let mut next = Some(format!(
        "{arm}/subscriptions/{}/providers/Microsoft.Insights/components?api-version=2020-02-02",
        sub.id
    ));
    let mut out = Vec::new();
    while let Some(url) = next.take() {
        let v = read_json(http.get(&url).bearer_auth(token).send().await?, "ARM").await?;
        for c in v["value"].as_array().map(|a| a.as_slice()).unwrap_or_default() {
            let id = c["id"].as_str().unwrap_or_default().to_string();
            let app_id = c["properties"]["AppId"].as_str().unwrap_or_default();
            if app_id.is_empty() {
                continue;
            }
            out.push(AppInsights {
                name: c["name"].as_str().unwrap_or_default().to_string(),
                resource_group: resource_group_of(&id),
                location: c["location"].as_str().unwrap_or_default().to_string(),
                subscription_name: sub.name.clone(),
                tenant_id: sub.tenant_id.clone(),
                app_id: app_id.to_string(),
                id,
            });
        }
        next = v["nextLink"].as_str().map(str::to_string);
    }
    Ok(out)
}

/// Run a KQL query. `timespan` is an ISO-8601 duration (e.g. `PT1H`).
pub async fn query(
    http: &reqwest::Client,
    token: &str,
    app_id: &str,
    kql: &str,
    timespan: &str,
) -> Result<QueryResult> {
    let resp = http
        .post(format!(
            "{}/{app_id}/query",
            endpoint("AZ_INSIGHTS_QUERY_URL", QUERY_API)
        ))
        .bearer_auth(token)
        .json(&json!({ "query": kql, "timespan": timespan }))
        .send()
        .await?;
    let v = read_json(resp, "Query").await?;
    parse_result(&v)
}

pub fn parse_result(v: &Value) -> Result<QueryResult> {
    let table = v["tables"]
        .as_array()
        .and_then(|t| t.first())
        .ok_or_else(|| anyhow!("query response contains no tables"))?;
    let columns = table["columns"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|c| Column {
            name: c["name"].as_str().unwrap_or_default().to_string(),
            kind: c["type"].as_str().unwrap_or_default().to_string(),
        })
        .collect();
    let rows = table["rows"]
        .as_array()
        .map(|a| a.as_slice())
        .unwrap_or_default()
        .iter()
        .map(|r| r.as_array().cloned().unwrap_or_default())
        .collect();
    Ok(QueryResult { columns, rows })
}

fn resource_group_of(id: &str) -> String {
    let parts: Vec<&str> = id.split('/').collect();
    parts
        .iter()
        .position(|p| p.eq_ignore_ascii_case("resourceGroups"))
        .and_then(|i| parts.get(i + 1))
        .unwrap_or(&"")
        .to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deepest_inner_error_is_reported() {
        let v: Value = serde_json::from_str(
            r#"{"error":{"message":"The request had some invalid properties","code":"BadArgumentError",
            "innererror":{"code":"SemanticError","message":"A semantic error occurred.",
            "innererror":{"code":"SEM0100","message":"Failed to resolve 'foo'"}}}}"#,
        )
        .unwrap();
        let m = error_message(&v, "");
        assert!(m.starts_with("[BadArgumentError]"));
        assert!(m.ends_with("— Failed to resolve 'foo'"));
    }

    #[test]
    fn parses_tables() {
        let v: Value = serde_json::from_str(
            r#"{"tables":[{"name":"PrimaryResult","columns":[{"name":"Count","type":"long"}],"rows":[[42]]}]}"#,
        )
        .unwrap();
        let r = parse_result(&v).unwrap();
        assert_eq!(r.columns[0].name, "Count");
        assert_eq!(r.rows[0][0], 42);
    }

    #[test]
    fn extracts_resource_group() {
        assert_eq!(
            resource_group_of("/subscriptions/x/resourceGroups/rg-a/providers/Microsoft.Insights/components/c"),
            "rg-a"
        );
    }
}

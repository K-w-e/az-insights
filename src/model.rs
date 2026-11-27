//! Plain data types shared between the worker and the UI.

use serde_json::Value;

#[derive(Debug, Clone)]
pub struct Subscription {
    pub id: String,
    pub name: String,
    pub tenant_id: String,
}

/// An Application Insights component reachable with the current identity.
#[derive(Debug, Clone)]
pub struct AppInsights {
    /// Full ARM resource id.
    pub id: String,
    pub name: String,
    pub resource_group: String,
    pub location: String,
    pub subscription_name: String,
    pub tenant_id: String,
    /// Application id used by the query API (`properties.AppId`).
    pub app_id: String,
}

#[derive(Debug, Clone)]
pub struct Column {
    pub name: String,
    pub kind: String,
}

#[derive(Debug, Clone, Default)]
pub struct QueryResult {
    pub columns: Vec<Column>,
    pub rows: Vec<Vec<Value>>,
}

impl QueryResult {
    pub fn column_index(&self, name: &str) -> Option<usize> {
        self.columns.iter().position(|c| c.name == name)
    }
}

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum DumpCategory {
    Dump,
    Query,
    Job,
    View,
    Request,
    Log,
    Cache,
    Http,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DumpEvent {
    pub id: u64,
    pub category: DumpCategory,
    pub ts_ms: u64,
    pub site: String,
    pub request_id: String,
    pub payload: serde_json::Value,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct DumpCounts {
    pub dumps: u32,
    pub queries: u32,
    pub jobs: u32,
    pub views: u32,
    pub requests: u32,
    pub logs: u32,
    pub cache: u32,
    pub http: u32,
}

impl DumpCounts {
    pub fn increment(&mut self, category: DumpCategory) {
        match category {
            DumpCategory::Dump => self.dumps += 1,
            DumpCategory::Query => self.queries += 1,
            DumpCategory::Job => self.jobs += 1,
            DumpCategory::View => self.views += 1,
            DumpCategory::Request => self.requests += 1,
            DumpCategory::Log => self.logs += 1,
            DumpCategory::Cache => self.cache += 1,
            DumpCategory::Http => self.http += 1,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DumpExtStatus {
    pub version: kaarrot_core::domain::PhpVersion,
    pub present: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub legacy: bool,
}

//! The HTTP calls. Every request sends the `x-ac-token` header.

use anyhow::{Context, Result, bail};

use crate::config::Endpoint;
use crate::types::Snapshot;

#[derive(Clone)]
pub struct Rest {
    ep: Endpoint,
    http: reqwest::Client,
}

impl Rest {
    pub fn new(ep: Endpoint) -> Self {
        let http = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(30))
            .build()
            .expect("build the HTTP client");
        Self { ep, http }
    }

    pub async fn health(&self) -> Result<bool> {
        let r = self
            .http
            .get(format!("{}/api/health", self.ep.base))
            .header("x-ac-token", &self.ep.token)
            .send()
            .await?;
        Ok(r.status().is_success())
    }

    pub async fn state(&self) -> Result<Snapshot> {
        let r = self
            .http
            .get(format!("{}/api/state", self.ep.base))
            .header("x-ac-token", &self.ep.token)
            .send()
            .await?;
        if !r.status().is_success() {
            bail!("GET /api/state: {}", r.status());
        }
        r.json().await.context("parse /api/state")
    }

    /// POST a JSON body. The result is the JSON answer, also for an error status.
    pub async fn post(&self, path: &str, body: serde_json::Value) -> Result<serde_json::Value> {
        let r = self
            .http
            .post(format!("{}{}", self.ep.base, path))
            .header("x-ac-token", &self.ep.token)
            .json(&body)
            .send()
            .await?;
        let status = r.status();
        let v: serde_json::Value = r.json().await.unwrap_or(serde_json::Value::Null);
        if !status.is_success() {
            bail!("POST {path}: {status} {v}");
        }
        Ok(v)
    }
}

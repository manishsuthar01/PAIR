use std::collections::HashSet;
use std::env;
use std::time::Duration;

use async_trait::async_trait;
use serde::{Deserialize, Serialize};

use crate::core::contracts::{
    LoadState, ModelInfo, PairResult, ProviderAdapter, ProviderInfo, ProviderReachability,
};

pub const DEFAULT_OLLAMA_URL: &str = "http://127.0.0.1:11434";

pub struct OllamaAdapter {
    endpoint: String,
    client: reqwest::Client,
}

#[derive(Debug, Deserialize)]
struct TagsResponse {
    #[serde(default)]
    models: Vec<OllamaTagModel>,
}

#[derive(Debug, Deserialize)]
struct OllamaTagModel {
    name: String,
    #[serde(default)]
    remote_host: Option<String>,
}

#[derive(Debug, Deserialize)]
struct PsResponse {
    #[serde(default)]
    models: Vec<OllamaPsModel>,
}

#[derive(Debug, Deserialize)]
struct OllamaPsModel {
    name: String,
}

#[derive(Debug, Serialize)]
struct ShowRequest<'a> {
    model: &'a str,
}

#[derive(Debug, Deserialize)]
struct ShowResponse {
    #[serde(default)]
    capabilities: Vec<String>,
}

impl OllamaAdapter {
    pub fn new(endpoint: Option<String>) -> Self {
        let base = endpoint.unwrap_or_else(Self::resolve_endpoint);
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(3))
            .build()
            .expect("reqwest client builder should not fail");
        Self {
            endpoint: base,
            client,
        }
    }

    pub fn resolve_endpoint() -> String {
        let raw = env::var("OLLAMA_HOST").unwrap_or_else(|_| DEFAULT_OLLAMA_URL.to_string());
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            trimmed.to_string()
        } else {
            format!("http://{trimmed}")
        }
    }
}

#[async_trait]
impl ProviderAdapter for OllamaAdapter {
    fn id(&self) -> &str {
        "ollama"
    }

    async fn discover(&self) -> PairResult<Vec<ProviderInfo>> {
        let tags_url = format!("{}/api/tags", self.endpoint);
        let reachability = match self.client.get(&tags_url).send().await {
            Ok(resp) if resp.status().is_success() => ProviderReachability::Reachable,
            _ => ProviderReachability::Offline,
        };

        Ok(vec![ProviderInfo {
            id: "ollama".into(),
            name: "Ollama".into(),
            endpoint: self.endpoint.clone(),
            protocol: "ollama".into(),
            reachability,
        }])
    }

    async fn list_models(&self, provider: &ProviderInfo) -> PairResult<Vec<ModelInfo>> {
        let tags_url = format!("{}/api/tags", provider.endpoint);
        let ps_url = format!("{}/api/ps", provider.endpoint);

        let tags_resp = self.client.get(&tags_url).send().await?;
        let tags: TagsResponse = tags_resp.error_for_status()?.json().await?;

        // A failed running-model query yields Unknown load state rather than failing discovery.
        let loaded_set: Option<HashSet<String>> = match self.client.get(&ps_url).send().await {
            Ok(resp) if resp.status().is_success() => resp
                .json::<PsResponse>()
                .await
                .ok()
                .map(|ps| ps.models.into_iter().map(|m| m.name).collect()),
            _ => None,
        };

        let mut models = Vec::with_capacity(tags.models.len());
        for m in tags.models {
            let is_cloud = m.remote_host.is_some() || m.name.ends_with(":cloud");
            let loaded = match &loaded_set {
                Some(set) if set.contains(&m.name) => LoadState::Loaded,
                Some(_) => LoadState::Unloaded,
                None => LoadState::Unknown,
            };

            // Probe /api/show for capabilities when available.
            let capabilities = self
                .fetch_capabilities(&provider.endpoint, &m.name)
                .await
                .unwrap_or_else(|| vec!["completion".into()]);

            models.push(ModelInfo {
                id: m.name,
                provider_id: provider.id.clone(),
                capabilities,
                loaded,
                local: !is_cloud,
            });
        }

        Ok(models)
    }
}

impl OllamaAdapter {
    async fn fetch_capabilities(&self, endpoint: &str, model: &str) -> Option<Vec<String>> {
        let show_url = format!("{endpoint}/api/show");
        let resp = self
            .client
            .post(&show_url)
            .json(&ShowRequest { model })
            .send()
            .await
            .ok()?;
        if !resp.status().is_success() {
            return None;
        }
        let parsed = resp.json::<ShowResponse>().await.ok()?;
        if parsed.capabilities.is_empty() {
            None
        } else {
            Some(parsed.capabilities)
        }
    }
}

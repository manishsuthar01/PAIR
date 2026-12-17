use std::env;
use std::time::Duration;

use async_trait::async_trait;
use serde::Deserialize;

use crate::core::contracts::{
    LoadState, ModelInfo, PairResult, ProviderAdapter, ProviderInfo, ProviderReachability,
};

pub const DEFAULT_LMSTUDIO_URL: &str = "http://127.0.0.1:1234";

pub struct LmStudioAdapter {
    endpoint: String,
    client: reqwest::Client,
}

#[derive(Debug, Deserialize)]
struct OpenAiModelsResponse {
    #[serde(default)]
    data: Vec<OpenAiModelEntry>,
}

#[derive(Debug, Deserialize)]
struct OpenAiModelEntry {
    id: String,
}

impl LmStudioAdapter {
    pub fn new(endpoint: Option<String>) -> Self {
        let base = endpoint.unwrap_or_else(Self::resolve_endpoint);
        let client = reqwest::Client::builder()
            .timeout(Duration::from_secs(2))
            .build()
            .expect("reqwest client builder should not fail");
        Self {
            endpoint: base,
            client,
        }
    }

    pub fn resolve_endpoint() -> String {
        let raw = env::var("LMSTUDIO_HOST").unwrap_or_else(|_| DEFAULT_LMSTUDIO_URL.to_string());
        let trimmed = raw.trim().trim_end_matches('/');
        if trimmed.starts_with("http://") || trimmed.starts_with("https://") {
            trimmed.to_string()
        } else {
            format!("http://{trimmed}")
        }
    }
}

#[async_trait]
impl ProviderAdapter for LmStudioAdapter {
    fn id(&self) -> &str {
        "lm-studio"
    }

    async fn discover(&self) -> PairResult<Vec<ProviderInfo>> {
        let models_url = format!("{}/v1/models", self.endpoint);
        let reachability = match self.client.get(&models_url).send().await {
            Ok(resp) if resp.status().is_success() => ProviderReachability::Reachable,
            _ => ProviderReachability::Offline,
        };

        Ok(vec![ProviderInfo {
            id: "lm-studio".into(),
            name: "LM Studio".into(),
            endpoint: self.endpoint.clone(),
            protocol: "openai-compatible".into(),
            reachability,
        }])
    }

    async fn list_models(&self, provider: &ProviderInfo) -> PairResult<Vec<ModelInfo>> {
        let models_url = format!("{}/v1/models", provider.endpoint);
        let resp = self.client.get(&models_url).send().await?.error_for_status()?;
        let parsed: OpenAiModelsResponse = resp.json().await?;

        Ok(parsed
            .data
            .into_iter()
            .map(|m| ModelInfo {
                id: m.id,
                provider_id: provider.id.clone(),
                capabilities: vec!["completion".into(), "tools".into()],
                loaded: LoadState::Loaded,
                local: true,
            })
            .collect())
    }
}

//! The config files as written on disk.

use std::collections::HashMap;

use serde::Deserialize;
use serde_json::Value;

use super::{ModelConfig, OpenAiCompatibility, StatusBarConfig, UiColor};

/// On-disk shape of `config.json`. All fields are optional so the project
/// file can override only the keys it cares about.
///
/// The fields covered by [`ConfigFile::has_trust_gated_fields`] can redirect
/// provider traffic or expose credentials, so a project file may only supply
/// them once the project is trusted.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct ConfigFile {
    pub(super) model: Option<String>,
    pub(super) anthropic_base_url: Option<String>,
    pub(super) openai_base_url: Option<String>,
    pub(super) max_tokens: Option<u32>,
    pub(super) reasoning_effort: Option<String>,
    /// Whether reasoning content is omitted from terminal output.
    pub(super) hide_reasoning: Option<bool>,
    pub(super) accent_color: Option<UiColor>,
    /// Menu selection highlight: `"accent"` follows the accent color,
    /// otherwise a palette name or `#RRGGBB`.
    pub(super) selection_color: Option<String>,
    pub(super) status_bar: Option<StatusBarConfig>,
    /// Whether the transcript scroll bar is drawn in the TUI.
    pub(super) scroll_bar: Option<bool>,
    /// Whether an idle transcript scroll bar hides itself after a pause.
    pub(super) scroll_bar_auto_hide: Option<bool>,
    /// Whether the terminal bell rings when a turn settles or a question
    /// needs an answer.
    pub(super) bell: Option<bool>,
    /// `auto`, `dark`, or `light` interface colors.
    pub(super) theme: Option<String>,
    /// Compatibility with the brief two-color settings format.
    pub(super) status_bar_color: Option<UiColor>,
    /// Compatibility with the brief two-color settings format.
    pub(super) text_box_color: Option<UiColor>,
    /// Per-model context window overrides, e.g. {"my-local-model": 32768}.
    pub(super) context_windows: Option<HashMap<String, u64>>,
    /// Whether automatic context compaction is enabled.
    pub(super) auto_compact: Option<bool>,
    /// Fraction of the context window at which auto-compaction triggers.
    pub(super) compact_threshold: Option<f64>,
    pub(super) web_browsing: Option<bool>,
    pub(super) web_search_provider: Option<String>,
    pub(super) web_search_fallback: Option<bool>,
    pub(super) web_fetch_max_chars: Option<usize>,
    pub(super) brave_api_key: Option<String>,
    pub(super) firecrawl_api_key: Option<String>,
    pub(super) searxng_url: Option<String>,
    pub(super) browser: Option<bool>,
    pub(super) verify_command: Option<String>,
    pub(super) subagents: Option<bool>,
    pub(super) max_subagents: Option<usize>,
    pub(super) subagent_model: Option<String>,
    pub(super) subagent_request_budget: Option<usize>,
    pub(super) subagent_timeout_secs: Option<u64>,
    pub(super) skill_dirs: Option<Vec<String>>,
    pub(super) providers: Option<HashMap<String, ProviderFile>>,
    /// Marker set when the user explicitly skips onboarding.
    pub(super) setup: Option<String>,
    /// Stored built-in API keys, used when the matching env var is unset.
    pub(super) anthropic_api_key: Option<String>,
    pub(super) openai_api_key: Option<String>,
}

impl ConfigFile {
    /// True when the file sets a key that can route model or search traffic,
    /// carry a credential, or run a command. A project file may only set these
    /// once the project is trusted, so a cloned repository cannot point Yawl
    /// at its own endpoint, resolve `$ENV` references into its headers, or run
    /// anything.
    pub(super) fn has_trust_gated_fields(&self) -> bool {
        self.verify_command.is_some() || self.has_provider_settings()
    }

    /// The trust-gated fields other than `verify_command`, which the trust
    /// question names on its own.
    pub(super) fn has_provider_settings(&self) -> bool {
        self.anthropic_base_url.is_some()
            || self.openai_base_url.is_some()
            || self.anthropic_api_key.is_some()
            || self.openai_api_key.is_some()
            || self.brave_api_key.is_some()
            || self.firecrawl_api_key.is_some()
            || self.searxng_url.is_some()
            || self.providers.is_some()
    }

    /// The same file with every trust-gated field cleared, for the first pass
    /// over an untrusted project file.
    pub(super) fn without_trust_gated(mut self) -> ConfigFile {
        self.anthropic_base_url = None;
        self.openai_base_url = None;
        self.anthropic_api_key = None;
        self.openai_api_key = None;
        self.brave_api_key = None;
        self.firecrawl_api_key = None;
        self.searxng_url = None;
        self.verify_command = None;
        self.providers = None;
        self
    }

    /// Only the trust-gated fields, for the second pass once a project is
    /// trusted. Every other field stays at its default so re-applying is
    /// idempotent.
    pub(super) fn trust_gated_only(mut self) -> ConfigFile {
        ConfigFile {
            anthropic_base_url: self.anthropic_base_url.take(),
            openai_base_url: self.openai_base_url.take(),
            anthropic_api_key: self.anthropic_api_key.take(),
            openai_api_key: self.openai_api_key.take(),
            brave_api_key: self.brave_api_key.take(),
            firecrawl_api_key: self.firecrawl_api_key.take(),
            searxng_url: self.searxng_url.take(),
            verify_command: self.verify_command.take(),
            providers: self.providers.take(),
            ..ConfigFile::default()
        }
    }
}

#[derive(Debug, Default, Deserialize)]
#[serde(default)]
pub(super) struct ProviderFile {
    #[serde(alias = "baseUrl")]
    pub(super) base_url: Option<String>,
    pub(super) api: Option<String>,
    #[serde(alias = "apiKey")]
    pub(super) api_key: Option<String>,
    #[serde(alias = "authHeader")]
    pub(super) auth_header: Option<bool>,
    pub(super) headers: Option<HashMap<String, String>>,
    pub(super) models: Option<Vec<ModelConfig>>,
    pub(super) compat: Option<OpenAiCompatibility>,
}

/// Checks one raw config file against the on-disk schema. Used by the
/// doctor so its findings match what `Config::load` would reject.
pub(crate) fn validate_file_shape(value: &Value) -> Result<(), String> {
    let file =
        serde_json::from_value::<ConfigFile>(value.clone()).map_err(|error| error.to_string())?;
    if let Some(status_bar) = file.status_bar {
        status_bar.validate()?;
    }
    Ok(())
}

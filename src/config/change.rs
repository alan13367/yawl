//! Validated configuration changes.

use std::path::PathBuf;

use serde_json::{Map, Value, json};

use super::{
    Config, MAX_SUBAGENT_REQUEST_BUDGET, MAX_SUBAGENT_TIMEOUT_SECS, MAX_WEB_FETCH_MAX_CHARS,
    OPENAI_COMPLETIONS_API, ProviderConfig, StatusBarConfig, Theme, UiColor, WebSearchProvider,
    expand_home_path, object_field, validate_bounded, validate_provider_name,
};
use crate::error::Error;

/// One requested change to the global configuration.
#[derive(Debug, Clone)]
pub(crate) enum ConfigChange {
    Reload,
    Model(String),
    MaxTokens(u32),
    ReasoningEffort {
        stored: String,
        effective: Option<String>,
    },
    HideReasoning(bool),
    AccentColor(UiColor),
    SelectionColor(Option<UiColor>),
    StatusBar(StatusBarConfig),
    ScrollBar(bool),
    ScrollBarAutoHide(bool),
    Bell(bool),
    Theme(Theme),
    AutoCompact(bool),
    CompactThreshold(f64),
    WebBrowsing(bool),
    WebSearchProvider(WebSearchProvider),
    WebSearchFallback(bool),
    WebFetchMaxChars(usize),
    BraveApiKey(Option<String>),
    FirecrawlApiKey(Option<String>),
    SearxngUrl(Option<String>),
    Browser(bool),
    Subagents(bool),
    MaxSubagents(usize),
    SubagentModel(String),
    SubagentRequestBudget(usize),
    SubagentTimeoutSecs(u64),
    ContextWindow {
        model: String,
        window: u64,
    },
    SkillDirectories(Vec<PathBuf>),
    SkillDirectoryNotConfigured(PathBuf),
    Provider {
        name: String,
        base_url: String,
        api_key: Option<String>,
    },
    ProviderModel {
        name: String,
        model: String,
        reasoning_efforts: Vec<String>,
        /// The served context limit to record. `None` keeps any saved value.
        context_window: Option<u64>,
        /// The display name saved as the model's `name`, shown in model lists
        /// instead of the ID. `None` keeps any saved name; `Some(None)`
        /// removes it.
        alias: Option<Option<String>>,
    },
    RemoveProviderModel {
        name: String,
        model: String,
    },
    AnthropicBaseUrl(String),
    OpenAiBaseUrl(String),
    AnthropicApiKey(Option<String>),
    OpenAiApiKey(Option<String>),
    SetupSkipped(bool),
}

#[derive(Debug, Clone, Copy)]
pub(crate) enum SkillDirectoryAction {
    Add,
    Remove,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum ConfigChangeEffect {
    Applied,
    Overridden,
    SkillDirectoryNotConfigured(PathBuf),
}

pub(crate) struct ConfigChangeOutcome {
    pub(crate) config: Config,
    pub(crate) effect: ConfigChangeEffect,
}

pub(crate) struct ConfigChangeBatchOutcome {
    pub(crate) config: Config,
    pub(crate) effects: Vec<ConfigChangeEffect>,
}

impl Config {
    /// Applies one validated global change, then reloads the merged effective
    /// configuration. The result says whether a project value overrode it.
    pub(crate) fn change_global(&self, change: ConfigChange) -> Result<ConfigChangeOutcome, Error> {
        let outcome = self.change_global_batch(vec![change])?;
        let effect = outcome
            .effects
            .into_iter()
            .next()
            .ok_or_else(|| Error::Config("configuration change produced no result".into()))?;
        Ok(ConfigChangeOutcome {
            config: outcome.config,
            effect,
        })
    }

    /// Validates every change before writing, updates the global JSON once,
    /// then reloads the merged effective configuration.
    pub(crate) fn change_global_batch(
        &self,
        changes: Vec<ConfigChange>,
    ) -> Result<ConfigChangeBatchOutcome, Error> {
        for change in &changes {
            change.validate()?;
        }
        if changes.iter().any(ConfigChange::writes) {
            self.update_global_json(|root| {
                for change in &changes {
                    change.apply_to_root(root, self)?;
                }
                Ok(())
            })?;
        }
        let config = self.reload()?;
        let effects = changes
            .iter()
            .map(|change| match change {
                ConfigChange::SkillDirectoryNotConfigured(path) => {
                    ConfigChangeEffect::SkillDirectoryNotConfigured(path.clone())
                }
                _ if change.is_effective(&config) => ConfigChangeEffect::Applied,
                _ => ConfigChangeEffect::Overridden,
            })
            .collect();
        Ok(ConfigChangeBatchOutcome { config, effects })
    }
}

impl ConfigChange {
    fn validate(&self) -> Result<(), Error> {
        match self {
            Self::Model(model) if model.trim().is_empty() => {
                Err(Error::Config("model name must not be empty".into()))
            }
            Self::MaxTokens(0) => Err(Error::Config(
                "max_tokens must be a positive integer".into(),
            )),
            Self::CompactThreshold(value) => {
                validate_bounded(*value, 0.1, 0.99, "compact_threshold").map(|_| ())
            }
            Self::StatusBar(layout) => layout.validate().map_err(Error::Config),
            Self::WebFetchMaxChars(value) => {
                validate_bounded(*value, 1, MAX_WEB_FETCH_MAX_CHARS, "web_fetch_max_chars")
                    .map(|_| ())
            }
            Self::MaxSubagents(value) => {
                validate_bounded(*value, 1, 16, "max_subagents").map(|_| ())
            }
            Self::SubagentModel(model) if model.trim().is_empty() => {
                Err(Error::Config("subagent_model must not be empty".into()))
            }
            Self::SubagentRequestBudget(value) => validate_bounded(
                *value,
                0,
                MAX_SUBAGENT_REQUEST_BUDGET,
                "subagent_request_budget",
            )
            .map(|_| ()),
            Self::SubagentTimeoutSecs(value) => validate_bounded(
                *value,
                0,
                MAX_SUBAGENT_TIMEOUT_SECS,
                "subagent_timeout_secs",
            )
            .map(|_| ()),
            Self::ContextWindow { model, window } if model.trim().is_empty() || *window == 0 => {
                Err(Error::Config(
                    "context_window requires a model and a positive integer".into(),
                ))
            }
            Self::Provider { name, base_url, .. } => {
                validate_provider_name(name)?;
                if matches!(name.as_str(), "anthropic" | "openai") {
                    return Err(Error::Config(format!(
                        "'{name}' is built in; use anthropic_base_url or openai_base_url"
                    )));
                }
                validate_http_url(base_url)
            }
            Self::ProviderModel {
                name,
                model,
                reasoning_efforts,
                context_window,
                alias,
            } => {
                validate_provider_name(name)?;
                if let Some(Some(alias)) = alias {
                    validate_model_alias(alias)?;
                }
                if *context_window == Some(0) {
                    return Err(Error::Config(
                        "provider model context window must be a positive integer".into(),
                    ));
                }
                if reasoning_efforts
                    .iter()
                    .any(|effort| !super::REASONING_EFFORTS.contains(&effort.as_str()))
                {
                    return Err(Error::Config("unsupported reasoning effort".into()));
                }
                if model.trim().is_empty() {
                    Err(Error::Config("provider model must not be empty".into()))
                } else {
                    Ok(())
                }
            }
            Self::RemoveProviderModel { name, model } => {
                validate_provider_name(name)?;
                if model.trim().is_empty() {
                    Err(Error::Config("provider model must not be empty".into()))
                } else {
                    Ok(())
                }
            }
            Self::AnthropicBaseUrl(url) | Self::OpenAiBaseUrl(url) => validate_http_url(url),
            Self::BraveApiKey(Some(key))
            | Self::FirecrawlApiKey(Some(key))
            | Self::AnthropicApiKey(Some(key))
            | Self::OpenAiApiKey(Some(key)) => validate_stored_api_key(key),
            Self::SearxngUrl(Some(url)) if url.trim_start().starts_with('$') => {
                validate_stored_api_key(url)
            }
            Self::SearxngUrl(Some(url)) => validate_http_url(url),
            _ => Ok(()),
        }
    }

    pub(crate) fn skill_directory(
        config: &Config,
        action: SkillDirectoryAction,
        raw_path: &str,
    ) -> Result<Self, Error> {
        if raw_path.trim().is_empty() {
            return Err(Error::Config("skill directory must not be empty".into()));
        }
        let path = expand_home_path(raw_path, &config.home_dir);
        let mut dirs = config.skill_dirs.clone();
        match action {
            SkillDirectoryAction::Add if !dirs.contains(&path) => dirs.push(path),
            SkillDirectoryAction::Add => {}
            SkillDirectoryAction::Remove => {
                let Some(index) = dirs.iter().position(|dir| dir == &path) else {
                    return Ok(Self::SkillDirectoryNotConfigured(path));
                };
                dirs.remove(index);
            }
        }
        Ok(Self::SkillDirectories(dirs))
    }

    fn writes(&self) -> bool {
        !matches!(self, Self::Reload | Self::SkillDirectoryNotConfigured(_))
    }

    fn apply_to_root(&self, root: &mut Map<String, Value>, config: &Config) -> Result<(), Error> {
        match self {
            Self::Reload => Ok(()),
            Self::Model(model) => insert_root(root, "model", json!(model)),
            Self::MaxTokens(tokens) => insert_root(root, "max_tokens", json!(tokens)),
            Self::ReasoningEffort { stored, .. } => {
                insert_root(root, "reasoning_effort", json!(stored))
            }
            Self::HideReasoning(hidden) => insert_root(root, "hide_reasoning", json!(hidden)),
            Self::AccentColor(color) => {
                root.insert("accent_color".into(), json!(color.config_value()));
                root.remove("status_bar_color");
                root.remove("text_box_color");
                Ok(())
            }
            Self::SelectionColor(selection) => insert_root(
                root,
                "selection_color",
                json!(UiColor::selection_config_value(*selection)),
            ),
            Self::StatusBar(layout) if layout == &StatusBarConfig::default() => {
                remove_root(root, "status_bar")
            }
            Self::StatusBar(layout) => insert_root(root, "status_bar", json!(layout)),
            Self::ScrollBar(enabled) => insert_root(root, "scroll_bar", json!(enabled)),
            Self::ScrollBarAutoHide(enabled) => {
                insert_root(root, "scroll_bar_auto_hide", json!(enabled))
            }
            Self::Bell(enabled) => insert_root(root, "bell", json!(enabled)),
            Self::Theme(theme) => insert_root(root, "theme", json!(theme.as_str())),
            Self::AutoCompact(enabled) => insert_root(root, "auto_compact", json!(enabled)),
            Self::CompactThreshold(threshold) => {
                insert_root(root, "compact_threshold", json!(threshold))
            }
            Self::WebBrowsing(enabled) => insert_root(root, "web_browsing", json!(enabled)),
            Self::Browser(enabled) => insert_root(root, "browser", json!(enabled)),
            Self::WebSearchProvider(provider) => {
                insert_root(root, "web_search_provider", json!(provider.as_str()))
            }
            Self::WebSearchFallback(enabled) => {
                insert_root(root, "web_search_fallback", json!(enabled))
            }
            Self::WebFetchMaxChars(limit) => insert_root(root, "web_fetch_max_chars", json!(limit)),
            Self::BraveApiKey(key) => match key {
                Some(key) => insert_root(root, "brave_api_key", json!(key)),
                None => remove_root(root, "brave_api_key"),
            },
            Self::FirecrawlApiKey(key) => match key {
                Some(key) => insert_root(root, "firecrawl_api_key", json!(key)),
                None => remove_root(root, "firecrawl_api_key"),
            },
            Self::SearxngUrl(url) => match url {
                Some(url) => insert_root(root, "searxng_url", json!(url)),
                None => remove_root(root, "searxng_url"),
            },
            Self::Subagents(enabled) => insert_root(root, "subagents", json!(enabled)),
            Self::MaxSubagents(limit) => insert_root(root, "max_subagents", json!(limit)),
            Self::SubagentModel(model) => insert_root(root, "subagent_model", json!(model)),
            Self::SubagentRequestBudget(budget) => {
                insert_root(root, "subagent_request_budget", json!(budget))
            }
            Self::SubagentTimeoutSecs(timeout) => {
                insert_root(root, "subagent_timeout_secs", json!(timeout))
            }
            Self::ContextWindow { model, window } => {
                object_field(root, "context_windows")?.insert(model.clone(), json!(window));
                Ok(())
            }
            Self::SkillDirectories(dirs) => {
                let home = config.home_dir.parent();
                let values = dirs
                    .iter()
                    .map(|dir| {
                        home.and_then(|home| dir.strip_prefix(home).ok())
                            .map_or_else(
                                || dir.display().to_string(),
                                |relative| format!("~/{}", relative.display()),
                            )
                    })
                    .collect::<Vec<_>>();
                insert_root(root, "skill_dirs", json!(values))
            }
            Self::SkillDirectoryNotConfigured(_) => Ok(()),
            Self::Provider {
                name,
                base_url,
                api_key,
            } => {
                let provider = provider_object(root, name)?;
                provider.insert("base_url".into(), json!(base_url));
                provider.insert("api".into(), json!(OPENAI_COMPLETIONS_API));
                provider.remove("baseUrl");
                if let Some(api_key) = api_key {
                    provider.remove("apiKey");
                    if api_key == "-" {
                        provider.remove("api_key");
                        provider.remove("auth_header");
                        provider.remove("authHeader");
                    } else {
                        provider.insert("api_key".into(), json!(api_key));
                        provider.insert("auth_header".into(), json!(true));
                    }
                }
                Ok(())
            }
            Self::ProviderModel {
                name,
                model,
                reasoning_efforts,
                context_window,
                alias,
            } => {
                let provider = provider_object(root, name)?;
                let models = provider
                    .entry("models".to_string())
                    .or_insert_with(|| Value::Array(Vec::new()));
                let Value::Array(models) = models else {
                    return Err(Error::Config(format!(
                        "providers.{name}.models must be an array"
                    )));
                };
                if let Some(entry) = models
                    .iter_mut()
                    .find(|entry| entry.get("id").and_then(Value::as_str) == Some(model))
                {
                    let entry = entry.as_object_mut().ok_or_else(|| {
                        Error::Config("provider model must be a JSON object".into())
                    })?;
                    entry.remove("reasoningEfforts");
                    entry.insert("reasoning_efforts".into(), json!(reasoning_efforts));
                    if let Some(window) = context_window {
                        entry.remove("contextWindow");
                        entry.insert("context_window".into(), json!(window));
                    }
                    match alias {
                        Some(Some(alias)) => {
                            entry.insert("name".into(), json!(alias));
                        }
                        Some(None) => {
                            entry.remove("name");
                        }
                        None => {}
                    }
                } else {
                    let mut entry = json!({"id": model, "reasoning_efforts": reasoning_efforts});
                    if let Some(window) = context_window {
                        entry["context_window"] = json!(window);
                    }
                    if let Some(Some(alias)) = alias {
                        entry["name"] = json!(alias);
                    }
                    models.push(entry);
                }
                Ok(())
            }
            Self::RemoveProviderModel { name, model } => {
                let Some(Value::Object(provider)) = root
                    .get_mut("providers")
                    .and_then(|providers| providers.get_mut(name))
                else {
                    return Ok(());
                };
                if let Some(Value::Array(models)) = provider.get_mut("models") {
                    models.retain(|entry| {
                        entry
                            .get("id")
                            .and_then(Value::as_str)
                            .or_else(|| entry.as_str())
                            != Some(model)
                    });
                }
                Ok(())
            }
            Self::AnthropicBaseUrl(url) => insert_root(root, "anthropic_base_url", json!(url)),
            Self::OpenAiBaseUrl(url) => insert_root(root, "openai_base_url", json!(url)),
            Self::AnthropicApiKey(key) => match key {
                Some(key) => insert_root(root, "anthropic_api_key", json!(key)),
                None => remove_root(root, "anthropic_api_key"),
            },
            Self::OpenAiApiKey(key) => match key {
                Some(key) => insert_root(root, "openai_api_key", json!(key)),
                None => remove_root(root, "openai_api_key"),
            },
            Self::SetupSkipped(skipped) => {
                if *skipped {
                    insert_root(root, "setup", json!("skipped"))
                } else {
                    remove_root(root, "setup")
                }
            }
        }
    }

    fn is_effective(&self, config: &Config) -> bool {
        match self {
            Self::Reload => true,
            Self::Model(model) => config.model.as_deref() == Some(model),
            Self::MaxTokens(tokens) => config.max_tokens == *tokens,
            Self::ReasoningEffort { effective, .. } => config.reasoning_effort == *effective,
            Self::HideReasoning(hidden) => config.hide_reasoning == *hidden,
            Self::AccentColor(color) => config.accent_color == *color,
            Self::SelectionColor(selection) => config.selection_color == *selection,
            Self::StatusBar(layout) => config.status_bar == *layout,
            Self::ScrollBar(enabled) => config.scroll_bar == *enabled,
            Self::ScrollBarAutoHide(enabled) => config.scroll_bar_auto_hide == *enabled,
            Self::Bell(enabled) => config.bell == *enabled,
            Self::Theme(theme) => config.theme == *theme,
            Self::AutoCompact(enabled) => config.auto_compact == *enabled,
            Self::CompactThreshold(threshold) => config.compact_threshold == *threshold,
            Self::WebBrowsing(enabled) => config.web_browsing == *enabled,
            Self::Browser(enabled) => config.browser == *enabled,
            Self::WebSearchProvider(provider) => config.web_search_provider == *provider,
            Self::WebSearchFallback(enabled) => config.web_search_fallback == *enabled,
            Self::WebFetchMaxChars(limit) => config.web_fetch_max_chars == *limit,
            Self::BraveApiKey(key) => config.brave_api_key == *key,
            Self::FirecrawlApiKey(key) => config.firecrawl_api_key == *key,
            Self::SearxngUrl(url) => config.searxng_url == *url,
            Self::Subagents(enabled) => config.subagents == *enabled,
            Self::MaxSubagents(limit) => config.max_subagents == *limit,
            Self::SubagentModel(model) => config.subagent_model == *model,
            Self::SubagentRequestBudget(budget) => config.subagent_request_budget == *budget,
            Self::SubagentTimeoutSecs(timeout) => config.subagent_timeout_secs == *timeout,
            Self::ContextWindow { model, window } => {
                config.context_windows.get(model) == Some(window)
            }
            Self::SkillDirectories(dirs) => config.skill_dirs == *dirs,
            Self::SkillDirectoryNotConfigured(_) => true,
            Self::Provider {
                name,
                base_url,
                api_key,
            } => config.providers.get(name).is_some_and(|provider| {
                provider.base_url == *base_url && api_key_is_effective(provider, api_key.as_deref())
            }),
            Self::ProviderModel {
                name,
                model,
                reasoning_efforts,
                context_window,
                alias,
            } => config.providers.get(name).is_some_and(|provider| {
                provider.models.iter().any(|entry| {
                    entry.id == *model
                        && entry.reasoning_efforts == *reasoning_efforts
                        && (context_window.is_none() || entry.context_window == *context_window)
                        && alias.as_ref().is_none_or(|alias| entry.name == *alias)
                })
            }),
            Self::RemoveProviderModel { name, model } => !config
                .providers
                .get(name)
                .is_some_and(|provider| provider.models.iter().any(|entry| entry.id == *model)),
            Self::AnthropicBaseUrl(url) => config.anthropic_base_url == *url,
            Self::OpenAiBaseUrl(url) => config.openai_base_url == *url,
            Self::AnthropicApiKey(key) => config.anthropic_api_key == *key,
            Self::OpenAiApiKey(key) => config.openai_api_key == *key,
            Self::SetupSkipped(skipped) => config.setup_skipped == *skipped,
        }
    }
}

fn insert_root(root: &mut Map<String, Value>, key: &str, value: Value) -> Result<(), Error> {
    root.insert(key.to_string(), value);
    Ok(())
}

fn remove_root(root: &mut Map<String, Value>, key: &str) -> Result<(), Error> {
    root.remove(key);
    Ok(())
}

/// Validates a built-in API key. `-` removes the stored key; otherwise the
/// value may be a literal, a `$NAME` or `${NAME}` reference, or `-` to clear.
pub(crate) fn parse_builtin_api_key(value: &str) -> Result<Option<String>, Error> {
    if value == "-" {
        return Ok(None);
    }
    if value.trim().is_empty() {
        return Err(Error::Config(
            "API key must not be empty; use '-' to remove the stored key".into(),
        ));
    }
    if let Some(reference) = value.strip_prefix("${") {
        let name = reference
            .strip_suffix('}')
            .ok_or_else(|| Error::Config("unterminated environment variable reference".into()))?;
        validate_environment_name(name)?;
    } else if let Some(name) = value.strip_prefix('$') {
        validate_environment_name(name)?;
    } else if value.starts_with('!') {
        return Err(Error::Config(
            "API keys beginning with '!' are not supported; use an environment variable reference"
                .into(),
        ));
    }
    Ok(Some(value.to_string()))
}

fn validate_stored_api_key(value: &str) -> Result<(), Error> {
    if parse_builtin_api_key(value)?.is_some() {
        Ok(())
    } else {
        Err(Error::Config(
            "use an empty API-key change to remove the stored key".into(),
        ))
    }
}

/// A model alias is shown in pickers, so it must be visible text on one line.
pub(crate) fn validate_model_alias(alias: &str) -> Result<(), Error> {
    if alias.trim().is_empty() {
        Err(Error::Config("model alias must not be empty".into()))
    } else if alias.chars().any(char::is_control) {
        Err(Error::Config(
            "model alias must not contain control characters".into(),
        ))
    } else {
        Ok(())
    }
}

pub(crate) fn validate_environment_name(name: &str) -> Result<(), Error> {
    let mut bytes = name.bytes();
    let valid_start = bytes
        .next()
        .is_some_and(|byte| byte.is_ascii_alphabetic() || byte == b'_');
    if valid_start && bytes.all(|byte| byte.is_ascii_alphanumeric() || byte == b'_') {
        Ok(())
    } else {
        Err(Error::Config("invalid environment variable name".into()))
    }
}

fn api_key_is_effective(provider: &ProviderConfig, requested: Option<&str>) -> bool {
    match requested {
        None => true,
        Some("-") => provider.api_key.is_none(),
        Some(value) => provider.api_key.as_deref() == Some(value),
    }
}

pub(crate) fn parse_on_off(value: &str) -> Result<bool, Error> {
    match value {
        "on" | "true" => Ok(true),
        "off" | "false" => Ok(false),
        _ => Err(Error::Config("expected on or off".into())),
    }
}

pub(crate) fn parse_threshold(value: &str) -> Result<f64, Error> {
    let threshold = if let Some(percent) = value.strip_suffix('%') {
        percent
            .parse::<f64>()
            .map_err(|_| Error::Config("invalid compaction percentage".into()))?
            / 100.0
    } else {
        value
            .parse::<f64>()
            .map_err(|_| Error::Config("invalid compaction threshold".into()))?
    };
    if !threshold.is_finite() {
        return Err(Error::Config(
            "compact_threshold must be between 0.1 and 0.99".into(),
        ));
    }
    validate_bounded(threshold, 0.1, 0.99, "compact_threshold")
}

fn validate_http_url(url: &str) -> Result<(), Error> {
    if url.starts_with("http://") || url.starts_with("https://") {
        Ok(())
    } else {
        Err(Error::Config(
            "provider URL must start with http:// or https://".into(),
        ))
    }
}

/// `providers.<name>` in a config file, created empty when missing.
fn provider_object<'a>(
    root: &'a mut Map<String, Value>,
    name: &str,
) -> Result<&'a mut Map<String, Value>, Error> {
    match object_field(root, "providers")?
        .entry(name.to_string())
        .or_insert_with(|| Value::Object(Map::new()))
    {
        Value::Object(provider) => Ok(provider),
        _ => Err(Error::Config(format!(
            "providers.{name} must be a JSON object"
        ))),
    }
}

#[cfg(test)]
mod tests {
    use std::fs;

    use super::*;

    struct TestDirs {
        root: PathBuf,
        home: PathBuf,
        project: PathBuf,
    }

    impl TestDirs {
        fn new(name: &str) -> Self {
            let root = crate::test_support::unique_temp_dir(&format!("config-change-{name}"));
            Self {
                home: root.join("home/.yawl"),
                project: root.join("project/.yawl"),
                root,
            }
        }

        fn config(&self) -> Config {
            Config::load_from(self.home.clone(), self.project.clone())
                .expect("test config should load")
        }
    }

    impl Drop for TestDirs {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    #[test]
    fn change_preserves_unrelated_json_and_reloads_effective_value() {
        let dirs = TestDirs::new("preserve");
        fs::create_dir_all(&dirs.home).expect("home config directory should be created");
        fs::write(
            dirs.home.join("config.json"),
            r#"{"unknown":{"keep":true},"max_tokens":100}"#,
        )
        .expect("global config should be written");
        let config = dirs.config();

        let outcome = config
            .change_global(ConfigChange::MaxTokens(2048))
            .expect("valid change should apply");

        assert_eq!(outcome.effect, ConfigChangeEffect::Applied);
        assert_eq!(outcome.config.max_tokens, 2048);
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("saved config should be readable"),
        )
        .expect("saved config should remain JSON");
        assert_eq!(saved["unknown"]["keep"], true);
    }

    #[test]
    fn model_reasoning_save_preserves_metadata_and_reports_project_override() {
        let dirs = TestDirs::new("model-reasoning");
        fs::create_dir_all(&dirs.home).unwrap();
        fs::write(dirs.home.join("config.json"), json!({
            "providers": {"local": {"base_url": "http://localhost/v1", "models": [
                {"id": "m", "name": "My model", "input": ["image"], "reasoningEfforts": ["low"], "custom": true},
                {"id": "other", "reasoning_efforts": ["medium"]}
            ]}}
        }).to_string()).unwrap();
        let config = dirs.config();
        let change = ConfigChange::ProviderModel {
            name: "local".into(),
            model: "m".into(),
            reasoning_efforts: vec!["high".into(), "ultra".into()],
            context_window: None,
            alias: None,
        };
        let outcome = config.change_global(change.clone()).unwrap();
        assert_eq!(outcome.effect, ConfigChangeEffect::Applied);
        assert_eq!(
            outcome.config.providers["local"].models[0].reasoning_efforts,
            ["high", "ultra"]
        );
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(dirs.home.join("config.json")).unwrap())
                .unwrap();
        let models = &saved["providers"]["local"]["models"];
        assert_eq!(models[0]["name"], "My model");
        assert_eq!(models[0]["input"], json!(["image"]));
        assert_eq!(models[0]["custom"], true);
        assert!(models[0].get("reasoningEfforts").is_none());
        assert_eq!(models[1]["reasoning_efforts"], json!(["medium"]));

        fs::create_dir_all(&dirs.project).unwrap();
        fs::write(
            dirs.project.join("config.json"),
            r#"{"providers":{"local":{"models":[{"id":"m","reasoning_efforts":[]}]}}}"#,
        )
        .unwrap();
        // Provider definitions in a project config apply only once the project
        // is trusted; without trust the global change would stay effective.
        let mut config = config;
        config.set_project_skills_trusted(true);
        config
            .apply_project_trusted_config()
            .expect("trusted project config should apply");
        let outcome = config.change_global(change).unwrap();
        assert_eq!(outcome.effect, ConfigChangeEffect::Overridden);
        assert!(
            outcome.config.providers["local"].models[0]
                .reasoning_efforts
                .is_empty()
        );
        assert!(
            config
                .change_global(ConfigChange::ProviderModel {
                    name: "local".into(),
                    model: "m".into(),
                    reasoning_efforts: vec!["typo".into()],
                    context_window: None,
                    alias: None,
                })
                .is_err()
        );
    }

    #[test]
    fn provider_model_sets_keeps_and_removes_an_alias() {
        let dirs = TestDirs::new("model-alias");
        fs::create_dir_all(&dirs.home).unwrap();
        fs::write(
            dirs.home.join("config.json"),
            json!({"providers": {"local": {"base_url": "http://localhost/v1", "models": [
                {"id": "C:\\models\\long-file-name.gguf"}
            ]}}})
            .to_string(),
        )
        .unwrap();
        let config = dirs.config();
        let change = |model: &str, alias: Option<Option<&str>>| ConfigChange::ProviderModel {
            name: "local".into(),
            model: model.into(),
            reasoning_efforts: Vec::new(),
            context_window: None,
            alias: alias.map(|alias| alias.map(str::to_string)),
        };
        let path = "C:\\models\\long-file-name.gguf";
        let listed = |config: &Config, spec: &str| {
            crate::model::available_models(config)
                .into_iter()
                .find(|(model, _)| model == spec)
                .map(|(_, label)| label)
        };

        let config = config
            .change_global_batch(vec![
                change(path, Some(Some("bonsai"))),
                change("new", Some(Some("New one"))),
            ])
            .unwrap()
            .config;
        assert_eq!(
            listed(&config, &format!("local:{path}")).as_deref(),
            Some("bonsai")
        );
        assert_eq!(listed(&config, "local:new").as_deref(), Some("New one"));

        let config = config.change_global(change(path, None)).unwrap().config;
        assert_eq!(
            config.providers["local"].models[0].name.as_deref(),
            Some("bonsai"),
            "no alias in the change keeps the saved one"
        );

        let config = config
            .change_global(change(path, Some(None)))
            .unwrap()
            .config;
        assert_eq!(config.providers["local"].models[0].name, None);
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(dirs.home.join("config.json")).unwrap())
                .unwrap();
        assert!(
            saved["providers"]["local"]["models"][0]
                .get("name")
                .is_none()
        );

        for alias in ["  ", "two\nlines"] {
            assert!(
                config
                    .change_global(change(path, Some(Some(alias))))
                    .is_err()
            );
        }
    }

    #[test]
    fn provider_model_records_a_discovered_context_window() {
        let dirs = TestDirs::new("model-context-window");
        fs::create_dir_all(&dirs.home).unwrap();
        fs::write(
            dirs.home.join("config.json"),
            json!({
                "providers": {"local": {"base_url": "http://localhost/v1", "models": [
                    {"id": "old", "contextWindow": 131072},
                    {"id": "kept", "contextWindow": 32768}
                ]}}
            })
            .to_string(),
        )
        .unwrap();
        let config = dirs.config();
        let change = |model: &str, context_window| ConfigChange::ProviderModel {
            name: "local".into(),
            model: model.into(),
            reasoning_efforts: Vec::new(),
            context_window,
            alias: None,
        };
        let outcome = config
            .change_global_batch(vec![
                change("old", Some(65_536)),
                change("kept", None),
                change("new", Some(262_144)),
            ])
            .unwrap();
        assert!(
            outcome
                .effects
                .iter()
                .all(|effect| *effect == ConfigChangeEffect::Applied)
        );
        let window = |model: &str| crate::model::context_window(&outcome.config, model);
        assert_eq!(window("local:old"), 65_536);
        assert_eq!(window("local:kept"), 32_768);
        assert_eq!(window("local:new"), 262_144);

        let saved: Value =
            serde_json::from_str(&fs::read_to_string(dirs.home.join("config.json")).unwrap())
                .unwrap();
        let models = &saved["providers"]["local"]["models"];
        assert!(models[0].get("contextWindow").is_none());
        assert_eq!(models[0]["context_window"], 65_536);
        assert_eq!(models[1]["contextWindow"], 32_768);
        assert!(config.change_global(change("zero", Some(0))).is_err());
    }

    #[test]
    fn removing_a_provider_model_keeps_the_provider_and_other_models() {
        let dirs = TestDirs::new("remove-model");
        fs::create_dir_all(&dirs.home).unwrap();
        fs::write(
            dirs.home.join("config.json"),
            json!({
                "model": "local:gone",
                "providers": {"local": {"base_url": "http://localhost/v1", "custom": 1, "models": [
                    {"id": "gone", "name": "Gone"},
                    {"id": "kept:free", "reasoning_efforts": ["low"]}
                ]}}
            })
            .to_string(),
        )
        .unwrap();
        let config = dirs.config();
        let change = ConfigChange::RemoveProviderModel {
            name: "local".into(),
            model: "gone".into(),
        };
        let outcome = config.change_global(change.clone()).unwrap();
        assert_eq!(outcome.effect, ConfigChangeEffect::Applied);
        let ids = outcome.config.providers["local"]
            .models
            .iter()
            .map(|model| model.id.as_str())
            .collect::<Vec<_>>();
        assert_eq!(ids, ["kept:free"]);
        let saved: Value =
            serde_json::from_str(&fs::read_to_string(dirs.home.join("config.json")).unwrap())
                .unwrap();
        assert_eq!(saved["providers"]["local"]["custom"], 1);
        assert_eq!(
            saved["model"], "local:gone",
            "the active model is untouched"
        );
        assert_eq!(
            saved["providers"]["local"]["models"],
            json!([{"id": "kept:free", "reasoning_efforts": ["low"]}])
        );

        let again = outcome.config.change_global(change).unwrap();
        assert_eq!(again.effect, ConfigChangeEffect::Applied);
        assert!(
            config
                .change_global(ConfigChange::RemoveProviderModel {
                    name: "missing".into(),
                    model: "gone".into(),
                })
                .is_ok_and(|outcome| outcome.effect == ConfigChangeEffect::Applied)
        );
    }

    #[test]
    fn change_reports_when_project_config_overrides_global_value() {
        let dirs = TestDirs::new("override");
        fs::create_dir_all(&dirs.project).expect("project config directory should be created");
        fs::write(dirs.project.join("config.json"), r#"{"max_tokens":4096}"#)
            .expect("project config should be written");
        let config = dirs.config();

        let outcome = config
            .change_global(ConfigChange::MaxTokens(2048))
            .expect("global value should still be saved");

        assert_eq!(outcome.effect, ConfigChangeEffect::Overridden);
        assert_eq!(outcome.config.max_tokens, 4096);
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("saved global config should be readable"),
        )
        .expect("saved global config should remain JSON");
        assert_eq!(saved["max_tokens"], 2048);
    }

    #[test]
    fn status_bar_change_persists_and_default_removes_the_key() {
        let dirs = TestDirs::new("status-bar");
        let config = dirs.config();
        let layout = StatusBarConfig {
            style: crate::config::StatusBarStyle::Plain,
            items: StatusBarConfig::default()
                .items
                .into_iter()
                .filter(|item| item.kind != crate::config::StatusBarKind::Reasoning)
                .collect(),
            ..StatusBarConfig::default()
        };

        let outcome = config
            .change_global(ConfigChange::StatusBar(layout.clone()))
            .expect("valid status bar should save");
        assert_eq!(outcome.config.status_bar, layout);
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("saved config should be readable"),
        )
        .expect("saved config should remain JSON");
        assert_eq!(saved["status_bar"]["style"], "plain");

        let reset = outcome
            .config
            .change_global(ConfigChange::StatusBar(StatusBarConfig::default()))
            .expect("default status bar should reset");
        assert_eq!(reset.config.status_bar, StatusBarConfig::default());
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("reset config should be readable"),
        )
        .expect("reset config should remain JSON");
        assert!(saved.get("status_bar").is_none());
    }

    #[test]
    fn project_status_bar_replaces_the_saved_global_layout() {
        let dirs = TestDirs::new("status-bar-override");
        fs::create_dir_all(&dirs.project).expect("project config directory should be created");
        fs::write(
            dirs.project.join("config.json"),
            r#"{"status_bar":{"style":"plain","separator":"","items":[]}}"#,
        )
        .expect("project config should be written");
        let config = dirs.config();

        let outcome = config
            .change_global(ConfigChange::StatusBar(StatusBarConfig::default()))
            .expect("global status bar should still save");

        assert_eq!(outcome.effect, ConfigChangeEffect::Overridden);
        assert!(outcome.config.status_bar.items.is_empty());
        assert_eq!(
            outcome.config.status_bar.style,
            crate::config::StatusBarStyle::Plain
        );
    }

    #[test]
    fn invalid_change_does_not_create_global_config() {
        let dirs = TestDirs::new("invalid");
        let config = dirs.config();

        let error = config
            .change_global(ConfigChange::CompactThreshold(0.05))
            .err()
            .expect("invalid threshold should fail");

        assert!(error.to_string().contains("between 0.1 and 0.99"));
        assert!(!dirs.home.join("config.json").exists());
    }

    #[test]
    fn batch_validation_is_atomic_and_writes_nothing_on_error() {
        let dirs = TestDirs::new("invalid-batch");
        fs::create_dir_all(&dirs.home).expect("home config directory should be created");
        let original = r#"{"unknown":{"keep":true},"max_tokens":100}"#;
        fs::write(dirs.home.join("config.json"), original)
            .expect("global config should be written");
        let config = dirs.config();

        let result = config.change_global_batch(vec![
            ConfigChange::MaxTokens(2048),
            ConfigChange::CompactThreshold(0.05),
        ]);

        assert!(result.is_err());
        assert_eq!(
            fs::read_to_string(dirs.home.join("config.json"))
                .expect("global config should remain readable"),
            original
        );
    }

    #[test]
    fn valid_batch_preserves_unrelated_provider_metadata() {
        let dirs = TestDirs::new("provider-batch");
        fs::create_dir_all(&dirs.home).expect("home config directory should be created");
        fs::write(
            dirs.home.join("config.json"),
            r#"{
                "providers": {
                    "local": {
                        "base_url": "http://old.test/v1",
                        "api": "openai-completions",
                        "headers": {"x-custom": "keep"},
                        "models": [{"id": "listed"}],
                        "compat": {"max_tokens_field": "max_completion_tokens"}
                    }
                },
                "unknown": true
            }"#,
        )
        .expect("global config should be written");
        let config = dirs.config();

        let outcome = config
            .change_global_batch(vec![
                ConfigChange::Provider {
                    name: "local".into(),
                    base_url: "http://new.test/v1".into(),
                    api_key: None,
                },
                ConfigChange::Model("local:listed".into()),
            ])
            .expect("valid batch should apply");

        assert_eq!(outcome.effects.len(), 2);
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("saved config should be readable"),
        )
        .expect("saved config should remain JSON");
        assert_eq!(
            saved["providers"]["local"]["base_url"],
            "http://new.test/v1"
        );
        assert_eq!(saved["providers"]["local"]["headers"]["x-custom"], "keep");
        assert_eq!(saved["providers"]["local"]["models"][0]["id"], "listed");
        assert_eq!(
            saved["providers"]["local"]["compat"]["max_tokens_field"],
            "max_completion_tokens"
        );
        assert_eq!(saved["unknown"], true);
    }

    #[test]
    fn accent_color_change_is_validated_persisted_and_reloaded() {
        let dirs = TestDirs::new("color");
        fs::create_dir_all(&dirs.home).expect("home config directory should be created");
        fs::write(
            dirs.home.join("config.json"),
            r#"{"status_bar_color":"white","text_box_color":"blue"}"#,
        )
        .expect("legacy colors should be written");
        let config = dirs.config();

        let outcome = config
            .change_global(ConfigChange::AccentColor(
                UiColor::parse("#123abc").expect("test color should parse"),
            ))
            .expect("valid RGB color should apply");

        assert_eq!(outcome.effect, ConfigChangeEffect::Applied);
        assert_eq!(outcome.config.accent_color, UiColor::new(0x12, 0x3a, 0xbc));
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("saved config should be readable"),
        )
        .expect("saved config should remain JSON");
        assert_eq!(saved["accent_color"], "#123abc");
        assert!(saved.get("status_bar_color").is_none());
        assert!(saved.get("text_box_color").is_none());

        assert!(UiColor::parse("transparent").is_err());
    }

    #[test]
    fn selection_color_change_supports_accent_and_explicit_colors() {
        let dirs = TestDirs::new("selection-color");
        let config = dirs.config();
        assert_eq!(config.selection_color, None);

        let outcome = config
            .change_global(ConfigChange::SelectionColor(
                UiColor::parse_selection("blue").expect("test selection should parse"),
            ))
            .expect("a palette color should apply");
        assert_eq!(outcome.effect, ConfigChangeEffect::Applied);
        assert_eq!(
            outcome.config.selection_color,
            Some(UiColor::new(117, 169, 255))
        );
        assert_eq!(
            outcome.config.effective_selection_color(),
            UiColor::new(117, 169, 255)
        );
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("saved config should be readable"),
        )
        .expect("saved config should remain JSON");
        assert_eq!(saved["selection_color"], "blue");

        let outcome = outcome
            .config
            .change_global(ConfigChange::SelectionColor(None))
            .expect("'accent' should restore following the accent color");
        assert_eq!(outcome.config.selection_color, None);
        assert_eq!(
            outcome.config.effective_selection_color(),
            outcome.config.accent_color
        );

        assert!(UiColor::parse_selection("transparent").is_err());
    }

    #[test]
    fn scroll_bar_change_is_validated_persisted_and_reloaded() {
        let dirs = TestDirs::new("scroll-bar");
        let config = dirs.config();
        assert!(config.scroll_bar);

        let outcome = config
            .change_global(ConfigChange::ScrollBar(false))
            .expect("a valid on/off value should apply");

        assert_eq!(outcome.effect, ConfigChangeEffect::Applied);
        assert!(!outcome.config.scroll_bar);
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("saved config should be readable"),
        )
        .expect("saved config should remain JSON");
        assert_eq!(saved["scroll_bar"], false);

        let error = parse_on_off("maybe").expect_err("non-boolean values should fail parsing");
        assert!(error.to_string().contains("on or off"));
    }

    #[test]
    fn scroll_bar_auto_hide_change_is_validated_persisted_and_reloaded() {
        let dirs = TestDirs::new("scroll-bar-auto-hide");
        let config = dirs.config();
        assert!(config.scroll_bar_auto_hide);

        let outcome = config
            .change_global(ConfigChange::ScrollBarAutoHide(false))
            .expect("a valid on/off value should apply");

        assert_eq!(outcome.effect, ConfigChangeEffect::Applied);
        assert!(!outcome.config.scroll_bar_auto_hide);
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("saved config should be readable"),
        )
        .expect("saved config should remain JSON");
        assert_eq!(saved["scroll_bar_auto_hide"], false);

        let error = parse_on_off("maybe").expect_err("non-boolean values should fail parsing");
        assert!(error.to_string().contains("on or off"));
    }

    #[test]
    fn bell_change_is_validated_persisted_and_reloaded() {
        let dirs = TestDirs::new("bell");
        let config = dirs.config();
        assert!(config.bell);

        let outcome = config
            .change_global(ConfigChange::Bell(false))
            .expect("a valid on/off value should apply");

        assert_eq!(outcome.effect, ConfigChangeEffect::Applied);
        assert!(!outcome.config.bell);
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("saved config should be readable"),
        )
        .expect("saved config should remain JSON");
        assert_eq!(saved["bell"], false);
    }

    #[test]
    fn theme_change_is_persisted_and_reloaded() {
        let dirs = TestDirs::new("theme");
        let config = dirs.config();
        assert_eq!(config.theme, Theme::Auto);

        let outcome = config
            .change_global(ConfigChange::Theme(Theme::Light))
            .expect("a valid theme should apply");

        assert_eq!(outcome.effect, ConfigChangeEffect::Applied);
        assert_eq!(outcome.config.theme, Theme::Light);
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("saved config should be readable"),
        )
        .expect("saved config should remain JSON");
        assert_eq!(saved["theme"], "light");
        assert!("sepia".parse::<Theme>().is_err());
    }

    #[test]
    fn removing_an_unknown_skill_directory_is_a_non_persisting_outcome() {
        let dirs = TestDirs::new("unknown-skill-directory");
        let config = dirs.config();
        let missing = dirs.root.join("missing-skills");

        let change = ConfigChange::skill_directory(
            &config,
            SkillDirectoryAction::Remove,
            &missing.display().to_string(),
        )
        .expect("skill-directory request should parse");
        let outcome = config
            .change_global(change)
            .expect("missing directory should be reported without failing");

        assert_eq!(
            outcome.effect,
            ConfigChangeEffect::SkillDirectoryNotConfigured(missing)
        );
        assert!(!dirs.home.join("config.json").exists());
    }

    #[test]
    fn builtin_key_changes_store_validate_and_reload() {
        let dirs = TestDirs::new("builtin-keys");
        let config = dirs.config();

        let stored = config
            .change_global(ConfigChange::AnthropicApiKey(Some("sk-ant-test".into())))
            .expect("a literal anthropic key should apply");
        assert_eq!(stored.effect, ConfigChangeEffect::Applied);
        assert_eq!(
            stored.config.anthropic_api_key.as_deref(),
            Some("sk-ant-test")
        );

        let reference = stored
            .config
            .change_global(ConfigChange::OpenAiApiKey(Some("$OPENAI_TEST_KEY".into())))
            .expect("an environment reference should apply");
        assert_eq!(
            reference.config.openai_api_key.as_deref(),
            Some("$OPENAI_TEST_KEY")
        );

        let removed = reference
            .config
            .change_global(ConfigChange::OpenAiApiKey(None))
            .expect("removing the stored key should apply");
        assert_eq!(removed.config.openai_api_key, None);

        assert!(parse_builtin_api_key("").is_err());
        assert!(parse_builtin_api_key("$2BAD").is_err());
        assert!(
            removed
                .config
                .change_global(ConfigChange::AnthropicApiKey(Some("!invalid".into())))
                .is_err()
        );
        assert!(
            removed
                .config
                .change_global(ConfigChange::OpenAiApiKey(Some("${BROKEN".into())))
                .is_err()
        );
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("saved keys should be readable"),
        )
        .expect("saved config should be JSON");
        assert_eq!(saved["anthropic_api_key"], "sk-ant-test");
        assert!(saved.get("openai_api_key").is_none());
    }

    #[test]
    fn web_changes_store_validate_and_remove_keys() {
        let dirs = TestDirs::new("web");
        let config = dirs.config();
        let enabled = config
            .change_global(ConfigChange::WebBrowsing(true))
            .expect("web browsing should enable");
        let provider = enabled
            .config
            .change_global(ConfigChange::WebSearchProvider(
                WebSearchProvider::Firecrawl,
            ))
            .expect("provider should apply");
        let limited = provider
            .config
            .change_global(ConfigChange::WebFetchMaxChars(12_345))
            .expect("limit should apply");
        let keyed = limited
            .config
            .change_global(ConfigChange::FirecrawlApiKey(Some(
                "$FIRECRAWL_TEST_KEY".into(),
            )))
            .expect("key reference should apply");
        assert!(keyed.config.web_browsing);
        assert_eq!(
            keyed.config.web_search_provider,
            WebSearchProvider::Firecrawl
        );
        assert_eq!(keyed.config.web_fetch_max_chars, 12_345);
        assert_eq!(
            keyed.config.firecrawl_api_key.as_deref(),
            Some("$FIRECRAWL_TEST_KEY")
        );

        let removed = keyed
            .config
            .change_global(ConfigChange::FirecrawlApiKey(None))
            .expect("key removal should apply");
        assert_eq!(removed.config.firecrawl_api_key, None);

        let no_fallback = removed
            .config
            .change_global(ConfigChange::WebSearchFallback(false))
            .expect("fallback should turn off");
        assert!(!no_fallback.config.web_search_fallback);
        let with_url = no_fallback
            .config
            .change_global(ConfigChange::SearxngUrl(Some(
                "http://localhost:8080".into(),
            )))
            .expect("address should apply");
        assert_eq!(
            with_url.config.searxng_url.as_deref(),
            Some("http://localhost:8080")
        );
        let with_reference = with_url
            .config
            .change_global(ConfigChange::SearxngUrl(Some("$SEARXNG_TEST_URL".into())))
            .expect("address reference should apply");
        assert_eq!(
            with_reference.config.searxng_url.as_deref(),
            Some("$SEARXNG_TEST_URL")
        );
        assert!(
            with_reference
                .config
                .change_global(ConfigChange::SearxngUrl(Some("not a url".into())))
                .is_err()
        );
        let without_url = with_reference
            .config
            .change_global(ConfigChange::SearxngUrl(None))
            .expect("address removal should apply");
        assert_eq!(without_url.config.searxng_url, None);
        assert!(
            removed
                .config
                .change_global(ConfigChange::WebFetchMaxChars(0))
                .is_err()
        );
        assert!("other".parse::<WebSearchProvider>().is_err());
    }

    #[test]
    fn setup_marker_round_trips_and_clears() {
        let dirs = TestDirs::new("setup-marker");
        let config = dirs.config();
        assert!(!config.setup_skipped);

        let skipped = config
            .change_global(ConfigChange::SetupSkipped(true))
            .expect("skipping setup should persist");
        assert!(skipped.config.setup_skipped);

        let restored = skipped
            .config
            .change_global(ConfigChange::SetupSkipped(false))
            .expect("clearing the marker should persist");
        assert!(!restored.config.setup_skipped);

        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("saved marker config should be readable"),
        )
        .expect("saved config should be JSON");
        assert!(saved.get("setup").is_none());
    }

    #[test]
    fn subagent_changes_validate_persist_and_reload() {
        let dirs = TestDirs::new("subagents");
        let config = dirs.config();
        let enabled = config
            .change_global(ConfigChange::Subagents(true))
            .expect("subagents should enable");
        let limited = enabled
            .config
            .change_global(ConfigChange::MaxSubagents(16))
            .expect("maximum valid subagent limit should apply");
        let modeled = limited
            .config
            .change_global(ConfigChange::SubagentModel("inherit".into()))
            .expect("inherit should be persisted");
        let budgeted = modeled
            .config
            .change_global(ConfigChange::SubagentRequestBudget(50))
            .expect("valid request budget should apply");
        let timed = budgeted
            .config
            .change_global(ConfigChange::SubagentTimeoutSecs(300))
            .expect("valid timeout should apply");

        assert!(timed.config.subagents);
        assert_eq!(timed.config.max_subagents, 16);
        assert_eq!(timed.config.subagent_model, "inherit");
        assert_eq!(timed.config.subagent_request_budget, 50);
        assert_eq!(timed.config.subagent_timeout_secs, 300);
        assert!(
            timed
                .config
                .change_global(ConfigChange::MaxSubagents(17))
                .is_err()
        );
        assert!(
            timed
                .config
                .change_global(ConfigChange::SubagentRequestBudget(1001))
                .is_err()
        );
        assert!(
            timed
                .config
                .change_global(ConfigChange::SubagentTimeoutSecs(86_401))
                .is_err()
        );
        let saved: Value = serde_json::from_str(
            &fs::read_to_string(dirs.home.join("config.json"))
                .expect("saved subagent config should be readable"),
        )
        .expect("saved subagent config should be JSON");
        assert_eq!(saved["subagents"], true);
        assert_eq!(saved["max_subagents"], 16);
        assert_eq!(saved["subagent_model"], "inherit");
        assert_eq!(saved["subagent_request_budget"], 50);
        assert_eq!(saved["subagent_timeout_secs"], 300);
    }
}

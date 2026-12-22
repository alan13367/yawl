//! The effective `Config`, with project or scratch workspace identity and
//! session scope. Loading, storage, and changes live in child modules.

use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

mod change;
mod loading;
mod schema;
mod storage;
mod types;

pub(crate) use change::{
    ConfigChange, ConfigChangeEffect, SkillDirectoryAction, parse_builtin_api_key, parse_on_off,
    parse_threshold, validate_environment_name, validate_model_alias,
};
pub(crate) use loading::{
    LOCAL_PROVIDERS, bounded_message, expand_home_path, parse_bounded, validate_bounded,
    validate_file_value,
};
pub(crate) use schema::validate_file_shape;
pub(crate) use storage::{
    ValueError, ValuePart, config_value_parts, read_json_object, resolve_config_value,
    write_json_object,
};
pub use types::{
    ModelConfig, OpenAiCompatibility, ProviderConfig, WebSearchProvider, WorkspaceKind,
};
pub(crate) use types::{
    REASONING_EFFORTS, StatusBarConfig, StatusBarFormat, StatusBarItemConfig, StatusBarKind,
    StatusBarStyle, StatusBarVisibility, Theme, UiColor,
};

use storage::{object_field, validate_provider_name};

pub const DEFAULT_ANTHROPIC_BASE_URL: &str = "https://api.anthropic.com";
pub const DEFAULT_OPENAI_BASE_URL: &str = "https://api.openai.com/v1";
pub const DEFAULT_MAX_TOKENS: u32 = 8192;
pub const DEFAULT_COMPACT_THRESHOLD: f64 = 0.85;
pub const DEFAULT_MAX_SUBAGENTS: usize = 3;
pub const DEFAULT_SUBAGENT_MODEL: &str = "inherit";
pub const DEFAULT_SUBAGENT_REQUEST_BUDGET: usize = 200;
pub const DEFAULT_SUBAGENT_TIMEOUT_SECS: u64 = 0;
pub const DEFAULT_WEB_FETCH_MAX_CHARS: usize = 20_000;
pub const MAX_WEB_FETCH_MAX_CHARS: usize = 50_000;
pub const MAX_SUBAGENT_REQUEST_BUDGET: usize = 1000;
pub const MAX_SUBAGENT_TIMEOUT_SECS: u64 = 86_400;
const OPENAI_COMPLETIONS_API: &str = "openai-completions";

/// Effective configuration: defaults <- `~/.yawl/config.json` <-
/// `./.yawl/config.json`.
#[derive(Debug, Clone)]
pub struct Config {
    pub model: Option<String>,
    pub anthropic_base_url: String,
    pub openai_base_url: String,
    pub max_tokens: u32,
    /// Reasoning effort sent when supported by the active model (`minimal` through `ultra`).
    /// `None` leaves the provider default unchanged.
    pub reasoning_effort: Option<String>,
    pub hide_reasoning: bool,
    pub(crate) accent_color: UiColor,
    /// Highlight color for the selected row in menus and pickers. `None`
    /// follows the accent color.
    pub(crate) selection_color: Option<UiColor>,
    /// Ordered status items and their presentation.
    pub(crate) status_bar: StatusBarConfig,
    /// Whether the TUI draws a transcript scroll bar.
    pub scroll_bar: bool,
    /// Whether an idle transcript scroll bar hides itself after a pause.
    pub scroll_bar_auto_hide: bool,
    /// Whether the terminal bell rings when a turn settles or a model
    /// question needs an answer.
    pub bell: bool,
    /// Background the interface colors target; `auto` asks the terminal.
    pub(crate) theme: Theme,
    pub context_windows: HashMap<String, u64>,
    pub auto_compact: bool,
    pub compact_threshold: f64,
    /// Whether the model-facing web search and fetch tools are enabled.
    pub web_browsing: bool,
    /// Search service used by `web_search`.
    pub web_search_provider: WebSearchProvider,
    /// Whether other configured search services may answer when the selected
    /// one cannot.
    pub web_search_fallback: bool,
    /// Maximum cleaned page characters returned by `web_fetch`.
    pub web_fetch_max_chars: usize,
    /// Brave key stored in config, used when `BRAVE_API_KEY` is unset.
    pub brave_api_key: Option<String>,
    /// Firecrawl key stored in config, used when `FIRECRAWL_API_KEY` is unset.
    pub firecrawl_api_key: Option<String>,
    /// SearXNG address stored in config, used when `SEARXNG_URL` is unset.
    pub searxng_url: Option<String>,
    /// Whether the model may test local pages in a headless browser.
    pub browser: bool,
    /// Shell command that must pass before a turn that changed files finishes.
    pub verify_command: Option<String>,
    /// Whether model-facing subagent orchestration tools are enabled.
    pub subagents: bool,
    /// Maximum number of subagents that may own active worker slots.
    pub max_subagents: usize,
    /// Default model for new subagents. `inherit` snapshots the parent model.
    pub subagent_model: String,
    /// Maximum model requests per subagent run before wrap-up steering,
    /// followed by a hard stop. `0` disables the budget.
    pub subagent_request_budget: usize,
    /// Wall-clock limit per subagent run in seconds. `0` disables it.
    pub subagent_timeout_secs: u64,
    /// Directories containing `NAME/SKILL.md` or `NAME.md` skills. Replacing
    /// this list programmatically replaces the configured skill roots.
    pub skill_dirs: Vec<PathBuf>,
    /// Skill directories from defaults plus the global config, before any
    /// project override. Project-controlled roots stay separate so trust can
    /// gate them without suppressing global skills.
    pub(crate) global_skill_dirs: Vec<PathBuf>,
    /// A `skill_dirs` override supplied by `./.yawl/config.json`.
    pub(crate) project_skill_dirs: Option<Vec<PathBuf>>,
    /// Whether project-controlled settings and sources may be used this
    /// invocation: `AGENTS.md` instructions, skill sources, subagent presets,
    /// `./.yawl/tools/` manifests, verify command, and provider settings.
    pub(crate) project_skills_trusted: bool,
    pub providers: HashMap<String, ProviderConfig>,
    /// Whether the user explicitly skipped onboarding, suppressing the
    /// first-run setup prompt.
    pub setup_skipped: bool,
    /// Anthropic key stored in config, used when `ANTHROPIC_API_KEY` is unset.
    pub anthropic_api_key: Option<String>,
    /// OpenAI key stored in config, used when `OPENAI_API_KEY` is unset.
    pub openai_api_key: Option<String>,
    /// `~/.yawl`.
    pub home_dir: PathBuf,
    /// The directory the agent works in: where its commands run, what its
    /// relative paths mean, and which project its sessions belong to. Nothing
    /// below startup may ask the process for its directory instead, because
    /// one process can hold agents for several projects.
    pub work_dir: PathBuf,
    /// `.yawl` in the working directory.
    pub project_dir: PathBuf,
    /// Whether this is a user-selected project or a Yawl-managed scratch chat.
    pub(crate) workspace: WorkspaceKind,
    /// The shared parent of per-chat directories, when this is a scratch config.
    pub(crate) scratch_root: Option<PathBuf>,
    /// True when `./.yawl/config.json` set a trust-gated field (provider
    /// endpoint, base URL, or credential) that has not been applied yet.
    pub(crate) project_config_restricted: bool,
}

impl Config {
    pub fn set_project_skills_trusted(&mut self, trusted: bool) {
        self.project_skills_trusted = trusted;
    }

    pub fn project_skills_trusted(&self) -> bool {
        self.project_skills_trusted
    }

    /// True when the project config set provider endpoints, base URLs, or
    /// credentials that are withheld until the project is trusted.
    pub fn project_config_restricted(&self) -> bool {
        self.project_config_restricted
    }

    pub(crate) fn has_project_skill_override(&self) -> bool {
        self.skill_dir_sources().1.is_some()
    }

    pub(crate) fn skill_dir_sources(&self) -> (&[PathBuf], Option<&[PathBuf]>) {
        let loaded_effective = self
            .project_skill_dirs
            .as_deref()
            .unwrap_or(&self.global_skill_dirs);
        if self.skill_dirs.as_slice() != loaded_effective {
            (&self.skill_dirs, None)
        } else {
            (&self.global_skill_dirs, self.project_skill_dirs.as_deref())
        }
    }

    /// The menu selection highlight color: the explicit `selection_color`
    /// when set, otherwise the accent color.
    pub(crate) fn effective_selection_color(&self) -> UiColor {
        self.selection_color.unwrap_or(self.accent_color)
    }

    pub fn global_config_path(&self) -> PathBuf {
        self.home_dir.join("config.json")
    }

    pub fn project_config_path(&self) -> PathBuf {
        self.project_dir.join("config.json")
    }

    /// The project config's path for messages, relative to the project.
    pub(crate) fn shown_project_config_path(&self) -> PathBuf {
        crate::paths::relative_to(&self.project_config_path(), &self.work_dir).to_path_buf()
    }

    pub fn sessions_dir(&self) -> PathBuf {
        self.home_dir.join("sessions")
    }

    /// Tool scan order. Later directories override earlier ones on name
    /// collisions, so project tools win over global tools.
    pub fn tool_dirs(&self) -> [PathBuf; 2] {
        [self.home_dir.join("tools"), self.project_dir.join("tools")]
    }

    /// Subagent preset scan order. Later directories override earlier ones
    /// on name collisions, so project presets win over global presets when
    /// the project is trusted.
    pub fn agent_dirs(&self) -> [PathBuf; 2] {
        [
            self.home_dir.join("agents"),
            self.project_dir.join("agents"),
        ]
    }

    /// Directory containing sessions scoped to the project that owns `cwd`.
    pub fn project_sessions_dir(&self, cwd: &Path) -> PathBuf {
        project_sessions(&self.home_dir, cwd)
    }

    pub(crate) fn workspace(&self) -> WorkspaceKind {
        self.workspace
    }

    /// The parent of the per-chat directories in a scratch workspace.
    pub(crate) fn scratch_root(&self) -> PathBuf {
        self.scratch_root
            .clone()
            .unwrap_or_else(|| scratch_root(&self.home_dir))
    }

    /// Sets both the shared scratch root and the initial working directory.
    pub(crate) fn set_scratch_root(&mut self, root: PathBuf) {
        self.scratch_root =
            Some(crate::paths::canonicalize(&root).unwrap_or_else(|_| root.clone()));
        self.set_scratch_work_dir(root);
    }

    /// Points a scratch agent at the directory belonging to one session. Trust
    /// belongs to a directory, so another one starts with what is remembered
    /// for it, which is nothing for a new chat.
    pub(crate) fn set_scratch_work_dir(&mut self, work_dir: PathBuf) {
        self.workspace = WorkspaceKind::Scratch;
        self.home_dir =
            crate::paths::canonicalize(&self.home_dir).unwrap_or_else(|_| self.home_dir.clone());
        let work_dir = crate::paths::canonicalize(&work_dir).unwrap_or(work_dir);
        if work_dir == self.work_dir {
            return;
        }
        self.project_dir = work_dir.join(".yawl");
        self.work_dir = work_dir;
        self.project_skills_trusted = matches!(
            crate::trust::load(&self.home_dir, &self.trust_root()),
            Ok(crate::trust::Decision::Trusted)
        );
    }

    /// The directory a trust decision is about.
    pub(crate) fn trust_root(&self) -> PathBuf {
        crate::trust::root_in(self.workspace, &self.work_dir)
    }

    /// Session storage layout for the workspace that owns `cwd`.
    pub fn session_dirs(&self, cwd: &Path) -> SessionDirs {
        if self.workspace == WorkspaceKind::Scratch {
            let project = self.sessions_dir().join("scratch");
            return SessionDirs {
                search: vec![project.clone()],
                project,
            };
        }
        let projects = self.sessions_dir().join("projects");
        let project = self.project_sessions_dir(cwd);
        let mut search = vec![project.clone()];
        if let Ok(entries) = fs::read_dir(&projects) {
            let mut rest: Vec<PathBuf> = entries
                .flatten()
                .map(|entry| entry.path())
                .filter(|path| path.is_dir() && path != &project)
                .collect();
            rest.sort();
            search.extend(rest);
        }
        SessionDirs { project, search }
    }
}

/// Where the sessions held in `cwd` are, below Yawl's own home directory.
pub(crate) fn project_sessions(home_dir: &Path, cwd: &Path) -> PathBuf {
    home_dir.join("sessions/projects").join(project_key(cwd))
}

/// The parent of the scratch directories in `home_dir`. Every caller gets the
/// same spelling of it, also when a link leads there, so that workspaces built
/// from it compare equal.
pub(crate) fn scratch_root(home_dir: &Path) -> PathBuf {
    let home = crate::paths::canonicalize(home_dir).unwrap_or_else(|_| home_dir.to_path_buf());
    let root = home.join("scratch");
    crate::paths::canonicalize(&root).unwrap_or(root)
}

/// Session storage directories for one invocation.
#[derive(Debug, Clone)]
pub struct SessionDirs {
    /// Sessions scoped to the current workspace.
    pub project: PathBuf,
    /// Every project directory to search for an explicit session id. Session
    /// ids must be unique across these directories; search order is not a
    /// conflict-resolution rule.
    pub search: Vec<PathBuf>,
}

/// The process's canonical working directory, defaulting to `.` when it cannot
/// be queried. Only startup and the terminal front end may use it; everything
/// else works in [`Config::work_dir`].
pub fn working_dir() -> PathBuf {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    crate::paths::canonicalize(&cwd).unwrap_or(cwd)
}

/// Stable directory key for a project: sanitized canonical basename plus a
/// short FNV-1a digest of the full canonical path, so same-named directories
/// stay distinct.
fn project_key(cwd: &Path) -> String {
    let canonical = crate::paths::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
    let digest = fnv1a(canonical.as_os_str().as_encoded_bytes());
    let name = canonical
        .file_name()
        .and_then(|name| name.to_str())
        .map(sanitize_project_name)
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "project".to_string());
    format!("{name}-{:08x}", digest as u32)
}

/// Lowercases a directory name and collapses it to `[a-z0-9-]`, trimming `-`
/// and capping the length so keys stay readable and filesystem-safe.
fn sanitize_project_name(name: &str) -> String {
    let mut sanitized = String::with_capacity(name.len());
    for ch in name.chars().flat_map(char::to_lowercase) {
        let mapped = if ch.is_ascii_alphanumeric() { ch } else { '-' };
        if mapped != '-' || !sanitized.ends_with('-') {
            sanitized.push(mapped);
        }
    }
    let mut key = sanitized.trim_matches('-').to_string();
    if key.len() > 24 {
        key.truncate(24);
        key = key.trim_end_matches('-').to_string();
    }
    key
}

/// FNV-1a digest over the path bytes, hand-rolled to keep the dependency
/// count low. Only the low 32 bits are used for directory keys.
fn fnv1a(bytes: &[u8]) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for &byte in bytes {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

#[cfg(test)]
impl Config {
    /// Built-in defaults without endpoints, providers, or skill
    /// directories, so tests never touch the user's setup.
    pub(crate) fn test_default() -> Self {
        Self {
            anthropic_base_url: String::new(),
            openai_base_url: String::new(),
            skill_dirs: Vec::new(),
            global_skill_dirs: Vec::new(),
            providers: HashMap::new(),
            ..Self::defaults(PathBuf::new(), PathBuf::new())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_keys_sanitize_names_and_split_same_named_directories() {
        let first = project_key(Path::new("/srv/alpha/My Project"));
        let second = project_key(Path::new("/srv/beta/My Project"));
        assert!(first.starts_with("my-project-"));
        assert_ne!(first, second);

        let messy = project_key(Path::new("/srv/---Messy   Project---Name###"));
        assert!(messy.starts_with("messy-project-name-"));

        let empty = project_key(Path::new("/srv/---###"));
        assert!(empty.starts_with("project-"));
    }

    #[cfg(unix)]
    #[test]
    fn project_keys_match_through_symlinks() {
        let root = crate::test_support::unique_temp_dir("config-key");
        std::fs::create_dir_all(root.join("real")).expect("test directory");
        std::os::unix::fs::symlink(root.join("real"), root.join("link")).expect("symlink");

        assert_eq!(
            project_key(&root.join("real")),
            project_key(&root.join("link"))
        );
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn session_dirs_search_current_and_other_projects() {
        let root = crate::test_support::unique_temp_dir("config-dirs");
        let config = Config {
            home_dir: root.clone(),
            ..Config::test_default()
        };
        let projects = config.sessions_dir().join("projects");
        std::fs::create_dir_all(projects.join("bbbb")).expect("other project");
        std::fs::create_dir_all(projects.join("aaaa")).expect("other project");

        let cwd = Path::new("/srv/yawl");
        let dirs = config.session_dirs(cwd);

        assert_eq!(dirs.project, projects.join(project_key(cwd)));
        assert_eq!(dirs.search[0], dirs.project);
        assert_eq!(dirs.search[1], projects.join("aaaa"));
        assert_eq!(dirs.search[2], projects.join("bbbb"));
        let _ = std::fs::remove_dir_all(&root);
    }
}

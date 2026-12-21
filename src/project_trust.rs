//! Invocation-level project trust resolution. The question itself is a
//! setup screen drawn by the TUI.

use crate::config::Config;
use crate::tui::TrustAnswer;

pub(super) fn resolve(
    config: &mut Config,
    trust_override: bool,
    stdin_is_terminal: bool,
) -> Result<(), Box<dyn std::error::Error>> {
    if trust_override {
        config.set_project_skills_trusted(true);
        return apply_trusted_project_config(config);
    }
    let root = config.trust_root();
    match crate::trust::load(&config.home_dir, &root)? {
        crate::trust::Decision::Trusted => {
            config.set_project_skills_trusted(true);
            apply_trusted_project_config(config)
        }
        crate::trust::Decision::Denied => {
            config.set_project_skills_trusted(false);
            Ok(())
        }
        crate::trust::Decision::Unknown if project_settings(config).is_empty() => {
            config.set_project_skills_trusted(false);
            Ok(())
        }
        crate::trust::Decision::Unknown if stdin_is_terminal => {
            let answer = crate::tui::ask_project_trust(config, &root, &project_settings(config))?;
            apply_answer(config, answer)
        }
        crate::trust::Decision::Unknown => {
            config.set_project_skills_trusted(false);
            eprintln!(
                "warning: project-controlled settings under {} are not trusted; AGENTS.md \
                 instructions, skills, subagent presets, tools, verify commands, provider \
                 endpoints, and credentials from this repository are ignored. Pass \
                 --trust-project to enable them for this invocation",
                root.display()
            );
            Ok(())
        }
    }
}

/// Applies and, unless it is for this session only, remembers the answer to
/// the trust question.
pub(super) fn apply_answer(
    config: &mut Config,
    answer: TrustAnswer,
) -> Result<(), Box<dyn std::error::Error>> {
    let trusted = answer != TrustAnswer::Deny;
    if answer != TrustAnswer::Session {
        let root = config.trust_root();
        crate::trust::store(&config.home_dir, &root, trusted)?;
    }
    config.set_project_skills_trusted(trusted);
    if trusted {
        apply_trusted_project_config(config)?;
    }
    Ok(())
}

/// Settles trust without asking or printing anything, for inspection
/// commands. Returns what trusting the project would enable when nobody has
/// decided yet; those settings stay ignored.
pub(super) fn resolve_quietly(
    config: &mut Config,
    trust_override: bool,
) -> Result<Vec<&'static str>, Box<dyn std::error::Error>> {
    let root = config.trust_root();
    let undecided = !trust_override
        && crate::trust::load(&config.home_dir, &root)? == crate::trust::Decision::Unknown;
    let pending = if undecided {
        project_settings(config)
    } else {
        Vec::new()
    };
    if pending.is_empty() {
        resolve(config, trust_override, false)?;
    } else {
        config.set_project_skills_trusted(false);
    }
    Ok(pending)
}

/// How to use the settings of a project the user chose not to trust.
pub(super) const DECLINED_FIX: &str = "pass --trust-project to use them for one run, or remove \
     the project from ~/.yawl/trust.json to be asked again";

/// What a project the user chose not to trust defines, all of it ignored.
/// Empty when the project is trusted or nobody has decided yet.
pub(super) fn declined(config: &Config) -> Vec<&'static str> {
    if config.project_skills_trusted() {
        return Vec::new();
    }
    match crate::trust::load(&config.home_dir, &config.trust_root()) {
        Ok(crate::trust::Decision::Denied) => project_settings(config),
        _ => Vec::new(),
    }
}

/// A one-shot run's warning that a project the user chose not to trust has
/// settings it ignores.
pub(super) fn declined_warning(config: &Config) -> Option<String> {
    let declined = declined(config);
    (!declined.is_empty()).then(|| {
        format!(
            "This project is not trusted, so its {} are ignored; {DECLINED_FIX}.",
            phrase(&declined)
        )
    })
}

/// Names project settings in one phrase: "skills, tools, and a verify
/// command it would run".
pub(super) fn phrase(settings: &[&str]) -> String {
    match settings {
        [] => String::new(),
        [only] => (*only).to_string(),
        [first, second] => format!("{first} and {second}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// Applies the project config's provider endpoints and credentials once the
/// project itself is trusted.
fn apply_trusted_project_config(config: &mut Config) -> Result<(), Box<dyn std::error::Error>> {
    if config.project_config_restricted() {
        config.apply_project_trusted_config()?;
    }
    Ok(())
}

/// What trusting the project would enable, for the trust question.
fn project_settings(config: &Config) -> Vec<&'static str> {
    let mut found = Vec::new();
    if crate::skills::has_project_sources(config) {
        found.push("skills");
    }
    if crate::tools::has_project_tools(config) {
        found.push("tools");
    }
    if crate::prompt::has_project_instructions(config) {
        found.push("AGENTS.md instructions");
    }
    if crate::subagent::presets::has_project_presets(config) {
        found.push("subagent presets");
    }
    if config.project_verify_command().is_some() {
        found.push("a verify command it would run");
    }
    if config.project_has_provider_settings() {
        found.push("provider settings");
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn project_instructions_and_presets_need_trust() {
        let root = crate::test_support::unique_temp_dir("project-trust");
        let work_dir = root.join("project");
        let project_dir = work_dir.join(".yawl");
        std::fs::create_dir_all(project_dir.join("agents")).expect("agents dir");
        std::fs::write(work_dir.join("AGENTS.md"), "project rules").expect("instructions");
        std::fs::write(
            project_dir.join("agents/reviewer.json"),
            r#"{"description":"project reviewer"}"#,
        )
        .expect("preset");
        let mut config = Config {
            home_dir: root.join("home"),
            project_dir,
            work_dir,
            ..Config::test_default()
        };

        let pending = resolve_quietly(&mut config, false).expect("pending settings");
        assert_eq!(pending, ["AGENTS.md instructions", "subagent presets"]);
        assert!(!config.project_skills_trusted());

        resolve_quietly(&mut config, true).expect("trusted");
        assert!(config.project_skills_trusted());
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn a_declined_project_says_what_it_ignores() {
        let root = crate::test_support::unique_temp_dir("project-declined");
        let work_dir = root.join("project");
        std::fs::create_dir_all(&work_dir).expect("project dir");
        let mut config = Config {
            home_dir: root.join("home"),
            project_dir: work_dir.join(".yawl"),
            work_dir: work_dir.clone(),
            ..Config::test_default()
        };
        crate::trust::store(&config.home_dir, &config.trust_root(), false).expect("declined");

        // Declining a project that defines nothing costs nothing to mention.
        resolve(&mut config, false, false).expect("declined");
        assert_eq!(declined_warning(&config), None);

        std::fs::write(work_dir.join("AGENTS.md"), "project rules").expect("instructions");
        resolve(&mut config, false, false).expect("declined");
        assert!(!config.project_skills_trusted());
        assert_eq!(declined(&config), ["AGENTS.md instructions"]);
        let warning = declined_warning(&config).expect("a warning");
        assert_eq!(
            warning,
            format!(
                "This project is not trusted, so its AGENTS.md instructions are ignored; \
                 {DECLINED_FIX}."
            )
        );

        // --trust-project overrides the saved answer for one run.
        resolve(&mut config, true, false).expect("trusted");
        assert_eq!(declined_warning(&config), None);

        // Nobody has decided about a project that was never asked.
        std::fs::remove_file(config.home_dir.join("trust.json")).expect("forget");
        config.set_project_skills_trusted(false);
        assert_eq!(declined_warning(&config), None);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn settings_read_as_one_phrase() {
        assert_eq!(phrase(&[]), "");
        assert_eq!(phrase(&["skills"]), "skills");
        assert_eq!(phrase(&["skills", "tools"]), "skills and tools");
        assert_eq!(phrase(&["a", "b", "c"]), "a, b, and c");
    }
}

//! Discovery and expansion of reusable Markdown skill instructions.

use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};
use std::time::SystemTime;

use crate::config::Config;

#[derive(Debug, Clone)]
pub struct Skill {
    pub name: String,
    pub description: String,
    pub directory: PathBuf,
    pub instructions: String,
    pub disable_model_invocation: bool,
}

#[derive(Debug, Default, Clone)]
pub struct Catalog {
    pub skills: Vec<Skill>,
    pub warnings: Vec<String>,
    pub directories: Vec<PathBuf>,
}

/// Reuses a catalog while every skill source keeps its size and modification
/// time. The tool registry rescans on every model step; without this cache
/// each scan re-read and re-parsed every `SKILL.md`. Cache hits share the
/// catalog through an `Arc` instead of cloning instruction bodies.
#[derive(Debug, Default)]
pub struct DiscoveryCache {
    fingerprint: Option<Fingerprint>,
    catalog: Option<std::sync::Arc<Catalog>>,
    generation: u64,
}

impl DiscoveryCache {
    /// Increases whenever the cached catalog was rebuilt.
    pub(crate) fn generation(&self) -> u64 {
        self.generation
    }
}

#[derive(Debug, PartialEq, Eq)]
struct Fingerprint {
    roots: Vec<PathBuf>,
    files: Vec<FileStamp>,
    walk_warnings: Vec<String>,
}

type FileStamp = (PathBuf, Option<SystemTime>, u64);

/// Scans every active skill source. Global roots are always active. Project
/// roots are added only after the invocation trusts the project.
pub fn discover(config: &Config) -> Catalog {
    discover_from(config, &config.work_dir)
}

/// Like [`discover`], sharing `cache`'s catalog while the source files are
/// unchanged.
pub fn discover_cached(config: &Config, cache: &mut DiscoveryCache) -> std::sync::Arc<Catalog> {
    let sources = Sources::collect(config, &config.work_dir);
    let fingerprint = sources.fingerprint();
    if cache.fingerprint.as_ref() == Some(&fingerprint)
        && let Some(catalog) = &cache.catalog
    {
        return std::sync::Arc::clone(catalog);
    }
    let catalog = std::sync::Arc::new(sources.load());
    cache.fingerprint = Some(fingerprint);
    cache.catalog = Some(std::sync::Arc::clone(&catalog));
    cache.generation = cache.generation.saturating_add(1);
    catalog
}

fn discover_from(config: &Config, cwd: &Path) -> Catalog {
    Sources::collect(config, cwd).load()
}

struct Sources {
    sources: Vec<Source>,
}

struct Source {
    root: PathBuf,
    candidates: Vec<PathBuf>,
    warnings: Vec<String>,
}

impl Sources {
    fn collect(config: &Config, cwd: &Path) -> Sources {
        let cwd = crate::paths::canonicalize(cwd).unwrap_or_else(|_| cwd.to_path_buf());
        let mut sources = Sources {
            sources: Vec::new(),
        };

        let (global_roots, project_roots) = config.skill_dir_sources();
        // A configured directory may be relative to the project.
        for root in global_roots {
            sources.add_root(&cwd.join(root));
        }

        if config.project_skills_trusted {
            if let Some(roots) = project_roots {
                for root in roots {
                    sources.add_root(&cwd.join(root));
                }
            }

            sources.add_root(&cwd.join(".yawl/skills"));
            for root in agent_skill_roots(config, &cwd) {
                sources.add_root(&root);
            }
        }

        sources
    }

    fn add_root(&mut self, root: &Path) {
        let mut candidates = Vec::new();
        let mut visited = HashSet::new();
        let mut warnings = Vec::new();
        collect_candidates(root, root, &mut candidates, &mut visited, &mut warnings);
        candidates.sort();
        self.sources.push(Source {
            root: root.to_path_buf(),
            candidates,
            warnings,
        });
    }

    fn fingerprint(&self) -> Fingerprint {
        Fingerprint {
            roots: self.sources.iter().map(|s| s.root.clone()).collect(),
            files: self
                .sources
                .iter()
                .flat_map(|s| s.candidates.iter().map(|path| file_stamp(path)))
                .collect(),
            walk_warnings: self
                .sources
                .iter()
                .flat_map(|s| s.warnings.iter().cloned())
                .collect(),
        }
    }

    fn load(self) -> Catalog {
        let mut catalog = Catalog::default();
        let mut skills = BTreeMap::new();
        for source in self.sources {
            catalog.warnings.extend(source.warnings);
            for path in source.candidates {
                match load_skill(&path) {
                    // The skill Yawl exports teaches other harnesses to call
                    // Yawl. It shares `~/.agents/skills` with Yawl's own
                    // skills, and is no use to Yawl itself.
                    Ok(skill) if skill.name == crate::skill_export::SKILL_NAME => {}
                    Ok(skill) => {
                        skills.insert(skill.name.clone(), skill);
                    }
                    Err(reason) => catalog
                        .warnings
                        .push(format!("{}: {reason}", path.display())),
                }
            }
            catalog.directories.push(source.root);
        }
        catalog.directories.dedup();
        catalog.skills = skills.into_values().collect();
        catalog
    }
}

fn file_stamp(path: &Path) -> FileStamp {
    let (modified, len) = std::fs::metadata(path).map_or((None, 0), |metadata| {
        (metadata.modified().ok(), metadata.len())
    });
    (path.to_path_buf(), modified, len)
}

/// Compatibility helper for explicit `/skill:NAME` callers.
pub fn scan(config: &Config) -> Vec<Skill> {
    discover(config).skills
}

pub fn has_project_sources(config: &Config) -> bool {
    if config.has_project_skill_override() {
        return true;
    }
    let cwd = &config.work_dir;
    cwd.join(".yawl/skills").is_dir()
        || agent_skill_roots(config, cwd)
            .into_iter()
            .any(|root| root.is_dir())
}

pub fn expand(skill: &Skill, arguments: &str) -> String {
    let mut prompt = format!(
        "Apply the following skill instructions. Resolve relative paths in them from {}; paths in the user request are relative to the working directory.\n\n<skill name=\"{}\">\n{}\n</skill>",
        skill.directory.display(),
        skill.name,
        skill.instructions.trim()
    );
    if !arguments.trim().is_empty() {
        prompt.push_str("\n\nUser request:\n");
        prompt.push_str(arguments.trim());
    }
    prompt
}

pub(crate) fn tool_result(skill: &Skill) -> String {
    format!(
        "Skill: {}\nLocation: {}\n\n{}",
        skill.name,
        skill.directory.display(),
        skill.instructions.trim()
    )
}

fn agent_skill_roots(config: &Config, cwd: &Path) -> Vec<PathBuf> {
    let boundary = crate::trust::root_in(config.workspace(), cwd);
    let mut ancestors = Vec::new();
    for ancestor in cwd.ancestors() {
        ancestors.push(ancestor.to_path_buf());
        if ancestor == boundary {
            break;
        }
    }
    if !ancestors.iter().any(|path| path == &boundary) {
        ancestors.push(boundary);
    }
    ancestors.reverse();
    ancestors
        .into_iter()
        .map(|path| path.join(".agents/skills"))
        .collect()
}

/// Directories walked per skill root. Discovery reruns before every model
/// step and follows symlinks, so a link to a large tree such as `~` must not
/// turn each step into a full filesystem walk.
const MAX_SKILL_DIRECTORIES: usize = 2_000;

fn collect_candidates(
    root: &Path,
    directory: &Path,
    candidates: &mut Vec<PathBuf>,
    visited: &mut HashSet<PathBuf>,
    warnings: &mut Vec<String>,
) {
    let canonical = match crate::paths::canonicalize(directory) {
        Ok(path) => path,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => return,
        Err(error) => {
            warnings.push(format!("{}: {error}", directory.display()));
            return;
        }
    };
    if visited.contains(&canonical) {
        return;
    }
    if visited.len() >= MAX_SKILL_DIRECTORIES {
        let limit = format!(
            "{}: stopped after {MAX_SKILL_DIRECTORIES} directories; check for a symlink to a large tree",
            root.display()
        );
        if !warnings.contains(&limit) {
            warnings.push(limit);
        }
        return;
    }
    visited.insert(canonical);
    let entries = match std::fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) => {
            warnings.push(format!("{}: {error}", directory.display()));
            return;
        }
    };
    let mut entries = entries.flatten().collect::<Vec<_>>();
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let path = entry.path();
        let Ok(mut file_type) = entry.file_type() else {
            continue;
        };
        // Follow linked skills; `visited` stops directory cycles and dangling
        // links are skipped.
        if file_type.is_symlink() {
            let Ok(metadata) = std::fs::metadata(&path) else {
                continue;
            };
            file_type = metadata.file_type();
        }
        if file_type.is_dir() {
            collect_candidates(root, &path, candidates, visited, warnings);
        } else if file_type.is_file()
            && (entry.file_name() == "SKILL.md"
                || path.parent() == Some(root)
                    && path.extension().and_then(|value| value.to_str()) == Some("md"))
        {
            candidates.push(path);
        }
    }
}

fn load_skill(path: &Path) -> Result<Skill, String> {
    let text = std::fs::read_to_string(path).map_err(|error| format!("cannot read: {error}"))?;
    let parsed = frontmatter(&text)?;
    let name = parsed
        .name
        .ok_or_else(|| "frontmatter must define name".to_string())?;
    if !valid_name(&name) {
        return Err("name must contain only ASCII letters, digits, '-' or '_'".into());
    }
    let description = parsed
        .description
        .filter(|description| !description.trim().is_empty())
        .ok_or_else(|| "frontmatter must define a nonempty description".to_string())?;
    if parsed.body.trim().is_empty() {
        return Err("instruction body must not be empty".into());
    }
    let path = crate::paths::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
    let directory = path.parent().unwrap_or(Path::new(".")).to_path_buf();
    Ok(Skill {
        name,
        description,
        directory,
        instructions: parsed.body.trim().to_string(),
        disable_model_invocation: parsed.disable_model_invocation,
    })
}

fn valid_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && name
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

struct ParsedFrontmatter {
    name: Option<String>,
    description: Option<String>,
    disable_model_invocation: bool,
    body: String,
}

fn frontmatter(text: &str) -> Result<ParsedFrontmatter, String> {
    let normalized = text.replace("\r\n", "\n");
    let Some(rest) = normalized.strip_prefix("---\n") else {
        return Err("missing YAML frontmatter".into());
    };
    let Some((header, body)) = rest.split_once("\n---\n") else {
        return Err("unterminated YAML frontmatter".into());
    };
    let mut lines = header.lines().peekable();
    let mut name = None;
    let mut description = None;
    let mut disable_model_invocation = false;
    while let Some(line) = lines.next() {
        if let Some(value) = line.strip_prefix("name:") {
            name = scalar(value);
        } else if let Some(value) = line.strip_prefix("description:") {
            let value = value.trim();
            if matches!(value, ">" | ">-" | "|" | "|-") {
                let separator = if value.starts_with('|') { "\n" } else { " " };
                let mut parts = Vec::new();
                while let Some(line) = lines.next_if(|line| {
                    line.starts_with(' ') || line.starts_with('\t') || line.is_empty()
                }) {
                    let part = line.trim();
                    if !part.is_empty() {
                        parts.push(part);
                    }
                }
                description = (!parts.is_empty()).then(|| parts.join(separator));
            } else {
                description = scalar(value);
            }
        } else if let Some(value) = line.strip_prefix("disable-model-invocation:") {
            disable_model_invocation = match value.trim() {
                "true" => true,
                "false" => false,
                _ => return Err("disable-model-invocation must be true or false".into()),
            };
        }
    }
    Ok(ParsedFrontmatter {
        name,
        description,
        disable_model_invocation,
        body: body.to_string(),
    })
}

fn scalar(value: &str) -> Option<String> {
    let value = value
        .trim()
        .trim_matches(|character| matches!(character, '\'' | '"'));
    (!value.is_empty()).then(|| value.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn skill(name: &str, description: &str, body: &str) -> String {
        format!("---\nname: {name}\ndescription: {description}\n---\n{body}\n")
    }

    fn test_config(root: &Path) -> Config {
        let skill_dirs = vec![root.join("global")];
        Config {
            home_dir: root.join("home/.yawl"),
            project_dir: root.join("project/.yawl"),
            skill_dirs: skill_dirs.clone(),
            global_skill_dirs: skill_dirs,
            ..Config::test_default()
        }
    }

    #[test]
    fn parses_body_and_manual_only_flag() {
        let parsed = frontmatter(
            "---\nname: review\ndescription: Review code\ndisable-model-invocation: true\n---\nDo it.",
        )
        .unwrap();
        assert_eq!(parsed.name.as_deref(), Some("review"));
        assert_eq!(parsed.description.as_deref(), Some("Review code"));
        assert!(parsed.disable_model_invocation);
        assert_eq!(parsed.body, "Do it.");
    }

    #[test]
    fn discovers_nested_skill_files_and_top_level_markdown() {
        let root = crate::test_support::unique_temp_dir("skills");
        std::fs::create_dir_all(root.join("global/nested/review")).unwrap();
        std::fs::write(
            root.join("global/nested/review/SKILL.md"),
            skill("review", "Review changes", "Check the patch."),
        )
        .unwrap();
        std::fs::write(
            root.join("global/format.md"),
            skill("format", "Format code", "Run the formatter."),
        )
        .unwrap();

        let catalog = discover(&test_config(&root));
        assert!(catalog.warnings.is_empty(), "{:?}", catalog.warnings);
        assert_eq!(
            catalog
                .skills
                .iter()
                .map(|skill| skill.name.as_str())
                .collect::<Vec<_>>(),
            ["format", "review"]
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_exported_yawl_skill_is_not_loaded_into_yawl() {
        let root = crate::test_support::unique_temp_dir("skills-exported");
        let installed = root.join("global").to_string_lossy().into_owned();
        crate::skill_export::install(&installed).expect("install the exported skill");
        std::fs::write(
            root.join("global/format.md"),
            skill("format", "Format code", "Run the formatter."),
        )
        .unwrap();
        let catalog = discover(&test_config(&root));
        let names = catalog
            .skills
            .iter()
            .map(|skill| skill.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["format"]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn cached_discovery_matches_uncached_and_tracks_changes() {
        let root = crate::test_support::unique_temp_dir("skills-cache");
        std::fs::create_dir_all(root.join("global/review")).unwrap();
        let skill_path = root.join("global/review/SKILL.md");
        std::fs::write(
            &skill_path,
            skill("review", "Review changes", "Check the patch."),
        )
        .unwrap();
        let config = test_config(&root);
        let mut cache = DiscoveryCache::default();

        let first = discover_cached(&config, &mut cache);
        assert_eq!(first.skills.len(), 1);
        assert_eq!(first.skills[0].instructions, "Check the patch.");

        let reused = discover_cached(&config, &mut cache);
        assert_eq!(reused.skills[0].instructions, "Check the patch.");
        assert_eq!(reused.directories, first.directories);

        // An edit is recognized from the file's new mtime, not directory mtime.
        std::fs::write(
            &skill_path,
            skill("review", "Review changes", "Check the diff."),
        )
        .unwrap();
        let touched = std::fs::File::options()
            .write(true)
            .open(&skill_path)
            .unwrap();
        touched
            .set_times(
                std::fs::FileTimes::new()
                    .set_modified(SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_000)),
            )
            .unwrap();
        let refreshed = discover_cached(&config, &mut cache);
        assert_eq!(refreshed.skills[0].instructions, "Check the diff.");

        // New and removed files change the catalog too.
        std::fs::create_dir_all(root.join("global/format")).unwrap();
        std::fs::write(
            root.join("global/format/SKILL.md"),
            skill("format", "Format code", "Run the formatter."),
        )
        .unwrap();
        let added = discover_cached(&config, &mut cache);
        assert_eq!(
            added
                .skills
                .iter()
                .map(|skill| skill.name.as_str())
                .collect::<Vec<_>>(),
            ["format", "review"]
        );

        std::fs::remove_file(&skill_path).unwrap();
        let removed = discover_cached(&config, &mut cache);
        assert_eq!(
            removed
                .skills
                .iter()
                .map(|skill| skill.name.as_str())
                .collect::<Vec<_>>(),
            ["format"]
        );
        assert_eq!(discover(&config).skills.len(), removed.skills.len());
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn rejects_missing_descriptions() {
        let root = crate::test_support::unique_temp_dir("skills-bad");
        std::fs::create_dir_all(root.join("global/bad")).unwrap();
        std::fs::write(
            root.join("global/bad/SKILL.md"),
            "---\nname: bad\n---\nInstructions",
        )
        .unwrap();

        let catalog = discover(&test_config(&root));
        assert!(catalog.skills.is_empty());
        assert_eq!(catalog.warnings.len(), 1);
        assert!(catalog.warnings[0].contains("nonempty description"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn survives_symlink_cycles_and_dangling_links() {
        let root = crate::test_support::unique_temp_dir("skills-cycle");
        std::fs::create_dir_all(root.join("global/bad")).unwrap();
        std::fs::write(
            root.join("global/bad/SKILL.md"),
            "---\nname: bad\n---\nInstructions",
        )
        .unwrap();
        std::os::unix::fs::symlink(root.join("global"), root.join("global/loop")).unwrap();
        std::os::unix::fs::symlink(root.join("missing"), root.join("global/dangling")).unwrap();

        let catalog = discover(&test_config(&root));
        assert!(catalog.skills.is_empty());
        assert_eq!(catalog.warnings.len(), 1);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn links_to_large_trees_stop_at_the_directory_limit() {
        let root = crate::test_support::unique_temp_dir("skills-limit");
        let big = root.join("big");
        for index in 0..=MAX_SKILL_DIRECTORIES {
            std::fs::create_dir_all(big.join(format!("d{index}"))).unwrap();
        }
        std::fs::create_dir_all(root.join("global")).unwrap();
        std::os::unix::fs::symlink(&big, root.join("global/everything")).unwrap();

        let catalog = discover(&test_config(&root));
        let limited = catalog
            .warnings
            .iter()
            .filter(|warning| warning.contains("stopped after"))
            .count();
        assert_eq!(limited, 1, "{:?}", catalog.warnings);
        let _ = std::fs::remove_dir_all(root);
    }

    #[cfg(unix)]
    #[test]
    fn follows_symlinked_skill_directories_and_files() {
        let root = crate::test_support::unique_temp_dir("skills-link");
        std::fs::create_dir_all(root.join("global")).unwrap();
        std::fs::create_dir_all(root.join("elsewhere/minipc")).unwrap();
        std::fs::write(
            root.join("elsewhere/minipc/SKILL.md"),
            skill("minipc", "Mini PC", "ssh"),
        )
        .unwrap();
        std::fs::write(
            root.join("elsewhere/notes.md"),
            skill("notes", "Notes", "write"),
        )
        .unwrap();
        std::os::unix::fs::symlink(root.join("elsewhere/minipc"), root.join("global/minipc"))
            .unwrap();
        std::os::unix::fs::symlink(
            root.join("elsewhere/notes.md"),
            root.join("global/notes.md"),
        )
        .unwrap();

        let catalog = discover(&test_config(&root));
        assert!(catalog.warnings.is_empty(), "{:?}", catalog.warnings);
        let names = catalog
            .skills
            .iter()
            .map(|skill| skill.name.as_str())
            .collect::<Vec<_>>();
        assert_eq!(names, ["minipc", "notes"]);
        let minipc = &catalog.skills[0];
        assert_eq!(
            minipc.directory,
            crate::paths::canonicalize(&root.join("elsewhere/minipc")).unwrap()
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn later_project_sources_override_global_skills_only_when_trusted() {
        let root = crate::test_support::unique_temp_dir("skills-trust");
        std::fs::create_dir_all(root.join("global/review")).unwrap();
        std::fs::create_dir_all(root.join("project-override/review")).unwrap();
        std::fs::write(
            root.join("global/review/SKILL.md"),
            skill("review", "Global review", "global"),
        )
        .unwrap();
        std::fs::write(
            root.join("project-override/review/SKILL.md"),
            skill("review", "Project review", "project"),
        )
        .unwrap();
        let mut config = test_config(&root);
        let project_skill_dirs = vec![root.join("project-override")];
        config.skill_dirs.clone_from(&project_skill_dirs);
        config.project_skill_dirs = Some(project_skill_dirs);

        assert_eq!(discover(&config).skills[0].instructions, "global");
        config.project_skills_trusted = true;
        assert_eq!(discover(&config).skills[0].instructions, "project");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn programmatic_skill_directory_replacement_is_discovered() {
        let root = crate::test_support::unique_temp_dir("skills-programmatic");
        std::fs::create_dir_all(root.join("replacement/review")).unwrap();
        std::fs::write(
            root.join("replacement/review/SKILL.md"),
            skill("review", "Replacement review", "replacement"),
        )
        .unwrap();
        let mut config = test_config(&root);
        config.skill_dirs = vec![root.join("replacement")];

        let catalog = discover(&config);

        assert_eq!(catalog.skills[0].instructions, "replacement");
        assert_eq!(catalog.directories, [root.join("replacement")]);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn nearer_agent_directory_overrides_git_root_and_global_skills() {
        let root = crate::test_support::unique_temp_dir("skills-ancestors");
        let repo = root.join("repo");
        let nested = repo.join("packages/app");
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        std::fs::create_dir_all(repo.join(".agents/skills/review")).unwrap();
        std::fs::create_dir_all(nested.join(".agents/skills/review")).unwrap();
        std::fs::create_dir_all(root.join("global/review")).unwrap();
        std::fs::write(
            root.join("global/review/SKILL.md"),
            skill("review", "Global", "global"),
        )
        .unwrap();
        std::fs::write(
            repo.join(".agents/skills/review/SKILL.md"),
            skill("review", "Root", "root"),
        )
        .unwrap();
        std::fs::write(
            nested.join(".agents/skills/review/SKILL.md"),
            skill("review", "Nearest", "nearest"),
        )
        .unwrap();
        let mut config = test_config(&root);
        config.project_skills_trusted = true;

        let catalog = discover_from(&config, &nested);
        assert_eq!(catalog.skills[0].instructions, "nearest");
        let canonical_root = crate::paths::canonicalize(&root).unwrap();
        assert!(
            catalog
                .directories
                .contains(&canonical_root.join("repo/.agents/skills"))
        );
        assert!(
            catalog
                .directories
                .contains(&canonical_root.join("repo/packages/app/.agents/skills"))
        );
        assert!(
            !catalog
                .directories
                .contains(&canonical_root.join(".agents/skills"))
        );
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn manual_only_skills_remain_in_the_explicit_catalog() {
        let root = crate::test_support::unique_temp_dir("skills-manual");
        std::fs::create_dir_all(root.join("global/manual")).unwrap();
        std::fs::write(
            root.join("global/manual/SKILL.md"),
            "---\nname: manual\ndescription: Run on request\ndisable-model-invocation: true\n---\nManual instructions.\n",
        )
        .unwrap();

        let skills = scan(&test_config(&root));
        assert_eq!(skills.len(), 1);
        assert!(skills[0].disable_model_invocation);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn expansion_uses_body_and_source_directory() {
        let skill = Skill {
            name: "review".into(),
            description: "Review code".into(),
            directory: Path::new("/tmp/review").into(),
            instructions: "Check the patch.".into(),
            disable_model_invocation: false,
        };
        let prompt = expand(&skill, "focus on safety");
        assert!(prompt.contains("Check the patch."));
        assert!(prompt.contains("/tmp/review"));
        assert!(prompt.contains("focus on safety"));
        assert!(!prompt.contains("description:"));
    }
}

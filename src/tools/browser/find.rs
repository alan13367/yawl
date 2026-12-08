//! Finds a Chromium browser to drive, lightest first.
//!
//! Chrome's headless shell starts in well under half the time of a full
//! Chrome and needs about a third of the memory, so a copy that Yawl or
//! Playwright downloaded is preferred over an installed browser.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// Names a specific browser, the variable other Chromium tools use too.
const PATH_VARIABLE: &str = "CHROME_PATH";
/// The headless shell's file name, newest first.
const SHELL_NAMES: &[&str] = if cfg!(windows) {
    &["chrome-headless-shell.exe", "headless_shell.exe"]
} else {
    &["chrome-headless-shell", "headless_shell"]
};

/// Where Yawl keeps the browser it downloaded.
pub(super) fn download_dir(yawl_home: &Path) -> PathBuf {
    yawl_home.join("browser")
}

/// The browser to use, or `None` when there is none.
pub(crate) fn find(yawl_home: &Path) -> Option<PathBuf> {
    find_with(yawl_home, |name| std::env::var_os(name))
}

fn find_with(yawl_home: &Path, env: impl Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let env = |name: &str| env(name).filter(|value| !value.is_empty());
    if let Some(path) = env(PATH_VARIABLE) {
        // An explicit choice is never replaced by another browser.
        return Some(PathBuf::from(path)).filter(|path| path.is_file());
    }
    // `~/.yawl` is inside the home directory.
    let home = yawl_home.parent().unwrap_or(yawl_home);
    newest_shell(&download_dir(yawl_home), "")
        .or_else(|| {
            let cache = env("PLAYWRIGHT_BROWSERS_PATH")
                .map(PathBuf::from)
                .or_else(|| playwright_cache(home, &env))?;
            newest_shell(&cache, "chromium_headless_shell-")
        })
        .or_else(|| {
            installed(home, &env)
                .into_iter()
                .find(|path| path.is_file())
        })
}

/// The shell in the highest-numbered `{prefix}{version}` directory. Archives
/// keep it one directory further down, named after the platform.
fn newest_shell(directory: &Path, prefix: &str) -> Option<PathBuf> {
    let mut versions = std::fs::read_dir(directory)
        .ok()?
        .flatten()
        .filter_map(|entry| {
            let name = entry.file_name();
            let version = name
                .to_str()?
                .strip_prefix(prefix)?
                .split('.')
                .map(|part| part.parse::<u32>().ok())
                .collect::<Option<Vec<_>>>()?;
            Some((version, entry.path()))
        })
        .collect::<Vec<_>>();
    versions.sort_by(|left, right| right.0.cmp(&left.0));
    versions.into_iter().find_map(|(_, directory)| {
        std::fs::read_dir(directory)
            .ok()?
            .flatten()
            .flat_map(|platform| {
                SHELL_NAMES
                    .iter()
                    .map(move |name| platform.path().join(name))
            })
            .find(|path| path.is_file())
    })
}

#[cfg(target_os = "macos")]
fn playwright_cache(home: &Path, _env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    Some(home.join("Library/Caches/ms-playwright"))
}

#[cfg(all(unix, not(target_os = "macos")))]
fn playwright_cache(home: &Path, env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let cache = env("XDG_CACHE_HOME").map_or_else(|| home.join(".cache"), PathBuf::from);
    Some(cache.join("ms-playwright"))
}

#[cfg(windows)]
fn playwright_cache(_home: &Path, env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    Some(PathBuf::from(env("LOCALAPPDATA")?).join("ms-playwright"))
}

#[cfg(target_os = "macos")]
fn installed(home: &Path, _env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    [
        "Google Chrome",
        "Chromium",
        "Brave Browser",
        "Microsoft Edge",
    ]
    .iter()
    .flat_map(|name| {
        let program = format!("Applications/{name}.app/Contents/MacOS/{name}");
        [Path::new("/").join(&program), home.join(&program)]
    })
    .collect()
}

#[cfg(all(unix, not(target_os = "macos")))]
fn installed(_home: &Path, env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let path = env("PATH").unwrap_or_default();
    let directories = std::env::split_paths(&path).collect::<Vec<_>>();
    [
        "google-chrome",
        "google-chrome-stable",
        "chromium",
        "chromium-browser",
        "brave-browser",
        "microsoft-edge",
    ]
    .iter()
    .flat_map(|name| {
        directories
            .iter()
            .map(move |directory| directory.join(name))
    })
    .collect()
}

#[cfg(windows)]
fn installed(_home: &Path, env: &dyn Fn(&str) -> Option<OsString>) -> Vec<PathBuf> {
    let roots = ["ProgramFiles", "ProgramFiles(x86)", "LOCALAPPDATA"]
        .iter()
        .filter_map(|name| env(name).map(PathBuf::from))
        .collect::<Vec<_>>();
    [
        r"Google\Chrome\Application\chrome.exe",
        r"Chromium\Application\chrome.exe",
        r"BraveSoftware\Brave-Browser\Application\brave.exe",
        r"Microsoft\Edge\Application\msedge.exe",
    ]
    .iter()
    .flat_map(|program| roots.iter().map(move |root| root.join(program)))
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn touch(path: &Path) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "").unwrap();
    }

    #[test]
    fn prefers_the_explicit_path_then_yawls_copy_then_playwrights() {
        let home = crate::test_support::unique_temp_dir("find-browser");
        let yawl_home = home.join(".yawl");
        let cache = home.join("playwright");
        let shell = SHELL_NAMES[0];
        let env = |name: &str| (name == "PLAYWRIGHT_BROWSERS_PATH").then(|| cache.clone().into());

        let old = cache.join("chromium_headless_shell-999/mac").join(shell);
        let new = cache.join("chromium_headless_shell-1255/mac").join(shell);
        touch(&old);
        touch(&new);
        touch(&cache.join("chromium_headless_shell-2000/INSTALLATION_INCOMPLETE"));
        assert_eq!(find_with(&yawl_home, env), Some(new), "newest complete");

        let own = download_dir(&yawl_home)
            .join("158.0.8127.107/mac")
            .join(shell);
        touch(&own);
        touch(
            &download_dir(&yawl_home)
                .join(".unpacking-1/mac")
                .join(shell),
        );
        assert_eq!(find_with(&yawl_home, env), Some(own));

        let chosen = home.join("my-browser");
        let explicit = |name: &str| (name == PATH_VARIABLE).then(|| chosen.clone().into());
        assert_eq!(find_with(&yawl_home, explicit), None, "never replaced");
        touch(&chosen);
        assert_eq!(find_with(&yawl_home, explicit), Some(chosen.clone()));
        std::fs::remove_dir_all(home).unwrap();
    }
}

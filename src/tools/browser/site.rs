//! Serves local files to the browser without a server.
//!
//! Pages opened from `file://` cannot load ES modules, fetch files, or start
//! workers, so local pages get an ordinary origin instead. The browser hands
//! every request for that origin to Yawl over the DevTools connection, so no
//! port is opened and nothing outside this browser can reach the files.

use std::collections::BTreeMap;
use std::path::{Component, Path, PathBuf};
use std::time::SystemTime;

use serde_json::Value;

/// The origin local pages live on. Names under `.localhost` count as secure,
/// so service workers and other restricted features work.
pub(super) const ORIGIN: &str = "http://yawl.localhost";
const MAX_FILE_BYTES: u64 = 32 * 1024 * 1024;

pub(super) struct Site {
    /// Directories searched for a path, innermost first. The opened file's
    /// directory is the root; the ones above it, up to the working directory,
    /// answer links such as `../shared.css` and paths from a higher root.
    bases: Vec<PathBuf>,
    /// The name of a script opened on its own, which gets a made-up page.
    script: Option<String>,
    /// The requested paths and what was there at the time.
    served: BTreeMap<String, Option<Stamp>>,
}

/// When a file was written, and its size.
type Stamp = (Option<SystemTime>, u64);

#[derive(Debug, PartialEq, Eq)]
pub(super) struct Response {
    pub(super) status: u16,
    /// The `Content-Type`, or `Location` for a redirect.
    pub(super) header: (&'static str, String),
    pub(super) body: Vec<u8>,
}

impl Response {
    fn empty(status: u16) -> Self {
        Self {
            status,
            header: ("Content-Type", "text/plain".into()),
            body: Vec::new(),
        }
    }
}

/// What the `open` argument names: the URL to load, and the files behind it
/// unless it is already served by something else.
pub(super) fn target(open: &str, cwd: &Path) -> Result<(String, Option<Site>), String> {
    let open = open.trim();
    if open.is_empty() {
        return Err("'open' must name an HTML file, a directory, or a localhost URL".into());
    }
    let lower = open.to_ascii_lowercase();
    if lower.starts_with("http://") || lower.starts_with("https://") {
        return local_url(open).map(|url| (url, None));
    }
    let path = match open.split_once("://") {
        Some((scheme, _)) if scheme.eq_ignore_ascii_case("file") => {
            file_url_path(open).ok_or("the file URL is not valid UTF-8")?
        }
        Some((scheme, _)) => return Err(format!("cannot open {scheme}:// addresses")),
        None => open.to_string(),
    };
    // `/app/index.html` may be meant from the project, as in a web address.
    let path = match path.strip_prefix('/') {
        Some(inside) if !Path::new(&path).exists() && cwd.join(inside).exists() => inside.into(),
        _ => path,
    };
    if !cwd.join(&path).exists() {
        if let Ok(url) = local_url(&format!("http://{open}")) {
            return Ok((url, None));
        }
        // `index.html?debug=1#/settings` names a file and what to open in it.
        if let Some(at) = path.find(['?', '#'])
            && cwd.join(&path[..at]).exists()
        {
            let (url, site) = file(&cwd.join(&path[..at]), cwd)?;
            return Ok((url + &path[at..], Some(site)));
        }
    }
    let (url, site) = file(&cwd.join(&path), cwd)?;
    Ok((url, Some(site)))
}

/// Accepts only addresses on this machine. Testing the project is the
/// purpose; arbitrary pages would bring in untrusted content.
fn local_url(url: &str) -> Result<String, String> {
    if is_local(url) {
        return Ok(url.to_string());
    }
    Err(format!(
        "browser opens only local files and localhost URLs, not '{url}'"
    ))
}

/// Whether an HTTP URL names this machine.
pub(super) fn is_local(url: &str) -> bool {
    let address = url.split('#').next().unwrap_or_default();
    let Ok(uri) = address.parse::<ureq::http::Uri>() else {
        return false;
    };
    let host = uri.host().unwrap_or_default().to_ascii_lowercase();
    let host = host.trim_matches(['[', ']']);
    host == "localhost"
        || host.ends_with(".localhost")
        || host
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback() || ip.is_unspecified())
}

/// The host, if `Page.frameNavigated` says that the page went to another
/// machine. Nothing it says may reach the model, as it could be instructions.
pub(super) fn elsewhere(params: &Value) -> Option<&str> {
    let frame = &params["frame"];
    let url = frame["unreachableUrl"].as_str().or(frame["url"].as_str())?;
    let is_page = frame["parentId"].is_null();
    (is_page && url.starts_with("http") && !is_local(url))
        .then(|| url.split('/').nth(2).unwrap_or_default())
}

fn file(path: &Path, cwd: &Path) -> Result<(String, Site), String> {
    let path = crate::paths::canonicalize(path)
        .map_err(|error| format!("could not open {}: {error}", path.display()))?;
    let home = std::env::home_dir().and_then(|home| crate::paths::canonicalize(&home).ok());
    let home = home.as_deref();
    if path.is_dir() {
        if !path.join("index.html").is_file() {
            return Err(format!("{} has no index.html", path.display()));
        }
        return Ok((format!("{ORIGIN}/"), Site::new(&path, cwd, home)));
    }
    let (Some(directory), Some(name)) = (path.parent(), path.file_name().and_then(|n| n.to_str()))
    else {
        return Err(format!("{} is not a file Yawl can serve", path.display()));
    };
    let mut site = Site::new(directory, cwd, home);
    let script = matches!(
        path.extension().and_then(|extension| extension.to_str()),
        Some("js" | "mjs")
    );
    site.script = script.then(|| name.to_string());
    // Routers expect the main page at `/`, as any web server has it.
    let at_root = script || name == "index.html";
    let name = if at_root { String::new() } else { encode(name) };
    Ok((format!("{ORIGIN}/{name}"), site))
}

impl Site {
    /// `directory` and `home` must be canonical.
    fn new(directory: &Path, cwd: &Path, home: Option<&Path>) -> Self {
        let mut bases = vec![directory.to_path_buf()];
        if let Ok(cwd) = crate::paths::canonicalize(cwd) {
            let parents = directory.ancestors().skip(1);
            bases.extend(
                parents
                    // A page has no business reading the whole home directory
                    // or disk, even when Yawl was started there.
                    .take_while(|base| {
                        base.parent().is_some() && !home.is_some_and(|home| home.starts_with(base))
                    })
                    // Only what was opened is served from a hidden directory.
                    .filter(|base| base.strip_prefix(&cwd).is_ok_and(is_public))
                    .map(Path::to_path_buf),
            );
        }
        Self {
            bases,
            script: None,
            served: BTreeMap::new(),
        }
    }

    /// Answers a request for `url`, which is on [`ORIGIN`].
    pub(super) fn answer(&mut self, method: &str, url: &str) -> Response {
        let path = url.strip_prefix(ORIGIN).unwrap_or(url);
        let path = path.split(['?', '#']).next().unwrap_or_default();
        if !matches!(method, "GET" | "HEAD") {
            return Response::empty(405);
        }
        if path == "/"
            && let Some(script) = &self.script
        {
            return Response {
                status: 200,
                header: ("Content-Type", content_type(Path::new("page.html")).into()),
                body: self.page_for(script).into_bytes(),
            };
        }
        let found = self.resolve(path);
        if found.as_ref().is_some_and(|found| found.is_dir()) {
            // Relative links inside resolve against the directory.
            return Response {
                header: ("Location", format!("{path}/")),
                ..Response::empty(301)
            };
        }
        self.served.insert(path.into(), self.stamp(path));
        let Some(found) = found else {
            // Browsers ask for the icon on their own; it is not a mistake in
            // the page.
            return Response::empty(if path == "/favicon.ico" { 204 } else { 404 });
        };
        match std::fs::metadata(&found) {
            Ok(metadata) if metadata.len() > MAX_FILE_BYTES => Response::empty(413),
            Ok(_) => match std::fs::read(&found) {
                Ok(body) => Response {
                    status: 200,
                    header: ("Content-Type", content_type(&found).into()),
                    body,
                },
                Err(_) => Response::empty(403),
            },
            Err(_) => Response::empty(404),
        }
    }

    /// A page that runs only `script`.
    fn page_for(&self, script: &str) -> String {
        let source = std::fs::read(self.bases[0].join(script)).unwrap_or_default();
        // Only a classic script leaves its functions where `eval` finds them.
        let module = script.ends_with(".mjs")
            || String::from_utf8_lossy(&source)
                .lines()
                .any(|line| line.starts_with("import ") || line.starts_with("export "));
        format!(
            "<!doctype html><meta charset=utf-8><title>{script}</title><body><script{} src=\"/{}\"></script>",
            if module { " type=module" } else { "" },
            encode(script)
        )
    }

    /// Starts over for a page that is loaded again, which may no longer ask for
    /// the same files.
    pub(super) fn forget(&mut self) {
        self.served.clear();
    }

    /// The requested files that were written, added, or removed since.
    pub(super) fn changed(&self) -> Vec<&str> {
        self.served
            .iter()
            .filter(|(path, stamp)| self.stamp(path) != **stamp)
            .map(|(path, _)| match path.as_str() {
                "/" => "index.html",
                path => path.trim_start_matches('/'),
            })
            .collect()
    }

    fn stamp(&self, path: &str) -> Option<Stamp> {
        let metadata = std::fs::metadata(self.resolve(path)?).ok()?;
        Some((metadata.modified().ok(), metadata.len()))
    }

    /// The file for a URL path, or the directory when the path names one
    /// without its trailing slash.
    fn resolve(&self, path: &str) -> Option<PathBuf> {
        let decoded = decode(path)?;
        let relative = decoded.trim_start_matches('/');
        if relative.contains(['\\', '\0', ':']) {
            return None;
        }
        let names_directory = relative.is_empty() || relative.ends_with('/');
        self.bases.iter().find_map(|base| {
            let found = crate::paths::canonicalize(&base.join(relative)).ok()?;
            if !self.may_serve(base, &found) {
                return None;
            }
            if found.is_file() {
                return (!names_directory).then_some(found);
            }
            let index = crate::paths::canonicalize(&found.join("index.html")).ok()?;
            if !index.is_file() || !self.may_serve(base, &index) {
                return None;
            }
            Some(if names_directory { index } else { found })
        })
    }

    /// Scripts from other sites may run in the page, so hidden files such as
    /// `.env` and `.git` stay private, also behind a symlink, and nothing
    /// outside the served directories is reachable.
    fn may_serve(&self, base: &Path, found: &Path) -> bool {
        let inside = |base: &Path| found.strip_prefix(base).ok().map(Path::to_path_buf);
        let outermost = || self.bases.last().and_then(|base| inside(base));
        inside(base)
            .or_else(outermost)
            .is_some_and(|relative| is_public(&relative))
    }
}

/// Whether no part of a relative path is hidden.
fn is_public(relative: &Path) -> bool {
    relative.components().all(|component| match component {
        // pnpm keeps every package in `node_modules/.pnpm`.
        Component::Normal(name) => name == ".pnpm" || !name.to_string_lossy().starts_with('.'),
        _ => false,
    })
}

fn content_type(path: &Path) -> &'static str {
    let extension = path
        .extension()
        .and_then(|extension| extension.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    match extension.as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "js" | "mjs" | "cjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "json" | "map" => "application/json",
        "webmanifest" => "application/manifest+json",
        "xml" => "text/xml; charset=utf-8",
        "txt" | "md" | "csv" => "text/plain; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "wasm" => "application/wasm",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "ogg" => "audio/ogg",
        "mp4" => "video/mp4",
        "webm" => "video/webm",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}

fn encode(name: &str) -> String {
    let mut encoded = String::with_capacity(name.len());
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            encoded.push(byte.into());
        } else {
            encoded.push_str(&format!("%{byte:02X}"));
        }
    }
    encoded
}

/// The path a `file://` address names, or `None` for any other address and
/// for one whose escapes are not UTF-8.
pub(crate) fn file_url_path(open: &str) -> Option<String> {
    let (scheme, path) = open.trim().split_once("://")?;
    if !scheme.eq_ignore_ascii_case("file") {
        return None;
    }
    let path = decode(path)?;
    // `file:///C:/site` names `C:/site`.
    Some(match path.strip_prefix('/') {
        Some(drive) if cfg!(windows) => drive.to_string(),
        _ => path,
    })
}

/// Decodes percent escapes. `None` when the result is not UTF-8.
fn decode(path: &str) -> Option<String> {
    let mut decoded = Vec::with_capacity(path.len());
    let mut rest = path.as_bytes();
    while let [first, tail @ ..] = rest {
        let escaped = (*first == b'%')
            .then(|| tail.get(..2))
            .flatten()
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .filter(|digits| digits.bytes().all(|digit| digit.is_ascii_hexdigit()))
            .and_then(|digits| u8::from_str_radix(digits, 16).ok());
        decoded.push(escaped.unwrap_or(*first));
        rest = if escaped.is_some() { &tail[2..] } else { tail };
    }
    String::from_utf8(decoded).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Project(PathBuf);

    impl Project {
        fn new(files: &[(&str, &str)]) -> Self {
            let root = crate::test_support::unique_temp_dir("browser-site");
            for (name, content) in files {
                let path = root.join(name);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(path, content).unwrap();
            }
            Self(root)
        }

        fn open(&self, open: &str) -> (String, Site) {
            let (url, site) = target(open, &self.0).unwrap();
            (url, site.expect("a local file"))
        }
    }

    impl Drop for Project {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn body(site: &mut Site, path: &str) -> Result<String, u16> {
        let response = site.answer("GET", &format!("{ORIGIN}{path}"));
        if response.status == 200 {
            Ok(String::from_utf8(response.body).unwrap())
        } else {
            Err(response.status)
        }
    }

    #[test]
    fn serves_the_opened_directory_as_the_root_and_falls_back_to_parents() {
        let project = Project::new(&[
            ("shared.css", "shared"),
            ("site/index.html", "home"),
            ("site/css/a.css", "css"),
            ("site/pages/about us.html", "about"),
            ("site/docs/index.html", "docs"),
        ]);
        let (url, mut site) = project.open("site/index.html");
        assert_eq!(url, format!("{ORIGIN}/"));
        assert_eq!(body(&mut site, "/").as_deref(), Ok("home"));
        assert_eq!(body(&mut site, "/css/a.css?v=2").as_deref(), Ok("css"));
        assert_eq!(body(&mut site, "/shared.css").as_deref(), Ok("shared"));
        assert_eq!(body(&mut site, "/missing.js"), Err(404));
        assert_eq!(body(&mut site, "/favicon.ico"), Err(204));
        assert_eq!(body(&mut site, "/docs/").as_deref(), Ok("docs"));
        assert_eq!(body(&mut site, "/css/"), Err(404), "no listings");
        let redirect = site.answer("GET", &format!("{ORIGIN}/docs"));
        assert_eq!(redirect.status, 301);
        assert_eq!(redirect.header, ("Location", "/docs/".into()));
        assert_eq!(site.answer("POST", &format!("{ORIGIN}/")).status, 405);

        let (url, mut site) = project.open("site/pages/about us.html");
        assert_eq!(url, format!("{ORIGIN}/about%20us.html"));
        assert_eq!(body(&mut site, "/about%20us.html").as_deref(), Ok("about"));
        // The browser resolves `../css/a.css` from the root to `/css/a.css`.
        assert_eq!(body(&mut site, "/css/a.css").as_deref(), Ok("css"));
    }

    #[test]
    fn hidden_and_outside_files_stay_private() {
        let project = Project::new(&[
            ("outside.txt", "outside"),
            ("app/.env", "secret"),
            ("app/.git/config", "secret"),
            ("app/site/index.html", "home"),
            ("app/node_modules/.pnpm/lib/index.js", "library"),
            ("app/.output/public/index.html", "built"),
            ("app/.output/public/a.js", "built script"),
        ]);
        let app = Project(project.0.join("app"));
        let (_, mut site) = app.open("site");
        for path in [
            "/.env",
            "/%2Eenv",
            "/.git/config",
            "/..%2F..%2Foutside.txt",
            "/outside.txt",
        ] {
            assert_eq!(body(&mut site, path), Err(404), "{path}");
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::symlink;
            symlink("../.env", app.0.join("site/env.txt")).unwrap();
            symlink("../../outside.txt", app.0.join("site/out.txt")).unwrap();
            symlink(".pnpm/lib", app.0.join("node_modules/lib")).unwrap();
            assert_eq!(body(&mut site, "/env.txt"), Err(404));
            assert_eq!(body(&mut site, "/out.txt"), Err(404));
            let library = body(&mut site, "/node_modules/lib/index.js");
            assert_eq!(library.as_deref(), Ok("library"));
        }
        // A hidden build directory is served when it was asked for, but not
        // what is next to it.
        std::fs::write(app.0.join(".output/token.txt"), "secret").unwrap();
        let (_, mut site) = app.open(".output/public");
        assert_eq!(body(&mut site, "/a.js").as_deref(), Ok("built script"));
        assert_eq!(body(&mut site, "/token.txt"), Err(404));
        assert_eq!(body(&mut site, "/site/").as_deref(), Ok("home"));
    }

    #[test]
    fn the_home_directory_and_those_above_it_stay_private() {
        let project = Project::new(&[
            ("me/private.txt", "secret"),
            ("me/work/shared.css", "shared"),
            ("me/work/site/index.html", "home"),
        ]);
        let root = crate::paths::canonicalize(&project.0).unwrap();
        let home = root.join("me");
        for cwd in [&root, &home] {
            let mut site = Site::new(&home.join("work/site"), cwd, Some(&home));
            assert_eq!(body(&mut site, "/").as_deref(), Ok("home"));
            assert_eq!(body(&mut site, "/shared.css").as_deref(), Ok("shared"));
            for path in ["/private.txt", "/me/private.txt"] {
                assert_eq!(body(&mut site, path), Err(404), "{path}");
            }
        }
    }

    #[test]
    fn a_script_opens_in_a_page_of_its_own() {
        let project = Project::new(&[
            ("classic.js", "function add(a, b) { return a + b }"),
            ("module.js", "import x from './x.js'"),
        ]);
        let (url, mut site) = project.open("classic.js");
        assert_eq!(url, format!("{ORIGIN}/"));
        let page = body(&mut site, "/").unwrap();
        assert!(page.contains("<script src=\"/classic.js\">"), "{page}");
        let (_, mut site) = project.open("module.js");
        let page = body(&mut site, "/").unwrap();
        assert!(page.contains("type=module src=\"/module.js\""), "{page}");
    }

    #[test]
    fn opens_only_addresses_on_this_machine() {
        let project = Project::new(&[("index.html", "home")]);
        for (open, expected) in [
            ("http://localhost:3000/a?b#c", "http://localhost:3000/a?b#c"),
            ("localhost:5173", "http://localhost:5173"),
            ("127.0.0.1:8000/x", "http://127.0.0.1:8000/x"),
            ("http://[::1]:80/", "http://[::1]:80/"),
            ("https://app.localhost/", "https://app.localhost/"),
        ] {
            let (url, site) = target(open, &project.0).unwrap();
            assert_eq!(url, expected);
            assert!(site.is_none());
        }
        for open in [
            "https://example.com",
            "http://localhost.example.com/",
            "http://localhost@example.com/",
            "http://192.168.1.4/",
            "chrome://version",
            "missing.html",
            "",
        ] {
            assert!(target(open, &project.0).is_err(), "{open}");
        }
        let (url, _) = project.open("index.html?debug=1#/settings");
        assert_eq!(url, format!("{ORIGIN}/?debug=1#/settings"));
        let absolute = format!("file://{}/index.html", project.0.display());
        assert_eq!(project.open(&absolute).0, format!("{ORIGIN}/"));
    }

    #[test]
    fn percent_escapes_round_trip() {
        assert_eq!(encode("a b/ü.html"), "a%20b%2F%C3%BC.html");
        assert_eq!(decode("a%20b%2F%C3%BC.html").as_deref(), Some("a b/ü.html"));
        assert_eq!(decode("100%").as_deref(), Some("100%"));
        assert_eq!(decode("%+1x").as_deref(), Some("%+1x"));
        assert_eq!(decode("%FF"), None);
    }
}

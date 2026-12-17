use std::collections::HashSet;
use std::env;
use std::fs;
use std::path::{Component, Path, PathBuf};

use serde::Serialize;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInstallation {
    /// Package / application root directory of this installation.
    pub install_dir: String,
    /// How the installation was discovered: "path" or "known".
    pub source: String,
    /// The executable / shim that resolved to this installation, if any.
    pub executable_path: Option<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInfo {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub installations: Vec<AgentInstallation>,
}

struct AgentSpec {
    id: &'static str,
    name: &'static str,
    /// Executable names looked up on PATH.
    commands: &'static [&'static str],
    /// npm package names used to map a shim / binary back to its package root.
    npm_packages: &'static [&'static str],
}

const AGENTS: &[AgentSpec] = &[
    AgentSpec {
        id: "antigravity",
        name: "Antigravity",
        commands: &[],
        npm_packages: &[],
    },
    AgentSpec {
        id: "antigravity-cli",
        name: "Antigravity CLI",
        commands: &["agy"],
        npm_packages: &[],
    },
    AgentSpec {
        id: "claude-code",
        name: "Claude Code",
        commands: &["claude"],
        npm_packages: &["@anthropic-ai/claude-code"],
    },
    AgentSpec {
        id: "codex",
        name: "Codex",
        commands: &["codex"],
        npm_packages: &["@openai/codex"],
    },
];

#[tauri::command]
pub fn detect_agents() -> Vec<AgentInfo> {
    AGENTS.iter().map(detect_agent).collect()
}

fn detect_agent(spec: &AgentSpec) -> AgentInfo {
    let mut installations = Vec::new();
    let mut seen = HashSet::new();

    for command in spec.commands {
        for executable in find_executables_on_path(command) {
            if let Some(root) = resolve_package_root(&executable, spec) {
                push_installation(&mut installations, &mut seen, root, "path", Some(executable));
            }
        }
    }

    for candidate in known_candidates(spec) {
        if let Some((root, executable)) = resolve_known_candidate(&candidate, spec) {
            push_installation(&mut installations, &mut seen, root, "known", executable);
        }
    }

    AgentInfo {
        id: spec.id.to_string(),
        name: spec.name.to_string(),
        installed: !installations.is_empty(),
        installations,
    }
}

fn push_installation(
    installations: &mut Vec<AgentInstallation>,
    seen: &mut HashSet<String>,
    root: PathBuf,
    source: &str,
    executable: Option<PathBuf>,
) {
    if !seen.insert(dedupe_key(&root)) {
        return;
    }
    installations.push(AgentInstallation {
        install_dir: clean_path(&root),
        source: source.to_string(),
        executable_path: executable.as_deref().map(clean_path),
    });
}

fn dedupe_key(path: &Path) -> String {
    clean_path(path).replace('\\', "/").to_lowercase()
}

// ---------------------------------------------------------------------------
// PATH lookup
// ---------------------------------------------------------------------------

fn find_executables_on_path(command: &str) -> Vec<PathBuf> {
    let Some(path_var) = env::var_os("PATH") else {
        return Vec::new();
    };
    let mut found: Vec<PathBuf> = Vec::new();
    for dir in env::split_paths(&path_var) {
        if dir.as_os_str().is_empty() {
            continue;
        }
        for candidate in executable_candidates(&dir, command) {
            if is_executable_file(&candidate) && !found.contains(&candidate) {
                found.push(candidate);
            }
        }
    }
    found
}

#[cfg(target_os = "windows")]
fn executable_candidates(dir: &Path, command: &str) -> Vec<PathBuf> {
    let mut extensions: Vec<String> = env::var("PATHEXT")
        .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".to_string())
        .split(';')
        .map(|ext| ext.trim().to_ascii_lowercase())
        .filter(|ext| !ext.is_empty())
        .collect();
    for required in [".exe", ".cmd"] {
        if !extensions.iter().any(|ext| ext == required) {
            extensions.push(required.to_string());
        }
    }

    let mut candidates = Vec::new();
    for ext in extensions {
        candidates.push(dir.join(format!("{command}{ext}")));
    }
    candidates.push(dir.join(command));
    candidates
}

#[cfg(not(target_os = "windows"))]
fn executable_candidates(dir: &Path, command: &str) -> Vec<PathBuf> {
    vec![dir.join(command)]
}

#[cfg(unix)]
fn is_executable_file(path: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    fs::metadata(path)
        .map(|meta| meta.is_file() && meta.permissions().mode() & 0o111 != 0)
        .unwrap_or(false)
}

#[cfg(not(unix))]
fn is_executable_file(path: &Path) -> bool {
    path.is_file()
}

// ---------------------------------------------------------------------------
// Resolving an executable to its package root
// ---------------------------------------------------------------------------

fn resolve_package_root(executable: &Path, spec: &AgentSpec) -> Option<PathBuf> {
    if !executable.is_file() {
        return None;
    }
    let canonical = fs::canonicalize(executable).unwrap_or_else(|_| executable.to_path_buf());

    // macOS .app bundle: the bundle itself is the package root.
    if let Some(app) = app_bundle_root(&canonical) {
        return Some(app);
    }
    // Symlink resolved into a node_modules package (npm / pnpm style).
    if let Some(package) = package_root_in_node_modules(&canonical, spec.npm_packages) {
        return Some(package);
    }
    // npm shim on Windows (e.g. %APPDATA%\npm\codex.cmd -> node_modules\@openai\codex),
    // or a symlink whose real path sits next to the package tree.
    if let Some(package) = package_root_beside_executable(executable, spec.npm_packages)
        .or_else(|| package_root_beside_executable(&canonical, spec.npm_packages))
    {
        return Some(package);
    }
    // Homebrew cellar layout: /opt/homebrew/Cellar/<formula>/<version>/bin/<bin>.
    if let Some(cellar) = homebrew_cellar_root(&canonical) {
        return Some(cellar);
    }
    // Standalone binary: use the directory that contains it.
    canonical.parent().map(Path::to_path_buf)
}

/// Returns the `.app` bundle root when `path` is inside a macOS app bundle.
fn app_bundle_root(path: &Path) -> Option<PathBuf> {
    let mut root = PathBuf::new();
    for component in path.components() {
        root.push(component.as_os_str());
        let is_bundle = root
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
        if is_bundle {
            return Some(root);
        }
    }
    None
}

/// Returns `<...>/node_modules/<package>` when `path` lives inside one of `packages`.
fn package_root_in_node_modules(path: &Path, packages: &[&str]) -> Option<PathBuf> {
    if packages.is_empty() {
        return None;
    }
    for ancestor in path.ancestors() {
        if ancestor.file_name().and_then(|name| name.to_str()) != Some("node_modules") {
            continue;
        }
        for package in packages {
            let root = join_package(ancestor, package);
            if path.starts_with(&root) && root.join("package.json").is_file() {
                return Some(root);
            }
        }
    }
    None
}

/// Looks for `<ancestor>/node_modules/<package>` next to (or above) an executable,
/// which is how npm global shims on Windows relate to their package.
fn package_root_beside_executable(executable: &Path, packages: &[&str]) -> Option<PathBuf> {
    if packages.is_empty() {
        return None;
    }
    for ancestor in executable.ancestors().skip(1).take(4) {
        for package in packages {
            let root = join_package(&ancestor.join("node_modules"), package);
            if root.join("package.json").is_file() {
                return Some(root);
            }
        }
    }
    None
}

/// Returns `/.../Cellar/<formula>/<version>` when `path` is inside a Homebrew cellar.
fn homebrew_cellar_root(path: &Path) -> Option<PathBuf> {
    let components: Vec<Component<'_>> = path.components().collect();
    for (index, component) in components.iter().enumerate() {
        let is_cellar = matches!(component, Component::Normal(name) if name.to_str() == Some("Cellar"));
        if is_cellar && index + 2 < components.len() {
            let mut root = PathBuf::new();
            for part in &components[..=index + 2] {
                root.push(part.as_os_str());
            }
            return Some(root);
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Known install locations
// ---------------------------------------------------------------------------

fn known_candidates(spec: &AgentSpec) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    push_known_candidates(spec, &mut candidates);

    // Honour an explicit npm global prefix if the user configured one.
    if let Some(prefix) = env::var_os("NPM_CONFIG_PREFIX").or_else(|| env::var_os("npm_config_prefix")) {
        let prefix = PathBuf::from(prefix);
        for package in spec.npm_packages {
            candidates.push(join_package(&prefix.join("lib").join("node_modules"), package));
            candidates.push(join_package(&prefix.join("node_modules"), package));
        }
    }
    candidates
}

/// A known candidate can be an executable, an npm package directory, or a macOS `.app` bundle.
fn resolve_known_candidate(candidate: &Path, spec: &AgentSpec) -> Option<(PathBuf, Option<PathBuf>)> {
    if candidate.is_file() {
        return resolve_package_root(candidate, spec).map(|root| (root, Some(candidate.to_path_buf())));
    }
    if candidate.is_dir() {
        let canonical = fs::canonicalize(candidate).unwrap_or_else(|_| candidate.to_path_buf());
        let is_app_bundle = canonical
            .extension()
            .and_then(|ext| ext.to_str())
            .is_some_and(|ext| ext.eq_ignore_ascii_case("app"));
        if is_app_bundle || canonical.join("package.json").is_file() {
            return Some((canonical, None));
        }
    }
    None
}

#[cfg(target_os = "windows")]
fn push_known_candidates(spec: &AgentSpec, out: &mut Vec<PathBuf>) {
    let local_app_data = env::var_os("LOCALAPPDATA").map(PathBuf::from);
    let app_data = env::var_os("APPDATA").map(PathBuf::from);
    let program_files = env::var_os("ProgramFiles").map(PathBuf::from);
    let home = env::var_os("USERPROFILE").map(PathBuf::from);

    match spec.id {
        "antigravity" => {
            if let Some(local) = &local_app_data {
                out.push(
                    local
                        .join("Programs")
                        .join("antigravity")
                        .join("Antigravity.exe"),
                );
            }
            if let Some(program_files) = &program_files {
                out.push(program_files.join("Antigravity").join("Antigravity.exe"));
            }
        }
        "antigravity-cli" => {
            if let Some(local) = &local_app_data {
                out.push(local.join("agy").join("bin").join("agy.exe"));
            }
        }
        "claude-code" => {
            if let Some(home) = &home {
                out.push(home.join(".local").join("bin").join("claude.exe"));
                out.push(home.join(".local").join("bin").join("claude.cmd"));
                out.push(
                    home.join(".bun")
                        .join("install")
                        .join("global")
                        .join("node_modules")
                        .join("@anthropic-ai")
                        .join("claude-code"),
                );
            }
            if let Some(app_data) = &app_data {
                out.push(
                    app_data
                        .join("npm")
                        .join("node_modules")
                        .join("@anthropic-ai")
                        .join("claude-code"),
                );
            }
        }
        "codex" => {
            if let Some(app_data) = &app_data {
                out.push(app_data.join("npm").join("codex.cmd"));
                out.push(
                    app_data
                        .join("npm")
                        .join("node_modules")
                        .join("@openai")
                        .join("codex"),
                );
            }
            if let Some(home) = &home {
                out.push(home.join(".bun").join("bin").join("codex.exe"));
                out.push(
                    home.join(".bun")
                        .join("install")
                        .join("global")
                        .join("node_modules")
                        .join("@openai")
                        .join("codex"),
                );
            }
        }
        _ => {}
    }
}

#[cfg(target_os = "macos")]
fn push_known_candidates(spec: &AgentSpec, out: &mut Vec<PathBuf>) {
    let home = env::var_os("HOME").map(PathBuf::from);

    match spec.id {
        "antigravity" => {
            out.push(PathBuf::from("/Applications/Antigravity.app"));
            if let Some(home) = &home {
                out.push(home.join("Applications").join("Antigravity.app"));
            }
        }
        "claude-code" => {
            if let Some(home) = &home {
                out.push(home.join(".local").join("bin").join("claude"));
                out.push(home.join(".npm-global").join("lib").join("node_modules").join("@anthropic-ai").join("claude-code"));
                out.push(
                    home.join(".bun")
                        .join("install")
                        .join("global")
                        .join("node_modules")
                        .join("@anthropic-ai")
                        .join("claude-code"),
                );
            }
            out.push(PathBuf::from("/opt/homebrew/bin/claude"));
            out.push(PathBuf::from("/usr/local/bin/claude"));
            out.push(PathBuf::from("/opt/homebrew/lib/node_modules/@anthropic-ai/claude-code"));
            out.push(PathBuf::from("/usr/local/lib/node_modules/@anthropic-ai/claude-code"));
        }
        "codex" => {
            if let Some(home) = &home {
                out.push(home.join(".bun").join("bin").join("codex"));
                out.push(
                    home.join(".bun")
                        .join("install")
                        .join("global")
                        .join("node_modules")
                        .join("@openai")
                        .join("codex"),
                );
            }
            out.push(PathBuf::from("/opt/homebrew/bin/codex"));
            out.push(PathBuf::from("/usr/local/bin/codex"));
            out.push(PathBuf::from("/opt/homebrew/lib/node_modules/@openai/codex"));
            out.push(PathBuf::from("/usr/local/lib/node_modules/@openai/codex"));
        }
        _ => {}
    }
}

#[cfg(not(any(target_os = "windows", target_os = "macos")))]
fn push_known_candidates(_spec: &AgentSpec, _out: &mut Vec<PathBuf>) {}

// ---------------------------------------------------------------------------
// Path helpers
// ---------------------------------------------------------------------------

/// Joins a slash-separated npm package name (e.g. "@openai/codex") onto `base`
/// using the platform path separator.
fn join_package(base: &Path, package: &str) -> PathBuf {
    package
        .split('/')
        .fold(base.to_path_buf(), |path, part| path.join(part))
}

/// Strips Windows verbatim prefixes (`\\?\`) and returns a display-friendly path.
fn clean_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_app_bundle_root() {
        let exe = Path::new("/Applications/Antigravity.app/Contents/MacOS/Antigravity");
        assert_eq!(
            app_bundle_root(exe),
            Some(PathBuf::from("/Applications/Antigravity.app"))
        );
    }

    #[test]
    fn ignores_paths_outside_app_bundles() {
        let exe = Path::new("/Users/me/.local/bin/claude");
        assert_eq!(app_bundle_root(exe), None);
    }

    #[test]
    fn finds_homebrew_cellar_root() {
        let exe = Path::new("/opt/homebrew/Cellar/codex/0.5.0/bin/codex");
        assert_eq!(
            homebrew_cellar_root(exe),
            Some(PathBuf::from("/opt/homebrew/Cellar/codex/0.5.0"))
        );
    }

    #[test]
    fn ignores_paths_outside_homebrew_cellar() {
        let exe = Path::new("/Users/me/.local/share/claude/versions/2.1.0");
        assert_eq!(homebrew_cellar_root(exe), None);
    }

    #[test]
    fn strips_windows_verbatim_prefix() {
        let path = Path::new(r"\\?\C:\Users\me\AppData\Roaming\npm\node_modules\@openai\codex");
        assert_eq!(
            clean_path(path),
            r"C:\Users\me\AppData\Roaming\npm\node_modules\@openai\codex"
        );
    }

    #[test]
    fn detect_agents_returns_consistent_results() {
        let agents = detect_agents();
        let ids: Vec<&str> = agents.iter().map(|agent| agent.id.as_str()).collect();
        assert_eq!(ids, ["antigravity", "antigravity-cli", "claude-code", "codex"]);
        for agent in &agents {
            assert_eq!(agent.installed, !agent.installations.is_empty());
            let mut keys = HashSet::new();
            for installation in &agent.installations {
                assert!(keys.insert(dedupe_key(Path::new(&installation.install_dir))));
                assert!((installation.source == "path") || (installation.source == "known"));
            }
        }
        eprintln!("{}", serde_json::to_string_pretty(&agents).unwrap());
    }
}

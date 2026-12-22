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
pub struct ConfigEntry {
    /// Absolute path of a global config file or directory.
    pub path: String,
    /// "file" or "dir".
    pub kind: String,
    /// Names found at this location: skill names, rule files, MCP server names,
    /// plugin names, … Empty for plain files or empty directories.
    pub items: Vec<String>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigCategory {
    /// Stable category key: "global-rules" | "rules" | "memory" | "skills" | "mcp" | "plugins" | "settings".
    pub kind: String,
    pub label: String,
    pub entries: Vec<ConfigEntry>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AgentInfo {
    pub id: String,
    pub name: String,
    pub installed: bool,
    pub installations: Vec<AgentInstallation>,
    /// User-level (all projects on this machine) configuration locations.
    pub config: Vec<ConfigCategory>,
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
        id: "codebuddy",
        name: "CodeBuddy",
        commands: &[],
        npm_packages: &[],
    },
    AgentSpec {
        id: "codex",
        name: "Codex",
        commands: &["codex"],
        npm_packages: &["@openai/codex"],
    },
    AgentSpec {
        id: "deepseek-harness",
        name: "DeepSeek Harness",
        commands: &["dsh"],
        npm_packages: &[],
    },
    AgentSpec {
        id: "github-copilot",
        name: "GitHub Copilot",
        commands: &["copilot"],
        npm_packages: &["@github/copilot"],
    },
    AgentSpec {
        id: "workbuddy",
        name: "WorkBuddy",
        commands: &[],
        npm_packages: &[],
    },
];

#[tauri::command]
pub fn detect_agents() -> Vec<AgentInfo> {
    AGENTS.iter().map(detect_agent).collect()
}

#[tauri::command]
pub fn inspect_project_config(
    agent_id: String,
    project_path: String,
) -> Result<Vec<ConfigCategory>, String> {
    let Some(spec) = AGENTS.iter().find(|spec| spec.id == agent_id) else {
        return Err(format!("未知的 Agent：{agent_id}"));
    };
    let root = PathBuf::from(project_path.trim());
    if root.as_os_str().is_empty() {
        return Err("项目路径为空".to_string());
    }
    if !root.is_dir() {
        return Err(format!("所选路径不存在或不是文件夹：{}", clean_path(&root)));
    }
    Ok(project_config_categories(spec, &root))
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

    let installed = !installations.is_empty();
    let config = if installed {
        config_categories(spec)
    } else {
        Vec::new()
    };

    AgentInfo {
        id: spec.id.to_string(),
        name: spec.name.to_string(),
        installed,
        installations,
        config,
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
    // DeepSeek Harness bundles its CLI under `<install>/resources/runtime/cli/bin`.
    if spec.id == "deepseek-harness" {
        if let Some(root) = harness_install_root(executable).or_else(|| harness_install_root(&canonical)) {
            return Some(root);
        }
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

/// Returns the installation root for executables living under
/// `<install>/resources/runtime/cli/bin` (DeepSeek Harness Windows layout).
fn harness_install_root(path: &Path) -> Option<PathBuf> {
    let components: Vec<Component<'_>> = path.components().collect();
    for index in 0..components.len() {
        let name = |offset: usize| -> Option<String> {
            components
                .get(index + offset)
                .and_then(|component| match component {
                    Component::Normal(value) => Some(value.to_string_lossy().to_lowercase()),
                    _ => None,
                })
        };
        let is_cli_bin = name(0).as_deref() == Some("resources")
            && name(1).as_deref() == Some("runtime")
            && name(2).as_deref() == Some("cli")
            && name(3).as_deref() == Some("bin");
        if !is_cli_bin || index == 0 {
            continue;
        }
        let mut root = PathBuf::new();
        for part in &components[..index] {
            root.push(part.as_os_str());
        }
        return Some(root);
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
        "codebuddy" => {
            if let Some(local) = &local_app_data {
                out.push(
                    local
                        .join("Programs")
                        .join("CodeBuddy CN")
                        .join("CodeBuddy CN.exe"),
                );
                out.push(
                    local
                        .join("Programs")
                        .join("CodeBuddy")
                        .join("CodeBuddy.exe"),
                );
            }
        }
        "workbuddy" => {
            if let Some(local) = &local_app_data {
                out.push(
                    local
                        .join("Programs")
                        .join("WorkBuddy")
                        .join("WorkBuddy.exe"),
                );
            }
            if let Some(program_files) = &program_files {
                out.push(program_files.join("WorkBuddy").join("WorkBuddy.exe"));
            }
        }
        "deepseek-harness" => {
            if let Some(local) = &local_app_data {
                out.push(
                    local
                        .join("Programs")
                        .join("DeepSeek Harness")
                        .join("DeepSeek Harness.exe"),
                );
            }
            if let Some(program_files) = &program_files {
                out.push(
                    program_files
                        .join("DeepSeek Harness")
                        .join("DeepSeek Harness.exe"),
                );
            }
        }
        "github-copilot" => {
            if let Some(app_data) = &app_data {
                out.push(app_data.join("npm").join("copilot.cmd"));
                out.push(
                    app_data
                        .join("npm")
                        .join("node_modules")
                        .join("@github")
                        .join("copilot"),
                );
            }
            if let Some(local) = &local_app_data {
                out.push(
                    local
                        .join("Programs")
                        .join("Microsoft VS Code")
                        .join("bin")
                        .join("copilot-shim")
                        .join("copilot.exe"),
                );
            }
            if let Some(home) = &home {
                out.push(home.join(".local").join("bin").join("copilot.exe"));
                out.push(home.join(".local").join("bin").join("copilot.cmd"));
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
        "codebuddy" => {
            out.push(PathBuf::from("/Applications/CodeBuddy.app"));
            out.push(PathBuf::from("/Applications/CodeBuddy CN.app"));
            if let Some(home) = &home {
                out.push(home.join("Applications").join("CodeBuddy.app"));
                out.push(home.join("Applications").join("CodeBuddy CN.app"));
            }
        }
        "workbuddy" => {
            out.push(PathBuf::from("/Applications/WorkBuddy.app"));
            if let Some(home) = &home {
                out.push(home.join("Applications").join("WorkBuddy.app"));
            }
        }
        "deepseek-harness" => {
            out.push(PathBuf::from("/Applications/DeepSeek Harness.app"));
            if let Some(home) = &home {
                out.push(home.join("Applications").join("DeepSeek Harness.app"));
            }
        }
        "github-copilot" => {
            if let Some(home) = &home {
                out.push(home.join(".local").join("bin").join("copilot"));
                out.push(
                    home.join(".npm-global")
                        .join("lib")
                        .join("node_modules")
                        .join("@github")
                        .join("copilot"),
                );
            }
            out.push(PathBuf::from("/opt/homebrew/bin/copilot"));
            out.push(PathBuf::from("/usr/local/bin/copilot"));
            out.push(PathBuf::from("/opt/homebrew/lib/node_modules/@github/copilot"));
            out.push(PathBuf::from("/usr/local/lib/node_modules/@github/copilot"));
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
pub(crate) fn clean_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if let Some(rest) = raw.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{rest}")
    } else if let Some(rest) = raw.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        raw.to_string()
    }
}

// ---------------------------------------------------------------------------
// Global (user-level) configuration locations
// ---------------------------------------------------------------------------

struct CategoryPlan {
    kind: &'static str,
    label: &'static str,
    entries: Vec<EntryPlan>,
}

struct EntryPlan {
    path: PathBuf,
    probe: EntryProbe,
}

#[derive(Clone, Copy)]
enum EntryProbe {
    Dir,
    File,
    JsonMcpServers,
    TomlMcpServers,
    /// DeepSeek Harness profile patch (`cordis.patch.yml`): MCP server keys.
    DshMcpServers,
    /// DeepSeek Harness profile manifest (`package.json`): bundles + dependencies.
    DshPlugins,
}

impl EntryPlan {
    fn dir(path: PathBuf) -> Self {
        Self {
            path,
            probe: EntryProbe::Dir,
        }
    }

    fn file(path: PathBuf) -> Self {
        Self {
            path,
            probe: EntryProbe::File,
        }
    }

    fn json_mcp(path: PathBuf) -> Self {
        Self {
            path,
            probe: EntryProbe::JsonMcpServers,
        }
    }

    fn toml_mcp(path: PathBuf) -> Self {
        Self {
            path,
            probe: EntryProbe::TomlMcpServers,
        }
    }

    fn dsh_mcp(path: PathBuf) -> Self {
        Self {
            path,
            probe: EntryProbe::DshMcpServers,
        }
    }

    fn dsh_plugins(path: PathBuf) -> Self {
        Self {
            path,
            probe: EntryProbe::DshPlugins,
        }
    }
}

fn config_categories(spec: &AgentSpec) -> Vec<ConfigCategory> {
    let plans = match spec.id {
        "claude-code" => claude_config_plan(),
        "codebuddy" => codebuddy_config_plan(),
        "codex" => codex_config_plan(),
        "antigravity" => antigravity_config_plan(false),
        "antigravity-cli" => antigravity_config_plan(true),
        "deepseek-harness" => deepseek_harness_config_plan(),
        "github-copilot" => copilot_config_plan(),
        "workbuddy" => workbuddy_config_plan(),
        _ => Vec::new(),
    };
    materialize_plan(plans)
}

fn claude_config_plan() -> Vec<CategoryPlan> {
    let Some(root) = claude_root() else {
        return Vec::new();
    };
    vec![
        CategoryPlan {
            kind: "global-rules",
            label: "全局规则",
            entries: vec![EntryPlan::file(root.join("CLAUDE.md"))],
        },
        CategoryPlan {
            kind: "rules",
            label: "Rules",
            entries: vec![EntryPlan::dir(root.join("rules"))],
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: vec![EntryPlan::dir(root.join("skills"))],
        },
        CategoryPlan {
            kind: "mcp",
            label: "MCP",
            entries: vec![EntryPlan::json_mcp(root.join(".claude.json"))],
        },
        CategoryPlan {
            kind: "plugins",
            label: "插件",
            entries: vec![EntryPlan::dir(root.join("plugins"))],
        },
        CategoryPlan {
            kind: "settings",
            label: "设置",
            entries: vec![EntryPlan::file(root.join("settings.json"))],
        },
    ]
}

fn codex_config_plan() -> Vec<CategoryPlan> {
    let Some(home) = codex_home() else {
        return Vec::new();
    };
    let Some(user_home) = home_dir() else {
        return Vec::new();
    };
    let agents_dir = user_home.join(".agents");
    let config_toml = home.join("config.toml");
    vec![
        CategoryPlan {
            kind: "global-rules",
            label: "全局规则",
            entries: vec![
                EntryPlan::file(home.join("AGENTS.override.md")),
                EntryPlan::file(home.join("AGENTS.md")),
            ],
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: vec![
                EntryPlan::dir(agents_dir.join("skills")),
                EntryPlan::dir(home.join("skills")),
            ],
        },
        CategoryPlan {
            kind: "mcp",
            label: "MCP",
            entries: vec![EntryPlan::toml_mcp(config_toml.clone())],
        },
        CategoryPlan {
            kind: "plugins",
            label: "插件",
            entries: vec![
                EntryPlan::dir(home.join("plugins")),
                EntryPlan::file(agents_dir.join("plugins").join("marketplace.json")),
            ],
        },
        CategoryPlan {
            kind: "settings",
            label: "设置",
            entries: vec![EntryPlan::file(config_toml)],
        },
    ]
}

fn antigravity_config_plan(is_cli: bool) -> Vec<CategoryPlan> {
    let Some(user_home) = home_dir() else {
        return Vec::new();
    };
    let gemini = user_home.join(".gemini");
    let config = gemini.join("config");
    let cli_dir = gemini.join("antigravity-cli");
    let agents_dir = user_home.join(".agents");

    let mut rules = vec![EntryPlan::dir(config.join("rules"))];
    let mut skills = vec![
        EntryPlan::dir(config.join("skills")),
        EntryPlan::dir(agents_dir.join("skills")),
    ];
    let mut settings = vec![EntryPlan::file(config.join("config.json"))];

    if is_cli {
        rules.push(EntryPlan::dir(cli_dir.join("rules")));
        skills.push(EntryPlan::dir(cli_dir.join("skills")));
        settings.push(EntryPlan::file(cli_dir.join("settings.json")));
    }

    vec![
        CategoryPlan {
            kind: "global-rules",
            label: "全局规则",
            entries: vec![
                EntryPlan::file(gemini.join("GEMINI.md")),
                EntryPlan::file(gemini.join("AGENTS.md")),
                EntryPlan::file(config.join("GEMINI.md")),
                EntryPlan::file(config.join("AGENTS.md")),
            ],
        },
        CategoryPlan {
            kind: "rules",
            label: "Rules",
            entries: rules,
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: skills,
        },
        CategoryPlan {
            kind: "mcp",
            label: "MCP",
            entries: vec![EntryPlan::json_mcp(config.join("mcp_config.json"))],
        },
        CategoryPlan {
            kind: "plugins",
            label: "插件",
            entries: vec![EntryPlan::dir(config.join("plugins"))],
        },
        CategoryPlan {
            kind: "settings",
            label: "设置",
            entries: settings,
        },
    ]
}

fn codebuddy_config_plan() -> Vec<CategoryPlan> {
    let Some(user_home) = home_dir() else {
        return Vec::new();
    };
    let root = user_home.join(".codebuddy");
    vec![
        CategoryPlan {
            kind: "memory",
            label: "记忆",
            entries: vec![EntryPlan::dir(root.join("memery"))],
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: vec![EntryPlan::dir(root.join("skills"))],
        },
        CategoryPlan {
            kind: "mcp",
            label: "MCP",
            entries: vec![EntryPlan::json_mcp(root.join("mcp.json"))],
        },
        CategoryPlan {
            kind: "plugins",
            label: "插件",
            entries: vec![EntryPlan::dir(root.join("plugins"))],
        },
        CategoryPlan {
            kind: "settings",
            label: "设置",
            entries: vec![EntryPlan::file(root.join("settings.json"))],
        },
    ]
}

fn deepseek_harness_config_plan() -> Vec<CategoryPlan> {
    let (Some(dsh_home), Some(agents_home)) = (dsh_home(), agents_home()) else {
        return Vec::new();
    };
    let profile = dsh_home.join("profiles").join("desktop");
    let patch = profile.join("cordis.patch.yml");
    let manifest = profile.join("package.json");
    vec![
        CategoryPlan {
            kind: "global-rules",
            label: "全局规则",
            entries: vec![
                EntryPlan::file(dsh_home.join("AGENTS.md")),
                EntryPlan::file(agents_home.join("AGENTS.md")),
            ],
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: vec![
                EntryPlan::dir(dsh_home.join("skills")),
                EntryPlan::dir(agents_home.join("skills")),
            ],
        },
        CategoryPlan {
            kind: "mcp",
            label: "MCP",
            entries: vec![EntryPlan::dsh_mcp(patch.clone())],
        },
        CategoryPlan {
            kind: "plugins",
            label: "插件",
            entries: vec![EntryPlan::dsh_plugins(manifest.clone())],
        },
        CategoryPlan {
            kind: "settings",
            label: "设置",
            entries: vec![EntryPlan::file(patch), EntryPlan::file(manifest)],
        },
    ]
}

fn copilot_config_plan() -> Vec<CategoryPlan> {
    let Some(root) = copilot_home() else {
        return Vec::new();
    };
    let Some(user_home) = home_dir() else {
        return Vec::new();
    };
    vec![
        CategoryPlan {
            kind: "global-rules",
            label: "全局规则",
            entries: vec![EntryPlan::file(root.join("copilot-instructions.md"))],
        },
        CategoryPlan {
            kind: "rules",
            label: "Rules",
            entries: vec![EntryPlan::dir(root.join("instructions"))],
        },
        CategoryPlan {
            kind: "agents",
            label: "Agents",
            entries: vec![EntryPlan::dir(root.join("agents"))],
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: vec![
                EntryPlan::dir(root.join("skills")),
                EntryPlan::dir(user_home.join(".agents").join("skills")),
            ],
        },
        CategoryPlan {
            kind: "mcp",
            label: "MCP",
            entries: vec![EntryPlan::json_mcp(root.join("mcp-config.json"))],
        },
        CategoryPlan {
            kind: "plugins",
            label: "插件",
            entries: vec![
                EntryPlan::dir(root.join("installed-plugins")),
                EntryPlan::dir(root.join("extensions")),
            ],
        },
        CategoryPlan {
            kind: "settings",
            label: "设置",
            entries: vec![
                EntryPlan::file(root.join("settings.json")),
                EntryPlan::file(root.join("providers.json")),
                EntryPlan::file(root.join("permissions-config.json")),
                EntryPlan::file(root.join("lsp-config.json")),
            ],
        },
    ]
}

fn workbuddy_config_plan() -> Vec<CategoryPlan> {
    let Some(user_home) = home_dir() else {
        return Vec::new();
    };
    let root = user_home.join(".workbuddy");
    vec![
        CategoryPlan {
            kind: "memory",
            label: "记忆",
            entries: vec![EntryPlan::dir(root.join("memory"))],
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: vec![EntryPlan::dir(root.join("skills"))],
        },
        CategoryPlan {
            kind: "mcp",
            label: "MCP",
            entries: vec![EntryPlan::json_mcp(root.join("mcp.json"))],
        },
        CategoryPlan {
            kind: "plugins",
            label: "插件",
            entries: vec![EntryPlan::dir(root.join("plugins"))],
        },
        CategoryPlan {
            kind: "settings",
            label: "设置",
            entries: vec![EntryPlan::file(root.join("settings.json"))],
        },
    ]
}

fn project_config_categories(spec: &AgentSpec, root: &Path) -> Vec<ConfigCategory> {
    let plans = match spec.id {
        "claude-code" => claude_project_plan(root),
        "codebuddy" => codebuddy_project_plan(root),
        "codex" => codex_project_plan(root),
        "antigravity" => antigravity_project_plan(root, false),
        "antigravity-cli" => antigravity_project_plan(root, true),
        "deepseek-harness" => deepseek_harness_project_plan(root),
        "github-copilot" => copilot_project_plan(root),
        "workbuddy" => workbuddy_project_plan(root),
        _ => Vec::new(),
    };
    materialize_plan(plans)
}

fn claude_project_plan(root: &Path) -> Vec<CategoryPlan> {
    let claude = root.join(".claude");
    vec![
        CategoryPlan {
            kind: "global-rules",
            label: "项目规则",
            entries: vec![
                EntryPlan::file(root.join("CLAUDE.md")),
                EntryPlan::file(root.join("CLAUDE.local.md")),
            ],
        },
        CategoryPlan {
            kind: "rules",
            label: "Rules",
            entries: vec![EntryPlan::dir(claude.join("rules"))],
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: vec![EntryPlan::dir(claude.join("skills"))],
        },
        CategoryPlan {
            kind: "mcp",
            label: "MCP",
            entries: vec![EntryPlan::json_mcp(root.join(".mcp.json"))],
        },
        CategoryPlan {
            kind: "settings",
            label: "设置",
            entries: vec![
                EntryPlan::file(claude.join("settings.json")),
                EntryPlan::file(claude.join("settings.local.json")),
            ],
        },
    ]
}

fn codex_project_plan(root: &Path) -> Vec<CategoryPlan> {
    let codex = root.join(".codex");
    let agents_dir = root.join(".agents");
    vec![
        CategoryPlan {
            kind: "global-rules",
            label: "项目规则",
            entries: vec![EntryPlan::file(root.join("AGENTS.md"))],
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: vec![
                EntryPlan::dir(agents_dir.join("skills")),
                EntryPlan::dir(codex.join("skills")),
            ],
        },
        CategoryPlan {
            kind: "mcp",
            label: "MCP",
            entries: vec![EntryPlan::toml_mcp(codex.join("config.toml"))],
        },
        CategoryPlan {
            kind: "plugins",
            label: "插件",
            entries: vec![EntryPlan::dir(agents_dir.join("plugins"))],
        },
        CategoryPlan {
            kind: "settings",
            label: "设置",
            entries: vec![EntryPlan::file(codex.join("config.toml"))],
        },
    ]
}

fn antigravity_project_plan(root: &Path, is_cli: bool) -> Vec<CategoryPlan> {
    let agent_dir = root.join(".agent");
    let gemini = root.join(".gemini");
    let agents_dir = root.join(".agents");

    let mut rules = vec![EntryPlan::dir(agent_dir.join("rules"))];
    let mut skills = vec![
        EntryPlan::dir(agent_dir.join("skills")),
        EntryPlan::dir(agents_dir.join("skills")),
    ];
    let mut settings = vec![
        EntryPlan::file(gemini.join("settings.json")),
        EntryPlan::file(gemini.join("config").join("config.json")),
    ];

    if is_cli {
        let cli_dir = gemini.join("antigravity-cli");
        rules.push(EntryPlan::dir(cli_dir.join("rules")));
        skills.push(EntryPlan::dir(cli_dir.join("skills")));
        settings.push(EntryPlan::file(cli_dir.join("settings.json")));
    }

    vec![
        CategoryPlan {
            kind: "global-rules",
            label: "项目规则",
            entries: vec![
                EntryPlan::file(root.join("AGENTS.md")),
                EntryPlan::file(root.join("GEMINI.md")),
            ],
        },
        CategoryPlan {
            kind: "rules",
            label: "Rules",
            entries: rules,
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: skills,
        },
        CategoryPlan {
            kind: "mcp",
            label: "MCP",
            entries: vec![EntryPlan::json_mcp(gemini.join("mcp_config.json"))],
        },
        CategoryPlan {
            kind: "plugins",
            label: "插件",
            entries: vec![
                EntryPlan::dir(agents_dir.join("plugins")),
                EntryPlan::dir(agent_dir.join("plugins")),
            ],
        },
        CategoryPlan {
            kind: "settings",
            label: "设置",
            entries: settings,
        },
    ]
}

fn codebuddy_project_plan(root: &Path) -> Vec<CategoryPlan> {
    let dir = root.join(".codebuddy");
    vec![
        CategoryPlan {
            kind: "global-rules",
            label: "项目规则",
            entries: vec![EntryPlan::file(root.join("CODEBUDDY.md"))],
        },
        CategoryPlan {
            kind: "rules",
            label: "Rules",
            entries: vec![EntryPlan::dir(dir.join("rules"))],
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: vec![EntryPlan::dir(dir.join("skills"))],
        },
        CategoryPlan {
            kind: "mcp",
            label: "MCP",
            entries: vec![EntryPlan::json_mcp(dir.join("mcp.json"))],
        },
        CategoryPlan {
            kind: "plugins",
            label: "插件",
            entries: vec![EntryPlan::dir(dir.join("plugins"))],
        },
        CategoryPlan {
            kind: "settings",
            label: "设置",
            entries: vec![EntryPlan::file(dir.join("settings.json"))],
        },
    ]
}

fn copilot_project_plan(root: &Path) -> Vec<CategoryPlan> {
    let github = root.join(".github");
    let agents_dir = root.join(".agents");
    vec![
        CategoryPlan {
            kind: "global-rules",
            label: "项目规则",
            entries: vec![
                EntryPlan::file(github.join("copilot-instructions.md")),
                EntryPlan::file(root.join("AGENTS.md")),
            ],
        },
        CategoryPlan {
            kind: "rules",
            label: "Rules",
            entries: vec![EntryPlan::dir(github.join("instructions"))],
        },
        CategoryPlan {
            kind: "agents",
            label: "Agents",
            entries: vec![EntryPlan::dir(github.join("agents"))],
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: vec![
                EntryPlan::dir(github.join("skills")),
                EntryPlan::dir(agents_dir.join("skills")),
            ],
        },
        CategoryPlan {
            kind: "mcp",
            label: "MCP",
            entries: vec![
                EntryPlan::json_mcp(root.join(".mcp.json")),
                EntryPlan::json_mcp(github.join("mcp.json")),
            ],
        },
        CategoryPlan {
            kind: "settings",
            label: "设置",
            entries: vec![
                EntryPlan::file(github.join("copilot").join("settings.json")),
                EntryPlan::file(github.join("copilot").join("settings.local.json")),
            ],
        },
    ]
}

fn workbuddy_project_plan(root: &Path) -> Vec<CategoryPlan> {
    let dir = root.join(".workbuddy");
    vec![
        CategoryPlan {
            kind: "global-rules",
            label: "项目规则",
            entries: vec![EntryPlan::file(root.join("WORKBUDDY.md"))],
        },
        CategoryPlan {
            kind: "memory",
            label: "记忆",
            entries: vec![EntryPlan::dir(dir.join("memory"))],
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: vec![EntryPlan::dir(dir.join("skills"))],
        },
        CategoryPlan {
            kind: "mcp",
            label: "MCP",
            entries: vec![EntryPlan::json_mcp(dir.join("mcp.json"))],
        },
        CategoryPlan {
            kind: "plugins",
            label: "插件",
            entries: vec![EntryPlan::dir(dir.join("plugins"))],
        },
        CategoryPlan {
            kind: "settings",
            label: "设置",
            entries: vec![EntryPlan::file(dir.join("settings.json"))],
        },
    ]
}

fn deepseek_harness_project_plan(root: &Path) -> Vec<CategoryPlan> {
    vec![
        CategoryPlan {
            kind: "global-rules",
            label: "项目规则",
            entries: vec![
                EntryPlan::file(root.join("AGENTS.md")),
                EntryPlan::file(root.join("CLAUDE.md")),
                EntryPlan::file(root.join("AGENTS.local.md")),
                EntryPlan::file(root.join("CLAUDE.local.md")),
            ],
        },
        CategoryPlan {
            kind: "skills",
            label: "Skills",
            entries: vec![
                EntryPlan::dir(root.join(".dsh").join("skills")),
                EntryPlan::dir(root.join(".agents").join("skills")),
            ],
        },
    ]
}

fn materialize_plan(plans: Vec<CategoryPlan>) -> Vec<ConfigCategory> {
    plans
        .into_iter()
        .filter_map(|plan| {
            let entries: Vec<ConfigEntry> = plan
                .entries
                .into_iter()
                .filter_map(materialize_entry)
                .collect();
            if entries.is_empty() {
                None
            } else {
                Some(ConfigCategory {
                    kind: plan.kind.to_string(),
                    label: plan.label.to_string(),
                    entries,
                })
            }
        })
        .collect()
}

fn materialize_entry(plan: EntryPlan) -> Option<ConfigEntry> {
    let meta = fs::metadata(&plan.path).ok()?;
    let is_dir = meta.is_dir();
    let items = match plan.probe {
        EntryProbe::Dir => {
            if is_dir {
                list_dir_names(&plan.path)
            } else {
                Vec::new()
            }
        }
        EntryProbe::File => Vec::new(),
        EntryProbe::JsonMcpServers => {
            if is_dir {
                Vec::new()
            } else {
                json_mcp_server_names(&plan.path)
            }
        }
        EntryProbe::TomlMcpServers => {
            if is_dir {
                Vec::new()
            } else {
                toml_mcp_server_names(&plan.path)
            }
        }
        EntryProbe::DshMcpServers => {
            if is_dir {
                Vec::new()
            } else {
                dsh_mcp_server_names(&plan.path)
            }
        }
        EntryProbe::DshPlugins => {
            if is_dir {
                Vec::new()
            } else {
                dsh_plugin_names(&plan.path)
            }
        }
    };
    Some(ConfigEntry {
        path: clean_path(&plan.path),
        kind: if is_dir { "dir" } else { "file" }.to_string(),
        items,
    })
}

fn list_dir_names(path: &Path) -> Vec<String> {
    let Ok(read_dir) = fs::read_dir(path) else {
        return Vec::new();
    };
    let mut names: Vec<String> = read_dir
        .filter_map(|entry| entry.ok())
        .filter_map(|entry| {
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') {
                None
            } else {
                Some(name)
            }
        })
        .collect();
    names.sort();
    names
}

fn json_mcp_server_names(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let Some(servers) = value
        .get("mcpServers")
        .or_else(|| value.get("servers"))
        .and_then(serde_json::Value::as_object)
    else {
        return Vec::new();
    };
    let mut names: Vec<String> = servers.keys().cloned().collect();
    names.sort();
    names
}

fn toml_mcp_server_names(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim();
        if !trimmed.starts_with('[') || !trimmed.ends_with(']') {
            continue;
        }
        let header = trimmed.trim_start_matches('[').trim_end_matches(']').trim();
        let Some(rest) = header.strip_prefix("mcp_servers.") else {
            continue;
        };
        let name = if let Some(quoted) = rest.strip_prefix('"') {
            quoted.split('"').next().unwrap_or("")
        } else {
            rest.split('.').next().unwrap_or("")
        }
        .trim();
        if name.is_empty() || names.iter().any(|existing| existing == name) {
            continue;
        }
        names.push(name.to_string());
    }
    names.sort();
    names
}

/// Extracts MCP server names from a DeepSeek Harness profile patch. The MCP
/// manager is patched as an entry whose `id` is `mcp` (or `mcp-manager`) with
/// `config.servers.<name>` children.
fn dsh_mcp_server_names(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    let mut in_entry = false;
    let mut entry_indent = 0usize;
    let mut servers_indent: Option<usize> = None;
    let mut child_indent: Option<usize> = None;

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.len() - line.trim_start().len();
        if !in_entry {
            if let Some(value) = trimmed.strip_prefix("- id:") {
                let id = unquote_yaml_scalar(value.trim());
                if id == "mcp" || id == "mcp-manager" {
                    in_entry = true;
                    entry_indent = indent;
                    servers_indent = None;
                    child_indent = None;
                }
            }
            continue;
        }
        if indent <= entry_indent && trimmed.starts_with('-') {
            break;
        }
        if let Some(servers_at) = servers_indent {
            if indent <= servers_at {
                servers_indent = None;
                child_indent = None;
            } else {
                if child_indent.is_none() {
                    child_indent = Some(indent);
                }
                if child_indent == Some(indent) {
                    if let Some((key, _)) = trimmed.split_once(':') {
                        let key = unquote_yaml_scalar(key.trim());
                        if !key.is_empty() && !names.iter().any(|name| name == key) {
                            names.push(key.to_string());
                        }
                    }
                }
                continue;
            }
        }
        if indent > entry_indent && trimmed == "servers:" {
            servers_indent = Some(indent);
        }
    }

    names.sort();
    names
}

fn unquote_yaml_scalar(raw: &str) -> &str {
    let text = raw.trim();
    for quote in ['"', '\''] {
        if let Some(inner) = text.strip_prefix(quote).and_then(|rest| rest.strip_suffix(quote)) {
            return inner;
        }
    }
    text
}

/// Lists the plugins of a DeepSeek Harness profile: installed `dependencies`
/// plus the enabled `dsh.profile.bundles`.
fn dsh_plugin_names(path: &Path) -> Vec<String> {
    let Ok(text) = fs::read_to_string(path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) else {
        return Vec::new();
    };
    let mut names: Vec<String> = Vec::new();
    if let Some(deps) = value.get("dependencies").and_then(serde_json::Value::as_object) {
        for key in deps.keys() {
            if !key.trim().is_empty() && !names.iter().any(|name| name == key) {
                names.push(key.clone());
            }
        }
    }
    if let Some(bundles) = value
        .get("dsh")
        .and_then(|value| value.get("profile"))
        .and_then(|value| value.get("bundles"))
        .and_then(serde_json::Value::as_array)
    {
        for bundle in bundles {
            if let Some(name) = bundle.as_str().map(str::trim).filter(|name| !name.is_empty()) {
                if !names.iter().any(|existing| existing == name) {
                    names.push(name.to_string());
                }
            }
        }
    }
    names.sort();
    names
}

#[cfg(target_os = "windows")]
pub(crate) fn home_dir() -> Option<PathBuf> {
    env::var_os("USERPROFILE")
        .or_else(|| env::var_os("HOME"))
        .map(PathBuf::from)
}

#[cfg(not(target_os = "windows"))]
pub(crate) fn home_dir() -> Option<PathBuf> {
    env::var_os("HOME").map(PathBuf::from)
}

pub(crate) fn claude_root() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("CLAUDE_CONFIG_DIR") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    home_dir().map(|home| home.join(".claude"))
}

pub(crate) fn codex_home() -> Option<PathBuf> {
    if let Some(dir) = env::var_os("CODEX_HOME") {
        if !dir.is_empty() {
            return Some(PathBuf::from(dir));
        }
    }
    home_dir().map(|home| home.join(".codex"))
}

fn non_empty_env_path(name: &str) -> Option<PathBuf> {
    let raw = env::var_os(name)?;
    let text = raw.to_string_lossy();
    let trimmed = text.trim();
    (!trimmed.is_empty()).then(|| PathBuf::from(trimmed))
}

pub(crate) fn dsh_home() -> Option<PathBuf> {
    non_empty_env_path("DSH_HOME").or_else(|| home_dir().map(|home| home.join(".dsh")))
}

pub(crate) fn agents_home() -> Option<PathBuf> {
    non_empty_env_path("DSH_AGENTS_HOME").or_else(|| home_dir().map(|home| home.join(".agents")))
}

pub(crate) fn copilot_home() -> Option<PathBuf> {
    non_empty_env_path("COPILOT_HOME").or_else(|| home_dir().map(|home| home.join(".copilot")))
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
        assert_eq!(
            ids,
            [
                "antigravity",
                "antigravity-cli",
                "claude-code",
                "codebuddy",
                "codex",
                "deepseek-harness",
                "github-copilot",
                "workbuddy"
            ]
        );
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

    #[test]
    fn config_categories_follow_fixed_order_with_existing_paths() {
        const ORDER: [(&str, &str); 8] = [
            ("global-rules", "全局规则"),
            ("rules", "Rules"),
            ("memory", "记忆"),
            ("skills", "Skills"),
            ("agents", "Agents"),
            ("mcp", "MCP"),
            ("plugins", "插件"),
            ("settings", "设置"),
        ];
        for agent in detect_agents() {
            let mut last_index: Option<usize> = None;
            for category in &agent.config {
                let index = ORDER
                    .iter()
                    .position(|(kind, _)| *kind == category.kind.as_str())
                    .unwrap_or_else(|| panic!("unknown config category {}", category.kind));
                assert_eq!(category.label, ORDER[index].1);
                if let Some(prev) = last_index {
                    assert!(index > prev, "categories must follow the fixed order");
                }
                last_index = Some(index);
                assert!(!category.entries.is_empty());
                for entry in &category.entries {
                    assert!(
                        Path::new(&entry.path).exists(),
                        "entry path should exist: {}",
                        entry.path
                    );
                    assert!(entry.kind == "file" || entry.kind == "dir");
                }
            }
        }
    }

    #[test]
    fn reads_project_level_config_for_each_agent() {
        let root = env::temp_dir().join(format!("ai-box-project-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join(".claude").join("skills").join("demo-skill")).unwrap();
        fs::create_dir_all(root.join(".codebuddy").join("rules")).unwrap();
        fs::create_dir_all(root.join(".workbuddy").join("memory")).unwrap();
        fs::create_dir_all(root.join(".agents").join("plugins").join("demo-plugin")).unwrap();
        fs::create_dir_all(root.join(".dsh").join("skills").join("dsh-skill")).unwrap();
        fs::create_dir_all(root.join(".github").join("instructions")).unwrap();
        fs::create_dir_all(root.join(".github").join("agents")).unwrap();
        fs::create_dir_all(root.join(".github").join("skills").join("copilot-skill")).unwrap();
        fs::write(root.join("AGENTS.md"), "# rules\n").unwrap();
        fs::write(root.join("CLAUDE.md"), "# rules\n").unwrap();
        fs::write(root.join(".github").join("copilot-instructions.md"), "# rules\n").unwrap();
        fs::write(root.join(".github").join("agents").join("reviewer.agent.md"), "x").unwrap();
        fs::write(root.join(".github").join("instructions").join("style.instructions.md"), "x").unwrap();
        fs::write(root.join(".codebuddy").join("rules").join("style.md"), "x").unwrap();
        fs::write(root.join(".workbuddy").join("memory").join("2026-01-01.md"), "x").unwrap();
        fs::write(
            root.join(".mcp.json"),
            r#"{"mcpServers":{"alpha":{"command":"a"},"beta":{"command":"b"}}}"#,
        )
        .unwrap();

        let claude = inspect_project_config("claude-code".to_string(), clean_path(&root)).unwrap();
        let claude_kinds: Vec<&str> = claude.iter().map(|c| c.kind.as_str()).collect();
        assert_eq!(claude_kinds, ["global-rules", "skills", "mcp"]);
        assert_eq!(claude[1].entries[0].items, ["demo-skill"]);
        assert_eq!(claude[2].entries[0].items, ["alpha", "beta"]);

        let codebuddy = inspect_project_config("codebuddy".to_string(), clean_path(&root)).unwrap();
        assert_eq!(codebuddy[0].label, "Rules");
        assert_eq!(codebuddy[0].entries[0].items, ["style.md"]);

        let workbuddy = inspect_project_config("workbuddy".to_string(), clean_path(&root)).unwrap();
        assert_eq!(workbuddy[0].kind, "memory");
        assert_eq!(workbuddy[0].entries[0].items, ["2026-01-01.md"]);

        let codex = inspect_project_config("codex".to_string(), clean_path(&root)).unwrap();
        assert_eq!(codex[0].kind, "global-rules");
        assert_eq!(codex[0].entries[0].path, clean_path(&root.join("AGENTS.md")));
        assert_eq!(codex[1].kind, "plugins");
        assert_eq!(codex[1].entries[0].items, ["demo-plugin"]);

        let harness =
            inspect_project_config("deepseek-harness".to_string(), clean_path(&root)).unwrap();
        let harness_kinds: Vec<&str> = harness.iter().map(|c| c.kind.as_str()).collect();
        assert_eq!(harness_kinds, ["global-rules", "skills"]);
        assert_eq!(harness[0].entries[0].path, clean_path(&root.join("AGENTS.md")));
        assert_eq!(harness[1].entries[0].items, ["dsh-skill"]);

        let copilot = inspect_project_config("github-copilot".to_string(), clean_path(&root)).unwrap();
        let copilot_kinds: Vec<&str> = copilot.iter().map(|c| c.kind.as_str()).collect();
        assert_eq!(
            copilot_kinds,
            ["global-rules", "rules", "agents", "skills", "mcp"]
        );
        assert_eq!(
            copilot[0].entries[0].path,
            clean_path(&root.join(".github").join("copilot-instructions.md"))
        );
        assert_eq!(copilot[1].entries[0].items, ["style.instructions.md"]);
        assert_eq!(copilot[2].entries[0].items, ["reviewer.agent.md"]);
        assert_eq!(copilot[3].entries[0].items, ["copilot-skill"]);
        assert_eq!(copilot[4].entries[0].items, ["alpha", "beta"]);

        assert!(inspect_project_config("claude-code".to_string(), clean_path(&root.join("missing"))).is_err());
        assert!(inspect_project_config("unknown".to_string(), clean_path(&root)).is_err());

        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn parses_mcp_server_names_from_toml_and_json() {
        let dir = env::temp_dir().join(format!("ai-box-config-test-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();

        let toml_path = dir.join("config.toml");
        fs::write(
            &toml_path,
            "model = \"gpt-5\"\n[mcp_servers.context7]\ncommand = \"npx\"\n[mcp_servers.\"my.server\"]\n[mcp_servers.context7.env]\nA = \"1\"\n",
        )
        .unwrap();
        assert_eq!(toml_mcp_server_names(&toml_path), vec!["context7", "my.server"]);

        let json_path = dir.join("mcp_config.json");
        fs::write(&json_path, r#"{"mcpServers":{"zap":{"command":"z"},"alpha":{"command":"a"}}}"#)
            .unwrap();
        assert_eq!(json_mcp_server_names(&json_path), vec!["alpha", "zap"]);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn parses_deepseek_harness_profile_patch_and_manifest() {
        let dir = env::temp_dir().join(format!("ai-box-dsh-test-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        let patch = dir.join("cordis.patch.yml");
        fs::write(
            &patch,
            "# comment\n- id: ui-chat\n  config:\n    transcriptView: detailed\n- id: mcp-manager\n  config:\n    servers:\n      github:\n        transport: stdio\n        command: npx\n      \"internal\":\n        transport: streamable-http\n        url: https://mcp.example.com/mcp\n- id: other\n  config:\n    servers:\n      ignored:\n        command: x\n",
        )
        .unwrap();
        assert_eq!(dsh_mcp_server_names(&patch), vec!["github", "internal"]);

        let manifest = dir.join("package.json");
        fs::write(
            &manifest,
            r#"{"dependencies":{"dsh-cost-meter":"1.9.94","better-dsh-session-deletetool":"0.7.5"},"dsh":{"profile":{"bundles":["@deepseek-ai/dsh-base","@deepseek-ai/dsh-web-app","dsh-cost-meter"]}}}"#,
        )
        .unwrap();
        assert_eq!(
            dsh_plugin_names(&manifest),
            vec![
                "@deepseek-ai/dsh-base",
                "@deepseek-ai/dsh-web-app",
                "better-dsh-session-deletetool",
                "dsh-cost-meter"
            ]
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn maps_harness_cli_bin_back_to_install_root() {
        assert_eq!(harness_install_root(Path::new("/usr/local/bin/dsh")), None);
        #[cfg(target_os = "windows")]
        {
            let exe = Path::new(
                r"C:\Users\me\AppData\Local\Programs\DeepSeek Harness\resources\runtime\cli\bin\dsh.cmd",
            );
            assert_eq!(
                harness_install_root(exe),
                Some(PathBuf::from(
                    r"C:\Users\me\AppData\Local\Programs\DeepSeek Harness"
                ))
            );
        }
        let unix_exe = Path::new(
            "/home/me/DeepSeek Harness/resources/runtime/cli/bin/dsh",
        );
        assert_eq!(
            harness_install_root(unix_exe),
            Some(PathBuf::from("/home/me/DeepSeek Harness"))
        );
    }
}

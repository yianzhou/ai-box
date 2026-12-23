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

#[cfg(target_os = "windows")]
#[test]
fn parses_codex_package_versions() {
    assert_eq!(
        package_version("OpenAI.Codex_26.1218.5643.0_x64__2p2nqsd0c76g0"),
        vec![26, 1218, 5643, 0]
    );
    assert!(package_version(
        "OpenAI.CodexPrimaryRuntime.v26-1221-1159-0_26.1221.1159.0_x64__3k8sg7r9htsxt"
    )
    .is_empty());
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
            assert!(matches!(
                installation.source.as_str(),
                "path" | "known" | "appx"
            ));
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

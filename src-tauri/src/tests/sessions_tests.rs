use super::*;

#[test]
fn parses_iso_and_sqlite_datetimes() {
    assert_eq!(
        parse_datetime_ms("2026-07-14T03:28:18.703Z"),
        Some(1_783_999_698_703)
    );
    assert_eq!(
        parse_datetime_ms("2026-12-17 08:47:42.4859565+00:00"),
        Some(1_797_497_262_485)
    );
    assert_eq!(parse_datetime_ms("0001-01-01 00:00:00+00:00"), None);
    assert_eq!(parse_datetime_ms("not a date"), None);
}

#[test]
fn strips_injected_context_and_extracts_query() {
    let raw = "<system-reminder data-role=\"user-context\">\n<user_info>OS: win32</user_info>\n</system-reminder>\n<user_query>在 agent 详情里 增加会话列表</user_query>";
    assert_eq!(clean_text(raw), "在 agent 详情里 增加会话列表");
    assert_eq!(clean_text("<environment_context><cwd>D:\\x</cwd></environment_context>"), "");
    assert_eq!(
        clean_text("# AGENTS.md instructions for D:\\work\\demo\n\n<INSTRUCTIONS>\n项目约定\n</INSTRUCTIONS>"),
        ""
    );
    let long = "a".repeat(300);
    assert_eq!(truncate_summary(&long).chars().count(), MAX_SUMMARY_CHARS + 1);
}

#[test]
fn decodes_antigravity_workspace_uris() {
    assert_eq!(
        antigravity_project_path(r#"["file:///d%3A/yianzhou/obssdk"]"#),
        normalize_project_path("d:/yianzhou/obssdk")
    );
    assert_eq!(
        antigravity_project_path(r#"["file:///D:/yianzhou/obssdk"]"#),
        normalize_project_path("D:/yianzhou/obssdk")
    );
    assert_eq!(antigravity_project_path(""), UNKNOWN_PROJECT);
}

#[test]
fn scans_runtime_jsonl_for_title_turns_and_cwd() {
    let dir = std::env::temp_dir().join(format!("ai-box-sessions-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let file = dir.join("session-1.jsonl");
    let content = [
        r#"{"type":"message","role":"user","sessionId":"session-1","cwd":"D:\\work\\demo","content":[{"type":"input_text","text":"<system-reminder data-role=\"x\">ignore</system-reminder>"},{"type":"input_text","text":"<user_query>修复登录 bug</user_query>"}]}"#,
        r#"{"type":"message","role":"assistant","content":[{"type":"text","text":"ok"}]}"#,
        r#"{"type":"message","role":"user","sessionId":"session-1","cwd":"D:\\work\\demo","content":[{"type":"input_text","text":"再补一个测试"}]}"#,
        r#"{"type":"ai-title","aiTitle":"修复登录问题","sessionId":"session-1"}"#,
    ]
    .join("\n");
    fs::write(&file, content).unwrap();

    let session = scan_runtime_jsonl(&file, "fallback").unwrap();
    assert_eq!(session.session_id, "session-1");
    assert_eq!(session.summary, "修复登录问题");
    assert_eq!(session.project_path, normalize_project_path(r"D:\work\demo"));
    assert_eq!(session.turn_count, 2);
    assert!(session.updated_at > 0);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn groups_sessions_by_project_with_latest_first() {
    let sessions = vec![
        SessionSummary {
            session_id: "a".into(),
            summary: "a".into(),
            project_path: normalize_project_path("D:/work/one"),
            updated_at: 10,
            turn_count: 1,
            source_path: None,
        },
        SessionSummary {
            session_id: "b".into(),
            summary: "b".into(),
            project_path: normalize_project_path("D:/work/two"),
            updated_at: 30,
            turn_count: 1,
            source_path: None,
        },
        SessionSummary {
            session_id: "c".into(),
            summary: "c".into(),
            project_path: normalize_project_path("d:\\work\\ONE"),
            updated_at: 20,
            turn_count: 1,
            source_path: None,
        },
    ];
    let groups = group_sessions(sessions);
    assert_eq!(groups.len(), 2);
    assert_eq!(groups[0].sessions[0].session_id, "b");
    assert_eq!(groups[1].sessions.len(), 2);
    assert_eq!(groups[1].sessions[0].session_id, "c");
    assert_eq!(groups[1].sessions[1].session_id, "a");
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("ai-box-{name}-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn pb_key(field: u32, wire: u32) -> Vec<u8> {
    let mut value = (u64::from(field) << 3) | u64::from(wire);
    let mut out = Vec::new();
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
    out
}

fn pb_len(field: u32, data: &[u8]) -> Vec<u8> {
    let mut out = pb_key(field, 2);
    let mut length = data.len() as u64;
    loop {
        let mut byte = (length & 0x7f) as u8;
        length >>= 7;
        if length > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if length == 0 {
            break;
        }
    }
    out.extend_from_slice(data);
    out
}

fn pb_uint(field: u32, value: u64) -> Vec<u8> {
    let mut out = pb_key(field, 0);
    let mut value = value;
    loop {
        let mut byte = (value & 0x7f) as u8;
        value >>= 7;
        if value > 0 {
            byte |= 0x80;
        }
        out.push(byte);
        if value == 0 {
            break;
        }
    }
    out
}

fn pb_join(parts: &[Vec<u8>]) -> Vec<u8> {
    parts.concat()
}

fn pb_step_meta(seconds: i64, nanos: i64, extra: Vec<Vec<u8>>) -> Vec<u8> {
    let time = pb_join(&[pb_uint(1, seconds as u64), pb_uint(2, nanos as u64)]);
    let mut meta_parts = vec![pb_len(1, &time)];
    meta_parts.extend(extra);
    pb_len(5, &pb_join(&meta_parts))
}

#[test]
fn builds_turns_pairs_tool_results_and_truncates() {
    let events = vec![
        RawEvent::User {
            text: "第一轮问题".into(),
            timestamp: 10,
        },
        RawEvent::ToolCall {
            call_id: "c1".into(),
            name: "read_file".into(),
            arguments: "a".repeat(MAX_TOOL_ARGUMENTS_CHARS + 10),
            timestamp: 20,
        },
        RawEvent::ToolResult {
            call_id: "c1".into(),
            name: Some("read_file".into()),
            arguments: String::new(),
            text: "b".repeat(MAX_TOOL_RESULT_CHARS + 10),
            status: Some("completed".into()),
            timestamp: 30,
        },
        RawEvent::Text {
            text: "done".into(),
            timestamp: 40,
        },
        RawEvent::User {
            text: "第二轮问题".into(),
            timestamp: 50,
        },
    ];
    let turns = build_turns(events);
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].index, 1);
    assert_eq!(turns[0].user_text, "第一轮问题");
    assert_eq!(turns[0].user_time, 10);
    assert_eq!(turns[0].events.len(), 2);
    let tool = &turns[0].events[0];
    assert_eq!(tool.kind, "tool");
    assert_eq!(tool.name.as_deref(), Some("read_file"));
    assert!(tool.result.as_ref().unwrap().contains("已截断"));
    assert_eq!(tool.status.as_deref(), Some("completed"));
    assert!(tool.arguments.as_ref().unwrap().chars().count() <= MAX_TOOL_ARGUMENTS_CHARS + 20);
    assert_eq!(turns[0].events[1].kind, "text");
    assert_eq!(turns[1].index, 2);
    assert_eq!(turns[1].user_text, "第二轮问题");
}

#[test]
fn parses_runtime_jsonl_detail_turns() {
    let dir = temp_dir("runtime-detail");
    let file = dir.join("s1.jsonl");
    let content = [
        r#"{"type":"message","role":"user","timestamp":1000,"content":[{"type":"input_text","text":"<system-reminder data-role=\"user-context\">ctx</system-reminder>"},{"type":"input_text","text":"<user_query>修复登录 bug</user_query>"}]}"#,
        r#"{"type":"reasoning","timestamp":1100,"rawContent":[{"type":"reasoning_text","text":"先看代码"}]}"#,
        r#"{"type":"function_call","timestamp":1200,"callId":"c1","name":"read_file","arguments":"{\"path\":\"a.ts\"}"}"#,
        r#"{"type":"function_call_result","timestamp":1300,"callId":"c1","name":"read_file","status":"completed","output":{"type":"text","text":"file body"}}"#,
        r#"{"type":"message","role":"assistant","timestamp":1400,"content":[{"type":"output_text","text":"已修复"}]}"#,
        r#"{"type":"message","role":"user","timestamp":1500,"content":[{"type":"input_text","text":"<user_query>再补一个测试</user_query>"}]}"#,
    ]
    .join("\n");
    fs::write(&file, content).unwrap();

    let events = parse_runtime_jsonl_detail(&file).unwrap();
    let turns = build_turns(events);
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].user_text, "修复登录 bug");
    assert_eq!(turns[0].events.len(), 3);
    assert_eq!(turns[0].events[0].kind, "reasoning");
    assert_eq!(turns[0].events[0].text, "先看代码");
    assert_eq!(turns[0].events[1].kind, "tool");
    assert_eq!(turns[0].events[1].name.as_deref(), Some("read_file"));
    assert_eq!(turns[0].events[1].result.as_deref(), Some("file body"));
    assert_eq!(turns[0].events[2].kind, "text");
    assert_eq!(turns[0].events[2].text, "已修复");
    assert_eq!(turns[1].user_text, "再补一个测试");
    assert_eq!(turns[1].events.len(), 0);

    let summary = scan_runtime_jsonl(&file, "fallback").unwrap();
    let serialized = serde_json::to_value(&summary).unwrap();
    assert!(serialized.get("sourcePath").is_none());
    assert_eq!(summary.summary, "修复登录 bug");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn scans_and_parses_deepseek_harness_zstd_sessions() {
    let dir = temp_dir("dsh-session");
    let session_dir = dir.join("--tmp-demo--").join("session-abc");
    fs::create_dir_all(&session_dir).unwrap();
    let file = session_dir.join("session.v4.jsonl.zstd");
    let rows = [
        r#"{"type":"session","version":4,"id":"session-abc","createdAt":1792494039221,"cwd":"D:\\work\\demo"}"#,
        r#"{"type":"user/message","seq":1,"time":1000,"data":{"content":[{"type":"text","text":"<system-reminder>ctx</system-reminder>"},{"type":"text","text":"修复登录 bug"}],"source":{"kind":"user"}}}"#,
        r#"{"type":"user/message","seq":2,"time":1010,"data":{"content":[{"type":"text","text":"Current runtime context"}],"source":{"kind":"runtime-context"}}}"#,
        r#"{"type":"session/title","seq":3,"time":1020,"data":{"title":"修复登录问题","source":{"kind":"provider"}}}"#,
        r#"{"type":"assistant/message","seq":4,"time":1100,"data":{"message":{"role":"assistant","content":[{"type":"reasoning","text":"先看代码"},{"type":"text","text":"我来查一下"},{"type":"tool-call","id":"c1","name":"bash","arguments":"{}"}]}}}"#,
        r#"{"type":"tool/call","seq":5,"time":1110,"data":{"callId":"c1","name":"bash","arguments":"{\"command\":\"ls\"}"}}"#,
        r#"{"type":"tool/result","seq":6,"time":1120,"data":{"message":{"role":"tool","toolCallId":"c1","content":[{"type":"text","text":"file.ts"}],"isError":false}}}"#,
        r#"{"type":"tool/call","seq":7,"time":1130,"data":{"callId":"c2","name":"read","arguments":"{}"}}"#,
        r#"{"type":"tool/result","seq":8,"time":1140,"data":{"message":{"role":"tool","toolCallId":"c2","content":[{"type":"text","text":"Error: no such file"}],"isError":true}}}"#,
        r#"{"type":"user/message","seq":9,"time":2000,"data":{"content":[{"type":"image","attachment":{"name":"a.png"}}],"source":{"kind":"user"}}}"#,
    ];
    // Two appended zstd frames followed by a torn trailing frame.
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&zstd::stream::encode_all(rows[..5].join("\n").as_bytes(), 0).unwrap());
    bytes.extend_from_slice(&zstd::stream::encode_all(rows[5..].join("\n").as_bytes(), 0).unwrap());
    bytes.extend_from_slice(&[0x28, 0xb5, 0x2f, 0xfd, 0x00, 0x01]);
    fs::write(&file, bytes).unwrap();

    let session = scan_dsh_session(&file).unwrap();
    assert_eq!(session.session_id, "session-abc");
    assert_eq!(session.summary, "修复登录问题");
    assert_eq!(session.project_path, normalize_project_path(r"D:\work\demo"));
    assert_eq!(session.turn_count, 2);

    let turns = build_turns(parse_dsh_jsonl_detail(&file).unwrap());
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].user_text, "修复登录 bug");
    assert_eq!(turns[0].user_time, 1000);
    let kinds: Vec<&str> = turns[0].events.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, ["reasoning", "text", "tool", "tool"]);
    assert_eq!(turns[0].events[0].text, "先看代码");
    assert_eq!(turns[0].events[1].text, "我来查一下");
    assert_eq!(turns[0].events[2].name.as_deref(), Some("bash"));
    assert_eq!(turns[0].events[2].arguments.as_deref(), Some(r#"{"command":"ls"}"#));
    assert_eq!(turns[0].events[2].result.as_deref(), Some("file.ts"));
    assert_eq!(turns[0].events[2].status, None);
    assert_eq!(turns[0].events[3].status.as_deref(), Some("error"));
    assert_eq!(turns[0].events[3].result.as_deref(), Some("Error: no such file"));
    assert_eq!(turns[1].user_text, "[图片]");
    assert_eq!(turns[1].user_time, 2000);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn parses_claude_jsonl_detail_turns() {
    let dir = temp_dir("claude-detail");
    let file = dir.join("c1.jsonl");
    let content = [
        r#"{"type":"user","timestamp":"2026-07-14T03:28:18.703Z","message":{"role":"user","content":"<system-reminder>x</system-reminder>\n<user_query>hi there</user_query>"}}"#,
        r#"{"type":"assistant","timestamp":"2026-07-14T03:28:19.000Z","message":{"role":"assistant","content":[{"type":"thinking","thinking":"plan"},{"type":"text","text":"working"},{"type":"tool_use","id":"t1","name":"Bash","input":{"command":"ls"}}]}}"#,
        r#"{"type":"user","timestamp":"2026-07-14T03:28:20.000Z","message":{"role":"user","content":[{"type":"tool_result","tool_use_id":"t1","content":[{"type":"text","text":"out"}]}]}}"#,
        r#"{"type":"assistant","timestamp":"2026-07-14T03:28:21.000Z","message":{"role":"assistant","content":[{"type":"text","text":"finished"}]}}"#,
        r#"{"type":"user","isSidechain":true,"timestamp":"2026-07-14T03:28:22.000Z","message":{"role":"user","content":"sidechain"}}"#,
    ]
    .join("\n");
    fs::write(&file, content).unwrap();

    let turns = build_turns(parse_claude_jsonl_detail(&file).unwrap());
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].user_text, "hi there");
    let kinds: Vec<&str> = turns[0].events.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, ["reasoning", "text", "tool", "text"]);
    assert_eq!(turns[0].events[0].text, "plan");
    assert_eq!(turns[0].events[2].name.as_deref(), Some("Bash"));
    assert_eq!(turns[0].events[2].result.as_deref(), Some("out"));
    assert_eq!(turns[0].events[3].text, "finished");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn parses_codex_jsonl_detail_turns() {
    let dir = temp_dir("codex-detail");
    let file = dir.join("rollout-s1.jsonl");
    let content = [
        r#"{"timestamp":"2026-07-14T03:28:18.703Z","type":"event_msg","payload":{"type":"user_message","message":"hi"}}"#,
        r#"{"timestamp":"2026-07-14T03:28:19.000Z","type":"event_msg","payload":{"type":"agent_reasoning","text":"think"}}"#,
        r#"{"timestamp":"2026-07-14T03:28:19.500Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"<environment_context>x</environment_context>"}]}}"#,
        r#"{"timestamp":"2026-07-14T03:28:20.000Z","type":"response_item","payload":{"type":"function_call","call_id":"c1","name":"shell","arguments":"{\"cmd\":\"ls\"}"}}"#,
        r#"{"timestamp":"2026-07-14T03:28:21.000Z","type":"response_item","payload":{"type":"function_call_output","call_id":"c1","output":"ok"}}"#,
        r#"{"timestamp":"2026-07-14T03:28:22.000Z","type":"event_msg","payload":{"type":"agent_message","message":"done"}}"#,
    ]
    .join("\n");
    fs::write(&file, content).unwrap();

    let turns = build_turns(parse_codex_jsonl_detail(&file).unwrap());
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].user_text, "hi");
    let kinds: Vec<&str> = turns[0].events.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, ["reasoning", "tool", "text"]);
    assert_eq!(turns[0].events[1].result.as_deref(), Some("ok"));
    assert_eq!(turns[0].events[2].text, "done");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn scans_and_parses_compressed_codex_rollouts() {
    let dir = temp_dir("codex-zst");
    let file = dir.join("rollout-2026-12-23T10-00-00-s-zst.jsonl.zst");
    let rows = [
        r#"{"timestamp":"2026-12-23T02:00:00.000Z","type":"session_meta","payload":{"id":"s-zst","cwd":"D:\\work\\demo"}}"#,
        r#"{"timestamp":"2026-12-23T02:00:01.000Z","type":"event_msg","payload":{"type":"user_message","message":"hello zst"}}"#,
        r#"{"timestamp":"2026-12-23T02:00:02.000Z","type":"event_msg","payload":{"type":"agent_message","message":"done"}}"#,
    ];
    let mut bytes = zstd::stream::encode_all(rows[..1].join("\n").as_bytes(), 0).unwrap();
    bytes.extend_from_slice(
        &zstd::stream::encode_all(rows[1..].join("\n").as_bytes(), 0).unwrap(),
    );
    fs::write(&file, bytes).unwrap();

    let summary = scan_codex_jsonl(&file).unwrap();
    assert_eq!(summary.session_id, "s-zst");
    assert_eq!(summary.summary, "hello zst");
    assert_eq!(summary.turn_count, 1);
    assert_eq!(summary.project_path, r"D:\work\demo");

    let turns = build_turns(parse_codex_jsonl_detail(&file).unwrap());
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].user_text, "hello zst");
    assert_eq!(turns[0].events.last().unwrap().text, "done");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn scans_item_based_codex_rollout_ignoring_injected_context() {
    let dir = temp_dir("codex-items");
    let file = dir.join("rollout-2026-12-23T10-56-59-s-items.jsonl");
    let lines = [
        r#"{"timestamp":"2026-12-23T02:57:00.216Z","type":"session_meta","payload":{"session_id":"s-items","id":"s-items","cwd":"D:\\work\\demo"}}"#,
        r#"{"timestamp":"2026-12-23T02:57:01.127Z","type":"response_item","payload":{"type":"message","role":"developer","content":[{"type":"input_text","text":"You are Codex."}]}}"#,
        r##"{"timestamp":"2026-12-23T02:57:01.136Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for D:\\work\\demo\n\n<INSTRUCTIONS>\n项目约定\n</INSTRUCTIONS>"}],"internal_chat_message_metadata_passthrough":{"content_item_kinds":["agents_md.instructions","environments.environment_context"],"content_item_metadata":[{"provenance":{"type":"agents_md"}},{"provenance":{"type":"harness","hook":false}}]}}}"##,
        r#"{"timestamp":"2026-12-23T02:57:01.137Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"修复陪玩监控启动时机"}],"internal_chat_message_metadata_passthrough":{"content_item_kinds":["user.text"],"content_item_metadata":[{"provenance":{"type":"user"}}]}}}"#,
        r#"{"timestamp":"2026-12-23T02:57:01.138Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"u1","content":[{"type":"text","text":"修复陪玩监控启动时机\n"}]}}}"#,
        r#"{"timestamp":"2026-12-23T02:57:10.000Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"AgentMessage","id":"a1","phase":"commentary","content":[{"type":"Text","text":"我先梳理调用链。"}]}}}"#,
        r#"{"timestamp":"2026-12-23T02:57:20.000Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"u2","content":[{"type":"text","text":"<send_user_message_question_reply>\n[{\"answer\":\"好\"}]\n</send_user_message_question_reply>"}]}}}"#,
    ]
    .join("\n");
    fs::write(&file, lines).unwrap();

    let summary = scan_codex_jsonl(&file).unwrap();
    assert_eq!(summary.session_id, "s-items");
    assert_eq!(summary.summary, "修复陪玩监控启动时机");
    assert_eq!(summary.project_path, normalize_project_path(r"D:\work\demo"));
    assert_eq!(summary.turn_count, 2);

    let turns = build_turns(parse_codex_jsonl_detail(&file).unwrap());
    assert_eq!(turns.len(), 2);
    assert_eq!(turns[0].user_text, "修复陪玩监控启动时机");
    assert!(turns[0].events.iter().any(|e| e.kind == "text" && e.text == "我先梳理调用链。"));
    assert!(turns[1].user_text.contains("send_user_message_question_reply"));

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn falls_back_to_user_provenance_from_response_items() {
    let dir = temp_dir("codex-fallback");
    let file = dir.join("rollout-2026-12-23T11-00-00-s-fallback.jsonl");
    let lines = [
        r#"{"timestamp":"2026-12-23T03:00:00.000Z","type":"session_meta","payload":{"id":"s-fallback","cwd":"D:\\work\\demo"}}"#,
        r##"{"timestamp":"2026-12-23T03:00:01.000Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"# AGENTS.md instructions for D:\\work\\demo\n\n<INSTRUCTIONS>\n项目约定\n</INSTRUCTIONS>"}],"internal_chat_message_metadata_passthrough":{"content_item_kinds":["agents_md.instructions"],"content_item_metadata":[{"provenance":{"type":"agents_md"}}]}}}"##,
        r#"{"timestamp":"2026-12-23T03:00:02.000Z","type":"response_item","payload":{"type":"message","role":"user","content":[{"type":"input_text","text":"真正的问题"}],"internal_chat_message_metadata_passthrough":{"content_item_kinds":["user.text"],"content_item_metadata":[{"provenance":{"type":"user"}}]}}}"#,
    ]
    .join("\n");
    fs::write(&file, lines).unwrap();

    let summary = scan_codex_jsonl(&file).unwrap();
    assert_eq!(summary.summary, "真正的问题");
    assert_eq!(summary.turn_count, 1);

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn skips_codex_internal_child_rollouts_and_prefers_own_thread_id() {
    let dir = temp_dir("codex-child");
    let guardian = dir.join("rollout-2026-12-23T11-03-26-s-guardian.jsonl");
    fs::write(
        &guardian,
        [
            r#"{"timestamp":"2026-12-23T03:03:26.164Z","type":"session_meta","payload":{"session_id":"s-parent","id":"s-guardian","parent_thread_id":"s-parent","cwd":"D:\\work\\demo","thread_source":"guardian_review","source":{"subagent":{"other":"guardian"}}}}"#,
            r#"{"timestamp":"2026-12-23T03:03:26.200Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"u1","content":[{"type":"text","text":"review this action"}]}}}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    assert!(scan_codex_jsonl(&guardian).is_none());

    // A user-visible thread whose `session_id` differs from its own `id`
    // (e.g. a child/fork) must be listed under its own id, not the parent's.
    let child = dir.join("rollout-2026-12-23T11-04-00-s-child.jsonl");
    fs::write(
        &child,
        [
            r#"{"timestamp":"2026-12-23T03:04:00.000Z","type":"session_meta","payload":{"session_id":"s-parent","id":"s-child","cwd":"D:\\work\\demo","thread_source":"user","source":"vscode"}}"#,
            r#"{"timestamp":"2026-12-23T03:04:01.000Z","type":"event_msg","payload":{"type":"item_completed","item":{"type":"UserMessage","id":"u1","content":[{"type":"text","text":"子线程问题"}]}}}"#,
        ]
        .join("\n"),
    )
    .unwrap();
    let summary = scan_codex_jsonl(&child).unwrap();
    assert_eq!(summary.session_id, "s-child");
    assert_eq!(summary.summary, "子线程问题");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn parses_antigravity_steps_protobuf() {
    let dir = temp_dir("ag-detail");
    let db = dir.join("ag.db");
    let conn = Connection::open(&db).unwrap();
    conn.execute_batch(
        "CREATE TABLE steps (
            idx INTEGER PRIMARY KEY,
            step_type INTEGER NOT NULL DEFAULT 0,
            status INTEGER NOT NULL DEFAULT 0,
            has_subtrajectory NUMERIC NOT NULL DEFAULT false,
            metadata BLOB,
            error_details BLOB,
            permissions BLOB,
            task_details BLOB,
            render_info BLOB,
            step_payload BLOB,
            step_format INTEGER NOT NULL DEFAULT 0
        );",
    )
    .unwrap();

    // user step (type 14)
    let user_payload = pb_join(&[
        pb_step_meta(1_700_000_000, 100_000_000, vec![]),
        pb_len(19, &pb_join(&[pb_len(2, "帮我看看这个 bug".as_bytes())])),
    ]);
    // assistant step with thinking + tool call (type 15)
    let call_msg = pb_join(&[
        pb_len(1, b"call_1"),
        pb_len(2, b"read_file"),
        pb_len(3, br#"{"Path":"a.ts"}"#),
    ]);
    let tool_step = pb_join(&[
        pb_step_meta(1_700_000_001, 0, vec![]),
        pb_len(
            20,
            &pb_join(&[
                pb_len(3, "先读文件".as_bytes()),
                pb_len(7, &call_msg),
            ]),
        ),
    ]);
    // executor result step (type 132)
    let exec_meta = pb_join(&[
        pb_len(1, &pb_join(&[pb_uint(1, 1_700_000_001), pb_uint(2, 0)])),
        pb_len(4, &call_msg),
    ]);
    let result_entry = pb_join(&[pb_len(1, b"file content")]);
    let exec_payload = pb_join(&[
        pb_len(5, &exec_meta),
        pb_len(140, &pb_join(&[pb_len(2, &result_entry)])),
    ]);
    // assistant final answer (type 15)
    let final_step = pb_join(&[
        pb_step_meta(1_700_000_002, 0, vec![]),
        pb_len(20, &pb_join(&[pb_len(1, "已经处理好了".as_bytes())])),
    ]);

    for (idx, step_type, payload) in [
        (0, 14, user_payload),
        (1, 15, tool_step),
        (2, 132, exec_payload),
        (3, 15, final_step),
    ] {
        conn.execute(
            "INSERT INTO steps (idx, step_type, step_payload) VALUES (?1, ?2, ?3)",
            rusqlite::params![idx, step_type, payload],
        )
        .unwrap();
    }
    drop(conn);

    let turns = build_turns(parse_antigravity_db_detail(&db).unwrap());
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].user_text, "帮我看看这个 bug");
    assert_eq!(turns[0].user_time, 1_700_000_000_100);
    let kinds: Vec<&str> = turns[0].events.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, ["reasoning", "tool", "text"]);
    assert_eq!(turns[0].events[0].text, "先读文件");
    let tool = &turns[0].events[1];
    assert_eq!(tool.name.as_deref(), Some("read_file"));
    assert_eq!(tool.arguments.as_deref(), Some(r#"{"Path":"a.ts"}"#));
    assert_eq!(tool.result.as_deref(), Some("file content"));
    assert_eq!(turns[0].events[2].text, "已经处理好了");

    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn scans_and_parses_copilot_cli_sessions() {
    let dir = temp_dir("copilot-sessions");
    let session_dir = dir.join("session-state").join("9cf21e9d-demo");
    fs::create_dir_all(&session_dir).unwrap();
    fs::write(
        session_dir.join("workspace.yaml"),
        "id: 9cf21e9d-demo\ncwd: D:\\work\\demo\nbranch: feature/demo\nname: sandbox 是什么\nuser_named: false\nsummary_count: 0\ncreated_at: 2026-12-22T11:49:17.464Z\nupdated_at: 2026-12-22T11:49:56.129Z\n",
    )
    .unwrap();
    let events_path = session_dir.join("events.jsonl");
    let lines = [
        r#"{"type":"session.start","data":{"sessionId":"9cf21e9d-demo","context":{"cwd":"D:\\work\\demo","branch":"feature/demo"}},"id":"","timestamp":"2026-12-22T11:49:17.493Z","parentId":null}"#,
        r#"{"type":"user.message","data":{"content":"Copilot 的 sandbox 是什么？","transformedContent":"<current_datetime>2026-12-22T19:49:29.186+08:00</current_datetime>\n\nCopilot 的 sandbox 是什么？"},"timestamp":"2026-12-22T11:49:29.191Z"}"#,
        r#"{"type":"assistant.message","data":{"content":"我查一下配置。","reasoningText":"先读 workspace 配置","toolRequests":[{"toolCallId":"call_1","name":"view","arguments":{"path":"workspace.yaml"}},{"toolCallId":"call_2","name":"bash","arguments":{"command":"ls"}}]},"timestamp":"2026-12-22T11:49:40.000Z"}"#,
        r#"{"type":"tool.execution_start","data":{"toolCallId":"call_1","toolName":"view","arguments":{"path":"workspace.yaml"}},"timestamp":"2026-12-22T11:49:41.000Z"}"#,
        r#"{"type":"tool.execution_complete","data":{"toolCallId":"call_1","success":true,"result":{"content":"id: 9cf21e9d-demo"}},"timestamp":"2026-12-22T11:49:41.100Z"}"#,
        r#"{"type":"tool.execution_complete","data":{"toolCallId":"call_2","success":false,"result":{"content":"boom"}},"timestamp":"2026-12-22T11:49:42.000Z"}"#,
        r#"{"type":"assistant.message","data":{"content":"它是一个沙箱。","toolRequests":[]},"timestamp":"2026-12-22T11:49:50.000Z"}"#,
        r#"{"type":"user.message","data":{"content":"","transformedContent":"auto continuation"},"timestamp":"2026-12-22T11:49:53.100Z"}"#,
    ];
    fs::write(&events_path, lines.join("\n")).unwrap();

    let session = scan_copilot_session(&session_dir).unwrap();
    assert_eq!(session.session_id, "9cf21e9d-demo");
    assert_eq!(session.summary, "sandbox 是什么");
    assert_eq!(session.project_path, normalize_project_path(r"D:\work\demo"));
    assert_eq!(session.turn_count, 1);
    assert_eq!(
        session.updated_at,
        parse_datetime_ms("2026-12-22T11:49:56.129Z").unwrap()
    );
    assert_eq!(session.source_path.as_deref(), Some(events_path.as_path()));

    let turns = build_turns(parse_copilot_jsonl_detail(&events_path).unwrap());
    assert_eq!(turns.len(), 1);
    assert_eq!(turns[0].user_text, "Copilot 的 sandbox 是什么？");
    assert_eq!(
        turns[0].user_time,
        parse_datetime_ms("2026-12-22T11:49:29.191Z").unwrap()
    );
    let kinds: Vec<&str> = turns[0].events.iter().map(|e| e.kind.as_str()).collect();
    assert_eq!(kinds, ["text", "reasoning", "tool", "tool", "text"]);
    assert_eq!(turns[0].events[0].text, "我查一下配置。");
    assert_eq!(turns[0].events[1].text, "先读 workspace 配置");
    assert_eq!(turns[0].events[2].name.as_deref(), Some("view"));
    assert_eq!(
        turns[0].events[2].arguments.as_deref(),
        Some(r#"{"path":"workspace.yaml"}"#)
    );
    assert_eq!(turns[0].events[2].result.as_deref(), Some("id: 9cf21e9d-demo"));
    assert_eq!(turns[0].events[2].status, None);
    assert_eq!(turns[0].events[3].name.as_deref(), Some("bash"));
    assert_eq!(turns[0].events[3].result.as_deref(), Some("boom"));
    assert_eq!(turns[0].events[3].status.as_deref(), Some("error"));
    assert_eq!(turns[0].events[4].text, "它是一个沙箱。");

    // Session directories holding only lock files are skipped.
    let empty_dir = dir.join("session-state").join("9cf21e9d-empty");
    fs::create_dir_all(&empty_dir).unwrap();
    fs::write(empty_dir.join("inuse.1.lock"), "1").unwrap();
    assert!(scan_copilot_session(&empty_dir).is_none());

    let _ = fs::remove_dir_all(&dir);
}

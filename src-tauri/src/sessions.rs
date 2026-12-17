use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::Value;

use crate::agents::{claude_root, codex_home, home_dir};

const UNKNOWN_PROJECT: &str = "未知项目";
const MAX_SUMMARY_CHARS: usize = 120;

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionSummary {
    pub session_id: String,
    /// Agent-provided title when available, otherwise a truncated excerpt of the first user message.
    pub summary: String,
    pub project_path: String,
    /// Last activity time as epoch milliseconds.
    pub updated_at: i64,
    /// Number of user turns (or native step count where that is all the source provides).
    pub turn_count: u32,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionGroup {
    pub project_path: String,
    pub sessions: Vec<SessionSummary>,
}

#[tauri::command]
pub fn list_agent_sessions(agent_id: String) -> Result<Vec<SessionGroup>, String> {
    let sessions = match agent_id.as_str() {
        "antigravity" => antigravity_sessions(false)?,
        "antigravity-cli" => antigravity_sessions(true)?,
        "claude-code" => claude_sessions(),
        "codebuddy" => codebuddy_sessions()?,
        "codex" => codex_sessions(),
        "workbuddy" => workbuddy_sessions(),
        other => return Err(format!("未知的 Agent：{other}")),
    };
    Ok(group_sessions(sessions))
}

fn group_sessions(mut sessions: Vec<SessionSummary>) -> Vec<SessionGroup> {
    sessions.sort_by(|a, b| {
        b.updated_at
            .cmp(&a.updated_at)
            .then_with(|| a.session_id.cmp(&b.session_id))
    });

    let mut groups: Vec<SessionGroup> = Vec::new();
    let mut index: HashMap<String, usize> = HashMap::new();
    for session in sessions {
        let key = project_key(&session.project_path);
        match index.get(&key) {
            Some(&position) => groups[position].sessions.push(session),
            None => {
                index.insert(key, groups.len());
                groups.push(SessionGroup {
                    project_path: session.project_path.clone(),
                    sessions: vec![session],
                });
            }
        }
    }
    groups
}

fn project_key(path: &str) -> String {
    path.trim()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

// ---------------------------------------------------------------------------
// WorkBuddy / CodeBuddy JSONL sessions
// ---------------------------------------------------------------------------

fn workbuddy_sessions() -> Vec<SessionSummary> {
    let Some(home) = home_dir() else {
        return Vec::new();
    };
    let root = home.join(".workbuddy").join("projects");
    let Ok(projects) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut sessions = Vec::new();
    for project in projects.flatten() {
        let project_dir = project.path();
        if !project_dir.is_dir() {
            continue;
        }
        let fallback = project.file_name().to_string_lossy().to_string();
        let Ok(files) = fs::read_dir(&project_dir) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if !is_jsonl_file(&path) {
                continue;
            }
            if let Some(session) = scan_runtime_jsonl(&path, &fallback) {
                sessions.push(session);
            }
        }
    }
    sessions
}

fn scan_runtime_jsonl(path: &Path, fallback_project: &str) -> Option<SessionSummary> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let updated_at = modified_ms(&meta);
    let file = File::open(path).ok()?;
    let reader = BufReader::new(file);

    let mut session_id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_string();
    let mut project_path: Option<String> = None;
    let mut ai_title: Option<String> = None;
    let mut first_summary: Option<String> = None;
    let mut turns = 0u32;

    for line in reader.lines() {
        let Ok(line) = line else {
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !(trimmed.contains("\"role\":\"user\"")
            || trimmed.contains("\"role\": \"user\"")
            || trimmed.contains("ai-title"))
        {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "ai-title" => {
                if let Some(title) = value
                    .get("aiTitle")
                    .and_then(Value::as_str)
                    .map(clean_text)
                    .filter(|text| !text.is_empty())
                {
                    ai_title = Some(truncate_summary(&title));
                }
            }
            "message" if value.get("role").and_then(Value::as_str) == Some("user") => {
                if project_path.is_none() {
                    if let Some(cwd) = value
                        .get("cwd")
                        .and_then(Value::as_str)
                        .filter(|text| !text.trim().is_empty())
                    {
                        project_path = Some(normalize_project_path(cwd));
                    }
                }
                if let Some(id) = value
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .filter(|text| !text.trim().is_empty())
                {
                    session_id = id.trim().to_string();
                }
                let texts = content_texts(value.get("content"));
                if let Some(summary) = summarize_texts(&texts) {
                    turns += 1;
                    if first_summary.is_none() {
                        first_summary = Some(summary);
                    }
                }
            }
            _ => {}
        }
    }

    Some(SessionSummary {
        session_id,
        summary: ai_title.or(first_summary).unwrap_or_default(),
        project_path: project_path
            .unwrap_or_else(|| normalize_project_path(fallback_project)),
        updated_at,
        turn_count: turns,
    })
}

// ---------------------------------------------------------------------------
// Claude Code JSONL sessions
// ---------------------------------------------------------------------------

fn claude_sessions() -> Vec<SessionSummary> {
    let Some(root) = claude_root() else {
        return Vec::new();
    };
    let projects_dir = root.join("projects");
    let Ok(projects) = fs::read_dir(&projects_dir) else {
        return Vec::new();
    };
    let mut sessions = Vec::new();
    for project in projects.flatten() {
        let project_dir = project.path();
        if !project_dir.is_dir() {
            continue;
        }
        let fallback = project.file_name().to_string_lossy().to_string();
        let Ok(files) = fs::read_dir(&project_dir) else {
            continue;
        };
        for file in files.flatten() {
            let path = file.path();
            if !is_jsonl_file(&path) {
                continue;
            }
            if let Some(session) = scan_claude_jsonl(&path, &fallback) {
                sessions.push(session);
            }
        }
    }
    sessions
}

fn scan_claude_jsonl(path: &Path, fallback_project: &str) -> Option<SessionSummary> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let updated_at = modified_ms(&meta);
    let file = File::open(path).ok()?;
    let reader = BufReader::new(file);

    let mut session_id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_string();
    let mut project_path: Option<String> = None;
    let mut summary_line: Option<String> = None;
    let mut first_user: Option<String> = None;
    let mut turns = 0u32;

    for line in reader.lines() {
        let Ok(line) = line else {
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !(trimmed.contains("\"type\":\"user\"")
            || trimmed.contains("\"type\": \"user\"")
            || trimmed.contains("\"type\":\"summary\"")
            || trimmed.contains("\"type\": \"summary\""))
        {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "summary" => {
                if let Some(text) = value
                    .get("summary")
                    .and_then(Value::as_str)
                    .map(clean_text)
                    .filter(|text| !text.is_empty())
                {
                    summary_line = Some(truncate_summary(&text));
                }
            }
            "user" => {
                if value.get("isSidechain").and_then(Value::as_bool) == Some(true) {
                    continue;
                }
                if project_path.is_none() {
                    if let Some(cwd) = value
                        .get("cwd")
                        .and_then(Value::as_str)
                        .filter(|text| !text.trim().is_empty())
                    {
                        project_path = Some(normalize_project_path(cwd));
                    }
                }
                if let Some(id) = value
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .filter(|text| !text.trim().is_empty())
                {
                    session_id = id.trim().to_string();
                }
                let texts = content_texts(
                    value
                        .get("message")
                        .and_then(|message| message.get("content")),
                );
                if let Some(summary) = summarize_texts(&texts) {
                    turns += 1;
                    if first_user.is_none() {
                        first_user = Some(summary);
                    }
                }
            }
            _ => {}
        }
    }

    Some(SessionSummary {
        session_id,
        summary: summary_line.or(first_user).unwrap_or_default(),
        project_path: project_path
            .unwrap_or_else(|| normalize_project_path(fallback_project)),
        updated_at,
        turn_count: turns,
    })
}

// ---------------------------------------------------------------------------
// Codex JSONL sessions
// ---------------------------------------------------------------------------

fn codex_sessions() -> Vec<SessionSummary> {
    let Some(home) = codex_home() else {
        return Vec::new();
    };
    let root = home.join("sessions");
    let mut files = Vec::new();
    collect_jsonl_files(&root, &mut files, 0);
    files
        .iter()
        .filter_map(|path| scan_codex_jsonl(path))
        .collect()
}

fn collect_jsonl_files(dir: &Path, out: &mut Vec<PathBuf>, depth: usize) {
    if depth > 8 {
        return;
    }
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        if path.is_dir() {
            collect_jsonl_files(&path, out, depth + 1);
        } else if is_jsonl_file(&path) {
            out.push(path);
        }
    }
}

fn scan_codex_jsonl(path: &Path) -> Option<SessionSummary> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let updated_at = modified_ms(&meta);
    let file = File::open(path).ok()?;
    let reader = BufReader::new(file);

    let mut session_id = path
        .file_stem()
        .and_then(|stem| stem.to_str())
        .unwrap_or_default()
        .to_string();
    let mut project_path: Option<String> = None;
    let mut event_first: Option<String> = None;
    let mut event_turns = 0u32;
    let mut response_first: Option<String> = None;
    let mut response_turns = 0u32;

    for line in reader.lines() {
        let Ok(line) = line else {
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !(trimmed.contains("session_meta")
            || trimmed.contains("user_message")
            || trimmed.contains("\"role\":\"user\"")
            || trimmed.contains("\"role\": \"user\""))
        {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "session_meta" => {
                if let Some(payload) = value.get("payload") {
                    if let Some(cwd) = payload
                        .get("cwd")
                        .and_then(Value::as_str)
                        .filter(|text| !text.trim().is_empty())
                    {
                        project_path = Some(normalize_project_path(cwd));
                    }
                    if let Some(id) = payload
                        .get("session_id")
                        .or_else(|| payload.get("id"))
                        .and_then(Value::as_str)
                        .filter(|text| !text.trim().is_empty())
                    {
                        session_id = id.trim().to_string();
                    }
                }
            }
            "event_msg" => {
                if let Some(payload) = value.get("payload") {
                    if payload.get("type").and_then(Value::as_str) == Some("user_message") {
                        if let Some(message) = payload.get("message").and_then(Value::as_str) {
                            let cleaned = clean_text(message);
                            if !cleaned.is_empty() {
                                event_turns += 1;
                                if event_first.is_none() {
                                    event_first = Some(truncate_summary(&cleaned));
                                }
                            }
                        }
                    }
                }
            }
            "response_item" => {
                if let Some(payload) = value.get("payload") {
                    if payload.get("type").and_then(Value::as_str) == Some("message")
                        && payload.get("role").and_then(Value::as_str) == Some("user")
                    {
                        let texts = content_texts(payload.get("content"));
                        if let Some(summary) = summarize_texts(&texts) {
                            response_turns += 1;
                            if response_first.is_none() {
                                response_first = Some(summary);
                            }
                        }
                    }
                }
            }
            _ => {}
        }
    }

    let (turn_count, first_summary) = if event_turns > 0 {
        (event_turns, event_first.or(response_first))
    } else {
        (response_turns, response_first)
    };

    Some(SessionSummary {
        session_id,
        summary: first_summary.unwrap_or_default(),
        project_path: project_path.unwrap_or_else(|| UNKNOWN_PROJECT.to_string()),
        updated_at,
        turn_count,
    })
}

// ---------------------------------------------------------------------------
// CodeBuddy SQLite sessions
// ---------------------------------------------------------------------------

struct CodeBuddyRow {
    id: String,
    workspace: String,
    title: String,
    custom_title: String,
    created_at: i64,
    last_message_at: i64,
}

fn codebuddy_sessions() -> Result<Vec<SessionSummary>, String> {
    let Some(home) = home_dir() else {
        return Ok(Vec::new());
    };
    let root = home.join(".codebuddy");
    let db_path = root.join("codebuddy.db");
    if !db_path.is_file() {
        return Ok(Vec::new());
    }
    let conn = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|err| format!("无法读取 CodeBuddy 会话数据库：{err}"))?;
    let mut stmt = match conn.prepare(
        "SELECT id, workspace, title, custom_title, created_at, last_message_at \
         FROM conversations WHERE deleted_at IS NULL",
    ) {
        Ok(stmt) => stmt,
        Err(err) if is_missing_table(&err) => return Ok(Vec::new()),
        Err(err) => return Err(format!("无法读取 CodeBuddy 会话记录：{err}")),
    };
    let rows = stmt
        .query_map([], |row| {
            Ok(CodeBuddyRow {
                id: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                workspace: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                title: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                custom_title: row.get::<_, Option<String>>(3)?.unwrap_or_default(),
                created_at: row.get::<_, Option<i64>>(4)?.unwrap_or(0),
                last_message_at: row.get::<_, Option<i64>>(5)?.unwrap_or(0),
            })
        })
        .map_err(|err| format!("无法读取 CodeBuddy 会话记录：{err}"))?;

    let runtime_files = runtime_session_files(&root.join("projects"));
    let mut sessions = Vec::new();
    for row in rows.flatten() {
        if row.id.trim().is_empty() {
            continue;
        }
        let project_path = normalize_project_path(&row.workspace);
        let title = if row.custom_title.trim().is_empty() {
            row.title.trim()
        } else {
            row.custom_title.trim()
        };
        let mut summary = truncate_summary(&clean_text(title));
        let mut turn_count = 0u32;
        if let Some(file) = runtime_files.get(&row.id) {
            if let Some(scanned) = scan_runtime_jsonl(file, &project_path) {
                turn_count = scanned.turn_count;
                if summary.is_empty() {
                    summary = scanned.summary;
                }
            }
        }
        let updated_at = if row.last_message_at > 0 {
            row.last_message_at
        } else {
            row.created_at
        };
        sessions.push(SessionSummary {
            session_id: row.id,
            summary,
            project_path,
            updated_at,
            turn_count,
        });
    }
    Ok(sessions)
}

fn runtime_session_files(projects_dir: &Path) -> HashMap<String, PathBuf> {
    let mut files = HashMap::new();
    let Ok(projects) = fs::read_dir(projects_dir) else {
        return files;
    };
    for project in projects.flatten() {
        let project_dir = project.path();
        if !project_dir.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&project_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if !is_jsonl_file(&path) {
                continue;
            }
            let non_empty = fs::metadata(&path)
                .map(|meta| meta.is_file() && meta.len() > 0)
                .unwrap_or(false);
            if !non_empty {
                continue;
            }
            if let Some(stem) = path.file_stem().and_then(|stem| stem.to_str()) {
                files.insert(stem.to_string(), path);
            }
        }
    }
    files
}

// ---------------------------------------------------------------------------
// Antigravity / Antigravity CLI SQLite sessions
// ---------------------------------------------------------------------------

struct AntigravityRow {
    conversation_id: String,
    title: String,
    preview: String,
    step_count: i64,
    last_modified_time: String,
    workspace_uris: String,
    source: String,
}

fn antigravity_sessions(is_cli: bool) -> Result<Vec<SessionSummary>, String> {
    let Some(home) = home_dir() else {
        return Ok(Vec::new());
    };
    let root = home.join(".gemini");
    let data_dir = if is_cli {
        root.join("antigravity-cli")
    } else {
        root.join("antigravity")
    };
    let db_path = data_dir.join("conversation_summaries.db");
    if !db_path.is_file() {
        return Ok(Vec::new());
    }
    let conn = Connection::open_with_flags(&db_path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|err| format!("无法读取 Antigravity 会话数据库：{err}"))?;
    let mut stmt = match conn.prepare(
        "SELECT conversation_id, title, preview, step_count, last_modified_time, \
         workspace_uris, source FROM conversation_summaries",
    ) {
        Ok(stmt) => stmt,
        Err(err) if is_missing_table(&err) => return Ok(Vec::new()),
        Err(err) => return Err(format!("无法读取 Antigravity 会话记录：{err}")),
    };
    let rows = stmt
        .query_map([], |row| {
            Ok(AntigravityRow {
                conversation_id: row.get::<_, Option<String>>(0)?.unwrap_or_default(),
                title: row.get::<_, Option<String>>(1)?.unwrap_or_default(),
                preview: row.get::<_, Option<String>>(2)?.unwrap_or_default(),
                step_count: row.get::<_, Option<i64>>(3)?.unwrap_or(0),
                last_modified_time: row.get::<_, Option<String>>(4)?.unwrap_or_default(),
                workspace_uris: row.get::<_, Option<String>>(5)?.unwrap_or_default(),
                source: row.get::<_, Option<String>>(6)?.unwrap_or_default(),
            })
        })
        .map_err(|err| format!("无法读取 Antigravity 会话记录：{err}"))?;

    let mut sessions = Vec::new();
    for row in rows.flatten() {
        if row.conversation_id.trim().is_empty() {
            continue;
        }
        // The desktop database also aggregates rows written by the CLI; skip those
        // so each Agent only lists its own sessions.
        if !is_cli && row.source.to_ascii_uppercase().contains("CLI") {
            continue;
        }
        let Some(updated_at) = parse_datetime_ms(&row.last_modified_time) else {
            continue;
        };
        let title = clean_text(&row.title);
        let summary = if title.is_empty() {
            truncate_summary(&clean_text(&row.preview))
        } else {
            truncate_summary(&title)
        };
        sessions.push(SessionSummary {
            session_id: row.conversation_id.trim().to_string(),
            summary,
            project_path: antigravity_project_path(&row.workspace_uris),
            updated_at,
            turn_count: row.step_count.clamp(0, u32::MAX as i64) as u32,
        });
    }
    Ok(sessions)
}

fn antigravity_project_path(raw: &str) -> String {
    let trimmed = raw.trim();
    if trimmed.is_empty() {
        return UNKNOWN_PROJECT.to_string();
    }
    let first_uri = serde_json::from_str::<Vec<String>>(trimmed)
        .ok()
        .and_then(|uris| uris.into_iter().next());
    let candidate = first_uri.as_deref().unwrap_or(trimmed);
    let path = decode_file_uri(candidate).unwrap_or_else(|| candidate.to_string());
    normalize_project_path(&path)
}

fn is_missing_table(err: &rusqlite::Error) -> bool {
    err.to_string().contains("no such table")
}

// ---------------------------------------------------------------------------
// Shared helpers
// ---------------------------------------------------------------------------

fn is_jsonl_file(path: &Path) -> bool {
    path.extension().and_then(|ext| ext.to_str()) == Some("jsonl")
}

fn modified_ms(meta: &fs::Metadata) -> i64 {
    meta.modified()
        .ok()
        .and_then(|time| time.duration_since(UNIX_EPOCH).ok())
        .map(|duration| duration.as_millis() as i64)
        .unwrap_or(0)
}

fn content_texts(content: Option<&Value>) -> Vec<String> {
    match content {
        Some(Value::String(text)) => vec![text.clone()],
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| {
                let kind = item.get("type").and_then(Value::as_str).unwrap_or("");
                if matches!(kind, "input_text" | "text") {
                    item.get("text").and_then(Value::as_str).map(str::to_string)
                } else {
                    None
                }
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn summarize_texts(texts: &[String]) -> Option<String> {
    let mut parts = Vec::new();
    for text in texts {
        let cleaned = clean_text(text);
        if !cleaned.is_empty() {
            parts.push(cleaned);
        }
    }
    if parts.is_empty() {
        None
    } else {
        Some(truncate_summary(&parts.join(" ")))
    }
}

/// Removes runtime-injected context blocks and collapses whitespace so only the
/// actual prompt text remains.
fn clean_text(raw: &str) -> String {
    let mut text = raw.to_string();
    for tag in [
        "system-reminder",
        "environment_context",
        "identity_context",
        "user_info",
        "additional-data",
        "permissions",
        "command-name",
        "command-message",
        "command-args",
        "local-command-stdout",
        "local-command-stderr",
    ] {
        text = remove_tag_block(&text, tag);
    }
    if let Some(inner) = inner_tag(&text, "user_query") {
        text = inner;
    }
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

fn inner_tag(text: &str, tag: &str) -> Option<String> {
    let open = format!("<{tag}>");
    let close = format!("</{tag}>");
    let start = text.find(&open)? + open.len();
    let end = text[start..].find(&close)? + start;
    Some(text[start..end].to_string())
}

fn remove_tag_block(input: &str, tag: &str) -> String {
    let open_prefix = format!("<{tag}");
    let close = format!("</{tag}>");
    let mut text = input.to_string();
    loop {
        let Some(start) = text.find(&open_prefix) else {
            break;
        };
        let after = text[start + open_prefix.len()..].chars().next();
        if !matches!(after, Some('>') | Some(' ') | Some('\n') | Some('\t') | Some('\r')) {
            break;
        }
        let Some(end_rel) = text[start..].find(&close) else {
            text.truncate(start);
            break;
        };
        let end = start + end_rel + close.len();
        text.replace_range(start..end, "");
    }
    text
}

fn truncate_summary(text: &str) -> String {
    let trimmed = text.trim();
    if trimmed.chars().count() <= MAX_SUMMARY_CHARS {
        return trimmed.to_string();
    }
    let mut shortened: String = trimmed.chars().take(MAX_SUMMARY_CHARS).collect();
    shortened.push('…');
    shortened
}

fn normalize_project_path(raw: &str) -> String {
    let trimmed = raw.trim().trim_matches('"').trim();
    if trimmed.is_empty() {
        return UNKNOWN_PROJECT.to_string();
    }
    #[cfg(target_os = "windows")]
    {
        let mut path = trimmed.replace('/', "\\");
        if path.len() >= 2
            && path.as_bytes()[0].is_ascii_alphabetic()
            && path.as_bytes()[1] == b':'
        {
            let letter = (path.as_bytes()[0] as char).to_ascii_uppercase();
            path.replace_range(0..1, &letter.to_string());
        }
        while path.len() > 3 && path.ends_with('\\') {
            path.pop();
        }
        path
    }
    #[cfg(not(target_os = "windows"))]
    {
        trimmed.trim_end_matches('/').to_string()
    }
}

fn decode_file_uri(uri: &str) -> Option<String> {
    let rest = uri.strip_prefix("file://")?;
    let decoded = percent_decode(rest);
    let path = if decoded.len() >= 3
        && decoded.as_bytes()[0] == b'/'
        && decoded.as_bytes()[1].is_ascii_alphabetic()
        && decoded.as_bytes()[2] == b':'
    {
        &decoded[1..]
    } else {
        decoded.as_str()
    };
    Some(path.to_string())
}

fn percent_decode(raw: &str) -> String {
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while index < bytes.len() {
        if bytes[index] == b'%' && index + 2 < bytes.len() {
            if let (Some(high), Some(low)) = (hex_value(bytes[index + 1]), hex_value(bytes[index + 2])) {
                out.push(high * 16 + low);
                index += 3;
                continue;
            }
        }
        out.push(bytes[index]);
        index += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn hex_value(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}

/// Parses ISO-8601 / SQLite datetime strings (`2026-07-14T03:28:18.703Z`,
/// `2026-12-17 08:47:42.4859565+00:00`) into epoch milliseconds.
fn parse_datetime_ms(raw: &str) -> Option<i64> {
    let text = raw.trim();
    let bytes = text.as_bytes();
    if bytes.len() < 19 {
        return None;
    }
    if bytes[4] != b'-'
        || bytes[7] != b'-'
        || !matches!(bytes[10], b'T' | b' ' | b't')
        || bytes[13] != b':'
        || bytes[16] != b':'
    {
        return None;
    }
    let year: i64 = text[0..4].parse().ok()?;
    let month: i64 = text[5..7].parse().ok()?;
    let day: i64 = text[8..10].parse().ok()?;
    let hour: i64 = text[11..13].parse().ok()?;
    let minute: i64 = text[14..16].parse().ok()?;
    let second: i64 = text[17..19].parse().ok()?;
    if !(1..=12).contains(&month)
        || !(1..=31).contains(&day)
        || hour > 23
        || minute > 59
        || second > 60
    {
        return None;
    }

    let mut index = 19;
    let mut millis: i64 = 0;
    if index < bytes.len() && bytes[index] == b'.' {
        index += 1;
        let start = index;
        while index < bytes.len() && bytes[index].is_ascii_digit() {
            index += 1;
        }
        let mut scale = 100i64;
        for byte in &bytes[start..index] {
            if scale == 0 {
                break;
            }
            millis += i64::from(byte - b'0') * scale;
            scale /= 10;
        }
    }

    let rest = &text[index..];
    let offset_minutes: i64 = if rest.is_empty() || rest.eq_ignore_ascii_case("z") {
        0
    } else if let Some(sign) = rest.chars().next().filter(|c| *c == '+' || *c == '-') {
        let body = &rest[1..];
        let (hours, minutes) = if body.len() >= 5 && body.as_bytes()[2] == b':' {
            (body[0..2].parse::<i64>().ok()?, body[3..5].parse::<i64>().ok()?)
        } else if body.len() >= 4 {
            (body[0..2].parse::<i64>().ok()?, body[2..4].parse::<i64>().ok()?)
        } else {
            return None;
        };
        let sign = if sign == '-' { -1 } else { 1 };
        sign * (hours * 60 + minutes)
    } else {
        return None;
    };

    let days = days_from_civil(year, month, day);
    let ms = (days * 86_400 + hour * 3_600 + minute * 60 + second - offset_minutes * 60) * 1_000
        + millis;
    if ms <= 0 {
        return None;
    }
    Some(ms)
}

fn days_from_civil(year: i64, month: i64, day: i64) -> i64 {
    let year = if month <= 2 { year - 1 } else { year };
    let era = if year >= 0 { year } else { year - 399 } / 400;
    let year_of_era = year - era * 400;
    let shifted_month = (month + 9) % 12;
    let day_of_year = (153 * shifted_month + 2) / 5 + day - 1;
    let day_of_era =
        year_of_era * 365 + year_of_era / 4 - year_of_era / 100 + day_of_year;
    era * 146_097 + day_of_era - 719_468
}

#[cfg(test)]
mod tests {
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
            },
            SessionSummary {
                session_id: "b".into(),
                summary: "b".into(),
                project_path: normalize_project_path("D:/work/two"),
                updated_at: 30,
                turn_count: 1,
            },
            SessionSummary {
                session_id: "c".into(),
                summary: "c".into(),
                project_path: normalize_project_path("d:\\work\\ONE"),
                updated_at: 20,
                turn_count: 1,
            },
        ];
        let groups = group_sessions(sessions);
        assert_eq!(groups.len(), 2);
        assert_eq!(groups[0].sessions[0].session_id, "b");
        assert_eq!(groups[1].sessions.len(), 2);
        assert_eq!(groups[1].sessions[0].session_id, "c");
        assert_eq!(groups[1].sessions[1].session_id, "a");
    }
}

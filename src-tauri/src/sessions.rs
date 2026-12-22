use std::collections::HashMap;
use std::fs::{self, File};
use std::io::{BufRead, BufReader, Read};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::UNIX_EPOCH;

use rusqlite::{Connection, OpenFlags};
use serde::Serialize;
use serde_json::Value;
use tauri::State;

use crate::agents::{claude_root, codex_home, copilot_home, dsh_home, home_dir};

const UNKNOWN_PROJECT: &str = "未知项目";
const MAX_SUMMARY_CHARS: usize = 120;
const MAX_TOOL_ARGUMENTS_CHARS: usize = 4_000;
const MAX_TOOL_RESULT_CHARS: usize = 12_000;
const MAX_REASONING_CHARS: usize = 20_000;
const MAX_DETAIL_PAGE_SIZE: u32 = 100;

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
    /// Backend-only storage location used by `get_session_detail`; never sent to the UI.
    #[serde(skip)]
    pub source_path: Option<PathBuf>,
}

/// Remembers where each listed session lives so opening its detail does not have
/// to rely on the session id alone (ids are not guaranteed to match file names).
#[derive(Default)]
pub struct SessionSourceCache {
    entries: Mutex<HashMap<String, PathBuf>>,
}

impl SessionSourceCache {
    fn insert(&self, agent_id: &str, summary: &SessionSummary) {
        let Some(path) = summary.source_path.as_ref() else {
            return;
        };
        let Ok(mut entries) = self.entries.lock() else {
            return;
        };
        entries.insert(
            source_key(agent_id, &summary.session_id, &summary.project_path),
            path.clone(),
        );
    }

    fn get(&self, agent_id: &str, session_id: &str, project_path: &str) -> Option<PathBuf> {
        let entries = self.entries.lock().ok()?;
        entries
            .get(&source_key(agent_id, session_id, project_path))
            .cloned()
    }
}

fn source_key(agent_id: &str, session_id: &str, project_path: &str) -> String {
    format!(
        "{agent_id}\u{1f}{session_id}\u{1f}{}",
        project_key(project_path)
    )
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionEvent {
    /// `text`, `reasoning` or `tool`.
    pub kind: String,
    pub text: String,
    pub timestamp: i64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
}

#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionTurn {
    /// 1-based position within the whole session.
    pub index: u32,
    pub user_text: String,
    pub user_time: i64,
    pub events: Vec<SessionEvent>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionDetailPage {
    pub turns: Vec<SessionTurn>,
    pub total_turns: u32,
    pub has_more: bool,
    pub next_offset: u32,
}

enum RawEvent {
    User {
        text: String,
        timestamp: i64,
    },
    Text {
        text: String,
        timestamp: i64,
    },
    Reasoning {
        text: String,
        timestamp: i64,
    },
    ToolCall {
        call_id: String,
        name: String,
        arguments: String,
        timestamp: i64,
    },
    ToolResult {
        call_id: String,
        name: Option<String>,
        arguments: String,
        text: String,
        status: Option<String>,
        timestamp: i64,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionGroup {
    pub project_path: String,
    pub sessions: Vec<SessionSummary>,
}

#[tauri::command]
pub fn list_agent_sessions(
    agent_id: String,
    cache: State<'_, SessionSourceCache>,
) -> Result<Vec<SessionGroup>, String> {
    let sessions = match agent_id.as_str() {
        "antigravity" => antigravity_sessions(false)?,
        "antigravity-cli" => antigravity_sessions(true)?,
        "claude-code" => claude_sessions(),
        "codebuddy" => codebuddy_sessions()?,
        "codex" => codex_sessions(),
        "deepseek-harness" => deepseek_harness_sessions(),
        "github-copilot" => copilot_sessions(),
        "workbuddy" => workbuddy_sessions(),
        other => return Err(format!("未知的 Agent：{other}")),
    };
    for session in &sessions {
        cache.insert(&agent_id, session);
    }
    Ok(group_sessions(sessions))
}

#[tauri::command]
pub fn get_session_detail(
    agent_id: String,
    session_id: String,
    project_path: String,
    offset: u32,
    limit: u32,
    cache: State<'_, SessionSourceCache>,
) -> Result<SessionDetailPage, String> {
    let limit = limit.clamp(1, MAX_DETAIL_PAGE_SIZE);
    let raw_events = load_session_events(&agent_id, &session_id, &project_path, &cache)?;
    let turns = build_turns(raw_events);
    let total = turns.len();
    let start = (offset as usize).min(total);
    let end = (start + limit as usize).min(total);
    Ok(SessionDetailPage {
        turns: turns[start..end].to_vec(),
        total_turns: total as u32,
        has_more: end < total,
        next_offset: end as u32,
    })
}

fn load_session_events(
    agent_id: &str,
    session_id: &str,
    project_path: &str,
    cache: &SessionSourceCache,
) -> Result<Vec<RawEvent>, String> {
    let path = match cache.get(agent_id, session_id, project_path) {
        Some(path) => path,
        None => resolve_session_source(agent_id, session_id, project_path)?,
    };
    match agent_id {
        "workbuddy" | "codebuddy" => parse_runtime_jsonl_detail(&path),
        "claude-code" => parse_claude_jsonl_detail(&path),
        "codex" => parse_codex_jsonl_detail(&path),
        "deepseek-harness" => parse_dsh_jsonl_detail(&path),
        "github-copilot" => parse_copilot_jsonl_detail(&path),
        "antigravity" | "antigravity-cli" => parse_antigravity_db_detail(&path),
        other => Err(format!("未知的 Agent：{other}")),
    }
}

fn resolve_session_source(
    agent_id: &str,
    session_id: &str,
    project_path: &str,
) -> Result<PathBuf, String> {
    match agent_id {
        "workbuddy" => {
            let root = home_dir()
                .map(|home| home.join(".workbuddy").join("projects"))
                .ok_or_else(|| "无法定位用户目录".to_string())?;
            find_jsonl_by_stem(&root, session_id)
                .ok_or_else(|| "未找到该会话的存储文件".to_string())
        }
        "codebuddy" => {
            let root = home_dir()
                .map(|home| home.join(".codebuddy").join("projects"))
                .ok_or_else(|| "无法定位用户目录".to_string())?;
            // CodeBuddy keeps its runtime transcript under the session's workspace folder;
            // an empty file still exists for conversations that only live in SQLite.
            find_jsonl_by_stem(&root, session_id)
                .ok_or_else(|| "未找到该会话的消息记录".to_string())
        }
        "claude-code" => {
            let root = claude_root()
                .map(|root| root.join("projects"))
                .ok_or_else(|| "无法定位用户目录".to_string())?;
            let direct = root
                .join(project_dir_name(project_path))
                .join(format!("{session_id}.jsonl"));
            if direct.is_file() {
                return Ok(direct);
            }
            find_jsonl_by_stem(&root, session_id)
                .ok_or_else(|| "未找到该会话的存储文件".to_string())
        }
        "codex" => {
            let root = codex_home()
                .map(|home| home.join("sessions"))
                .ok_or_else(|| "无法定位用户目录".to_string())?;
            let mut files = Vec::new();
            collect_jsonl_files(&root, &mut files, 0);
            files
                .into_iter()
                .find(|path| {
                    path.file_name()
                        .and_then(|name| name.to_str())
                        .is_some_and(|name| name.contains(session_id))
                })
                .ok_or_else(|| "未找到该会话的存储文件".to_string())
        }
        "antigravity" | "antigravity-cli" => {
            let home = home_dir().ok_or_else(|| "无法定位用户目录".to_string())?;
            let dir = if agent_id == "antigravity-cli" {
                "antigravity-cli"
            } else {
                "antigravity"
            };
            let path = home
                .join(".gemini")
                .join(dir)
                .join("conversations")
                .join(format!("{session_id}.db"));
            if path.is_file() {
                Ok(path)
            } else {
                Err("未找到该会话的数据库文件".to_string())
            }
        }
        "deepseek-harness" => {
            let root = dsh_home()
                .map(|home| home.join("sessions"))
                .ok_or_else(|| "无法定位用户目录".to_string())?;
            find_dsh_session_log(&root, session_id)
                .ok_or_else(|| "未找到该会话的存储文件".to_string())
        }
        "github-copilot" => {
            let root = copilot_home()
                .map(|home| home.join("session-state"))
                .ok_or_else(|| "无法定位用户目录".to_string())?;
            let direct = root.join(session_id).join("events.jsonl");
            if direct.is_file() {
                return Ok(direct);
            }
            find_copilot_events(&root, session_id)
                .ok_or_else(|| "未找到该会话的存储文件".to_string())
        }
        other => Err(format!("未知的 Agent：{other}")),
    }
}

fn project_dir_name(project_path: &str) -> String {
    // Claude Code names project folders by replacing path separators and ':' with '-'.
    project_path
        .trim()
        .chars()
        .map(|ch| match ch {
            '\\' | '/' | ':' => '-',
            other => other,
        })
        .collect()
}

fn find_jsonl_by_stem(root: &Path, session_id: &str) -> Option<PathBuf> {
    let projects = fs::read_dir(root).ok()?;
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
            if is_jsonl_file(&path)
                && path.file_stem().and_then(|stem| stem.to_str()) == Some(session_id)
            {
                return Some(path);
            }
        }
    }
    None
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
        source_path: Some(path.to_path_buf()),
    })
}

// ---------------------------------------------------------------------------
// DeepSeek Harness sessions (`~/.dsh/sessions/<project>/<session>/session.v4.jsonl.zstd`)
// ---------------------------------------------------------------------------

const DSH_IMAGE_PLACEHOLDER: &str = "[图片]";

fn deepseek_harness_sessions() -> Vec<SessionSummary> {
    let Some(root) = dsh_home().map(|home| home.join("sessions")) else {
        return Vec::new();
    };
    let Ok(projects) = fs::read_dir(&root) else {
        return Vec::new();
    };
    let mut sessions = Vec::new();
    for project in projects.flatten() {
        let project_dir = project.path();
        if !project_dir.is_dir() {
            continue;
        }
        let Ok(dirs) = fs::read_dir(&project_dir) else {
            continue;
        };
        for dir in dirs.flatten() {
            let session_dir = dir.path();
            if !session_dir.is_dir() {
                continue;
            }
            let Some(log) = find_dsh_log(&session_dir) else {
                continue;
            };
            if let Some(session) = scan_dsh_session(&log) {
                sessions.push(session);
            }
        }
    }
    sessions
}

/// Picks the newest session log generation inside one session directory.
fn find_dsh_log(session_dir: &Path) -> Option<PathBuf> {
    for name in ["session.v4.jsonl.zstd", "session.v4.jsonl"] {
        let candidate = session_dir.join(name);
        if candidate.is_file() {
            return Some(candidate);
        }
    }
    let entries = fs::read_dir(session_dir).ok()?;
    entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.is_file()
                && path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| name.starts_with("session") && name.contains(".jsonl"))
        })
        .max_by(|a, b| a.file_name().cmp(&b.file_name()))
}

fn find_dsh_session_log(root: &Path, session_id: &str) -> Option<PathBuf> {
    let projects = fs::read_dir(root).ok()?;
    for project in projects.flatten() {
        let project_dir = project.path();
        if !project_dir.is_dir() {
            continue;
        }
        if let Some(log) = find_dsh_log(&project_dir.join(session_id)) {
            return Some(log);
        }
    }
    // Directory names are encoded session ids, so fall back to the header id.
    let projects = fs::read_dir(root).ok()?;
    for project in projects.flatten() {
        let project_dir = project.path();
        if !project_dir.is_dir() {
            continue;
        }
        let Ok(entries) = fs::read_dir(&project_dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let Some(log) = find_dsh_log(&entry.path()) else {
                continue;
            };
            let header_id = read_dsh_session_lines(&log)
                .into_iter()
                .next()
                .and_then(|line| serde_json::from_str::<Value>(&line).ok())
                .and_then(|value| {
                    value
                        .get("id")
                        .and_then(Value::as_str)
                        .map(str::to_string)
                });
            if header_id.as_deref() == Some(session_id) {
                return Some(log);
            }
        }
    }
    None
}

/// Reads a dsh session log. The file is JSONL compressed as concatenated zstd
/// frames appended as the session grows; lines decoded before a torn tail frame
/// are kept.
fn read_dsh_session_lines(path: &Path) -> Vec<String> {
    let Ok(file) = File::open(path) else {
        return Vec::new();
    };
    let is_zstd = path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("zstd"));
    let mut lines = Vec::new();
    if is_zstd {
        let Ok(mut file) = File::open(path) else {
            return lines;
        };
        let mut bytes = Vec::new();
        if file.read_to_end(&mut bytes).is_err() {
            return lines;
        }
        // Split the concatenated container into frames and decode each one on its
        // own, so a torn trailing frame never discards earlier frames.
        let mut pending = String::new();
        let mut offset = 0usize;
        while offset < bytes.len() {
            let Ok(frame_size) =
                zstd::zstd_safe::find_frame_compressed_size(&bytes[offset..])
            else {
                break;
            };
            if frame_size == 0 || offset + frame_size > bytes.len() {
                break;
            }
            let Ok(decoded) = zstd::stream::decode_all(&bytes[offset..offset + frame_size])
            else {
                break;
            };
            offset += frame_size;
            pending.push_str(&String::from_utf8_lossy(&decoded));
            while let Some(newline) = pending.find('\n') {
                let line = pending[..newline].trim().to_string();
                if !line.is_empty() {
                    lines.push(line);
                }
                pending.drain(..=newline);
            }
            // Each appended frame holds complete rows; a frame boundary also ends a row.
            let tail = pending.trim().to_string();
            pending.clear();
            if !tail.is_empty() {
                lines.push(tail);
            }
        }
    } else {
        let reader = BufReader::new(file);
        for line in reader.lines() {
            let Ok(line) = line else {
                break;
            };
            let trimmed = line.trim();
            if !trimmed.is_empty() {
                lines.push(trimmed.to_string());
            }
        }
    }
    lines
}

fn dsh_event_time(value: &Value) -> i64 {
    value
        .get("time")
        .and_then(Value::as_i64)
        .filter(|time| *time > 0)
        .unwrap_or(0)
}

fn dsh_is_user_authored(data: &Value) -> bool {
    data.get("source")
        .and_then(|source| source.get("kind"))
        .and_then(Value::as_str)
        == Some("user")
}

/// User-facing text of a dsh message. Injected context messages are excluded by
/// the caller; image blocks become a placeholder so image-only turns stay visible.
fn dsh_user_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => clean_text_keep_layout(text),
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|block| match block.get("type").and_then(Value::as_str).unwrap_or("") {
                "text" => block
                    .get("text")
                    .and_then(Value::as_str)
                    .map(clean_text_keep_layout)
                    .filter(|text| !text.is_empty()),
                "image" => Some(DSH_IMAGE_PLACEHOLDER.to_string()),
                _ => None,
            })
            .collect::<Vec<_>>()
            .join("\n"),
        _ => String::new(),
    }
}

fn scan_dsh_session(path: &Path) -> Option<SessionSummary> {
    let meta = fs::metadata(path).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let updated_at = modified_ms(&meta);
    let lines = read_dsh_session_lines(path);
    if lines.is_empty() {
        return None;
    }

    let mut session_id = path
        .parent()
        .and_then(|dir| dir.file_name())
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string();
    let mut project_path: Option<String> = None;
    let mut title: Option<String> = None;
    let mut first_summary: Option<String> = None;
    let mut turns = 0u32;

    for (index, line) in lines.iter().enumerate() {
        let Ok(value) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        let data = value.get("data");
        match kind {
            "session" if index == 0 => {
                if let Some(id) = value
                    .get("id")
                    .and_then(Value::as_str)
                    .filter(|id| !id.trim().is_empty())
                {
                    session_id = id.trim().to_string();
                }
                if let Some(cwd) = value
                    .get("cwd")
                    .and_then(Value::as_str)
                    .filter(|cwd| !cwd.trim().is_empty())
                {
                    project_path = Some(normalize_project_path(cwd));
                }
            }
            "session/title" => {
                if let Some(text) = data
                    .and_then(|data| data.get("title"))
                    .and_then(Value::as_str)
                    .map(clean_text)
                    .filter(|text| !text.is_empty())
                {
                    title = Some(truncate_summary(&text));
                }
            }
            "user/message" => {
                let Some(data) = data else {
                    continue;
                };
                if !dsh_is_user_authored(data) {
                    continue;
                }
                turns += 1;
                if first_summary.is_none() {
                    let text = dsh_user_text(data.get("content"));
                    if let Some(summary) = summarize_texts(&[text]) {
                        first_summary = Some(summary);
                    }
                }
            }
            _ => {}
        }
    }

    Some(SessionSummary {
        session_id,
        summary: title.or(first_summary).unwrap_or_default(),
        project_path: project_path.unwrap_or_else(|| UNKNOWN_PROJECT.to_string()),
        updated_at,
        turn_count: turns,
        source_path: Some(path.to_path_buf()),
    })
}

fn parse_dsh_jsonl_detail(path: &Path) -> Result<Vec<RawEvent>, String> {
    if !path.is_file() {
        return Err("未找到该会话的存储文件".to_string());
    }
    let mut events = Vec::new();
    for line in read_dsh_session_lines(path) {
        let Ok(value) = serde_json::from_str::<Value>(&line) else {
            continue;
        };
        let kind = value.get("type").and_then(Value::as_str).unwrap_or("");
        let timestamp = dsh_event_time(&value);
        let Some(data) = value.get("data") else {
            continue;
        };
        match kind {
            "user/message" => {
                if !dsh_is_user_authored(data) {
                    continue;
                }
                let text = dsh_user_text(data.get("content"));
                if !text.trim().is_empty() {
                    events.push(RawEvent::User { text, timestamp });
                }
            }
            "assistant/message" => {
                let Some(blocks) = data
                    .get("message")
                    .and_then(|message| message.get("content"))
                    .and_then(Value::as_array)
                else {
                    continue;
                };
                for block in blocks {
                    let text = block.get("text").and_then(Value::as_str).unwrap_or("");
                    match block.get("type").and_then(Value::as_str).unwrap_or("") {
                        "reasoning" => {
                            if !text.trim().is_empty() {
                                events.push(RawEvent::Reasoning {
                                    text: text.to_string(),
                                    timestamp,
                                });
                            }
                        }
                        "text" => {
                            if !text.trim().is_empty() {
                                events.push(RawEvent::Text {
                                    text: text.to_string(),
                                    timestamp,
                                });
                            }
                        }
                        // `tool-call` blocks mirror the dedicated `tool/call` events.
                        _ => {}
                    }
                }
            }
            "tool/call" => {
                let call_id = data
                    .get("callId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let name = data
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let arguments = data.get("arguments").map(json_text).unwrap_or_default();
                events.push(RawEvent::ToolCall {
                    call_id,
                    name,
                    arguments,
                    timestamp,
                });
            }
            "tool/result" => {
                let Some(message) = data.get("message") else {
                    continue;
                };
                let call_id = message
                    .get("toolCallId")
                    .or_else(|| {
                        message
                            .get("source")
                            .and_then(|source| source.get("callId"))
                    })
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let text = collect_block_texts(message.get("content"), &["text"])
                    .into_iter()
                    .filter(|text| !text.trim().is_empty())
                    .collect::<Vec<_>>()
                    .join("\n");
                let status = (message.get("isError").and_then(Value::as_bool) == Some(true))
                    .then(|| "error".to_string());
                events.push(RawEvent::ToolResult {
                    call_id,
                    name: None,
                    arguments: String::new(),
                    text,
                    status,
                    timestamp,
                });
            }
            _ => {}
        }
    }
    Ok(events)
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
        source_path: Some(path.to_path_buf()),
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
        source_path: Some(path.to_path_buf()),
    })
}

// ---------------------------------------------------------------------------
// GitHub Copilot CLI sessions (`~/.copilot/session-state/<id>/events.jsonl`)
// ---------------------------------------------------------------------------

fn copilot_sessions() -> Vec<SessionSummary> {
    let Some(home) = copilot_home() else {
        return Vec::new();
    };
    let root = home.join("session-state");
    let Ok(entries) = fs::read_dir(&root) else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let dir = entry.path();
            if dir.is_dir() {
                scan_copilot_session(&dir)
            } else {
                None
            }
        })
        .collect()
}

fn find_copilot_events(root: &Path, session_id: &str) -> Option<PathBuf> {
    let entries = fs::read_dir(root).ok()?;
    for entry in entries.flatten() {
        let dir = entry.path();
        if !dir.is_dir() {
            continue;
        }
        let events = dir.join("events.jsonl");
        if !events.is_file() {
            continue;
        }
        if dir.file_name().and_then(|name| name.to_str()) == Some(session_id)
            || copilot_session_id(&events).as_deref() == Some(session_id)
        {
            return Some(events);
        }
    }
    None
}

/// Reads the session id from the first `session.start` record of an events log.
fn copilot_session_id(events_path: &Path) -> Option<String> {
    let file = File::open(events_path).ok()?;
    let reader = BufReader::new(file);
    for line in reader.lines().map_while(Result::ok).take(20) {
        let trimmed = line.trim();
        if !trimmed.contains("\"session.start\"") {
            continue;
        }
        let value = serde_json::from_str::<Value>(trimmed).ok()?;
        if value.get("type").and_then(Value::as_str) != Some("session.start") {
            continue;
        }
        return value
            .get("data")
            .and_then(|data| data.get("sessionId"))
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|id| !id.is_empty())
            .map(str::to_string);
    }
    None
}

/// Reads one top-level scalar field (`key: value`) from a Copilot `workspace.yaml`.
fn copilot_workspace_field(text: &str, key: &str) -> Option<String> {
    for line in text.lines() {
        let Some((name, raw_value)) = line.split_once(':') else {
            continue;
        };
        if name.trim() != key {
            continue;
        }
        let value = raw_value.trim();
        let unquoted = if value.len() >= 2
            && ((value.starts_with('"') && value.ends_with('"'))
                || (value.starts_with('\'') && value.ends_with('\'')))
        {
            &value[1..value.len() - 1]
        } else {
            value
        };
        let unquoted = unquoted.trim();
        if !unquoted.is_empty() {
            return Some(unquoted.to_string());
        }
    }
    None
}

fn scan_copilot_session(dir: &Path) -> Option<SessionSummary> {
    let events_path = dir.join("events.jsonl");
    let meta = fs::metadata(&events_path).ok()?;
    if !meta.is_file() || meta.len() == 0 {
        return None;
    }
    let workspace = fs::read_to_string(dir.join("workspace.yaml")).ok();
    let workspace = workspace.as_deref();
    let field = |key: &str| workspace.and_then(|text| copilot_workspace_field(text, key));

    let mut session_id = dir
        .file_name()
        .and_then(|name| name.to_str())
        .unwrap_or_default()
        .to_string();
    let mut cwd: Option<String> = None;
    let mut first_user: Option<String> = None;
    let mut turns = 0u32;
    let mut last_event_time = 0i64;

    let file = File::open(&events_path).ok()?;
    let reader = BufReader::new(file);
    for line in reader.lines() {
        let Ok(line) = line else {
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty()
            || !(trimmed.contains("\"session.start\"") || trimmed.contains("\"user.message\""))
        {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let timestamp = value_timestamp_ms(&value);
        if timestamp > last_event_time {
            last_event_time = timestamp;
        }
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "session.start" => {
                let Some(data) = value.get("data") else {
                    continue;
                };
                if let Some(id) = data
                    .get("sessionId")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|id| !id.is_empty())
                {
                    session_id = id.to_string();
                }
                if cwd.is_none() {
                    cwd = data
                        .get("context")
                        .and_then(|context| context.get("cwd"))
                        .and_then(Value::as_str)
                        .map(str::trim)
                        .filter(|path| !path.is_empty())
                        .map(normalize_project_path);
                }
            }
            "user.message" => {
                let Some(text) = value
                    .get("data")
                    .and_then(|data| data.get("content"))
                    .and_then(Value::as_str)
                else {
                    continue;
                };
                let cleaned = clean_text(text);
                if cleaned.is_empty() {
                    continue;
                }
                turns += 1;
                if first_user.is_none() {
                    first_user = Some(truncate_summary(&cleaned));
                }
            }
            _ => {}
        }
    }

    let updated_at = field("updated_at")
        .and_then(|raw| parse_datetime_ms(&raw))
        .filter(|time| *time > 0)
        .unwrap_or_else(|| {
            if last_event_time > 0 {
                last_event_time
            } else {
                modified_ms(&meta)
            }
        });
    let project_path = field("cwd")
        .map(|path| normalize_project_path(&path))
        .or(cwd)
        .or_else(|| field("git_root").map(|path| normalize_project_path(&path)))
        .unwrap_or_else(|| UNKNOWN_PROJECT.to_string());
    let summary = field("name")
        .map(|name| clean_text(&name))
        .filter(|name| !name.is_empty())
        .map(|name| truncate_summary(&name))
        .or(first_user)
        .unwrap_or_default();

    Some(SessionSummary {
        session_id,
        summary,
        project_path,
        updated_at,
        turn_count: turns,
        source_path: Some(events_path),
    })
}

fn copilot_reasoning_text(data: &Value) -> Option<String> {
    if let Some(text) = data.get("reasoningText").and_then(Value::as_str) {
        let trimmed = text.trim();
        if !trimmed.is_empty() {
            return Some(trimmed.to_string());
        }
    }
    let blocks = data.get("reasoningBlocks").and_then(Value::as_array)?;
    let joined = blocks
        .iter()
        .filter_map(|block| {
            block
                .get("text")
                .and_then(Value::as_str)
                .or_else(|| block.get("content").and_then(Value::as_str))
        })
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n");
    (!joined.is_empty()).then_some(joined)
}

/// Copilot CLI transcripts: `{type, data, timestamp, ...}` records in `events.jsonl`.
fn parse_copilot_jsonl_detail(path: &Path) -> Result<Vec<RawEvent>, String> {
    let file = File::open(path).map_err(|err| format!("无法读取会话文件：{err}"))?;
    let reader = BufReader::new(file);
    let mut events = Vec::new();

    for line in reader.lines() {
        let Ok(line) = line else {
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(data) = value.get("data") else {
            continue;
        };
        if !data.is_object() {
            continue;
        }
        let timestamp = value_timestamp_ms(&value);
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "user.message" => {
                if let Some(text) = data.get("content").and_then(Value::as_str) {
                    let text = clean_text_keep_layout(text);
                    if !text.is_empty() {
                        events.push(RawEvent::User { text, timestamp });
                    }
                }
            }
            "assistant.message" => {
                if let Some(text) = data
                    .get("content")
                    .and_then(Value::as_str)
                    .map(str::trim)
                    .filter(|text| !text.is_empty())
                {
                    events.push(RawEvent::Text {
                        text: text.to_string(),
                        timestamp,
                    });
                }
                if let Some(text) = copilot_reasoning_text(data) {
                    events.push(RawEvent::Reasoning { text, timestamp });
                }
                if let Some(requests) = data.get("toolRequests").and_then(Value::as_array) {
                    for request in requests {
                        let name = request
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim();
                        if name.is_empty() {
                            continue;
                        }
                        let call_id = request
                            .get("toolCallId")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_string();
                        let arguments = request.get("arguments").map(json_text).unwrap_or_default();
                        events.push(RawEvent::ToolCall {
                            call_id,
                            name: name.to_string(),
                            arguments,
                            timestamp,
                        });
                    }
                }
            }
            "tool.execution_complete" => {
                let call_id = data
                    .get("toolCallId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim()
                    .to_string();
                if call_id.is_empty() {
                    continue;
                }
                let text = extract_tool_output(data.get("result"));
                let status = (data.get("success").and_then(Value::as_bool) == Some(false))
                    .then(|| "error".to_string());
                events.push(RawEvent::ToolResult {
                    call_id,
                    name: None,
                    arguments: String::new(),
                    text,
                    status,
                    timestamp,
                });
            }
            _ => {}
        }
    }
    Ok(events)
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
        let source_path = runtime_files.get(&row.id).cloned();
        if let Some(file) = source_path.as_deref() {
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
        // CodeBuddy 在启动 / 新开空窗口时会写入 Pending 占位会话：无标题、无消息、
        // 转录文件为 0 字节（runtime_session_files 已跳过空文件，故 source_path 为 None）。
        // 这类记录没有任何可展示的信息，直接丢弃。
        if summary.is_empty() && turn_count == 0 {
            continue;
        }
        sessions.push(SessionSummary {
            session_id: row.id,
            summary,
            project_path,
            updated_at,
            turn_count,
            source_path,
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
         workspace_uris FROM conversation_summaries",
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
            })
        })
        .map_err(|err| format!("无法读取 Antigravity 会话记录：{err}"))?;

    let mut sessions = Vec::new();
    for row in rows.flatten() {
        let conversation_id = row.conversation_id.trim().to_string();
        if conversation_id.is_empty() {
            continue;
        }
        // Both summary databases mirror every conversation (desktop and CLI alike),
        // so the `source` column is not reliable for telling them apart. A session
        // truly belongs to this Agent only when its per-conversation DB exists in
        // this Agent's own `conversations` directory.
        let conversation_db = data_dir
            .join("conversations")
            .join(format!("{conversation_id}.db"));
        if !conversation_db.is_file() {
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
            session_id: conversation_id,
            summary,
            project_path: antigravity_project_path(&row.workspace_uris),
            updated_at,
            turn_count: row.step_count.clamp(0, u32::MAX as i64) as u32,
            source_path: Some(conversation_db),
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
// Session detail parsing
// ---------------------------------------------------------------------------

struct TurnBuilder {
    user_text: String,
    user_time: i64,
    events: Vec<SessionEvent>,
}

fn ensure_turn(builders: &mut Vec<TurnBuilder>, timestamp: i64) -> usize {
    if builders.is_empty() {
        builders.push(TurnBuilder {
            user_text: String::new(),
            user_time: timestamp,
            events: Vec::new(),
        });
    }
    builders.len() - 1
}

fn push_text_event(builders: &mut Vec<TurnBuilder>, kind: &str, text: &str, timestamp: i64) {
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return;
    }
    let turn = ensure_turn(builders, timestamp);
    builders[turn].events.push(SessionEvent {
        kind: kind.to_string(),
        text: trimmed.to_string(),
        timestamp,
        name: None,
        arguments: None,
        result: None,
        status: None,
    });
}

fn build_turns(events: Vec<RawEvent>) -> Vec<SessionTurn> {
    let mut builders: Vec<TurnBuilder> = Vec::new();
    let mut pending_tools: HashMap<String, (usize, usize)> = HashMap::new();

    for event in events {
        match event {
            RawEvent::User { text, timestamp } => {
                let trimmed = text.trim();
                if trimmed.is_empty() {
                    continue;
                }
                builders.push(TurnBuilder {
                    user_text: trimmed.to_string(),
                    user_time: timestamp,
                    events: Vec::new(),
                });
            }
            RawEvent::Text { text, timestamp } => {
                push_text_event(&mut builders, "text", &text, timestamp);
            }
            RawEvent::Reasoning { text, timestamp } => {
                let text = truncate_chars(text.trim(), MAX_REASONING_CHARS);
                push_text_event(&mut builders, "reasoning", &text, timestamp);
            }
            RawEvent::ToolCall {
                call_id,
                name,
                arguments,
                timestamp,
            } => {
                let turn = ensure_turn(&mut builders, timestamp);
                let arguments = truncate_chars(arguments.trim(), MAX_TOOL_ARGUMENTS_CHARS);
                let event_index = builders[turn].events.len();
                builders[turn].events.push(SessionEvent {
                    kind: "tool".to_string(),
                    text: String::new(),
                    timestamp,
                    name: Some(name),
                    arguments: (!arguments.is_empty()).then_some(arguments),
                    result: None,
                    status: None,
                });
                if !call_id.is_empty() {
                    pending_tools.insert(call_id, (turn, event_index));
                }
            }
            RawEvent::ToolResult {
                call_id,
                name,
                arguments,
                text,
                status,
                timestamp,
            } => {
                let result = truncate_chars(text.trim(), MAX_TOOL_RESULT_CHARS);
                let pending = (!call_id.is_empty())
                    .then(|| pending_tools.remove(&call_id))
                    .flatten();
                if let Some((turn, event_index)) = pending {
                    let tool = &mut builders[turn].events[event_index];
                    if !result.is_empty() {
                        tool.result = Some(result);
                    }
                    if tool.name.as_deref().is_none_or(str::is_empty) {
                        if let Some(name) = name.filter(|name| !name.trim().is_empty()) {
                            tool.name = Some(name);
                        }
                    }
                    if tool.status.is_none() {
                        tool.status = status;
                    }
                } else {
                    let turn = ensure_turn(&mut builders, timestamp);
                    let arguments = truncate_chars(arguments.trim(), MAX_TOOL_ARGUMENTS_CHARS);
                    builders[turn].events.push(SessionEvent {
                        kind: "tool".to_string(),
                        text: String::new(),
                        timestamp,
                        name: name.filter(|name| !name.trim().is_empty()),
                        arguments: (!arguments.is_empty()).then_some(arguments),
                        result: (!result.is_empty()).then_some(result),
                        status,
                    });
                }
            }
        }
    }

    builders
        .into_iter()
        .enumerate()
        .map(|(position, builder)| SessionTurn {
            index: (position + 1) as u32,
            user_text: builder.user_text,
            user_time: builder.user_time,
            events: builder.events,
        })
        .collect()
}

fn truncate_chars(text: &str, max: usize) -> String {
    if text.chars().count() <= max {
        return text.to_string();
    }
    let mut shortened: String = text.chars().take(max).collect();
    shortened.push_str("\n…（内容过长，已截断）");
    shortened
}

fn value_timestamp_ms(value: &Value) -> i64 {
    match value.get("timestamp") {
        Some(Value::Number(number)) => number.as_i64().unwrap_or(0),
        Some(Value::String(text)) => parse_datetime_ms(text).unwrap_or(0),
        _ => 0,
    }
}

fn collect_block_texts(content: Option<&Value>, allowed: &[&str]) -> Vec<String> {
    match content {
        Some(Value::String(text)) => vec![text.clone()],
        Some(Value::Array(blocks)) => blocks
            .iter()
            .filter_map(|block| {
                let kind = block.get("type").and_then(Value::as_str).unwrap_or("");
                if allowed.contains(&kind) {
                    block.get("text").and_then(Value::as_str).map(str::to_string)
                } else {
                    None
                }
            })
            .collect(),
        _ => Vec::new(),
    }
}

fn join_cleaned_user_blocks(blocks: &[String]) -> String {
    blocks
        .iter()
        .map(|block| clean_text_keep_layout(block))
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn join_trimmed(blocks: &[String]) -> String {
    blocks
        .iter()
        .map(|block| block.trim())
        .filter(|text| !text.is_empty())
        .collect::<Vec<_>>()
        .join("\n")
}

fn runtime_reasoning_text(value: &Value) -> String {
    for key in ["rawContent", "content"] {
        let Some(items) = value.get(key).and_then(Value::as_array) else {
            continue;
        };
        let joined = items
            .iter()
            .filter_map(|item| item.get("text").and_then(Value::as_str))
            .map(str::trim)
            .filter(|text| !text.is_empty())
            .collect::<Vec<_>>()
            .join("\n");
        if !joined.is_empty() {
            return joined;
        }
    }
    String::new()
}

fn extract_tool_output(output: Option<&Value>) -> String {
    match output {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(text) => Some(text.clone()),
                _ => item.get("text").and_then(Value::as_str).map(str::to_string),
            })
            .filter(|text| !text.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n"),
        Some(Value::Object(map)) => {
            if let Some(text) = map.get("text").and_then(Value::as_str) {
                return text.to_string();
            }
            if let Some(content) = map.get("content") {
                if content.is_string() || content.is_array() {
                    return extract_tool_output(Some(content));
                }
            }
            output.map(Value::to_string).unwrap_or_default()
        }
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

fn json_text(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        other => other.to_string(),
    }
}

/// WorkBuddy / CodeBuddy runtime transcript JSONL.
fn parse_runtime_jsonl_detail(path: &Path) -> Result<Vec<RawEvent>, String> {
    let file = File::open(path).map_err(|err| format!("无法读取会话文件：{err}"))?;
    let reader = BufReader::new(file);
    let mut events = Vec::new();

    for line in reader.lines() {
        let Ok(line) = line else {
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let timestamp = value_timestamp_ms(&value);
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "message" => match value.get("role").and_then(Value::as_str).unwrap_or("") {
                "user" => {
                    let blocks = collect_block_texts(value.get("content"), &["input_text", "text"]);
                    let text = join_cleaned_user_blocks(&blocks);
                    if !text.is_empty() {
                        events.push(RawEvent::User { text, timestamp });
                    }
                }
                "assistant" => {
                    let blocks =
                        collect_block_texts(value.get("content"), &["output_text", "text"]);
                    let text = join_trimmed(&blocks);
                    if !text.is_empty() {
                        events.push(RawEvent::Text { text, timestamp });
                    }
                }
                _ => {}
            },
            "reasoning" => {
                let text = runtime_reasoning_text(&value);
                if !text.is_empty() {
                    events.push(RawEvent::Reasoning { text, timestamp });
                }
            }
            "function_call" => {
                let call_id = value
                    .get("callId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let name = value
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let arguments = value
                    .get("arguments")
                    .map(json_text)
                    .unwrap_or_default();
                events.push(RawEvent::ToolCall {
                    call_id,
                    name,
                    arguments,
                    timestamp,
                });
            }
            "function_call_result" => {
                let call_id = value
                    .get("callId")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                let name = value.get("name").and_then(Value::as_str).map(str::to_string);
                let status = value
                    .get("status")
                    .and_then(Value::as_str)
                    .map(str::to_string);
                let text = extract_tool_output(value.get("output"));
                events.push(RawEvent::ToolResult {
                    call_id,
                    name,
                    arguments: String::new(),
                    text,
                    status,
                    timestamp,
                });
            }
            _ => {}
        }
    }
    Ok(events)
}

/// Claude Code transcript JSONL.
fn parse_claude_jsonl_detail(path: &Path) -> Result<Vec<RawEvent>, String> {
    let file = File::open(path).map_err(|err| format!("无法读取会话文件：{err}"))?;
    let reader = BufReader::new(file);
    let mut events = Vec::new();

    for line in reader.lines() {
        let Ok(line) = line else {
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if value.get("isSidechain").and_then(Value::as_bool) == Some(true) {
            continue;
        }
        let timestamp = value_timestamp_ms(&value);
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "user" => {
                let Some(content) = value
                    .get("message")
                    .and_then(|message| message.get("content"))
                else {
                    continue;
                };
                match content {
                    Value::String(text) => {
                        let cleaned = clean_text_keep_layout(text);
                        if !cleaned.is_empty() {
                            events.push(RawEvent::User {
                                text: cleaned,
                                timestamp,
                            });
                        }
                    }
                    Value::Array(blocks) => {
                        let mut user_parts = Vec::new();
                        for block in blocks {
                            match block.get("type").and_then(Value::as_str).unwrap_or("") {
                                "text" => {
                                    if let Some(text) = block.get("text").and_then(Value::as_str) {
                                        let cleaned = clean_text_keep_layout(text);
                                        if !cleaned.is_empty() {
                                            user_parts.push(cleaned);
                                        }
                                    }
                                }
                                "tool_result" => {
                                    let call_id = block
                                        .get("tool_use_id")
                                        .or_else(|| block.get("toolUseId"))
                                        .and_then(Value::as_str)
                                        .unwrap_or("")
                                        .to_string();
                                    let text = claude_tool_result_text(block.get("content"));
                                    let status = (block.get("is_error").and_then(Value::as_bool)
                                        == Some(true))
                                    .then(|| "error".to_string());
                                    events.push(RawEvent::ToolResult {
                                        call_id,
                                        name: None,
                                        arguments: String::new(),
                                        text,
                                        status,
                                        timestamp,
                                    });
                                }
                                _ => {}
                            }
                        }
                        if !user_parts.is_empty() {
                            events.push(RawEvent::User {
                                text: user_parts.join("\n"),
                                timestamp,
                            });
                        }
                    }
                    _ => {}
                }
            }
            "assistant" => {
                let Some(blocks) = value
                    .get("message")
                    .and_then(|message| message.get("content"))
                    .and_then(Value::as_array)
                else {
                    continue;
                };
                for block in blocks {
                    match block.get("type").and_then(Value::as_str).unwrap_or("") {
                        "text" => {
                            if let Some(text) = block.get("text").and_then(Value::as_str) {
                                events.push(RawEvent::Text {
                                    text: text.to_string(),
                                    timestamp,
                                });
                            }
                        }
                        "thinking" => {
                            if let Some(text) = block
                                .get("thinking")
                                .or_else(|| block.get("text"))
                                .and_then(Value::as_str)
                            {
                                events.push(RawEvent::Reasoning {
                                    text: text.to_string(),
                                    timestamp,
                                });
                            }
                        }
                        "tool_use" => {
                            let call_id = block
                                .get("id")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            let name = block
                                .get("name")
                                .and_then(Value::as_str)
                                .unwrap_or("")
                                .to_string();
                            let arguments = block
                                .get("input")
                                .map(json_text)
                                .unwrap_or_default();
                            events.push(RawEvent::ToolCall {
                                call_id,
                                name,
                                arguments,
                                timestamp,
                            });
                        }
                        _ => {}
                    }
                }
            }
            _ => {}
        }
    }
    Ok(events)
}

fn claude_tool_result_text(content: Option<&Value>) -> String {
    match content {
        Some(Value::String(text)) => text.clone(),
        Some(Value::Array(items)) => items
            .iter()
            .filter_map(|item| match item {
                Value::String(text) => Some(text.clone()),
                _ => item.get("text").and_then(Value::as_str).map(str::to_string),
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Some(other) => other.to_string(),
        None => String::new(),
    }
}

/// Codex rollout JSONL. `event_msg` carries the visible dialogue (the same text
/// is mirrored in `response_item` messages, so those are skipped); tool calls
/// and their outputs only exist as `response_item` entries.
fn parse_codex_jsonl_detail(path: &Path) -> Result<Vec<RawEvent>, String> {
    let file = File::open(path).map_err(|err| format!("无法读取会话文件：{err}"))?;
    let reader = BufReader::new(file);
    let mut events = Vec::new();

    for line in reader.lines() {
        let Ok(line) = line else {
            continue;
        };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(value) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        let Some(payload) = value.get("payload") else {
            continue;
        };
        let timestamp = value_timestamp_ms(&value);
        match value.get("type").and_then(Value::as_str).unwrap_or("") {
            "event_msg" => match payload.get("type").and_then(Value::as_str).unwrap_or("") {
                "user_message" => {
                    if let Some(message) = payload.get("message").and_then(Value::as_str) {
                        let cleaned = clean_text_keep_layout(message);
                        if !cleaned.is_empty() {
                            events.push(RawEvent::User {
                                text: cleaned,
                                timestamp,
                            });
                        }
                    }
                }
                "agent_message" => {
                    if let Some(message) = payload.get("message").and_then(Value::as_str) {
                        events.push(RawEvent::Text {
                            text: message.to_string(),
                            timestamp,
                        });
                    }
                }
                "agent_reasoning" => {
                    if let Some(text) = payload.get("text").and_then(Value::as_str) {
                        events.push(RawEvent::Reasoning {
                            text: text.to_string(),
                            timestamp,
                        });
                    }
                }
                _ => {}
            },
            "response_item" => {
                let payload_type = payload.get("type").and_then(Value::as_str).unwrap_or("");
                let call_id = payload
                    .get("call_id")
                    .or_else(|| payload.get("id"))
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .to_string();
                match payload_type {
                    "function_call" | "custom_tool_call" => {
                        let name = payload
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .to_string();
                        let arguments = payload
                            .get("arguments")
                            .or_else(|| payload.get("input"))
                            .map(json_text)
                            .unwrap_or_default();
                        events.push(RawEvent::ToolCall {
                            call_id,
                            name,
                            arguments,
                            timestamp,
                        });
                    }
                    "local_shell_call" | "web_search_call" => {
                        let name = if payload_type == "local_shell_call" {
                            "shell"
                        } else {
                            "web_search"
                        }
                        .to_string();
                        let arguments = payload
                            .get("action")
                            .or_else(|| payload.get("query"))
                            .map(json_text)
                            .unwrap_or_default();
                        events.push(RawEvent::ToolCall {
                            call_id,
                            name,
                            arguments,
                            timestamp,
                        });
                    }
                    "function_call_output" | "custom_tool_call_output" => {
                        let text = extract_tool_output(payload.get("output"));
                        events.push(RawEvent::ToolResult {
                            call_id,
                            name: None,
                            arguments: String::new(),
                            text,
                            status: None,
                            timestamp,
                        });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }
    Ok(events)
}

/// Antigravity / Antigravity CLI store each conversation in its own SQLite DB;
/// `steps.step_payload` is a protobuf message whose schema is not published.
/// Only the handful of stable fields needed for the transcript are decoded here.
#[derive(Clone, Copy)]
enum PbValue<'a> {
    Varint(u64),
    Bytes(&'a [u8]),
}

fn pb_varint(data: &[u8], start: usize) -> Option<(u64, usize)> {
    let mut result = 0u64;
    let mut shift = 0u32;
    let mut index = start;
    while index < data.len() && shift < 64 {
        let byte = data[index];
        index += 1;
        result |= u64::from(byte & 0x7f) << shift;
        if byte & 0x80 == 0 {
            return Some((result, index));
        }
        shift += 7;
    }
    None
}

fn pb_fields(data: &[u8]) -> Option<Vec<(u32, PbValue<'_>)>> {
    let mut fields = Vec::new();
    let mut index = 0usize;
    while index < data.len() {
        let (key, next) = pb_varint(data, index)?;
        index = next;
        let field = (key >> 3) as u32;
        let wire = key & 0x7;
        if field == 0 || field > 100_000 {
            return None;
        }
        match wire {
            0 => {
                let (value, next) = pb_varint(data, index)?;
                index = next;
                fields.push((field, PbValue::Varint(value)));
            }
            1 => {
                let end = index.checked_add(8)?;
                if end > data.len() {
                    return None;
                }
                let value = u64::from_le_bytes(data[index..end].try_into().ok()?);
                index = end;
                fields.push((field, PbValue::Varint(value)));
            }
            2 => {
                let (length, next) = pb_varint(data, index)?;
                index = next;
                let length = usize::try_from(length).ok()?;
                let end = index.checked_add(length)?;
                if end > data.len() {
                    return None;
                }
                fields.push((field, PbValue::Bytes(&data[index..end])));
                index = end;
            }
            5 => {
                let end = index.checked_add(4)?;
                if end > data.len() {
                    return None;
                }
                let value = u32::from_le_bytes(data[index..end].try_into().ok()?) as u64;
                index = end;
                fields.push((field, PbValue::Varint(value)));
            }
            _ => return None,
        }
    }
    Some(fields)
}

fn pb_field_bytes<'a>(data: &'a [u8], field: u32) -> Vec<&'a [u8]> {
    pb_fields(data)
        .map(|fields| {
            fields
                .into_iter()
                .filter_map(|(number, value)| match (number == field, value) {
                    (true, PbValue::Bytes(bytes)) => Some(bytes),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default()
}

fn pb_first_bytes<'a>(data: &'a [u8], field: u32) -> Option<&'a [u8]> {
    pb_field_bytes(data, field).into_iter().next()
}

fn pb_string(data: &[u8], field: u32) -> Option<String> {
    pb_field_bytes(data, field)
        .into_iter()
        .find_map(|bytes| std::str::from_utf8(bytes).ok().map(str::to_string))
}

fn pb_varint_field(data: &[u8], field: u32) -> Option<u64> {
    pb_fields(data)?
        .into_iter()
        .find_map(|(number, value)| match (number == field, value) {
            (true, PbValue::Varint(value)) => Some(value),
            _ => None,
        })
}

fn antigravity_step_timestamp(payload: &[u8]) -> i64 {
    let Some(meta) = pb_first_bytes(payload, 5) else {
        return 0;
    };
    let Some(time) = pb_first_bytes(meta, 1).or_else(|| pb_first_bytes(meta, 32)) else {
        return 0;
    };
    let seconds = pb_varint_field(time, 1).unwrap_or(0) as i64;
    let nanos = pb_varint_field(time, 2).unwrap_or(0) as i64;
    if seconds <= 0 {
        0
    } else {
        seconds * 1000 + nanos / 1_000_000
    }
}

fn antigravity_user_text(payload: &[u8]) -> String {
    let Some(user_input) = pb_first_bytes(payload, 19) else {
        return String::new();
    };
    if let Some(text) = pb_string(user_input, 2) {
        if !text.trim().is_empty() {
            return text;
        }
    }
    if let Some(nested) = pb_first_bytes(user_input, 3) {
        if let Some(text) = pb_string(nested, 1) {
            if !text.trim().is_empty() {
                return text;
            }
        }
        if let Ok(text) = std::str::from_utf8(nested) {
            let trimmed = text.trim();
            if !trimmed.is_empty() {
                return trimmed.to_string();
            }
        }
    }
    String::new()
}

fn parse_antigravity_db_detail(path: &Path) -> Result<Vec<RawEvent>, String> {
    let conn = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)
        .map_err(|err| format!("无法读取 Antigravity 会话数据库：{err}"))?;
    let mut stmt = match conn.prepare("SELECT step_type, step_payload FROM steps ORDER BY idx") {
        Ok(stmt) => stmt,
        Err(err) if is_missing_table(&err) => return Ok(Vec::new()),
        Err(err) => return Err(format!("无法读取 Antigravity 会话步骤：{err}")),
    };
    let rows = stmt
        .query_map([], |row| {
            let step_type = row.get::<_, Option<i64>>(0)?.unwrap_or(0);
            let payload = row.get::<_, Option<Vec<u8>>>(1)?;
            Ok((step_type, payload))
        })
        .map_err(|err| format!("无法读取 Antigravity 会话步骤：{err}"))?;

    let mut events = Vec::new();
    for row in rows.flatten() {
        let (step_type, Some(payload)) = row else {
            continue;
        };
        let timestamp = antigravity_step_timestamp(&payload);
        match step_type {
            14 => {
                let text = clean_text_keep_layout(&antigravity_user_text(&payload));
                if !text.is_empty() {
                    events.push(RawEvent::User { text, timestamp });
                }
            }
            15 => {
                let Some(output) = pb_first_bytes(&payload, 20) else {
                    continue;
                };
                if let Some(thought) = pb_string(output, 3) {
                    if !thought.trim().is_empty() {
                        events.push(RawEvent::Reasoning {
                            text: thought,
                            timestamp,
                        });
                    }
                }
                for call in pb_field_bytes(output, 7) {
                    let call_id = pb_string(call, 1).unwrap_or_default();
                    let name = pb_string(call, 2).unwrap_or_default();
                    let arguments = pb_string(call, 3).unwrap_or_default();
                    if !name.is_empty() || !call_id.is_empty() {
                        events.push(RawEvent::ToolCall {
                            call_id,
                            name,
                            arguments,
                            timestamp,
                        });
                    }
                }
                let text = pb_string(output, 1)
                    .filter(|text| !text.trim().is_empty())
                    .or_else(|| {
                        pb_string(output, 8).filter(|text| !text.trim().is_empty())
                    });
                if let Some(text) = text {
                    events.push(RawEvent::Text { text, timestamp });
                }
            }
            132 => {
                let tool_call = pb_first_bytes(&payload, 5)
                    .and_then(|meta| pb_first_bytes(meta, 4));
                let (call_id, name, arguments) = if let Some(call) = tool_call {
                    (
                        pb_string(call, 1).unwrap_or_default(),
                        pb_string(call, 2).unwrap_or_default(),
                        pb_string(call, 3).unwrap_or_default(),
                    )
                } else {
                    (String::new(), String::new(), String::new())
                };
                let mut parts = Vec::new();
                for entry in pb_field_bytes(&payload, 140) {
                    for output in pb_field_bytes(entry, 2) {
                        if let Some(text) = pb_string(output, 1) {
                            if !text.trim().is_empty() {
                                parts.push(text);
                            }
                        } else if let Ok(text) = std::str::from_utf8(output) {
                            let text = text.trim();
                            if !text.is_empty() {
                                parts.push(text.to_string());
                            }
                        }
                    }
                }
                events.push(RawEvent::ToolResult {
                    call_id,
                    name: (!name.trim().is_empty()).then_some(name),
                    arguments,
                    text: parts.join("\n"),
                    status: None,
                    timestamp,
                });
            }
            _ => {}
        }
    }
    Ok(events)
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

const INJECTED_CONTEXT_TAGS: [&str; 11] = [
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
];

fn strip_injected_context(raw: &str) -> String {
    let mut text = raw.to_string();
    for tag in INJECTED_CONTEXT_TAGS {
        text = remove_tag_block(&text, tag);
    }
    if let Some(inner) = inner_tag(&text, "user_query") {
        text = inner;
    }
    text
}

/// Removes runtime-injected context blocks and collapses whitespace so only the
/// actual prompt text remains.
fn clean_text(raw: &str) -> String {
    strip_injected_context(raw)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

/// Same cleanup as `clean_text`, but keeps line breaks for transcript display.
fn clean_text_keep_layout(raw: &str) -> String {
    strip_injected_context(raw).trim().to_string()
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
}

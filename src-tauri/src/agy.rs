//! Antigravity (agy) session discovery + parsing adapter.
//! Sessions live in `~/.gemini/antigravity-cli/brain/<uuid>/.system_generated/logs/transcript.jsonl`.
//! Metadata is indexed in `~/.gemini/antigravity-cli/conversation_summaries.db`.

use crate::sessions::{ContentBlock, Entry, Project, RmuxRuntime, SessionMeta};
use crate::sessions::runtime::{apply_rmux_runtime, RmuxSessionCount};
use serde::Deserialize;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, OnceLock};
use std::time::SystemTime;

pub fn agy_dir() -> PathBuf {
    if let Ok(d) = std::env::var("AGY_CLI_HOME") {
        return PathBuf::from(d);
    }
    if let Ok(d) = std::env::var("ANTIGRAVITY_CLI_HOME") {
        return PathBuf::from(d);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".gemini").join("antigravity-cli")
}

pub fn db_path() -> PathBuf {
    agy_dir().join("conversation_summaries.db")
}

pub fn is_agy_available() -> bool {
    db_path().is_file()
}

pub fn is_agy_path(path: &str) -> bool {
    path.contains("antigravity-cli") || path.contains(".gemini")
}

pub fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

pub fn resolve_agy_bin() -> Option<String> {
    if let Ok(b) = std::env::var("AGY_BIN") {
        if !b.is_empty() {
            return Some(b);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    for cand in [
        &format!("{home}/bin/agy"),
        &format!("{home}/.local/bin/agy"),
        "/opt/homebrew/bin/agy",
        "/usr/local/bin/agy",
        "/usr/bin/agy",
    ] {
        if Path::new(cand).is_file() {
            return Some(cand.to_string());
        }
    }
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(':') {
            let p = Path::new(dir).join("agy");
            if p.is_file() {
                return Some(p.to_string_lossy().to_string());
            }
        }
    }
    None
}

pub fn build_agy_tui_command(session_path: &str) -> Result<(String, String, String), String> {
    let bin = resolve_agy_bin().ok_or("agy executable not found")?;
    let id = conversation_id_from_path(session_path)
        .ok_or_else(|| format!("unable to extract agy conversation id from path: {session_path}"))?;
    let mut cwd = lookup_workspace_cwd(&id).unwrap_or_default();
    if cwd.is_empty() {
        cwd = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    }
    let cmd = format!(
        "cd {} && {} --dangerously-skip-permissions --conversation {}",
        shell_quote(&cwd),
        shell_quote(&bin),
        shell_quote(&id)
    );
    Ok((cwd, id, cmd))
}

pub fn conversation_id_from_path(path: &str) -> Option<String> {
    let p = Path::new(path);
    let comps: Vec<String> = p
        .components()
        .map(|c| c.as_os_str().to_string_lossy().to_string())
        .collect();
    for i in 0..comps.len() {
        if comps[i] == "brain" && i + 1 < comps.len() {
            let candidate = &comps[i + 1];
            if candidate.len() >= 32 {
                return Some(candidate.clone());
            }
        }
    }
    None
}

pub fn extract_workspace_path(uris_json: &str) -> Option<String> {
    let list: Vec<String> = serde_json::from_str(uris_json).ok()?;
    list.iter().find_map(|uri| {
        if uri.chars().any(char::is_control) {
            return None;
        }
        let path = if uri.starts_with("file://") {
            let url = tauri::Url::parse(uri).ok()?;
            if url.query().is_some() || url.fragment().is_some()
                || url.host_str().is_some_and(|host| host != "localhost")
            {
                return None;
            }
            url.to_file_path().ok()?.into_os_string().into_string().ok()?
        } else {
            uri.clone()
        };
        if !path.starts_with('/') || path.starts_with("//") || path.contains('\\')
            || path.chars().any(char::is_control)
        {
            return None;
        }
        let trimmed = path.trim_end_matches('/');
        Some(if trimmed.is_empty() { "/".to_owned() } else { trimmed.to_owned() })
    })
}

pub fn lookup_workspace_cwd(conv_id: &str) -> Option<String> {
    lookup_workspace_cwd_in(&db_path(), conv_id)
}

pub(crate) fn lookup_workspace_cwd_in(db: &Path, conv_id: &str) -> Option<String> {
    if !db.is_file() {
        return None;
    }
    let query = format!(
        "SELECT workspace_uris FROM conversation_summaries WHERE conversation_id = '{}' LIMIT 1;",
        conv_id.replace('\'', "''")
    );
    let out = Command::new("sqlite3")
        .args(["-readonly", "-json"])
        .arg(db)
        .arg(query)
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let list: Vec<Value> = serde_json::from_slice(&out.stdout).ok()?;
    let uris = list.first()?.get("workspace_uris")?.as_str()?;
    extract_workspace_path(uris)
}

#[derive(serde::Deserialize, Default, Clone, Debug)]
pub struct AgySummary {
    #[serde(default)]
    pub conversation_id: String,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub preview: String,
    #[serde(default)]
    pub step_count: usize,
    #[serde(default)]
    pub last_modified_time: String,
    #[serde(default)]
    pub workspace_uris: String,
    #[serde(default)]
    pub parent_conversation_id: String,
    #[serde(default)]
    pub nesting_depth: usize,
    #[serde(default, deserialize_with = "deserialize_idle_flag")]
    pub not_fully_idle: bool,
    #[serde(default)]
    pub agent_name: String,
}

fn deserialize_idle_flag<'de, D>(deserializer: D) -> Result<bool, D::Error>
where
    D: serde::Deserializer<'de>,
{
    let v = Value::deserialize(deserializer)?;
    Ok(match v {
        Value::Bool(b) => b,
        Value::Number(n) => n.as_i64().unwrap_or(0) != 0,
        Value::String(s) => s == "1" || s.eq_ignore_ascii_case("true"),
        _ => false,
    })
}

type FileStamp = (SystemTime, u64);
type DbStamp = (Option<FileStamp>, Option<FileStamp>);

fn file_stamp(path: &Path) -> Option<FileStamp> {
    let md = std::fs::metadata(path).ok()?;
    Some((md.modified().ok()?, md.len()))
}

fn db_stamp(db: &Path) -> DbStamp {
    let wal = PathBuf::from(format!("{}-wal", db.display()));
    (file_stamp(db), file_stamp(&wal))
}

pub fn query_all_summaries() -> Vec<AgySummary> {
    let db = db_path();
    if !db.is_file() {
        return Vec::new();
    }
    type SummaryCache = Option<(PathBuf, DbStamp, Vec<AgySummary>)>;
    static SUMMARY_CACHE: OnceLock<Mutex<SummaryCache>> = OnceLock::new();
    let stamp = db_stamp(&db);
    let mut cache = SUMMARY_CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
    if let Some((cached_path, cached_stamp, cached_rows)) = cache.as_ref() {
        if *cached_path == db && *cached_stamp == stamp {
            return cached_rows.clone();
        }
    }
    let out = Command::new("sqlite3")
        .arg("-json")
        .arg(&db)
        .arg("SELECT conversation_id, title, preview, step_count, last_modified_time, workspace_uris, parent_conversation_id, nesting_depth, not_fully_idle, agent_name FROM conversation_summaries ORDER BY last_modified_time DESC;")
        .output();
    match out {
        Ok(output) if output.status.success() => {
            let rows = serde_json::from_slice::<Vec<AgySummary>>(&output.stdout).unwrap_or_default();
            if db_stamp(&db) == stamp {
                *cache = Some((db, stamp, rows.clone()));
            }
            rows
        }
        _ => Vec::new(),
    }
}

pub fn parse_agy_iso_epoch(s: &str) -> i64 {
    let s = s.trim();
    if s.is_empty() {
        return 0;
    }
    let iso = s.replace(' ', "T");
    let iso_clean = if let Some(idx) = iso.find('+') {
        &iso[..idx]
    } else {
        &iso
    };
    let formatted = format!("{}Z", iso_clean.trim_end_matches('Z'));
    crate::sessions::parse_iso_ts(&formatted).unwrap_or(0)
}

pub fn list_agy_projects() -> Vec<Project> {
    list_agy_projects_with_runtime(&crate::sessions::rmux_runtime_map())
}

/// Reuse the caller's inventory; never collect runtime evidence per conversation.
pub fn list_agy_projects_with_runtime(rmux: &HashMap<String, RmuxRuntime>) -> Vec<Project> {
    build_agy_projects(&query_all_summaries(), &agy_dir(), rmux)
}

fn transcript_path(root: &Path, conversation_id: &str) -> PathBuf {
    root.join("brain")
        .join(conversation_id)
        .join(".system_generated")
        .join("logs")
        .join("transcript.jsonl")
}

/// Recognize only this engine's actual transcript location. Unlike the
/// display heuristic, a ".gemini" path component is not proof of membership.
pub(crate) fn validate_link_transcript(path: &str, root: &Path) -> Result<Option<String>, String> {
    let input = Path::new(path);
    if !root.is_absolute() || !input.starts_with(root.join("brain")) {
        return Ok(None);
    }
    let invalid = "Session path is not a local AGY transcript";
    if path.chars().any(char::is_control) || path.split('/').any(|p| p == "." || p == "..") {
        return Err(invalid.into());
    }
    let id = input.strip_prefix(root.join("brain")).ok()
        .and_then(|suffix| suffix.components().next())
        .and_then(|part| part.as_os_str().to_str()).ok_or(invalid)?;
    let valid_id = id.len() == 36 && id.bytes().enumerate().all(|(i, byte)| {
        if [8, 13, 18, 23].contains(&i) { byte == b'-' } else { byte.is_ascii_hexdigit() }
    });
    if !valid_id || input != transcript_path(root, id) {
        return Err(invalid.into());
    }
    let canonical = input.canonicalize().map_err(|_| "Local AGY transcript not found")?;
    let root = root.canonicalize().map_err(|_| "Local AGY root not found")?;
    if canonical != transcript_path(&root, id) || !canonical.is_file() {
        return Err(invalid.into());
    }
    Ok(Some(id.to_owned()))
}

// These builders only use supplied summaries/root/runtime and transcript metadata.
// In particular they must not query sqlite, processes, rmux, or environment paths.
fn build_agy_projects(
    summaries: &[AgySummary],
    root: &Path,
    rmux: &HashMap<String, RmuxRuntime>,
) -> Vec<Project> {
    if summaries.is_empty() {
        return Vec::new();
    }

    let mut parent_workspaces: HashMap<String, String> = HashMap::new();
    for s in summaries {
        if let Some(cwd) = extract_workspace_path(&s.workspace_uris) {
            parent_workspaces.insert(s.conversation_id.clone(), cwd);
        }
    }

    struct Group {
        cwd: String,
        session_count: usize,
        subagent_count: usize,
        running_count: usize,
        rmux_count: RmuxSessionCount,
        updated_at: i64,
    }

    let mut groups: HashMap<String, Group> = HashMap::new();

    for s in summaries {
        let cwd_opt = extract_workspace_path(&s.workspace_uris)
            .or_else(|| parent_workspaces.get(&s.parent_conversation_id).cloned());
        let cwd = match cwd_opt {
            Some(c) if !c.is_empty() => c,
            _ => continue,
        };

        let transcript_path = transcript_path(root, &s.conversation_id);

        if !transcript_path.is_file() {
            continue;
        }

        let updated = parse_agy_iso_epoch(&s.last_modified_time);
        let g = groups.entry(cwd.clone()).or_insert_with(|| Group {
            cwd: cwd.clone(),
            session_count: 0,
            subagent_count: 0,
            running_count: 0,
            rmux_count: RmuxSessionCount::default(),
            updated_at: 0,
        });

        if s.parent_conversation_id.is_empty() {
            g.session_count += 1;
        } else {
            g.subagent_count += 1;
        }
        if s.not_fully_idle {
            g.running_count += 1;
        }
        g.rmux_count.observe(
            &s.conversation_id, transcript_path.to_string_lossy().as_ref(), rmux,
        );
        if updated > g.updated_at {
            g.updated_at = updated;
        }
    }

    groups
        .into_values()
        .map(|g| Project {
            key: crate::sessions::encode_dir_name(&g.cwd),
            cwd: g.cwd,
            session_count: g.session_count,
            subagent_count: g.subagent_count,
            updated_at: g.updated_at,
            running_count: g.running_count,
            rmux_count: g.rmux_count.len(),
            term_count: 0,
        })
        .collect()
}

pub fn list_agy_sessions(cwd: &str) -> Vec<SessionMeta> {
    list_agy_sessions_with_runtime(cwd, &crate::sessions::rmux_runtime_map())
}

pub fn list_agy_sessions_with_runtime(
    cwd: &str,
    rmux: &HashMap<String, RmuxRuntime>,
) -> Vec<SessionMeta> {
    build_agy_sessions(cwd, &query_all_summaries(), &agy_dir(), rmux)
}

fn build_agy_sessions(
    cwd: &str,
    summaries: &[AgySummary],
    root: &Path,
    rmux: &HashMap<String, RmuxRuntime>,
) -> Vec<SessionMeta> {
    if summaries.is_empty() {
        return Vec::new();
    }

    let mut parent_workspaces: HashMap<String, String> = HashMap::new();
    for s in summaries {
        if let Some(c) = extract_workspace_path(&s.workspace_uris) {
            parent_workspaces.insert(s.conversation_id.clone(), c);
        }
    }

    let norm_cwd = cwd.trim_end_matches('/');
    let mut out = Vec::new();

    for s in summaries {
        let scwd = extract_workspace_path(&s.workspace_uris)
            .or_else(|| parent_workspaces.get(&s.parent_conversation_id).cloned())
            .unwrap_or_default();

        if scwd.trim_end_matches('/') != norm_cwd {
            continue;
        }

        let transcript_path = transcript_path(root, &s.conversation_id);

        let meta = match std::fs::metadata(&transcript_path) {
            Ok(m) => m,
            Err(_) => continue,
        };

        let file_size = meta.len();
        let mtime_sec = meta
            .modified()
            .ok()
            .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
            .map(|d| d.as_secs() as i64)
            .unwrap_or_else(|| parse_agy_iso_epoch(&s.last_modified_time));

        let created_epoch = parse_agy_iso_epoch(&s.last_modified_time);
        let path_str = transcript_path.to_string_lossy().to_string();

        let is_subagent = !s.parent_conversation_id.is_empty();
        let parent_session_path = if is_subagent {
            Some(
                self::transcript_path(root, &s.parent_conversation_id)
                    .to_string_lossy()
                    .to_string(),
            )
        } else {
            None
        };

        let mut session = SessionMeta {
            path: path_str,
            id: s.conversation_id.clone(),
            cwd: norm_cwd.to_string(),
            name: if s.title.is_empty() {
                None
            } else {
                Some(s.title.clone())
            },
            first_message: if s.preview.is_empty() {
                None
            } else {
                Some(s.preview.clone())
            },
            last_message: None,
            created_iso: s.last_modified_time.clone(),
            created_at: created_epoch,
            updated_at: mtime_sec,
            model: Some("gemini".to_string()),
            is_subagent,
            task_id: if s.agent_name.is_empty() {
                None
            } else {
                Some(s.agent_name.clone())
            },
            task_ids: Vec::new(),
            fork: None,
            parent_session_id: if is_subagent {
                Some(s.parent_conversation_id.clone())
            } else {
                None
            },
            parent_session_path,
            message_count: s.step_count,
            running: s.not_fully_idle,
            sleeping: false,
            interrupted: false,
            in_rmux: false,
            rmux_target: None,
            rmux_attached: false,
            rmux_pi_alive: None,
            rmux_dead: false,
            term_alive: false,
            size: file_size,
            engine: Some("agy".to_string()),
        };
        // Exact-path decoration is shared with Pi; AGY supplies only metadata
        // and its own busy flag. Parent/cwd are never runtime ownership.
        let runtime = rmux.get(&session.path);
        apply_rmux_runtime(&mut session, runtime);
        out.push(session);
    }

    out
}

pub fn clean_user_input(text: &str) -> String {
    if let Some(start_tag) = text.find("<USER_REQUEST>") {
        let after_start = &text[start_tag + "<USER_REQUEST>".len()..];
        if let Some(end_tag) = after_start.find("</USER_REQUEST>") {
            return after_start[..end_tag].trim().to_string();
        }
    }
    text.trim().to_string()
}

pub fn parse_agy_step(v: &Value) -> Option<Entry> {
    let id = v
        .get("id")
        .and_then(|x| x.as_str())
        .map(|s| s.to_string())
        .or_else(|| v.get("step_index").map(|s| s.to_string()))?;

    // A step index is not a parent pointer: AGY may omit indexes. Readers
    // attach the actual previous parsed record through agy_history.
    let parent_id = None;

    let ts = v
        .get("created_at")
        .and_then(|x| x.as_str())
        .or_else(|| v.get("timestamp").and_then(|x| x.as_str()))
        .map(str::to_string);

    let kind = v.get("type").and_then(|x| x.as_str()).unwrap_or("");

    match kind {
        "USER_INPUT" => {
            let content_text = v.get("content").and_then(|x| x.as_str()).unwrap_or("");
            let cleaned = clean_user_input(content_text);
            let mut content = Vec::new();
            if !cleaned.is_empty() {
                content.push(ContentBlock::Text { text: cleaned });
            }
            Some(Entry {
                kind: "message".into(),
                id,
                parent_id,
                ts,
                role: Some("user".into()),
                content,
                model: None,
                tool_name: None,
                tool_call_id: None,
                is_error: None,
                summary: None,
                name: None,
                label: None,
                labeled: None,
                body_ref: None,
            })
        }
        "PLANNER_RESPONSE" => {
            let mut content = Vec::new();
            if let Some(thinking) = v.get("thinking").and_then(|x| x.as_str()) {
                if !thinking.trim().is_empty() {
                    content.push(ContentBlock::Thinking {
                        thinking: thinking.trim().to_string(),
                    });
                }
            }
            if let Some(tool_calls) = v.get("tool_calls").and_then(|x| x.as_array()) {
                for (i, tc) in tool_calls.iter().enumerate() {
                    let name = tc
                        .get("name")
                        .and_then(|x| x.as_str())
                        .unwrap_or("tool")
                        .to_string();
                    let args = tc.get("args").map(|a| a.to_string()).unwrap_or_default();
                    let call_id = format!("call_{}_{}", id, i);
                    content.push(ContentBlock::ToolCall {
                        id: call_id,
                        name,
                        arguments: args,
                    });
                }
            }
            if let Some(resp) = v.get("content").and_then(|x| x.as_str()) {
                if !resp.trim().is_empty() {
                    content.push(ContentBlock::Text {
                        text: resp.to_string(),
                    });
                }
            }
            Some(Entry {
                kind: "message".into(),
                id,
                parent_id,
                ts,
                role: Some("assistant".into()),
                content,
                model: Some("gemini".into()),
                tool_name: None,
                tool_call_id: None,
                is_error: None,
                summary: None,
                name: None,
                label: None,
                labeled: None,
                body_ref: None,
            })
        }
        "GENERIC" => {
            let mut content = Vec::new();
            if let Some(text) = v.get("content").and_then(|x| x.as_str()) {
                if !text.is_empty() {
                    content.push(ContentBlock::Text {
                        text: text.to_string(),
                    });
                }
            }
            if let Some(media) = v.get("media").and_then(|x| x.as_array()) {
                for m in media {
                    let mime = m
                        .get("mime_type")
                        .and_then(|x| x.as_str())
                        .unwrap_or("image/png")
                        .to_string();
                    content.push(ContentBlock::Image { mime_type: mime });
                }
            }
            let is_error = v.get("status").and_then(|x| x.as_str()).map(|s| s == "ERROR");
            Some(Entry {
                kind: "message".into(),
                id,
                parent_id,
                ts,
                role: Some("toolResult".into()),
                content,
                model: None,
                tool_name: None,
                tool_call_id: None,
                is_error,
                summary: None,
                name: None,
                label: None,
                labeled: None,
                body_ref: None,
            })
        }
        "SYSTEM_MESSAGE" => {
            let content_text = v.get("content").and_then(|x| x.as_str()).unwrap_or("");
            let mut content = Vec::new();
            if !content_text.is_empty() {
                content.push(ContentBlock::Text {
                    text: content_text.to_string(),
                });
            }
            Some(Entry {
                kind: "message".into(),
                id,
                parent_id,
                ts,
                role: Some("system".into()),
                content,
                model: None,
                tool_name: None,
                tool_call_id: None,
                is_error: None,
                summary: Some("System Notification".into()),
                name: None,
                label: None,
                labeled: None,
                body_ref: None,
            })
        }
        "ERROR_MESSAGE" => {
            let err = v
                .get("error")
                .and_then(|x| x.as_str())
                .or_else(|| v.get("content").and_then(|x| x.as_str()))
                .unwrap_or("Error");
            Some(Entry {
                kind: "message".into(),
                id,
                parent_id,
                ts,
                role: Some("system".into()),
                content: vec![ContentBlock::Text {
                    text: err.to_string(),
                }],
                model: None,
                tool_name: None,
                tool_call_id: None,
                is_error: Some(true),
                summary: Some("Error".into()),
                name: None,
                label: None,
                labeled: None,
                body_ref: None,
            })
        }
        _ => Some(Entry {
            kind: kind.to_string(),
            id,
            parent_id,
            ts,
            role: None,
            content: vec![],
            model: None,
            tool_name: None,
            tool_call_id: None,
            is_error: None,
            summary: None,
            name: None,
            label: None,
            labeled: None,
            body_ref: None,
        }),
    }
}

/// Converts an Antigravity `transcript.jsonl` file into a temporary Pi Session v3
/// JSONL file so `pi --export` can render it into HTML, returning the conversation ID.
pub fn write_agy_as_pi_jsonl(session_path: &str, out_jsonl: &Path) -> Result<String, String> {
    use std::collections::VecDeque;
    use std::io::{BufRead, BufReader};

    let conv_id = conversation_id_from_path(session_path)
        .unwrap_or_else(|| "agy-session".to_string());
    let cwd = lookup_workspace_cwd(&conv_id).unwrap_or_default();

    let file = std::fs::File::open(session_path)
        .map_err(|e| format!("Failed to open AGY transcript {session_path}: {e}"))?;
    let reader = BufReader::new(file);

    let mut created_iso = String::new();
    let mut prev_id: Option<String> = None;
    let mut pending_tools: VecDeque<(String, String)> = VecDeque::new();
    let mut lines_out: Vec<String> = Vec::new();

    for line_res in reader.lines() {
        let Ok(line) = line_res else { break };
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(v) = serde_json::from_str::<Value>(trimmed) else {
            continue;
        };
        if created_iso.is_empty() {
            if let Some(ts) = v
                .get("created_at")
                .or_else(|| v.get("timestamp"))
                .and_then(Value::as_str)
            {
                created_iso = ts.to_string();
            }
        }
        let Some(mut entry) = parse_agy_step(&v) else {
            continue;
        };

        if entry.role.as_deref() == Some("assistant") {
            for block in &entry.content {
                if let ContentBlock::ToolCall { id, name, .. } = block {
                    pending_tools.push_back((id.clone(), name.clone()));
                }
            }
        } else if entry.role.as_deref() == Some("toolResult") {
            if let Some((call_id, tool_name)) = pending_tools.pop_front() {
                entry.tool_call_id = Some(call_id);
                entry.tool_name = Some(tool_name);
            }
        }

        let ts = entry.ts.clone().unwrap_or_default();
        let pi_entry: Option<Value> = match entry.role.as_deref() {
            Some("user") => {
                let blocks: Vec<Value> = entry
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::Text { text } => {
                            Some(serde_json::json!({ "type": "text", "text": text }))
                        }
                        _ => None,
                    })
                    .collect();
                if blocks.is_empty() {
                    None
                } else {
                    Some(serde_json::json!({
                        "type": "message",
                        "id": entry.id,
                        "parentId": prev_id,
                        "timestamp": ts,
                        "message": {
                            "role": "user",
                            "content": blocks,
                        }
                    }))
                }
            }
            Some("assistant") => {
                let blocks: Vec<Value> = entry
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::Thinking { thinking } => {
                            Some(serde_json::json!({ "type": "thinking", "thinking": thinking }))
                        }
                        ContentBlock::ToolCall { id, name, arguments } => {
                            let args_obj = serde_json::from_str::<Value>(arguments)
                                .ok()
                                .filter(|val| val.is_object())
                                .unwrap_or_else(|| serde_json::json!({ "raw": arguments }));
                            Some(serde_json::json!({
                                "type": "toolCall",
                                "id": id,
                                "name": name,
                                "arguments": args_obj,
                            }))
                        }
                        ContentBlock::Text { text } => {
                            Some(serde_json::json!({ "type": "text", "text": text }))
                        }
                        _ => None,
                    })
                    .collect();
                if blocks.is_empty() {
                    None
                } else {
                    let in_tok = v.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
                    let out_tok = v.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
                    let cache_tok = v
                        .get("cache_read_tokens")
                        .and_then(Value::as_u64)
                        .unwrap_or(0);
                    let model = v
                        .get("model")
                        .and_then(Value::as_str)
                        .or(entry.model.as_deref())
                        .unwrap_or("gemini");
                    Some(serde_json::json!({
                        "type": "message",
                        "id": entry.id,
                        "parentId": prev_id,
                        "timestamp": ts,
                        "message": {
                            "role": "assistant",
                            "provider": "google",
                            "model": model,
                            "content": blocks,
                            "usage": {
                                "input": in_tok,
                                "output": out_tok,
                                "cacheRead": cache_tok,
                                "cacheWrite": 0,
                                "totalTokens": in_tok + out_tok,
                            }
                        }
                    }))
                }
            }
            Some("toolResult") => {
                let blocks: Vec<Value> = entry
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::Text { text } => {
                            Some(serde_json::json!({ "type": "text", "text": text }))
                        }
                        ContentBlock::Image { mime_type } => {
                            Some(serde_json::json!({ "type": "text", "text": format!("[image: {mime_type}]") }))
                        }
                        _ => None,
                    })
                    .collect();
                Some(serde_json::json!({
                    "type": "message",
                    "id": entry.id,
                    "parentId": prev_id,
                    "timestamp": ts,
                    "message": {
                        "role": "toolResult",
                        "toolCallId": entry.tool_call_id.unwrap_or_default(),
                        "toolName": entry.tool_name.unwrap_or_else(|| "tool".into()),
                        "isError": entry.is_error.unwrap_or(false),
                        "content": blocks,
                    }
                }))
            }
            Some("system") => {
                let text: String = entry
                    .content
                    .iter()
                    .filter_map(|b| match b {
                        ContentBlock::Text { text } => Some(text.as_str()),
                        _ => None,
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                if text.trim().is_empty() {
                    None
                } else {
                    Some(serde_json::json!({
                        "type": "custom_message",
                        "id": entry.id,
                        "parentId": prev_id,
                        "timestamp": ts,
                        "customType": if entry.is_error == Some(true) { "error" } else { "system" },
                        "content": text,
                        "display": true,
                    }))
                }
            }
            _ => None,
        };

        if let Some(val) = pi_entry {
            prev_id = Some(entry.id);
            lines_out.push(
                serde_json::to_string(&val)
                    .map_err(|e| format!("Failed to serialize converted AGY step: {e}"))?,
            );
        }
    }

    let header = serde_json::json!({
        "type": "session",
        "version": 3,
        "id": conv_id,
        "timestamp": if created_iso.is_empty() { "1970-01-01T00:00:00Z" } else { &created_iso },
        "cwd": cwd,
    });
    let mut output = serde_json::to_string(&header)
        .map_err(|e| format!("Failed to serialize Pi session header: {e}"))?;
    output.push('\n');
    for line in &lines_out {
        output.push_str(line);
        output.push('\n');
    }
    std::fs::write(out_jsonl, output)
        .map_err(|e| format!("Failed to write temporary Pi JSONL {}: {e}", out_jsonl.display()))?;

    Ok(conv_id)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_clean_user_input() {
        let raw = "<USER_REQUEST>\n请仔细识别以下图片\n</USER_REQUEST>\n<ADDITIONAL_METADATA>\ntime\n</ADDITIONAL_METADATA>";
        assert_eq!(clean_user_input(raw), "请仔细识别以下图片");

        let plain = "Hello world";
        assert_eq!(clean_user_input(plain), "Hello world");
    }

    #[test]
    fn test_extract_workspace_path() {
        let json = r#"["file:///Users/wenliu/Code/python/quantnight"]"#;
        assert_eq!(
            extract_workspace_path(json),
            Some("/Users/wenliu/Code/python/quantnight".to_string())
        );

        let multi = r#"["file:///tmp/other", "file:///Users/wenliu/Code"]"#;
        assert_eq!(
            extract_workspace_path(multi),
            Some("/tmp/other".to_string())
        );

        assert_eq!(
            extract_workspace_path(r#"["file://remote/tmp/ignore", "file://localhost/tmp/%E4%B8%AD%20%2520/"]"#),
            Some("/tmp/中 %20".to_string())
        );
        assert_eq!(extract_workspace_path("[]"), None);
        assert_eq!(extract_workspace_path(""), None);
    }

    #[test]
    fn test_conversation_id_from_path() {
        let path = "/Users/wenliu/.gemini/antigravity-cli/brain/23e37d0e-07f8-45ce-a40c-5b2f8c61aec6/.system_generated/logs/transcript.jsonl";
        assert_eq!(
            conversation_id_from_path(path),
            Some("23e37d0e-07f8-45ce-a40c-5b2f8c61aec6".to_string())
        );
    }

    #[test]
    fn test_parse_agy_steps() {
        let user_val = serde_json::json!({
            "step_index": 0,
            "source": "USER_EXPLICIT",
            "type": "USER_INPUT",
            "created_at": "2026-11-01T00:31:16Z",
            "content": "<USER_REQUEST>\nFix this bug\n</USER_REQUEST>"
        });
        let e0 = parse_agy_step(&user_val).unwrap();
        assert_eq!(e0.id, "0");
        assert_eq!(e0.parent_id, None);
        assert_eq!(e0.role.as_deref(), Some("user"));
        assert_eq!(e0.content.len(), 1);
        if let ContentBlock::Text { text } = &e0.content[0] {
            assert_eq!(text, "Fix this bug");
        } else {
            panic!("Expected text block");
        }

        let model_val = serde_json::json!({
            "step_index": 1,
            "source": "MODEL",
            "type": "PLANNER_RESPONSE",
            "created_at": "2026-11-01T00:31:17Z",
            "thinking": "Let's read files",
            "tool_calls": [
                { "name": "read_file", "args": { "Path": "test.txt" } }
            ],
            "content": "Looking at files."
        });
        let e1 = parse_agy_step(&model_val).unwrap();
        assert_eq!(e1.id, "1");
        assert_eq!(e1.parent_id, None); // standalone parsing cannot know its predecessor
        assert_eq!(e1.role.as_deref(), Some("assistant"));
        assert_eq!(e1.content.len(), 3); // Thinking + ToolCall + Text
        if let ContentBlock::ToolCall { id, name, .. } = &e1.content[1] {
            assert_eq!(id, "call_1_0");
            assert_eq!(name, "read_file");
        } else {
            panic!("Expected ToolCall block");
        }

        let generic_val = serde_json::json!({
            "step_index": 2,
            "source": "MODEL",
            "type": "GENERIC",
            "created_at": "2026-11-01T00:31:18Z",
            "content": "File contents here",
            "status": "DONE"
        });
        let e2 = parse_agy_step(&generic_val).unwrap();
        assert_eq!(e2.id, "2");
        assert_eq!(e2.parent_id, None); // linked by the ordered transcript reader
        assert_eq!(e2.role.as_deref(), Some("toolResult"));
        assert_eq!(e2.is_error, Some(false));
    }

    #[test]
    fn test_real_or_synthetic_detail_page() {
        let sess_id = "23e37d0e-07f8-45ce-a40c-5b2f8c61aec6";
        let path = agy_dir()
            .join("brain")
            .join(sess_id)
            .join(".system_generated")
            .join("logs")
            .join("transcript.jsonl");

        if path.is_file() {
            let path_str = path.to_string_lossy().to_string();
            let detail = crate::sessions::detail::page(&path_str, Default::default())
                .expect("detail page should succeed");
            assert_eq!(detail.id, sess_id);
            assert!(!detail.entries.is_empty());
            assert!(detail.stats.token_count > 0);
            if let Some(page) = &detail.page {
                assert!(!page.tool_pairs.is_empty(), "Should have paired tool calls");
            }
        }
    }

    #[test]
    fn test_agy_tui_command_generation() {
        let fake_path = "/Users/test/.gemini/antigravity-cli/brain/c2ec9bfb-e49a-4d8e-842a-eb9bcbadba07/.system_generated/logs/transcript.jsonl";
        let res = build_agy_tui_command(fake_path);
        if resolve_agy_bin().is_some() {
            let (cwd, id, cmd) = res.expect("command should build when agy bin is present");
            assert_eq!(id, "c2ec9bfb-e49a-4d8e-842a-eb9bcbadba07");
            assert!(!cwd.is_empty());
            assert!(cmd.contains("--dangerously-skip-permissions"));
            assert!(cmd.contains("--conversation 'c2ec9bfb-e49a-4d8e-842a-eb9bcbadba07'"));
        }
    }

    #[test]
    fn test_write_agy_as_pi_jsonl() {
        let nanos = SystemTime::now()
            .duration_since(SystemTime::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!(
            "agy-export-test-{}-{nanos}",
            std::process::id()
        ));
        let conv_id = "11111111-2222-3333-4444-555555555555";
        let logs_dir = dir
            .join("brain")
            .join(conv_id)
            .join(".system_generated")
            .join("logs");
        std::fs::create_dir_all(&logs_dir).unwrap();
        let transcript = logs_dir.join("transcript.jsonl");
        let lines = [
            serde_json::json!({
                "step_index": 0,
                "type": "USER_INPUT",
                "created_at": "2026-11-01T00:31:16Z",
                "content": "<USER_REQUEST>\nFix this bug\n</USER_REQUEST>"
            }),
            serde_json::json!({
                "step_index": 1,
                "type": "PLANNER_RESPONSE",
                "created_at": "2026-11-01T00:31:17Z",
                "thinking": "Checking file",
                "tool_calls": [{ "name": "read_file", "args": { "Path": "test.txt" } }],
                "content": "Reading file.",
                "input_tokens": 100,
                "output_tokens": 25,
                "cache_read_tokens": 50
            }),
            serde_json::json!({
                "step_index": 2,
                "type": "CHECKPOINT",
                "created_at": "2026-11-01T00:31:17Z"
            }),
            serde_json::json!({
                "step_index": 3,
                "type": "GENERIC",
                "created_at": "2026-11-01T00:31:18Z",
                "content": "File body",
                "status": "DONE"
            }),
            serde_json::json!({
                "step_index": 4,
                "type": "SYSTEM_MESSAGE",
                "created_at": "2026-11-01T00:31:19Z",
                "content": "Note from system"
            }),
            serde_json::json!({
                "step_index": 5,
                "type": "ERROR_MESSAGE",
                "created_at": "2026-11-01T00:31:20Z",
                "error": "Something failed"
            }),
        ];
        let content = lines
            .iter()
            .map(|v| serde_json::to_string(v).unwrap())
            .collect::<Vec<_>>()
            .join("\n")
            + "\n";
        std::fs::write(&transcript, content).unwrap();

        let out_jsonl = dir.join("converted.jsonl");
        let out_id = write_agy_as_pi_jsonl(&transcript.to_string_lossy(), &out_jsonl)
            .expect("conversion should succeed");
        assert_eq!(out_id, conv_id);

        let parsed: Vec<Value> = std::fs::read_to_string(&out_jsonl)
            .unwrap()
            .lines()
            .map(|l| serde_json::from_str(l).unwrap())
            .collect();
        assert_eq!(parsed.len(), 6);
        assert_eq!(parsed[0]["type"], "session");
        assert_eq!(parsed[0]["version"], 3);
        assert_eq!(parsed[0]["id"], conv_id);
        assert_eq!(parsed[0]["timestamp"], "2026-11-01T00:31:16Z");

        assert_eq!(parsed[1]["parentId"], Value::Null);
        assert_eq!(parsed[1]["message"]["role"], "user");
        assert_eq!(parsed[1]["message"]["content"][0]["text"], "Fix this bug");

        assert_eq!(parsed[2]["parentId"], "0");
        assert_eq!(parsed[2]["message"]["role"], "assistant");
        assert_eq!(parsed[2]["message"]["content"][1]["type"], "toolCall");
        assert_eq!(parsed[2]["message"]["content"][1]["arguments"]["Path"], "test.txt");
        assert_eq!(parsed[2]["message"]["usage"]["input"], 100);
        assert_eq!(parsed[2]["message"]["usage"]["output"], 25);
        assert_eq!(parsed[2]["message"]["usage"]["cacheRead"], 50);

        // CHECKPOINT (step 2) is skipped without breaking parentId linkage
        assert_eq!(parsed[3]["id"], "3");
        assert_eq!(parsed[3]["parentId"], "1");
        assert_eq!(parsed[3]["message"]["role"], "toolResult");
        assert_eq!(parsed[3]["message"]["toolCallId"], "call_1_0");
        assert_eq!(parsed[3]["message"]["toolName"], "read_file");

        assert_eq!(parsed[4]["id"], "4");
        assert_eq!(parsed[4]["parentId"], "3");
        assert_eq!(parsed[4]["type"], "custom_message");
        assert_eq!(parsed[4]["customType"], "system");

        assert_eq!(parsed[5]["id"], "5");
        assert_eq!(parsed[5]["parentId"], "4");
        assert_eq!(parsed[5]["type"], "custom_message");
        assert_eq!(parsed[5]["customType"], "error");

        if let Some(pi_bin) = crate::sessions::resolve_pi_bin() {
            let out_html = dir.join("exported.html");
            let status = std::process::Command::new(&pi_bin)
                .arg("--export")
                .arg(&out_jsonl)
                .arg(&out_html)
                .env("PATH", crate::sessions::full_path())
                .output()
                .expect("pi --export should launch");
            assert!(
                status.status.success(),
                "pi --export failed: {}",
                String::from_utf8_lossy(&status.stderr)
            );
            let html = std::fs::read_to_string(&out_html).unwrap();
            let marker = "<script id=\"session-data\" type=\"application/json\">";
            let start = html.find(marker).expect("session-data script tag present") + marker.len();
            let end = start + html[start..].find("</script>").expect("closing script tag");
            let b64 = html[start..end].trim();
            let decoded = decode_base64_for_test(b64);
            let session_data: Value =
                serde_json::from_slice(&decoded).expect("decoded session-data should be JSON");
            assert_eq!(session_data["header"]["id"], conv_id);
            assert_eq!(session_data["leafId"], "5");
            assert_eq!(session_data["entries"].as_array().unwrap().len(), 5);
            let session_json_str = String::from_utf8(decoded).unwrap();
            assert!(session_json_str.contains("Fix this bug"));
            assert!(session_json_str.contains("Reading file."));
        }

        let _ = std::fs::remove_dir_all(&dir);
    }

    fn decode_base64_for_test(input: &str) -> Vec<u8> {
        let mut out = Vec::with_capacity(input.len() * 3 / 4);
        let mut buf: u32 = 0;
        let mut bits: u8 = 0;
        for b in input.bytes() {
            let val = match b {
                b'A'..=b'Z' => b - b'A',
                b'a'..=b'z' => b - b'a' + 26,
                b'0'..=b'9' => b - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                b'=' | b'\n' | b'\r' | b' ' | b'\t' => continue,
                other => panic!("unexpected base64 byte: {other}"),
            };
            buf = (buf << 6) | u32::from(val);
            bits += 6;
            if bits >= 8 {
                bits -= 8;
                out.push(((buf >> bits) & 0xff) as u8);
            }
        }
        out
    }
}

#[cfg(test)]
mod runtime_tests {
    use super::*;
    use std::sync::atomic::{AtomicU64, Ordering};

    // Every fixture owns a unique temp tree. No CLI, database, environment
    // mutation, real session files, or process inventory is needed by these tests.
    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            static NEXT: AtomicU64 = AtomicU64::new(0);
            let nonce = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos();
            let root = std::env::temp_dir().join(format!(
                "agy-runtime-{}-{nonce}-{}",
                std::process::id(),
                NEXT.fetch_add(1, Ordering::Relaxed)
            ));
            std::fs::create_dir(&root).unwrap();
            Self(root)
        }

        fn path(&self, id: &str) -> String {
            transcript_path(&self.0, id).to_string_lossy().into_owned()
        }

        fn transcript(&self, id: &str) {
            let path = transcript_path(&self.0, id);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "{}\n").unwrap();
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn summary(id: &str, cwd: &str, running: bool) -> AgySummary {
        AgySummary {
            conversation_id: id.into(),
            title: format!("Title {id}"),
            preview: "Preview".into(),
            step_count: 7,
            last_modified_time: "2026-10-01T12:34:56Z".into(),
            workspace_uris: serde_json::json!([format!("file://{cwd}")]).to_string(),
            not_fully_idle: running,
            ..Default::default()
        }
    }

    fn runtime(target: &str, attached: bool, dead: bool, pi_alive: Option<bool>) -> RmuxRuntime {
        RmuxRuntime {
            target: target.into(),
            attached,
            dead,
            pi_alive,
        }
    }

    #[test]
    fn session_runtime_matrix_preserves_busy_and_metadata() {
        let fixture = Fixture::new();
        let cwd = "/synthetic/workspace";
        let cases = [
            Some(runtime("agy:attached", true, false, Some(true))),
            Some(runtime("agy:detached", false, false, Some(true))),
            Some(runtime("agy:ended-shell", true, false, Some(false))),
            Some(runtime("agy:dead", false, true, Some(false))),
            Some(runtime("agy:unknown", true, false, None)),
            None,
        ];
        for (index, rt) in cases.iter().enumerate() {
            for busy in [false, true] {
                let id = format!("conversation-{index}-{busy}");
                fixture.transcript(&id);
                let s = summary(&id, cwd, busy);
                let mut rmux = HashMap::new();
                if let Some(rt) = rt {
                    rmux.insert(fixture.path(&id), rt.clone());
                }
                let sessions = build_agy_sessions(cwd, &[s.clone()], &fixture.0, &rmux);
                assert_eq!(sessions.len(), 1);
                let m = &sessions[0];
                assert_eq!(m.path, fixture.path(&id));
                assert_eq!(m.id, id);
                assert_eq!(m.cwd, cwd);
                assert_eq!(m.running, busy, "pane state must not override AGY busy");
                assert_eq!(m.in_rmux, rt.is_some());
                assert_eq!(m.rmux_target, rt.as_ref().map(|rt| rt.target.clone()));
                assert_eq!(m.rmux_attached, rt.as_ref().is_some_and(|rt| rt.attached));
                assert_eq!(m.rmux_dead, rt.as_ref().is_some_and(|rt| rt.dead));
                assert_eq!(m.rmux_pi_alive, rt.as_ref().and_then(|rt| rt.pi_alive));
                assert_eq!(m.name.as_deref(), Some(s.title.as_str()));
                assert_eq!(m.first_message.as_deref(), Some("Preview"));
                assert_eq!(m.message_count, 7);
                assert_eq!(m.created_iso, s.last_modified_time);
                assert_eq!(m.created_at, parse_agy_iso_epoch(&s.last_modified_time));
                assert!(m.updated_at > 0);
                assert_eq!(m.size, 3);
                assert_eq!(m.engine.as_deref(), Some("agy"));
                assert_eq!(m.model.as_deref(), Some("gemini"));
                assert!(!m.is_subagent && !m.sleeping && !m.interrupted && !m.term_alive);
                assert!(m.parent_session_id.is_none() && m.parent_session_path.is_none());

                let projects = build_agy_projects(&[s], &fixture.0, &rmux);
                assert_eq!(projects.len(), 1);
                assert_eq!(projects[0].running_count, usize::from(busy));
                let confirmed = rt
                    .as_ref()
                    .is_some_and(|rt| !rt.dead && rt.pi_alive == Some(true));
                assert_eq!(projects[0].rmux_count, usize::from(confirmed));
            }
        }
    }

    #[test]
    fn project_counts_include_inherited_children_but_not_unknown_or_dead_runtime() {
        let fixture = Fixture::new();
        let cwd = "/synthetic/project";
        let mut summaries = vec![
            summary("parent", cwd, false),
            summary("detached", cwd, true),
            summary("ended", cwd, true),
            summary("dead", cwd, true),
            summary("unknown", cwd, false),
            summary("unmapped", cwd, true),
            summary("child", cwd, true),
            summary("missing-transcript", cwd, true),
            summary("orphan", cwd, true),
            summary("other", "/synthetic/other", false),
        ];
        summaries[6].workspace_uris = "[]".into();
        summaries[6].parent_conversation_id = "parent".into();
        summaries[6].agent_name = "researcher".into();
        summaries[6].nesting_depth = 1;
        summaries[6].last_modified_time = "2026-10-02T12:34:56Z".into();
        summaries[8].workspace_uris = "[]".into();
        summaries[8].parent_conversation_id = "absent-parent".into();
        for s in &summaries {
            if s.conversation_id != "missing-transcript" {
                fixture.transcript(&s.conversation_id);
            }
        }
        let mut rmux = HashMap::new();
        for (id, attached, dead, alive) in [
            ("parent", true, false, Some(true)),
            ("detached", false, false, Some(true)),
            ("ended", false, false, Some(false)),
            // Even contradictory liveness must not count a dead pane.
            ("dead", false, true, Some(true)),
            ("unknown", false, false, None),
            ("child", false, false, Some(true)),
            ("missing-transcript", true, false, Some(true)),
            ("orphan", true, false, Some(true)),
            ("other", true, false, Some(true)),
        ] {
            rmux.insert(
                fixture.path(id),
                runtime(&format!("agy:{id}"), attached, dead, alive),
            );
        }
        let projects = build_agy_projects(&summaries, &fixture.0, &rmux);
        assert_eq!(projects.len(), 2);
        let p = projects.iter().find(|p| p.cwd == cwd).unwrap();
        assert_eq!(p.key, crate::sessions::encode_dir_name(cwd));
        assert_eq!(p.session_count, 6);
        assert_eq!(p.subagent_count, 1);
        assert_eq!(p.running_count, 5);
        assert_eq!(p.rmux_count, 3);
        assert_eq!(p.term_count, 0);
        assert_eq!(
            p.updated_at,
            parse_agy_iso_epoch(&summaries[6].last_modified_time)
        );
        let other = projects
            .iter()
            .find(|p| p.cwd == "/synthetic/other")
            .unwrap();
        assert_eq!(
            (
                other.session_count,
                other.subagent_count,
                other.running_count,
                other.rmux_count
            ),
            (1, 0, 0, 1)
        );

        let sessions = build_agy_sessions(&format!("{cwd}/"), &summaries, &fixture.0, &rmux);
        assert_eq!(sessions.len(), 7);
        let child = sessions.iter().find(|s| s.id == "child").unwrap();
        assert_eq!(child.cwd, cwd);
        assert!(child.is_subagent && child.running && child.in_rmux);
        assert_eq!(child.parent_session_id.as_deref(), Some("parent"));
        assert_eq!(
            child.parent_session_path.as_deref(),
            Some(fixture.path("parent").as_str())
        );
        assert_eq!(child.task_id.as_deref(), Some("researcher"));
        assert_eq!(child.rmux_target.as_deref(), Some("agy:child"));
        assert!(
            !child.rmux_attached,
            "child must not inherit parent pane state"
        );
    }

    #[test]
    fn runtime_ownership_requires_exact_transcript_path_not_cwd_id_or_parent() {
        let fixture = Fixture::new();
        let other_root = Fixture::new();
        let cwd = "/synthetic/shared";
        let parent = summary("parent", cwd, false);
        let mut child = summary("child", cwd, true);
        child.workspace_uris = "[]".into();
        child.parent_conversation_id = parent.conversation_id.clone();
        let sibling = summary("sibling", cwd, true);
        let summaries = [parent, child, sibling];
        for s in &summaries {
            fixture.transcript(&s.conversation_id);
            other_root.transcript(&s.conversation_id);
        }
        let live = runtime("agy:not-the-child", true, false, Some(true));
        let mut rmux = HashMap::from([
            (fixture.path("parent"), live.clone()),
            (other_root.path("child"), live.clone()),
            (cwd.to_string(), live.clone()),
            ("child".to_string(), live.clone()),
            (format!("{}/", fixture.path("child")), live),
        ]);
        let sessions = build_agy_sessions(cwd, &summaries, &fixture.0, &rmux);
        assert_eq!(sessions.len(), 3);
        assert!(sessions[0].in_rmux);
        for s in &sessions[1..] {
            assert!(s.running);
            assert!(!s.in_rmux && !s.rmux_attached && !s.rmux_dead && !s.term_alive);
            assert!(s.rmux_target.is_none() && s.rmux_pi_alive.is_none());
        }
        let projects = build_agy_projects(&summaries, &fixture.0, &rmux);
        assert_eq!(projects[0].rmux_count, 1);
        assert_eq!(projects[0].running_count, 2);

        rmux.insert(
            fixture.path("child"),
            runtime("agy:exact-child", false, false, Some(false)),
        );
        let sessions = build_agy_sessions(cwd, &summaries, &fixture.0, &rmux);
        assert!(sessions[1].in_rmux && sessions[1].running);
        assert_eq!(sessions[1].rmux_target.as_deref(), Some("agy:exact-child"));
        assert_eq!(sessions[1].rmux_pi_alive, Some(false));
        assert_eq!(
            build_agy_projects(&summaries, &fixture.0, &rmux)[0].rmux_count,
            1
        );
    }

    #[test]
    fn empty_and_missing_transcripts_stay_absent() {
        let fixture = Fixture::new();
        let rmux = HashMap::new();
        assert!(build_agy_projects(&[], &fixture.0, &rmux).is_empty());
        assert!(build_agy_sessions("/synthetic", &[], &fixture.0, &rmux).is_empty());
        let summaries = [summary("missing", "/synthetic", true)];
        assert!(build_agy_projects(&summaries, &fixture.0, &rmux).is_empty());
        assert!(build_agy_sessions("/synthetic", &summaries, &fixture.0, &rmux).is_empty());
    }
}

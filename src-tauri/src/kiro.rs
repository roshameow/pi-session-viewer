//! Read-only Kiro CLI (local) transcripts. There is no project or session migration:
//! match the recorded absolute workspace, never decode a directory hash.
use crate::sessions::{parse_iso_ts, ContentBlock, Entry, Project, SessionMeta};
use serde_json::Value;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

const HEADER_LIMIT: u64 = 512 * 1024;
const TRANSCRIPT: &str = "messages.jsonl";

#[cfg(test)]
#[path = "kiro_tests.rs"]
mod tests;

// Tests opt in per thread; a routine test run must not enumerate the user's sessions.
#[cfg(test)]
thread_local! {
    static TEST_ROOT: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

fn root() -> Option<PathBuf> {
    #[cfg(test)]
    return TEST_ROOT.with(|r| r.borrow().clone());
    #[cfg(not(test))]
    std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".kiro/sessions"))
}

fn session_id(id: &str) -> bool {
    id.strip_prefix("sess_").is_some_and(|s| {
        s.len() == 36
            && s.bytes().enumerate().all(|(i, b)| {
                if matches!(i, 8 | 13 | 18 | 23) {
                    b == b'-'
                } else {
                    b.is_ascii_hexdigit()
                }
            })
    })
}

fn workspace_hash(s: &str) -> bool {
    s.len() == 16 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn directory(p: &Path) -> bool {
    p.symlink_metadata().is_ok_and(|m| m.is_dir())
}

#[derive(Hash)]
pub(crate) struct Header {
    pub id: String,
    pub cwd: String,
    pub created: String,
    pub model: Option<String>,
    title: Option<String>,
}

fn header(root: &Path, path: &Path) -> Option<Header> {
    let dir = path.parent()?;
    let group = dir.parent()?;
    let hash = group.file_name()?.to_str()?;
    let id = dir.file_name()?.to_str()?;
    if path.file_name()? != TRANSCRIPT
        || group.parent()? != root
        || !workspace_hash(hash)
        || !session_id(id)
        || !directory(group)
        || !directory(dir)
        || !path.symlink_metadata().ok()?.is_file()
    {
        return None;
    }
    let file = dir.join("session.json");
    let md = file.symlink_metadata().ok()?;
    if !md.is_file() || md.len() > HEADER_LIMIT {
        return None;
    }
    let mut bytes = Vec::new();
    fs::File::open(file)
        .ok()?
        .take(HEADER_LIMIT + 1)
        .read_to_end(&mut bytes)
        .ok()?;
    if bytes.len() as u64 > HEADER_LIMIT {
        return None;
    }
    let v: Value = serde_json::from_slice(&bytes).ok()?;
    if v.get("id")?.as_str()? != id {
        return None;
    }
    let workspace = v
        .pointer("/workspacePaths/0")
        .or_else(|| v.pointer("/rootPaths/0"))?
        .as_str()?;
    let path = Path::new(workspace);
    if !path.is_absolute()
        || workspace.len() > 4096
        || workspace.contains('\0')
        || path
            .components()
            .any(|c| c == std::path::Component::ParentDir)
    {
        return None;
    }
    let field = |name: &str, max| {
        v.get(name)?
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .map(|s| s.chars().take(max).collect::<String>())
    };
    Some(Header {
        id: id.into(),
        cwd: workspace.into(),
        created: field("createdAt", 64).unwrap_or_default(),
        model: field("modelId", 128),
        title: field("title", 256),
    })
}

// Both paths matter: an alias must not let a Kiro log masquerade as a Pi
// session, nor redirect our sidecar reader outside the local session root.
pub(crate) fn is_local_log(path: &Path) -> bool {
    let Some(root) = root() else { return false };
    path.starts_with(&root) || path.canonicalize().is_ok_and(|p| p.starts_with(&root))
}

pub(crate) fn reject_action(path: &str) -> Result<(), String> {
    if is_local_log(Path::new(path)) {
        return Err("Kiro CLI history is read-only.".into());
    }
    Ok(())
}

pub(crate) fn detail_header(input: &Path, canonical: &Path) -> Result<Option<Header>, String> {
    let Some(root) = root() else { return Ok(None) };
    if !input.starts_with(&root) && !canonical.starts_with(&root) {
        return Ok(None);
    }
    let invalid = "Invalid or unavailable local Kiro CLI transcript";
    if crate::remote::current_host().is_some() || input != canonical || !directory(&root) {
        return Err(invalid.into());
    }
    header(&root, canonical)
        .map(Some)
        .ok_or_else(|| invalid.into())
}

// Only read the small sidecar and stat the log. History is indexed on selection.
fn inventory(mut visit: impl FnMut(Header, PathBuf, u64, i64)) {
    let Some(root) = root().filter(|p| directory(p)) else {
        return;
    };
    let Ok(groups) = fs::read_dir(&root) else {
        return;
    };
    for group in groups.flatten() {
        if !group.file_name().to_str().is_some_and(workspace_hash)
            || !group.file_type().is_ok_and(|t| t.is_dir())
        {
            continue;
        }
        let Ok(dirs) = fs::read_dir(group.path()) else {
            continue;
        };
        for dir in dirs.flatten() {
            if !dir.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let path = dir.path().join(TRANSCRIPT);
            let Some(h) = header(&root, &path) else {
                continue;
            };
            let Ok(md) = path.symlink_metadata() else {
                continue;
            };
            if !md.is_file() || md.len() == 0 {
                continue;
            }
            let updated = md
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs() as i64)
                .unwrap_or_default();
            visit(h, path, md.len(), updated);
        }
    }
}

pub(crate) fn count_existing(projects: &mut [Project]) {
    inventory(|h, _, _, updated| {
        if let Some(p) = projects
            .iter_mut()
            .find(|p| Path::new(&p.cwd) == Path::new(&h.cwd))
        {
            p.session_count += 1;
            p.updated_at = p.updated_at.max(updated);
        }
    });
}

pub(crate) fn append_existing(rows: &mut Vec<SessionMeta>) {
    // Do not invent projects, or guess from a lossy '--a-b--' directory name.
    let workspaces: std::collections::HashSet<_> = rows
        .iter()
        .filter(|s| !s.is_subagent && !s.cwd.is_empty())
        .map(|s| Path::new(&s.cwd))
        .collect();
    if workspaces.is_empty() {
        return;
    }
    let mut matched = Vec::new();
    inventory(|h, path, size, updated_at| {
        if !workspaces.contains(Path::new(&h.cwd)) {
            return;
        }
        matched.push(SessionMeta {
            path: path.to_string_lossy().into_owned(),
            name: Some(h.title.unwrap_or_else(|| h.id.clone())),
            id: h.id,
            cwd: h.cwd,
            model: h.model,
            first_message: None,
            last_message: None,
            created_at: parse_iso_ts(&h.created).unwrap_or(updated_at),
            created_iso: h.created,
            updated_at,
            size,
            engine: Some("kiro".into()),
            is_subagent: false,
            task_id: None,
            task_ids: Vec::new(),
            fork: None,
            parent_session_id: None,
            parent_session_path: None,
            message_count: 0,
            running: false,
            sleeping: false,
            interrupted: false,
            in_rmux: false,
            rmux_target: None,
            rmux_attached: false,
            rmux_pi_alive: None,
            rmux_dead: false,
            term_alive: false,
        });
    });
    rows.extend(matched);
}

pub(crate) fn parse_entry(v: &Value) -> Option<Entry> {
    let p = v.get("payload")?;
    let text = || p.get("content")?.as_str().map(str::to_owned);
    let tool_id = || {
        p.get("toolCallId")?
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
    };
    let mut tool_call_id = None;
    let mut is_error = None;
    let (role, block) = match p.get("type")?.as_str() {
        Some("user") => ("user", ContentBlock::Text { text: text()? }),
        Some("assistant") => {
            let block = match p.get("operationType").and_then(Value::as_str) {
                Some("Reasoning") => ContentBlock::Thinking { thinking: text()? },
                Some("Say") | None => ContentBlock::Text { text: text()? },
                _ => return None,
            };
            ("assistant", block)
        }
        Some("tool_call") => (
            "assistant",
            ContentBlock::ToolCall {
                id: tool_id()?,
                name: p.get("toolName")?.as_str()?.to_owned(),
                arguments: p.get("args").map(Value::to_string).unwrap_or_default(),
            },
        ),
        Some("tool_result") => {
            tool_call_id = Some(tool_id()?);
            is_error = p.get("success").and_then(Value::as_bool).map(|ok| !ok);
            ("toolResult", ContentBlock::Text { text: text()? })
        }
        // Turn bookkeeping, steering files, agent notes and usage in credits
        // are not chat messages or Pi token/cost counters.
        _ => return None,
    };
    Some(Entry {
        id: v.get("id")?.as_str().filter(|s| !s.is_empty())?.into(),
        ts: v
            .get("timestamp")
            .and_then(Value::as_str)
            .map(str::to_owned),
        kind: "message".into(),
        role: Some(role.into()),
        content: vec![block],
        tool_call_id,
        is_error,
        parent_id: None,
        model: None,
        tool_name: None,
        summary: None,
        name: None,
        label: None,
        body_ref: None,
        labeled: None,
    })
}

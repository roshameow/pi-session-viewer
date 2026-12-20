//! Session discovery + JSONL parsing for pi coding agent sessions.
//!
//! Session files live in `~/.pi/agent/sessions/--<cwd-encoded>--/<ts>_<uuid>.jsonl`
//! (format documented in pi's docs/session-format.md). Subagent mirror files from
//! the pi-subagent-durable extension live in the same dir, named
//! `<ts>_subagent-task-<taskId>.jsonl`. Their header `id` is the child's UUID,
//! shared with its canonical session; controller and context source can differ.

use serde::Serialize;
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};

pub(crate) mod runtime;
pub use runtime::RmuxRuntime;
use runtime::{apply_rmux_runtime, runtime_rank, RmuxSessionCount};

// ---------------------------------------------------------------------------
// Global running-session registry (written by agent.rs, read by sessions.rs)
// ---------------------------------------------------------------------------

static RUNNING: OnceLock<Mutex<HashSet<String>>> = OnceLock::new();

pub fn running_set() -> &'static Mutex<HashSet<String>> {
    RUNNING.get_or_init(|| Mutex::new(HashSet::new()))
}

pub fn mark_running(path: &str) {
    if let Ok(mut s) = running_set().lock() {
        s.insert(path.to_string());
    }
}

pub fn unmark_running(path: &str) {
    if let Ok(mut s) = running_set().lock() {
        s.remove(path);
    }
}

// ---------------------------------------------------------------------------
// Paths
// ---------------------------------------------------------------------------

pub fn pi_agent_dir() -> PathBuf {
    // 远程源:所有读取指向同步缓存(~/.pi/remote/<host>/agent)
    if let Some(h) = crate::remote::current_host() {
        return crate::remote::remote_agent_dir(&h);
    }
    if let Ok(d) = std::env::var("PI_CODING_AGENT_DIR") {
        return PathBuf::from(d);
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    PathBuf::from(home).join(".pi").join("agent")
}

pub fn sessions_dir() -> PathBuf {
    // 远程时忽略 PI_CODING_AGENT_SESSION_DIR(那是本机环境的覆盖)
    if crate::remote::current_host().is_some() {
        return pi_agent_dir().join("sessions");
    }
    if let Ok(d) = std::env::var("PI_CODING_AGENT_SESSION_DIR") {
        return PathBuf::from(d);
    }
    pi_agent_dir().join("sessions")
}

// Scope process/location caches to their source and captured snapshots. A remote
// PID can equal a local PID; neither that identity nor a 2s cache is transferable.
#[derive(Clone, PartialEq, Eq)]
struct InventorySource {
    root: PathBuf,
    sessions: PathBuf,
    remote: bool,
    ps: Option<(std::time::SystemTime, u64)>,
    rmux: Option<(std::time::SystemTime, u64)>,
}
fn snapshot_stamp(path: &Path) -> Option<(std::time::SystemTime, u64)> {
    let md = fs::metadata(path).ok()?;
    Some((md.modified().ok()?, md.len()))
}
fn inventory_source() -> InventorySource {
    let root = pi_agent_dir();
    let remote = crate::remote::current_host().is_some();
    InventorySource {
        sessions: sessions_dir(),
        ps: remote.then(|| snapshot_stamp(&root.join("ps_snapshot.txt"))).flatten(),
        rmux: remote.then(|| snapshot_stamp(&root.join("rmux_snapshot.txt"))).flatten(),
        root, remote,
    }
}
fn inventory_command(name: &str) -> std::process::Command {
    // Only isolated test children set this; never changes production binaries.
    #[cfg(test)]
    if let Some(dir) = std::env::var_os("PI_VIEWER_TEST_COMMAND_DIR") {
        return std::process::Command::new(PathBuf::from(dir).join(name));
    }
    std::process::Command::new(name)
}

pub fn resolve_pi_bin() -> Option<String> {
    if let Ok(b) = std::env::var("PI_CODING_AGENT_BIN") {
        if !b.is_empty() {
            return Some(b);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    for cand in [
        "/opt/homebrew/bin/pi",
        "/usr/local/bin/pi",
        &format!("{home}/.local/bin/pi"),
        "/usr/bin/pi",
    ] {
        if Path::new(cand).is_file() {
            return Some(cand.to_string());
        }
    }
    // last resort: PATH lookup
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(':') {
            let p = Path::new(dir).join("pi");
            if p.is_file() {
                return Some(p.to_string_lossy().to_string());
            }
        }
    }
    None
}

// ---------------------------------------------------------------------------
// Data model (serialized to the frontend)
// ---------------------------------------------------------------------------

const RUNNING_FRESH_SECS: u64 = 60;

/// A main pi session is running if it was written recently (pi appends to the
/// session JSONL while a turn executes in the terminal).
fn session_file_running(path: &Path) -> bool {
    let Ok(md) = fs::metadata(path) else { return false };
    let Ok(mt) = md.modified() else { return false };
    let Ok(now) = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH) else {
        return false;
    };
    let Ok(mtime) = mt.duration_since(std::time::UNIX_EPOCH) else { return false };
    now.saturating_sub(mtime).as_secs() < RUNNING_FRESH_SECS
}

// A transcript is not a streaming heartbeat: Pi persists at message_end.
// Only extend a pending turn beyond freshness when this exact Pi is alive.
// This is a compatibility inference, not a read of the SDK's isStreaming.
fn message_turn_pending(v: &Value) -> Option<bool> {
    if v.get("type")?.as_str()? != "message" { return None; }
    let m = v.get("message")?;
    match m.get("role")?.as_str()? {
        "user" | "toolResult" => Some(true),
        "assistant" => Some(match m.get("stopReason").and_then(Value::as_str) {
            Some("error" | "aborted" | "stop" | "length") => false,
            Some("toolUse") => true,
            _ => m.get("content").and_then(Value::as_array)
                .is_some_and(|blocks| blocks.iter().any(|b| b.get("type").and_then(Value::as_str) == Some("toolCall"))),
        }),
        _ => None,
    }
}

#[allow(dead_code)]
fn session_turn_pending(path: &Path) -> Option<bool> {
    let md = fmetadata(path)?;
    session_turn_pending_with_md(path, &md)
}

fn session_turn_pending_with_md(path: &Path, md: &Fmeta) -> Option<bool> {
    use std::io::{Read, Seek, SeekFrom};
    type Cache = HashMap<String, (i64, u64, Option<bool>)>;
    static CACHE: OnceLock<Mutex<Cache>> = OnceLock::new();
    let key = path.to_string_lossy().into_owned();
    {
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
        if let Some((mtime, size, pending)) = cache.get(&key) {
            if *mtime == md.mtime && *size == md.size { return *pending; }
        }
    }
    let pending = (|| {
        let mut file = fs::File::open(path).ok()?;
        let start = md.size.saturating_sub(256 * 1024);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut data = Vec::new();
        file.read_to_end(&mut data).ok()?;
        let text = String::from_utf8_lossy(&data);
        // The first line may be clipped; never mistake that fragment for a
        // message. Later malformed/partial records are unknown, not idle.
        let text = if start > 0 { text.split_once('\n')?.1 } else { &text };
        for line in text.lines().rev().filter(|line| !line.trim().is_empty()) {
            let v: Value = serde_json::from_str(line).ok()?;
            if let Some(pending) = message_turn_pending(&v) { return Some(pending); }
        }
        None
    })();
    let mut cache = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if cache.len() > 4096 { cache.clear(); }
    cache.insert(key, (md.mtime, md.size, pending));
    pending
}

fn inferred_main_running(live: Option<bool>, pending: Option<bool>, fresh: bool) -> bool {
    match live {
        Some(false) => false,
        Some(true) => pending.unwrap_or(fresh),
        None => fresh && pending != Some(false),
    }
}

fn main_file_running(path: &Path, map: &HashMap<String, RmuxRuntime>) -> bool {
    // Targeted callers preserve the old lazy registry lookup for non-rmux paths.
    let paths = if map.contains_key(path.to_string_lossy().as_ref()) {
        HashSet::new()
    } else {
        runtime_registry().values().map(|e| e.session_path.clone()).collect()
    };
    main_file_running_with_paths(path, map, &paths)
}

fn main_file_running_with_paths(
    path: &Path, map: &HashMap<String, RmuxRuntime>, registered_paths: &HashSet<String>,
) -> bool {
    let Some(md) = fmetadata(path) else { return false; };
    main_file_running_with_md(path, &md, map, registered_paths)
}

fn main_file_running_with_md(
    path: &Path, md: &Fmeta, map: &HashMap<String, RmuxRuntime>, registered_paths: &HashSet<String>,
) -> bool {
    let key = path.to_string_lossy();
    let live = map.get(key.as_ref()).map(|rt| rt.pi_alive)
        .unwrap_or_else(|| registered_paths.contains(key.as_ref()).then_some(true));
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let fresh = md.mtime >= 0 && now.saturating_sub(md.mtime) < RUNNING_FRESH_SECS as i64;
    if live == Some(false) || (live.is_none() && !fresh) { return false; }
    inferred_main_running(live, session_turn_pending_with_md(path, md), fresh)
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Project {
    pub key: String,          // encoded dir name
    pub cwd: String,          // real cwd from a session header (best effort)
    pub session_count: usize,
    pub subagent_count: usize,
    pub updated_at: i64,      // latest file mtime (secs)
    pub running_count: usize, // running main sessions + running subagents
    pub rmux_count: usize,    // distinct identity-proven live agents in non-dead rmux panes
    pub term_count: usize,    // main sessions actively running in a terminal window
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionMeta {
    pub path: String,
    pub id: String,
    pub cwd: String,
    pub name: Option<String>,
    pub first_message: Option<String>,
    pub last_message: Option<String>,
    pub created_iso: String,
    pub created_at: i64,      // epoch secs from header timestamp
    pub updated_at: i64,      // file mtime (secs)
    pub model: Option<String>,
    pub is_subagent: bool,
    pub task_id: Option<String>,
    pub task_ids: Vec<String>, // unique attempt aliases, same suffix convention as task_id
    pub fork: Option<ForkInfo>,
    pub parent_session_id: Option<String>, // explicit durable parent UUID, when unambiguous
    pub parent_session_path: Option<String>, // canonical explicit parent, or legacy text match
    pub message_count: usize,
    pub running: bool,
    pub sleeping: bool,   // process alive, waiting on a bash sleep
    pub interrupted: bool, // process dead + no terminal event, resumable
    pub in_rmux: bool,
    pub rmux_target: Option<String>, // e.g. "pi-Users-...:s<id8>"
    pub rmux_attached: bool, // a terminal client is attached to the rmux session
    pub rmux_pi_alive: Option<bool>, // legacy IPC name: Pi/AGY identity evidence; None = location only
    pub rmux_dead: bool,     // rmux window kept by remain-on-exit, pane process exited
    pub term_alive: bool,    // an alive pi process runs this session in a terminal window
    pub size: u64,
    #[serde(default)]
    pub engine: Option<String>,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ForkInfo {
    pub task_id: String,
    pub parent_session_id: String,
    pub source_session_id: String,
    pub source_entry_id: Option<String>,
    pub source_task_id: Option<String>,
    pub inherited_entry_count: usize,
}

impl ForkInfo {
    // Only contiguous model-facing messages are inherited. Never trust a
    // damaged count past the first run marker (or any other non-message).
    fn inherited(&mut self, n: usize, kind: &str) -> bool {
        if kind != "message" {
            self.inherited_entry_count = self.inherited_entry_count.min(n);
        }
        n < self.inherited_entry_count
    }
}

fn durable_task_suffix(value: &str) -> Option<&str> {
    let suffix = value.strip_prefix("task-")?;
    let (time, code) = suffix.split_once('-')?;
    let valid = |s: &str| !s.is_empty() && s.bytes().all(|b| b.is_ascii_alphanumeric());
    (value.len() <= 256 && valid(time) && valid(code)).then_some(suffix)
}

// IDs are opaque. Never resolve parentSession (a path on the originating
// machine), and never treat the source of inherited context as the owner.
pub fn parse_fork(header: &Value) -> Option<ForkInfo> {
    fn id(v: &Value) -> Option<&str> {
        v.as_str().filter(|s| !s.is_empty() && !s.starts_with('.') && s.len() <= 256
            && s.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')))
    }
    fn task(v: &Value) -> Option<String> {
        let value = v.as_str()?;
        durable_task_suffix(value)?;
        Some(value.to_owned())
    }
    let fork = header.get("subagentFork")?;
    let child = id(header.get("id")?)?;
    let parent = id(fork.get("parentSessionId")?)?;
    let source = id(fork.get("sourceSessionId")?)?;
    let count = usize::try_from(fork.get("inheritedEntryCount")?.as_u64()?).ok()?;
    if header.get("type")?.as_str()? != "session" || fork.get("version")?.as_u64()? != 1
        || id(fork.get("childId")?)? != child || parent == child || source == child || count == 0 {
        return None;
    }
    Some(ForkInfo {
        task_id: task(fork.get("taskId")?)?,
        parent_session_id: parent.to_owned(),
        source_session_id: source.to_owned(),
        source_entry_id: match fork.get("sourceEntryId") {
            None | Some(Value::Null) => None,
            Some(v) => Some(id(v)?.to_owned()),
        },
        source_task_id: match fork.get("sourceTaskId") {
            None | Some(Value::Null) => None,
            Some(v) => Some(task(v)?),
        },
        inherited_entry_count: count,
    })
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FirstRequest {
    pub input: u64,
    pub cache_read: u64,
    pub cache_write: u64,
}

pub fn first_request(usage: &Value) -> Option<FirstRequest> {
    // An unreported cache counter is not evidence of a zero-cache request.
    let input = usage.get("input")?.as_u64()?;
    let cache_read = usage.get("cacheRead")?.as_u64()?;
    let cache_write = usage.get("cacheWrite").map_or(Some(0), Value::as_u64)?;
    (input > 0 || cache_read > 0 || cache_write > 0).then_some(FirstRequest {
        input, cache_read, cache_write,
    })
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub first_request: Option<FirstRequest>,
    pub token_count: u64,
    pub message_count: usize,
    pub model: Option<String>,
    pub provider: Option<String>,
    pub thinking_level: Option<String>,
    pub context_tokens: Option<u64>,
    pub context_limit: Option<u64>,
    pub cost_total: f64,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase", tag = "kind")]
pub enum ContentBlock {
    Text { text: String },
    Thinking { thinking: String },
    ToolCall { id: String, name: String, arguments: String },
    Bash { command: String, output: String, exit_code: Option<i64>, truncated: bool },
    Image { mime_type: String },
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub body_ref: Option<detail::BodyRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub labeled: Option<bool>,
    pub kind: String,           // message | model_change | thinking_level_change | compaction | branch_summary | custom_message | label | session_info
    pub id: String,
    pub parent_id: Option<String>,
    pub ts: Option<String>,
    pub role: Option<String>,   // user | assistant | toolResult | bashExecution | ...
    pub content: Vec<ContentBlock>,
    pub model: Option<String>,
    pub tool_name: Option<String>,
    pub tool_call_id: Option<String>,
    pub is_error: Option<bool>,
    pub summary: Option<String>,
    pub name: Option<String>,
    pub label: Option<String>,
}

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct SessionDetail {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub page: Option<detail::PageMeta>,
    pub id: String,
    pub cwd: String,
    pub created_iso: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub engine: Option<String>,
    pub task_id: Option<String>,
    pub fork: Option<ForkInfo>,
    pub stats: Stats,
    pub entries: Vec<Entry>,
    pub active: Vec<usize>, // indices of the active branch, root -> leaf
    pub size: u64,          // session file size — lets the frontend skip refetch
    pub updated_at: i64,    // session file mtime (secs) — ditto
}

// ---------------------------------------------------------------------------
// Encoding helpers
// ---------------------------------------------------------------------------

pub fn decode_dir_name(dir: &str) -> String {
    // "--Users-<user>--" -> "/Users/<user>" (best effort; header cwd is authoritative)
    let inner = dir.trim_start_matches('-').trim_end_matches('-');
    if inner.is_empty() {
        return String::new();
    }
    format!("/{}", inner.replace('-', "/"))
}

/// "/Users/a/b" -> "--Users-a-b--" (mirror of decode; pi's session dir naming).
pub fn encode_dir_name(cwd: &str) -> String {
    format!("--{}--", cwd.trim_start_matches('/').replace('/', "-"))
}

/// Parse `YYYY-MM-DDTHH:MM:SS(.mmm)Z` -> epoch secs (std only).
pub(crate) fn parse_iso_ts(s: &str) -> Option<i64> {
    let s = s.trim().trim_end_matches('Z');
    if s.is_empty() {
        return None;
    }
    // numeric epoch fallback
    if let Ok(n) = s.parse::<i64>() {
        if n > 10_000_000_000 {
            return Some(n / 1000);
        }
        return Some(n);
    }
    let parts: Vec<&str> = s.split('T').collect();
    if parts.len() != 2 {
        return None;
    }
    let date: Vec<&str> = parts[0].split('-').collect();
    if date.len() != 3 {
        return None;
    }
    let year: i64 = date[0].parse().ok()?;
    let month: i64 = date[1].parse().ok()?;
    let day: i64 = date[2].parse().ok()?;
    let time: Vec<&str> = parts[1].split(':').collect();
    if time.len() != 3 {
        return None;
    }
    let hour: i64 = time[0].parse().ok()?;
    let min: i64 = time[1].parse().ok()?;
    let sec: f64 = time[2].parse().ok()?;
    // days from civil (Howard Hinnant's algorithm)
    let y = if month <= 2 { year - 1 } else { year };
    let era = if y >= 0 { y } else { y - 399 } / 400;
    let yoe = y - era * 400;
    let mp = (month + 9) % 12;
    let doy = (153 * mp + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146097 + doe - 719468;
    Some(days * 86400 + hour * 3600 + min * 60 + sec as i64)
}

fn task_id_from_filename(name: &str) -> Option<String> {
    // 2026-08-04T03-37-30-125Z_subagent-task-msmmchn4-kml1.jsonl
    let base = name.strip_suffix(".jsonl").unwrap_or(name);
    base.split("subagent-task-").nth(1).map(|s| s.to_string())
}

// ---------------------------------------------------------------------------
// Listing
// ---------------------------------------------------------------------------

/// 目录指纹:所有会话文件 + agent-log 的文件名、mtime 和大小。会话写入/新会话/子代理
/// 活动都会触发变化;纯进程状态变化(attach/detach)由 TTL 兜底。
fn agent_state_fingerprint() -> (u64, u64) {
    #[cfg(test)] switching_tests::record("fingerprint");
    (
        tree_fingerprint(&sessions_dir()),
        tree_fingerprint(&pi_agent_dir().join("agent-logs")),
    )
}

pub fn list_projects() -> Vec<Project> {
    // 结果级缓存:10s 轮询 + 窗口聚焦都会调 list_projects,全量扫描
    // (ps/rmux/lsof 子进程 + 每个会话文件头部读取)在 470+ 会话的项目上要
    // 6-8s。目录指纹不变(会话文件/agent-log 无新写入)且 12s 内就复用结果;
    // 指纹变化(有会话在写)时重新扫描。进程状态(attach/detach)最多滞后 12s。
    type PjCache = Option<(std::time::Instant, InventorySource, (u64, u64), Vec<Project>)>;
    static PJ_CACHE: OnceLock<Mutex<PjCache>> = OnceLock::new();
    let source = inventory_source();
    let fp = agent_state_fingerprint();
    // Serialize cold misses as well as hits; equivalent concurrent readers share one fill.
    let mut cache = PJ_CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
    {
        if let Some((at, prev_source, prev_fp, res)) = cache.as_ref() {
            if at.elapsed() < std::time::Duration::from_secs(12) && *prev_source == source && *prev_fp == fp {
                return res.clone();
            }
        }
    }
    let root = sessions_dir();
    let mut out = Vec::new();
    let evidence = ListEvidence::read(source.clone(), fp);
    let (_, task_by_uuid, _, _) = &evidence.workers.index;
    let alive = &evidence.alive;
    let rmux_map = &evidence.rmux;
    // alive_terminal_pis() spawns ps+lsof; compute once, not per project
    let term_alive = alive_terminal_pis();
    // registry-driven terminal pis (primary enumeration)
    let reg_term = registry_terminal_pis_with_registry(&evidence.registry);
    if let Ok(rd) = fs::read_dir(&root) {
        for e in rd.flatten() {
            let path = e.path();
            if !path.is_dir() {
                continue;
            }
            let name = e.file_name().to_string_lossy().to_string();
            if !name.starts_with("--") {
                continue;
            }
            let mut count = 0usize;
            let mut sub_count = 0usize;
            let mut updated = 0i64;
            let mut running_count = 0usize;
            let mut rmux_count = RmuxSessionCount::default();
            let mut seen_uuids: HashSet<String> = HashSet::new();
            let mut best_cwd: Option<(i64, String)> = None;
            let cwd = decode_dir_name(&name);
            if let Ok(fd) = fs::read_dir(&path) {
                for f in fd.flatten() {
                    let fpath = f.path();
                    if !fpath.is_file() {
                        continue;
                    }
                    let fname = f.file_name().to_string_lossy().to_string();
                    if !fname.ends_with(".jsonl") {
                        continue;
                    }
                    let is_mirror = fname.contains("subagent-task-");
                    let Some(md) = fmetadata(&fpath) else {
                        continue;
                    };
                    if md.mtime > updated {
                        updated = md.mtime;
                    }
                    let (header_id, header_cwd) = if is_mirror {
                        let info = cached_mirror_info(&fpath, &md, false);
                        (info.id, info.cwd)
                    } else {
                        let info = cached_header_info(&fpath, &md);
                        (info.id, info.cwd)
                    };
                    if let Some(u) = header_id.as_deref() {
                        // Count location independently of metadata scan order:
                        // either a real file or its later mirror may own the pane.
                        rmux_count.observe(u, fpath.to_string_lossy().as_ref(), rmux_map);
                        if seen_uuids.insert(u.to_string()) {
                            // Mirrors are attempts, not additional sessions. Sync
                            // launches and canonical forks may have no mirror.
                            count += 1;
                            if let Some(tasks) = task_by_uuid.get(u) {
                                sub_count += 1;
                                // Task activity and rmux location are independent.
                                let is_running = tasks.iter().any(|t| alive.contains(t));
                                if is_running {
                                    running_count += 1;
                                }
                            } else if main_file_running_with_md(
                                &fpath,
                                &md,
                                rmux_map,
                                &evidence.registered_paths,
                            ) {
                                running_count += 1;
                            }
                        }
                    }
                    // best-effort real cwd from newest session header
                    if let Some(c) = header_cwd {
                        if best_cwd.as_ref().map(|(bm, _)| md.mtime > *bm).unwrap_or(true) {
                            best_cwd = Some((md.mtime, c));
                        }
                    }
                }
            }
            // term sessions = registered (registry-driven) + unregistered
            // (ps comm=pi fallback) terminal pi processes in this project
            let reg_pids: HashSet<u32> = reg_term.iter().map(|(p, _, _)| *p).collect();
            let term_count = reg_term.iter().filter(|(_, c, _)| *c == cwd).count()
                + term_alive
                    .iter()
                    .filter(|(p, c)| *c == cwd && !reg_pids.contains(p))
                    .count();

            if count == 0 {
                continue;
            }
            let cwd = best_cwd.map(|(_, c)| c).unwrap_or(cwd);
            out.push(Project {
                key: name,
                cwd,
                session_count: count,
                subagent_count: sub_count,
                updated_at: updated,
                running_count,
                rmux_count: rmux_count.len(),
                term_count,
            });
        }
    }
    if !source.remote && crate::agy::is_agy_available() {
        let agy_projects = crate::agy::list_agy_projects_with_runtime(rmux_map);
        for agy_p in agy_projects {
            if let Some(existing) = out.iter_mut().find(|p| p.cwd == agy_p.cwd) {
                existing.session_count += agy_p.session_count;
                existing.subagent_count += agy_p.subagent_count;
                existing.running_count += agy_p.running_count;
                existing.rmux_count += agy_p.rmux_count;
                existing.term_count += agy_p.term_count;
                if agy_p.updated_at > existing.updated_at {
                    existing.updated_at = agy_p.updated_at;
                }
            } else {
                out.push(agy_p);
            }
        }
    }
    if !source.remote {
        crate::kiro::count_existing(&mut out);
    }
    out.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
    *cache =
        Some((std::time::Instant::now(), source, fp, out.clone()));
    out
}

fn first_line(p: &Path) -> Option<String> {
    first_line_reader(fs::File::open(p).ok()?).ok().flatten()
}

fn first_line_reader(reader: impl std::io::Read) -> std::io::Result<Option<String>> {
    use std::io::{BufRead, BufReader};
    // Cap the underlying reader, not just the consumer, to bound read-ahead.
    let mut reader = BufReader::with_capacity(1024, reader.take(16 * 1024));
    let mut row = Vec::new();
    reader.read_until(b'\n', &mut row)?;
    Ok(String::from_utf8_lossy(&row).lines().next().map(str::to_string))
}

type LogPreamble = (Option<String>, Option<String>);
type PreambleCache<T> = HashMap<PathBuf, ((std::time::SystemTime, u64), T)>;
static PREAMBLE_CACHE: OnceLock<Mutex<PreambleCache<PreambleRead>>> = OnceLock::new();

#[derive(Clone, Default)]
struct PreambleRead {
    parsed: LogPreamble,
    task: Option<(String, String)>, // declared task ID + bounded title, never transcript text
    cacheable: bool,
}

fn agent_log_preamble(p: &Path) -> PreambleRead {
    let Some(key) = abs_cache_key(p) else { return PreambleRead::default(); };
    let mut cache = PREAMBLE_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    cached_preamble(&key, &mut cache, || snapshot_stamp(&key), || {
        agent_log_preamble_reader(fs::File::open(&key)?)
    }, |r| r)
}

#[cfg(test)]
fn cached_log_preamble(
    key: &Path,
    cache: &mut PreambleCache<LogPreamble>,
    stamp: impl Fn() -> Option<(std::time::SystemTime, u64)>,
    read: impl FnOnce() -> std::io::Result<PreambleRead>,
) -> LogPreamble {
    cached_preamble(key, cache, stamp, read, |r| r.parsed)
}

// Reuse unchanged source-qualified files. A racing write/read, malformed
// preamble or unavailable metadata is never published to the cache.
fn cached_preamble<T: Clone + Default>(
    key: &Path,
    cache: &mut PreambleCache<T>,
    stamp: impl Fn() -> Option<(std::time::SystemTime, u64)>,
    read: impl FnOnce() -> std::io::Result<PreambleRead>,
    project: impl FnOnce(PreambleRead) -> T,
) -> T {
    let Some(before) = stamp() else {
        cache.remove(key);
        return T::default();
    };
    if let Some((old_stamp, parsed)) = cache.get(key) {
        if *old_stamp == before {
            let parsed = parsed.clone();
            if stamp() == Some(before) { return parsed; }
            cache.remove(key);
            return T::default();
        }
    }
    cache.remove(key);
    let Ok(result) = read() else { return T::default() };
    if stamp() != Some(before) { return T::default(); }
    // Marker-less legacy logs may cache their valid child ID. Unknown/malformed
    // results and unusually large non-UUID strings remain uncached.
    let cacheable = result.cacheable && result.parsed.0.as_ref().is_some_and(|s| !s.is_empty())
        && result.parsed.0.iter().chain(result.parsed.1.iter()).all(|s| s.len() <= 256);
    let value = project(result);
    if cacheable {
        if cache.len() >= 16_384 { cache.clear(); }
        cache.insert(key.to_path_buf(), (before, value.clone()));
    }
    value
}

fn task_preview(v: &Value) -> Option<(String, String)> {
    let task_id = v.get("taskId")?.as_str()?;
    let task = v.get("task")?.as_str()?.trim();
    if task_id.len() > 256 || task.is_empty() { return None; }
    let mut chars = task.chars();
    let mut title: String = chars.by_ref().take(140).collect();
    if chars.next().is_some() { title.push('…'); }
    Some((task_id.to_owned(), title))
}

/// Same 64 KiB / 64-row preamble as before, but stop actual reads once both
/// markers exist. A clipped final JSON row retains the old lossy parse behavior.
fn agent_log_preamble_reader(reader: impl std::io::Read) -> std::io::Result<PreambleRead> {
    use std::io::{BufRead, BufReader};
    let mut reader = BufReader::with_capacity(4 * 1024, reader.take(64 * 1024));
    let mut row = Vec::new();
    let mut session_id = None;
    let mut parent_id = None;
    let mut task = None;
    let mut cacheable = true;
    for _ in 0..64 {
        row.clear();
        if reader.read_until(b'\n', &mut row)? == 0 { break; }
        let text = String::from_utf8_lossy(&row);
        let line = text.lines().next().unwrap_or("");
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            cacheable = false;
            continue;
        };
        match v.get("type").and_then(|x| x.as_str()) {
            Some("session") if session_id.is_none() => {
                session_id = v.get("id").and_then(|x| x.as_str()).map(str::to_string);
            }
            // A sync launch prepends a desktop-only session before the
            // assignment. Discard it *before* parent + session can early-exit;
            // a launch still in progress must never claim that synthetic ID.
            Some("pi_subagent_task") => {
                session_id = None;
                task = task_preview(&v);
            }
            Some("pi_subagent_launch") if v.get("mode").and_then(Value::as_str) == Some("sync") => {
                session_id = None;
            }
            Some("pi_subagent_parent") if parent_id.is_none() => {
                parent_id = v.get("parentId").and_then(|x| x.as_str()).map(str::to_string);
            }
            _ => {}
        }
        if session_id.is_some() && parent_id.is_some() { break; }
    }
    Ok(PreambleRead { parsed: (session_id, parent_id), task, cacheable })
}

/// Look up a model's context window from `~/.pi/agent/models.json`
/// (provider catalog). Result is cached per process.
fn model_context_window(model_id: &str) -> Option<u64> {
    type ModelCacheKey = (PathBuf, Option<(std::time::SystemTime, u64)>, String);
    static CACHE: OnceLock<Mutex<HashMap<ModelCacheKey, u64>>> = OnceLock::new();
    let catalog = pi_agent_dir().join("models.json");
    let key = (catalog.clone(), snapshot_stamp(&catalog), model_id.to_string());
    let mut cache = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if let Some(v) = cache.get(&key) {
        return Some(*v);
    }
    let found = (|| {
        let Ok(data) = fs::read_to_string(&catalog) else {
            return None;
        };
        let Ok(root) = serde_json::from_str::<Value>(&data) else {
            return None;
        };
        fn find(v: &Value, id: &str) -> Option<u64> {
            match v {
                Value::Object(map) => {
                    if map.get("id").and_then(|x| x.as_str()) == Some(id) {
                        if let Some(w) = map
                            .get("contextWindow")
                            .and_then(|x| x.as_u64())
                        {
                            return Some(w);
                        }
                    }
                    for val in map.values() {
                        if let Some(w) = find(val, id) {
                            return Some(w);
                        }
                    }
                    None
                }
                Value::Array(arr) => arr.iter().find_map(|x| find(x, id)),
                _ => None,
            }
        }
        find(&root, model_id)
    })();
    if let Some(w) = found {
        if snapshot_stamp(&catalog) != key.1 { return None; }
        if cache.len() >= 4096 { cache.clear(); }
        cache.insert(key, w);
        Some(w)
    } else {
        None
    }
}

/// A PATH that includes common Homebrew/local bins. GUI-launched apps have a
/// minimal PATH; child pi/rmux processes need /opt/homebrew/bin etc. so the
/// pi-subagent-durable extension can find rmux (execSync("rmux -V")).
pub fn full_path() -> String {
    let home = std::env::var("HOME").unwrap_or_default();
    let existing = std::env::var("PATH").unwrap_or_default();
    let mut parts: Vec<String> = Vec::new();
    for p in [
        "/opt/homebrew/bin".to_string(),
        "/usr/local/bin".to_string(),
        format!("{home}/.local/bin"),
        format!("{home}/.pi/agent/bin"),
    ] {
        if !parts.iter().any(|x| x == &p) {
            parts.push(p);
        }
    }
    for p in existing.split(':') {
        if !p.is_empty() && !parts.iter().any(|x| x == p) {
            parts.push(p.to_string());
        }
    }
    parts.join(":")
}

/// Is this session uuid one of the subagent uuids (from mirrors / agent-logs)?
pub fn is_subagent_uuid(id: &str) -> bool {
    let (uuids, _, _, _) = subagent_index();
    uuids.contains(id)
}

/// Read the session uuid from a session file's header (first line only).
pub fn session_id(path: &str) -> Option<String> {
    first_line(Path::new(path)).and_then(|l| {
        serde_json::from_str::<Value>(&l)
            .ok()
            .and_then(|v| v.get("id").and_then(|x| x.as_str()).map(|s| s.to_string()))
    })
}

// ---------------------------------------------------------------------------
// Subagent detection: a session is a subagent if its uuid appears in any
// agent-logs/task-*.jsonl preamble, in a *subagent-task-* mirror header,
// or in a canonical v1 fork header. The pi-subagent-durable extension
// spawns real pi sessions (normal filenames) that ALSO have a slim mirror file
// and a task log — all sharing the same session uuid.
// ---------------------------------------------------------------------------

// ---------------------------------------------------------------------------
// Cached indexes (rebuilt only when files change, so the 10s UI poll is cheap)
// ---------------------------------------------------------------------------

fn abs_cache_key(p: &Path) -> Option<PathBuf> {
    if p.is_absolute() {
        Some(p.to_path_buf())
    } else {
        std::env::current_dir().ok().map(|cwd| cwd.join(p))
    }
}

#[derive(Clone, Default)]
struct HeaderInfo {
    id: Option<String>,
    cwd: Option<String>,
    fork: Option<ForkInfo>,
}

#[derive(Clone, Default)]
struct MirrorInfo {
    id: Option<String>,
    cwd: Option<String>,
    first_msg: Option<String>,
}

fn cached_header_info(path: &Path, md: &Fmeta) -> HeaderInfo {
    type HeaderCache = HashMap<PathBuf, ((i64, u64), HeaderInfo)>;
    static HEADER_CACHE: OnceLock<Mutex<HeaderCache>> = OnceLock::new();
    let Some(key) = abs_cache_key(path) else {
        return HeaderInfo::default();
    };
    {
        let cache = HEADER_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
        if let Some((stamp, info)) = cache.get(&key) {
            if *stamp == (md.mtime_ns, md.size) {
                return info.clone();
            }
        }
    }
    let mut info = HeaderInfo::default();
    if let Some(line) = first_line(path) {
        if let Ok(v) = serde_json::from_str::<Value>(&line) {
            info.id = v.get("id").and_then(|x| x.as_str()).map(str::to_string);
            info.cwd = v.get("cwd").and_then(|x| x.as_str()).map(str::to_string);
            info.fork = parse_fork(&v);
        }
    }
    if info.id.is_some() {
        let mut cache = HEADER_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
        if cache.len() >= 32_768 {
            cache.clear();
        }
        cache.insert(key, ((md.mtime_ns, md.size), info.clone()));
    }
    info
}

fn cached_mirror_info(path: &Path, md: &Fmeta, include_prompt: bool) -> MirrorInfo {
    type MirrorCache = HashMap<PathBuf, ((i64, u64), bool, MirrorInfo)>;
    static MIRROR_CACHE: OnceLock<Mutex<MirrorCache>> = OnceLock::new();
    let Some(key) = abs_cache_key(path) else {
        return MirrorInfo::default();
    };
    let stamp = (md.mtime_ns, md.size);
    {
        let cache = MIRROR_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
        if let Some((old_stamp, has_prompt_scan, info)) = cache.get(&key) {
            if *old_stamp == stamp && (!include_prompt || *has_prompt_scan) {
                return info.clone();
            }
        }
    }
    let Ok(file) = fs::File::open(path) else { return MirrorInfo::default(); };
    let info = read_mirror_info(file, include_prompt);
    if info.id.is_some() {
        let mut cache = MIRROR_CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
        // A concurrent header-only read must not discard a full scan.
        if include_prompt || !cache.get(&key).is_some_and(|(old_stamp, full, _)| *old_stamp == stamp && *full) {
            if cache.len() >= 32_768 && !cache.contains_key(&key) {
                cache.clear();
            }
            cache.insert(key, (stamp, include_prompt, info.clone()));
        }
    }
    info
}

fn read_mirror_info(reader: impl std::io::Read, include_prompt: bool) -> MirrorInfo {
    use std::io::{BufRead, BufReader};
    // Header-only inventory stops before the transcript after a normal first-row header.
    let capacity = if include_prompt { 4 * 1024 } else { 1024 };
    let mut reader = BufReader::with_capacity(capacity, reader.take(16 * 1024));
    let mut info = MirrorInfo::default();
    let mut row = Vec::new();
    for _ in 0..=20 {
        row.clear();
        let Ok(n) = reader.read_until(b'\n', &mut row) else {
            break;
        };
        if n == 0 {
            break;
        }
        let text = String::from_utf8_lossy(&row);
        let line = text.lines().next().unwrap_or("");
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match v.get("type").and_then(|x| x.as_str()).unwrap_or("") {
            "session" if info.id.is_none() => {
                info.id = v.get("id").and_then(|x| x.as_str()).map(str::to_string);
                info.cwd = v.get("cwd").and_then(|x| x.as_str()).map(str::to_string);
            }
            "message" if include_prompt && info.first_msg.is_none() => {
                if let Some(m) = v.get("message") {
                    if m.get("role").and_then(|x| x.as_str()) == Some("user") {
                        info.first_msg = text_of_message(m, 400);
                    }
                }
            }
            _ => {}
        }
        if info.id.is_some() && (!include_prompt || info.first_msg.is_some()) {
            break;
        }
    }
    info
}

// Order-independent fingerprint over the same metadata walk. A max-second
// timestamp misses the real header appended just after a synthetic sync
// preamble, and older task logs arriving via snapshot sync.
fn tree_fingerprint(dir: &Path) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut sum = 0u64;
    let mut observe = |entry: &fs::DirEntry| {
        let path = entry.path();
        if path.extension().and_then(|s| s.to_str()) != Some("jsonl") { return; }
        let Ok(md) = entry.metadata() else { return; };
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        path.hash(&mut hasher);
        md.modified().ok().hash(&mut hasher);
        md.len().hash(&mut hasher);
        sum = sum.wrapping_add(hasher.finish());
    };
    if let Ok(rd) = fs::read_dir(dir) {
        for entry in rd.flatten() {
            let path = entry.path();
            if path.is_dir() {
                if let Ok(sub) = fs::read_dir(path) {
                    for file in sub.flatten() { observe(&file); }
                }
            } else {
                observe(&entry);
            }
        }
    }
    sum
}

type SubIdx = (
    HashSet<String>,
    HashMap<String, Vec<String>>,
    HashMap<String, Vec<PathBuf>>, // child UUID -> candidate mirrors for legacy matching
    HashMap<String, Option<String>>, // child UUID -> explicit parent UUID; None = conflicting claims
);
// The global walk already reads each task preamble. Keep the bounded title
// next to that snapshot, not in the per-session cache (a reload need not have
// written a single byte to the canonical file yet).
struct SubagentInventory {
    index: SubIdx,
    titles: HashMap<String, (String, String)>, // task suffix -> (child UUID, assignment)
}
type IndexCache = Option<(InventorySource, (u64, u64), Arc<SubagentInventory>)>;
static SUB_IDX: OnceLock<Mutex<IndexCache>> = OnceLock::new();

pub fn subagent_index() -> SubIdx {
    subagent_index_with_fingerprint(inventory_source(), agent_state_fingerprint()).index.clone()
}

fn subagent_index_with_fingerprint(mut source: InventorySource, fp: (u64, u64)) -> Arc<SubagentInventory> {
    #[cfg(test)] switching_tests::record("index");
    // Header/log association depends on the data tree, not process snapshots.
    // A PS-only refresh must not trigger another global header rebuild.
    source.ps = None;
    source.rmux = None;
    let mut cache = SUB_IDX.get_or_init(|| Mutex::new(None)).lock().unwrap();
    // Keep both fingerprints: combining the prior max-second timestamps
    // with XOR lost simultaneous session + log writes (t ^ t == 0).
    if let Some((prev_source, k, idx)) = cache.as_ref() {
        if *prev_source == source && *k == fp {
            return idx.clone();
        }
    }
    let idx = Arc::new(build_subagent_index(&source));
    *cache = Some((source, fp, idx.clone()));
    idx
}

fn build_subagent_index(source: &InventorySource) -> SubagentInventory {
    let mut titles = HashMap::new();
    // uuid -> taskIds (一个会话 reload 后可能有多个任务:旧已死 + 新在跑)
    let mut by_uuid: HashMap<String, Vec<String>> = HashMap::new();
    // Keep all eligible mirrors in scan order (including prior reloads and
    // mirrors outside the selected project). Only selected legacy workers
    // need to read their prompt text to match an original subagent call.
    let mut mirrors_by_uuid: HashMap<String, Vec<PathBuf>> = HashMap::new();
    // Explicit linkage written by the durable extension. Keep the marker from
    // the newest reload log when a child session has had several task IDs.
    let mut parent_claims: HashMap<String, (i64, Option<String>)> = HashMap::new();
    // session uuid -> creation time of its (normal-named) session file.
    // A subagent mirror/agent-log whose header id points to a session created
    // long BEFORE the mirror is corrupted: a buggy reload ran the subagent
    // with `pi --session <parent>`, so its log/mirror carry the PARENT session
    // id and would wrongly flag the parent session as a subagent. A legit
    // subagent creates its own session file at the same moment as the mirror.
    let mut session_created: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    // 预扫描:每个 id 被 agent-log/mirror 首次认领的时间(取最早)。
    // 一个 id 只有在其会话文件创建时刻附近没有任何 log 认领、而首次认领
    // 发生在很久之后时,才是"被污染的主会话"——这要求全量 min,不能只看
    // 当前这条 log(否则 resume 的子代理——新镜像头 id 是旧会话、创建时间
    // 远晚——会被误杀)。
    let mut first_log_created: std::collections::HashMap<String, i64> = std::collections::HashMap::new();
    let mut claim = |id: &str, c: i64| {
        match first_log_created.get(id) {
            Some(ex) if *ex <= c => {}
            _ => {
                first_log_created.insert(id.to_string(), c);
            }
        }
    };

    // Single pass over agent-logs
    let mut log_entries = Vec::new();
    let logs_dir = source.root.join("agent-logs");
    if let Ok(fd) = fs::read_dir(&logs_dir) {
        for f in fd.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            if !name.starts_with("task-") || !name.ends_with(".jsonl") {
                continue;
            }
            let fpath = f.path();
            let Some(md) = fmetadata(&fpath) else {
                continue;
            };
            let log = agent_log_preamble(&fpath);
            let (Some(id), parent_id) = log.parsed else { continue; };
            let Some(task) = name.strip_suffix(".jsonl") else { continue; };
            let Some(suffix) = task.strip_prefix("task-") else { continue; };
            if let Some((declared, title)) = log.task {
                if declared != task { continue; }
                titles.insert(suffix.to_owned(), (id.clone(), title));
            }
            claim(&id, md.created);
            log_entries.push((suffix.to_owned(), id, parent_id, md.mtime));
        }
    }

    // Single pass over sessions_dir (normal files + mirrors)
    let mut mirror_entries: Vec<(String, Option<String>, PathBuf)> = Vec::new();
    if let Ok(rd) = fs::read_dir(&source.sessions) {
        for e in rd.flatten() {
            let path = e.path();
            if !path.is_dir() {
                continue;
            }
            if let Ok(fd) = fs::read_dir(&path) {
                for f in fd.flatten() {
                    let name = f.file_name().to_string_lossy().to_string();
                    if !name.ends_with(".jsonl") {
                        continue;
                    }
                    let fpath = f.path();
                    let Some(md) = fmetadata(&fpath) else {
                        continue;
                    };
                    if !name.contains("subagent-task-") {
                        let info = cached_header_info(&fpath, &md);
                        if let Some(id) = info.id {
                            if let Some(fork) = info.fork {
                                // A canonical fork is itself evidence of worker creation,
                                // even if only a much later resume log is still available.
                                claim(&id, md.created);
                                by_uuid.entry(id.clone()).or_default();
                                // Use only the explicit controller. A log marker (including
                                // a tied conflict) takes precedence over the original header.
                                record_parent_claim(&mut parent_claims, id.clone(), i64::MIN, fork.parent_session_id);
                            }
                            session_created.entry(id).or_insert(md.created);
                        }
                    } else {
                        let info = cached_mirror_info(&fpath, &md, false);
                        if let Some(id) = info.id {
                            claim(&id, md.created);
                            mirror_entries.push((
                                id,
                                task_id_from_filename(&name),
                                fpath,
                            ));
                        }
                    }
                }
            }
        }
    }

    // corrupted: id 的会话文件存在,且它被 log/mirror 首次认领的时间
    // 晚于会话创建 >2 分钟 → 这是真正的主会话(用户会话),任何 log/mirror
    // 声称它是子代理都是 buggy reload 的污染。
    let corrupted_log = |id: &str| -> bool {
        match (session_created.get(id), first_log_created.get(id)) {
            (Some(sc), Some(fl)) => *fl > *sc + 120,
            _ => false,
        }
    };

    for (task_id, id, parent_id, mtime) in log_entries {
        if corrupted_log(&id) {
            continue; // corrupted log: session id is a main session
        }
        by_uuid.entry(id.clone()).or_default().push(task_id);
        if let Some(parent) = parent_id {
            record_parent_claim(&mut parent_claims, id, mtime, parent);
        }
    }

    for (id, task_id, path) in mirror_entries {
        if corrupted_log(&id) {
            continue; // corrupted mirror: header id is a main session
        }
        if let Some(t) = &task_id {
            by_uuid.entry(id.clone()).or_default().push(t.clone());
        } else {
            by_uuid.entry(id.clone()).or_default();
        }
        mirrors_by_uuid.entry(id).or_default().push(path);
    }

    // One run usually has both a mirror and a log. Keep the order stable
    // independent of readdir; generated task suffixes start with base36 time.
    for tasks in by_uuid.values_mut() {
        tasks.sort_unstable();
        tasks.dedup();
    }
    let uuids: HashSet<String> = by_uuid.keys().cloned().collect();
    let parent_by_uuid = parent_claims
        .into_iter()
        .map(|(child, (_, parent))| (child, parent))
        .collect();
    SubagentInventory {
        index: (uuids, by_uuid, mirrors_by_uuid, parent_by_uuid),
        titles,
    }
}

/// Task lifecycle, process-alive aware:
/// - Running:     process alive, last event is not a long sleep
/// - Sleeping:    process alive, currently executing a bash `sleep` (will auto-continue)
/// - Interrupted: process dead + no terminal event (killed, resumable via reload)
/// - Finished:    last line is a terminal event (agent_end/agent_settled)
#[derive(PartialEq, Clone, Copy, Debug)]
pub enum TaskStatus {
    Running,
    Sleeping,
    Interrupted,
    Finished,
    Unknown,
}

/// Subagent pi processes are visible in `ps` with the agent-logs path
/// `task-<id>.jsonl` (or the `pi-task-<id>.md` system-prompt arg) in the
/// command line. One ps call covers every task.
fn alive_task_ids() -> HashSet<String> {
    let (_, tasks_by_uuid, _, _) = subagent_index();
    alive_task_ids_with_registry(&tasks_by_uuid, &runtime_registry())
}

fn alive_task_ids_with_registry(
    tasks_by_uuid: &HashMap<String, Vec<String>>, registry: &HashMap<u32, RuntimeEntry>,
) -> HashSet<String> {
    let mut out = HashSet::new();
    // 远程主机:子代理进程只存在于 host 上,本机 ps 永远看不到——必须读同步
    // 下来的 ps_snapshot.txt(ps_lines() 已做远程适配);本地模式仍走实时 ps。
    let lines = ps_lines();
    for line in lines.iter() {
        let command = line.split_whitespace().skip(3).collect::<Vec<_>>().join(" ");
        out.extend(command_task_ids(&command));
    }
    // Scrubbed argv no longer carries task ids. A validated private PID slot
    // is stronger than shell argv or a leftover @pi_session option. Attribute
    // one current task per UUID, not all historical reloads of that UUID.
    for entry in registry.values() {
        if let Some(id) = session_id(&entry.session_path) {
            if let Some(tasks) = tasks_by_uuid.get(&id) {
                if let Some(task) = tasks.iter().max_by_key(|t| {
                    fmetadata(&pi_agent_dir().join("agent-logs").join(format!("task-{t}.jsonl")))
                        .map(|m| m.mtime).unwrap_or(0)
                }) { out.insert(task.clone()); }
            }
        }
    }
    out
}

// Match the executable, not mentions of pi/tasks inside bash -c, tee, tail,
// or a print-worker wrapper waiting on read. Unknown SDK runners stay unknown.
fn is_pi_command(command: &str) -> bool {
    let mut args = command.split_whitespace();
    let Some(exe) = args.next() else { return false };
    let base = Path::new(exe).file_name().and_then(|x| x.to_str()).unwrap_or("");
    base == "pi" || worker_title_task(base).is_some() || (matches!(base, "node" | "bun") && args.next().is_some_and(|script| {
        script.contains("pi-coding-agent/") && script.ends_with("/cli.js")
    }))
}

// An AGY argv is stronger session evidence than a historical @pi_session.
// Match the executable and exact conversation flag, never shell command text.
fn agy_command_conversation(command: &str) -> Option<&str> {
    let mut args = command.split_whitespace();
    let exe = args.next()?.trim_matches(['\'', '"']);
    if Path::new(exe).file_name()?.to_str()? != "agy" { return None; }
    while let Some(arg) = args.next() {
        let id = if arg == "--conversation" {
            args.next()?
        } else if let Some(id) = arg.strip_prefix("--conversation=") {
            id
        } else {
            continue;
        }.trim_matches(['\'', '"']);
        if is_conversation_uuid(id) { return Some(id); }
        return None;
    }
    None
}

fn is_conversation_uuid(id: &str) -> bool {
    id.len() == 36 && id.bytes().enumerate().all(|(i, b)| {
        if matches!(i, 8 | 13 | 18 | 23) { b == b'-' } else { b.is_ascii_hexdigit() }
    })
}

fn agy_transcript_conversation(path: &str) -> Option<&str> {
    let mut p = Path::new(path);
    for name in ["transcript.jsonl", "logs", ".system_generated"] {
        if p.file_name()?.to_str()? != name { return None; }
        p = p.parent()?;
    }
    let id = p.file_name()?.to_str()?;
    if p.parent()?.file_name()?.to_str()? != "brain" || !is_conversation_uuid(id) {
        return None;
    }
    Some(id)
}

fn agy_pane_liveness(dead: bool, exact: bool, path: &str, command: Option<&str>) -> Option<bool> {
    if dead { return Some(false); }
    if let Some(current) = command.and_then(agy_command_conversation) {
        return Some(current == agy_transcript_conversation(path)?);
    }
    if exact { Some(true) } else { None }
}

fn worker_title_task(title: &str) -> Option<String> {
    let task = title.strip_prefix("pi-subagent-task-")?;
    let (id, suffix) = task.split_once('-')?;
    if id.is_empty() || suffix.is_empty() || task.len() > 48 ||
        !task.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') {
        return None;
    }
    Some(task.to_string())
}

fn command_task_ids(command: &str) -> HashSet<String> {
    let mut out = HashSet::new();
    if !is_pi_command(command) { return out; }
    if let Some(task) = command.split_whitespace().next().and_then(worker_title_task) {
        out.insert(task);
    }
    let mut args = command.split_whitespace();
    while let Some(arg) = args.next() {
        if matches!(arg, "--session" | "--append-system-prompt" | "--system-prompt") {
            if let Some(path) = args.next() {
                let path = path.trim_matches(['\'', '"']);
                if (path.ends_with(".jsonl") || path.ends_with(".md")) && path.contains("task-") {
                    if let Some(task) = extract_task_id(path) { out.insert(task); }
                }
            }
        }
    }
    out
}

#[derive(Clone, Copy)]
enum LastTaskEvent {
    Sleep,
    Terminal,
    Other,
}

/// Classify only the last agent-log event. Some task logs are tens of MB; the
/// old `fs::read` path loaded and UTF-8-scanned every log for every 10-second
/// poll (hundreds of MB per refresh). Tail reads are bounded, and unchanged
/// files reuse the metadata-keyed classification.
fn last_task_event(path: &Path) -> LastTaskEvent {
    type TailCache = HashMap<String, (i64, u64, LastTaskEvent)>;
    static CACHE: OnceLock<Mutex<TailCache>> = OnceLock::new();

    let key = path.to_string_lossy().into_owned();
    let Some(md) = fmetadata(path) else { return LastTaskEvent::Other };
    {
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
        if let Some((mtime, size, event)) = cache.get(&key) {
            if *mtime == md.mtime && *size == md.size {
                return *event;
            }
        }
    }

    use std::io::{Read, Seek, SeekFrom};
    const MAX_TAIL: u64 = 64 * 1024;
    let event = (|| {
        let mut file = fs::File::open(path).ok()?;
        let start = md.size.saturating_sub(MAX_TAIL);
        file.seek(SeekFrom::Start(start)).ok()?;
        let mut data = Vec::with_capacity((md.size - start) as usize);
        file.read_to_end(&mut data).ok()?;
        let text = String::from_utf8_lossy(&data);
        // A successful shell exit marker follows agent_settled; it is not a
        // new unfinished agent event.
        let v = task_tail_event_value(&text)?;
        if matches!(
            v.get("type").and_then(|x| x.as_str()),
            Some("agent_end") | Some("agent_settled")
        ) {
            return Some(LastTaskEvent::Terminal);
        }
        if v.get("toolName").and_then(|x| x.as_str()) == Some("bash") {
            let cmd = v
                .get("args")
                .and_then(|a| a.get("command"))
                .and_then(|c| c.as_str())
                .unwrap_or("")
                .trim_start();
            if cmd.starts_with("sleep ") || cmd.starts_with("sleep\t") {
                return Some(LastTaskEvent::Sleep);
            }
        }
        Some(LastTaskEvent::Other)
    })()
    .unwrap_or(LastTaskEvent::Other);

    let mut cache = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    // Avoid retaining stale entries forever after task logs are removed.
    if cache.len() > 4096 {
        cache.clear();
    }
    cache.insert(key, (md.mtime, md.size, event));
    event
}

fn task_tail_event_value(text: &str) -> Option<Value> {
    for line in text.lines().rev().filter(|line| !line.trim().is_empty()) {
        let v: Value = serde_json::from_str(line).ok()?;
        if v.get("type").and_then(Value::as_str) == Some("pi_subagent_exit")
            && v.get("exitCode").and_then(Value::as_i64) == Some(0) { continue; }
        return Some(v);
    }
    None
}

/// 一个 uuid 有多个任务时(reload 留下旧死任务 + 新活任务),选**活着**的
/// 那个作为状态依据;全死则取最早的(显示用)。
fn pick_task<'a>(tasks: &'a [String], alive: &HashSet<String>) -> Option<&'a String> {
    tasks
        .iter()
        .find(|t| alive.contains(*t))
        .or_else(|| tasks.last()) // sorted launch suffixes; report the latest inactive attempt
}

fn task_status(task_id: &str, alive: &HashSet<String>) -> TaskStatus {
    let p = pi_agent_dir()
        .join("agent-logs")
        .join(format!("task-{task_id}.jsonl"));
    if !p.is_file() {
        return if alive.contains(task_id) {
            TaskStatus::Running
        } else {
            TaskStatus::Unknown
        };
    }
    let event = last_task_event(&p);
    if alive.contains(task_id) {
        // process alive: sleeping only while a bash sleep is running
        if matches!(event, LastTaskEvent::Sleep) {
            TaskStatus::Sleeping
        } else {
            TaskStatus::Running
        }
    } else if matches!(event, LastTaskEvent::Terminal) {
        TaskStatus::Finished
    } else {
        TaskStatus::Interrupted
    }
}

/// A lightweight snapshot of currently running sessions across ALL projects
/// (used by the frontend to notify when a running session finishes).
#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
pub struct RunningSession {
    pub path: String,
    pub title: String,
    pub is_subagent: bool,
    pub task_id: Option<String>,
    pub project_key: String,
}

/// Status of a session file for the frontend: "running" | "sleeping" |
/// "finished" | "unknown". Used to classify a session that left the running set.
pub fn session_status(path: String) -> String {
    let id = session_id(&path).unwrap_or_default();
    let (_, task_by_uuid, _, _) = subagent_index();
    let alive = alive_task_ids();
    if let Some(tid) = task_by_uuid.get(&id).and_then(|tasks| pick_task(tasks, &alive)) {
        return match task_status(tid, &alive) {
            TaskStatus::Running => "running".into(),
            TaskStatus::Sleeping => "sleeping".into(),
            TaskStatus::Interrupted => "interrupted".into(),
            TaskStatus::Finished => "finished".into(),
            TaskStatus::Unknown => "unknown".into(),
        };
    }
    if running_set().lock().map(|s| s.contains(&path)).unwrap_or(false)
        || main_file_running(Path::new(&path), &rmux_runtime_map()) {
        "running".into()
    } else {
        "finished".into()
    }
}

// One copy of current validated ownership and association evidence per list.
// All existing source/2s/age guards remain in the underlying readers.
struct ListEvidence {
    workers: Arc<SubagentInventory>,
    registry: HashMap<u32, RuntimeEntry>,
    registered_paths: HashSet<String>,
    alive: HashSet<String>,
    rmux: HashMap<String, RmuxRuntime>,
}
impl ListEvidence {
    fn read(source: InventorySource, fp: (u64, u64)) -> Self {
        #[cfg(test)] let mut timing = perf_tests::PhaseTimer::new();
        let workers = subagent_index_with_fingerprint(source, fp);
        #[cfg(test)] timing.mark("evidence-index");
        let registry = runtime_registry();
        let registered_paths = registry.values().map(|e| e.session_path.clone()).collect();
        let alive = alive_task_ids_with_registry(&workers.index.1, &registry);
        #[cfg(test)] timing.mark("evidence-registry-and-ps");
        let rmux = rmux_runtime_map_with_evidence(Some(&registry), Some(&alive));
        #[cfg(test)] timing.mark("evidence-rmux");
        Self { workers, registry, registered_paths, alive, rmux }
    }
}

pub fn list_running() -> Vec<RunningSession> {
    let mut out = Vec::new();
    let root = sessions_dir();
    let running = running_set().lock().map(|s| s.clone()).unwrap_or_default();
    let evidence = ListEvidence::read(inventory_source(), agent_state_fingerprint());
    let (sub_uuids, task_by_uuid, _, _) = &evidence.workers.index;
    let alive = &evidence.alive;
    let rmux_map = &evidence.rmux;
    let mut seen: HashSet<String> = HashSet::new();
    if let Ok(rd) = fs::read_dir(&root) {
        for e in rd.flatten() {
            let dir = e.path();
            if !dir.is_dir() {
                continue;
            }
            let project_key = e.file_name().to_string_lossy().to_string();
            if let Ok(fd) = fs::read_dir(&dir) {
                for f in fd.flatten() {
                    let path = f.path();
                    if !path.is_file() {
                        continue;
                    }
                    let fname = f.file_name().to_string_lossy().to_string();
                    if !fname.ends_with(".jsonl") {
                        continue;
                    }
                    let Some(md) = fmetadata(&path) else {
                        continue;
                    };
                    let is_mirror = fname.contains("subagent-task-");
                    let id = if is_mirror {
                        cached_mirror_info(&path, &md, false).id
                    } else {
                        cached_header_info(&path, &md).id
                    }
                    .unwrap_or_default();
                    if id.is_empty() || !seen.insert(id.clone()) {
                        continue;
                    }
                    let spath = path.to_string_lossy().to_string();
                    let is_sub = is_mirror || sub_uuids.contains(&id);
                    let task_id = if is_sub {
                        task_by_uuid.get(&id).and_then(|tasks| pick_task(tasks, alive).cloned())
                            .or_else(|| task_id_from_filename(&fname))
                    } else {
                        None
                    };
                    let is_running = if is_sub {
                        task_id
                            .as_ref()
                            .map(|t| alive.contains(t))
                            .unwrap_or(false)
                    } else {
                        main_file_running_with_md(&path, &md, rmux_map, &evidence.registered_paths)
                    };
                    if !is_running && !running.contains(&spath) {
                        continue;
                    }
                    let title = parse_meta_with_md(
                        &path,
                        &fname,
                        &md,
                        &running,
                        &evidence.workers,
                        alive,
                    )
                    .and_then(|m| m.first_message)
                    .unwrap_or_else(|| "(empty)".into());
                    out.push(RunningSession {
                        title,
                        path: spath,
                        is_subagent: is_sub,
                        task_id,
                        project_key: project_key.clone(),
                    });
                }
            }
        }
    }
    out
}

/// A task id looks like `msmsnt8i-sebj` (8 lowercase alnum + "-" + 4 alnum).
fn is_task_id_token(s: &str, i: usize) -> bool {
    let b = s.as_bytes();
    if i + 13 > b.len() {
        return false;
    }
    if b[i + 8] != b'-' {
        return false;
    }
    let alnum_lc = |k: usize| b[k].is_ascii_digit() || b[k].is_ascii_lowercase();
    (0..8).all(|k| alnum_lc(i + k)) && (9..13).all(|k| alnum_lc(i + k))
}

fn extract_task_id(s: &str) -> Option<String> {
    let mut i = 0;
    while i + 13 <= s.len() {
        if is_task_id_token(s, i) {
            return Some(s[i..i + 13].to_string());
        }
        i += 1;
    }
    None
}

/// Map of session file path -> rmux runtime info for sessions running inside
/// rmux panes.
///
/// rmux pane processes are pi itself, whose argv is scrubbed down to just
/// `pi` (the --session args are gone), so `ps -o command=` can never reveal
/// the session path. Instead we map by **window name**:
///
/// - Open TUI mains: window `s<id8>` (first 8 hex chars of the session id)
/// - subagents: window `<agent>-<taskId>` in the `pi-agents` session
///
/// Attached state comes from a single `rmux list-clients -F` call (all
/// clients; this rmux has no `-a` flag).
/// Alive pi processes running in terminal windows (not inside any rmux pane).
/// pi scrubs its argv to just "pi", so we identify them by process name and
/// exclude anything attached to an rmux pane pty. Returns (pid, cwd).
pub fn alive_terminal_pis() -> Vec<(u32, String)> {
    if crate::remote::current_host().is_some() {
        // No source cwd exists for unregistered snapshot processes. Never run
        // desktop lsof on a host PID or guess a remote terminal's ownership.
        return registry_terminal_pis().into_iter().map(|(pid, cwd, _)| (pid, cwd)).collect();
    }
    // lsof/ps are ~150ms; a 2s TTL dedupes the list_projects + list_sessions
    // calls inside one refresh cycle. Attach flows stay fresh (they take >2s).
    let source = inventory_source();
    type TermCache = Option<(std::time::Instant, InventorySource, Vec<(u32, String)>)>;
    static CACHE: OnceLock<Mutex<TermCache>> = OnceLock::new();
    // Serialize cold misses as well as hits; equivalent concurrent readers share one fill.
    let mut cache = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
    {
        if let Some((at, prev_source, res)) = cache.as_ref() {
            if *prev_source == source && at.elapsed() < std::time::Duration::from_secs(2) {
                return res.clone();
            }
        }
    }
    let mut out = Vec::new();
    let mut pending: Vec<u32> = Vec::new();
    // tty devices owned by rmux panes (normalized to "ttysNNN")
    let pane_ttys = local_pane_ttys();
    for line in ps_lines() {
        let mut it = line.split_whitespace();
        // ps_lines 格式:pid tty etime command
        let (Some(pid_s), Some(tty), Some(_etime), Some(comm)) =
            (it.next(), it.next(), it.next(), it.next())
        else {
            continue;
        };
        if comm != "pi" || tty == "??" || pane_ttys.contains(tty) {
            continue;
        }
        let Ok(pid) = pid_s.parse::<u32>() else { continue };
        // cwd of the pi process = the project it runs in; one batched lsof
        // call for all candidate pids (lsof startup dominates the cost)
        pending.push(pid);
    }
    if !pending.is_empty() {
        let pid_list = pending
            .iter()
            .map(|p| p.to_string())
            .collect::<Vec<_>>()
            .join(",");
        if let Ok(res) = inventory_command("lsof")
            .args(["-a", "-p", &pid_list, "-d", "cwd", "-Fn"])
            .env("PATH", full_path())
            .output()
        {
            let mut cur: Option<u32> = None;
            for line in String::from_utf8_lossy(&res.stdout).lines() {
                if let Some(rest) = line.strip_prefix('p') {
                    cur = rest.parse::<u32>().ok();
                } else if let Some(rest) = line.strip_prefix('n') {
                    if let Some(pid) = cur {
                        out.push((pid, rest.to_string()));
                    }
                }
            }
        }
    }
    *cache =
        Some((std::time::Instant::now(), source, out.clone()));
    out
}

/// cwd of a live process via lsof (single targeted call).
fn lsof_cwd(pid: u32) -> Option<String> {
    if crate::remote::current_host().is_some() { return None; }
    inventory_command("lsof")
        .args(["-a", "-p", &pid.to_string(), "-d", "cwd", "-Fn"])
        .env("PATH", full_path())
        .output()
        .ok()
        .and_then(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .find(|l| l.starts_with('n'))
                .map(|l| l[1..].to_string())
        })
        .filter(|c| !c.is_empty())
}

/// True when a pi process is currently running this session in a terminal
/// window — actively writing (fresh mtime) or alive-but-idle. Mirrors the
/// term_alive rule in list_sessions: the session must be among the N freshest
/// non-rmux main sessions of its project, where N = live terminal pis there.
/// Used by attach to avoid spawning a duplicate pi for an already-running
/// session (two pis appending the same jsonl corrupts it).
#[derive(Clone)]
struct RuntimeEntry {
    pid: u32,
    pane_pid: Option<u32>,
    session_path: String,
    cwd: String,
    tty: String,
}

/// Parse `ps -o etime=` output ("123", "01:02", "1:02:03", "2-01:02:03") -> secs.
fn parse_etime(s: &str) -> Option<i64> {
    let s = s.trim();
    let (days, rest) = match s.split_once('-') {
        Some((d, r)) => (d.parse::<i64>().ok()?, r),
        None => (0, s),
    };
    let parts: Vec<&str> = rest.split(':').collect();
    let secs: i64 = match parts.len() {
        1 => parts[0].parse().ok()?,
        2 => parts[0].parse::<i64>().ok()? * 60 + parts[1].parse::<i64>().ok()?,
        3 => {
            parts[0].parse::<i64>().ok()? * 3600
                + parts[1].parse::<i64>().ok()? * 60
                + parts[2].parse::<i64>().ok()?
        }
        _ => return None,
    };
    Some(days * 86400 + secs)
}

/// Per-process runtime registry written by the pi extension at session_start
/// (~/.pi/agent/runtime/<pid>.jsonl). Each pi writes ONLY its own pid file —
/// a private identity slot, so the desktop maps a process (by pid or rmux
/// pane_pid) straight to its session: no shared mutable state, no heuristics
/// for registered pis. Validation: one batched ps existence + elapsed-time vs
/// registry-age consistency (rejects pid reuse: a fresh process would be
/// younger than the registry by more than the startup latency). Invalid entries
/// are ignored, never deleted by this read-only inventory.
fn runtime_registry() -> HashMap<u32, RuntimeEntry> {
    #[cfg(test)] switching_tests::record("registry");
    // One batch per source-scoped 2s inventory, never per-entry kill/ps.
    let source = inventory_source();
    type RegCache = Option<(std::time::Instant, InventorySource, HashMap<u32, RuntimeEntry>)>;
    static CACHE: OnceLock<Mutex<RegCache>> = OnceLock::new();
    // Serialize cold misses as well as hits; equivalent concurrent readers share one fill.
    let mut cache = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
    {
        if let Some((at, prev_source, res)) = cache.as_ref() {
            if *prev_source == source && at.elapsed() < std::time::Duration::from_secs(2) {
                return res.clone();
            }
        }
    }
    let dir = source.root.join("runtime");
    let remote = source.remote;
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0);
    let mut parsed: Vec<(u32, i64, RuntimeEntry)> = Vec::new();
    if let Ok(fd) = fs::read_dir(&dir) {
        for f in fd.flatten() {
            let p = f.path();
            let Some(name) = p.file_name().and_then(|n| n.to_str()).map(|s| s.to_string()) else {
                continue;
            };
            let Some(pid) = name.strip_suffix(".jsonl").and_then(|s| s.parse::<u32>().ok()) else {
                continue;
            };
            let Ok(text) = fs::read_to_string(&p) else { continue };
            let Ok(v) = serde_json::from_str::<Value>(&text) else { continue };
            if v.get("pid").and_then(Value::as_u64).is_some_and(|p| p != pid as u64) { continue; }
            let Some(mut session_path) = v
                .get("sessionPath")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string())
            else {
                continue;
            };
            // A remote runtime registry contains host-side absolute paths.
            // Translate them into the local rsync cache namespace, otherwise
            // Path::is_file() rejects the strongest pid→session evidence and
            // the mapper falls back to a stale/polluted @pi_session option.
            if remote {
                let Some(path) = remote_session_path(&session_path, &source.root) else { continue };
                session_path = path;
            }
            // 扩展写 Date.now()(毫秒),归一化为秒(旧格式可能已是秒)
            let started_at_raw = v.get("startedAt").and_then(|x| x.as_i64()).unwrap_or(0);
            let started_at = if started_at_raw > 10_000_000_000 {
                started_at_raw / 1000
            } else {
                started_at_raw
            };
            parsed.push((pid, started_at, RuntimeEntry {
                pid,
                pane_pid: v.get("panePid").and_then(|x| x.as_i64()).map(|x| x as u32),
                session_path,
                cwd: v.get("cwd").and_then(|x| x.as_str()).map(|s| s.to_string()).unwrap_or_default(),
                tty: v.get("tty").and_then(|x| x.as_str()).map(|s| s.to_string()).unwrap_or_default(),
            }));
        }
    }
    // ONE batch validates existence AND elapsed time, including startedAt=0.
    // The source snapshot's clock is fixed at capture, never desktop now.
    let snapshot = remote.then(|| read_remote_ps_snapshot(&source.root)).flatten();
    let observed_at = if remote { snapshot.as_ref().map(|s| s.observed_at) } else { Some(now) };
    let out = validate_runtime_batch(parsed, observed_at, |pids| {
        if remote {
            snapshot.as_ref().map(|s| s.batch(pids)).unwrap_or_default()
        } else {
            batch_ps(pids)
        }
    });
    *cache =
        Some((std::time::Instant::now(), source, out.clone()));
    out
}

// Host absolute paths must never be resolved against desktop session files.
fn remote_session_path(path: &str, root: &Path) -> Option<String> {
    let rel = Path::new(path).strip_prefix(root).ok().map(PathBuf::from).or_else(|| {
        path.find("/.pi/agent/").map(|i| PathBuf::from(&path[i + "/.pi/agent/".len()..]))
    })?;
    if rel.is_absolute() || rel.components().any(|c| matches!(c, std::path::Component::ParentDir)) {
        return None;
    }
    Some(root.join(rel).to_string_lossy().into_owned())
}

#[derive(Clone)]
struct SourceProcess {
    tty: String,
    etime: i64,
    command: String,
}
struct RemoteProcessSnapshot {
    observed_at: i64,
    processes: HashMap<u32, SourceProcess>,
}
impl RemoteProcessSnapshot {
    fn batch(&self, pids: &[u32]) -> HashMap<u32, (i64, String)> {
        pids.iter().filter_map(|pid| self.processes.get(pid)
            .map(|p| (*pid, (p.etime, p.command.clone())))).collect()
    }
}

// Malformed rows are not liveness evidence. Legacy snapshots use a fixed file
// mtime; modern snapshots carry the source clock captured with the PS rows.
fn parse_remote_ps_snapshot(text: &str, legacy_time: i64) -> Option<RemoteProcessSnapshot> {
    let mut lines = text.lines();
    let mut pending = None;
    let observed_at = if text.starts_with("---TIME---") {
        if lines.next()? != "---TIME---" { return None; }
        let time = snapshot_source_time(text)?;
        lines.next()?;
        if time <= 0 || lines.next()? != "---PS---" { return None; }
        time
    } else {
        pending = lines.next();
        if pending == Some("---PS---") { pending = None; }
        legacy_time
    };
    let mut processes = HashMap::new();
    for line in pending.into_iter().chain(lines) {
        if line.trim().is_empty() { continue; }
        let mut parts = line.split_whitespace();
        let pid = parts.next()?.parse::<u32>().ok().filter(|p| *p > 0)?;
        let tty = parts.next()?.to_string();
        let etime = parse_etime(parts.next()?).filter(|e| *e >= 0)?;
        let command = parts.collect::<Vec<_>>().join(" ");
        if command.is_empty() || processes.contains_key(&pid) { return None; }
        processes.insert(pid, SourceProcess { tty, etime, command });
    }
    Some(RemoteProcessSnapshot { observed_at, processes })
}
fn read_remote_ps_snapshot(root: &Path) -> Option<RemoteProcessSnapshot> {
    let path = root.join("ps_snapshot.txt");
    let text = fs::read_to_string(&path).ok()?;
    let legacy_time = fs::metadata(path).ok()?.modified().ok()?
        .duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64;
    parse_remote_ps_snapshot(&text, legacy_time)
}
fn remote_process_observed_at() -> Option<i64> {
    read_remote_ps_snapshot(&pi_agent_dir()).map(|s| s.observed_at)
}

fn validate_runtime_batch(
    parsed: Vec<(u32, i64, RuntimeEntry)>,
    observed_at: Option<i64>,
    lookup: impl FnOnce(&[u32]) -> HashMap<u32, (i64, String)>,
) -> HashMap<u32, RuntimeEntry> {
    let Some(now) = observed_at else { return HashMap::new() };
    let mut pids: Vec<_> = parsed.iter().map(|(pid, _, _)| *pid).collect();
    pids.sort_unstable();
    pids.dedup();
    let processes = lookup(&pids);
    parsed.into_iter().filter_map(|(pid, started_at, entry)| {
        let (etime, command) = processes.get(&pid)?;
        if *etime < 0 || command.is_empty() { return None; }
        // Preserve private SDK caller slots even when command is not 'pi'.
        // Missing startedAt skips only age comparison, NOT PID existence.
        if started_at > 0 && *etime < now - started_at - 300 { return None; }
        Some((pid, entry))
    }).collect()
}

fn parse_remote_panes(text: &str) -> Option<Vec<(u32, bool)>> {
    let mut panes = Vec::new();
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let mut parts = line.split_whitespace();
        let target = parts.next()?;
        let (window, index) = target.rsplit_once('.')?;
        if !window.contains(':') || index.parse::<u32>().is_err() { return None; }
        let pid = parts.next()?.parse::<u32>().ok().filter(|p| *p > 0)?;
        let dead = match parts.next()? { "0" => false, "1" => true, _ => return None };
        panes.push((pid, dead));
    }
    Some(panes)
}
fn remote_terminal_inventory(root: &Path, registry: &HashMap<u32, RuntimeEntry>) -> Vec<(u32, String, String)> {
    let Some(ps) = read_remote_ps_snapshot(root) else { return Vec::new() };
    let Some(panes) = fs::read_to_string(root.join("rmux_snapshot.txt")).ok()
        .and_then(|s| parse_remote_panes(&s)) else { return Vec::new() };
    let mut pane_ttys = HashSet::new();
    for (pid, dead) in panes {
        if dead { continue; }
        let tty = ps.processes.get(&pid).map(|p| p.tty.as_str()).or_else(|| {
            registry.values().find(|e| e.pane_pid == Some(pid))
                .and_then(|e| ps.processes.get(&e.pid)).map(|p| p.tty.as_str())
        });
        // The source PS is Pi-filtered: a shell pane may be absent. Without a
        // validated child slot/TTY we cannot safely label other PIDs non-pane.
        let Some(tty) = tty.filter(|t| *t != "??" && *t != "?" && !t.is_empty()) else { return Vec::new() };
        pane_ttys.insert(tty.trim_start_matches("/dev/").to_string());
    }
    registry.values().filter_map(|e| {
        let process = ps.processes.get(&e.pid)?;
        let tty = process.tty.trim_start_matches("/dev/");
        if e.pane_pid.is_some() || tty.is_empty() || tty == "??" || tty == "?"
            || pane_ttys.contains(tty) || e.cwd.is_empty() || !Path::new(&e.session_path).is_file() {
            return None;
        }
        Some((e.pid, e.cwd.clone(), e.session_path.clone()))
    }).collect()
}

fn snapshot_source_time(text: &str) -> Option<i64> {
    let mut lines = text.lines();
    if lines.next()? != "---TIME---" { return None; }
    lines.next()?.trim().parse().ok()
}

/// Registered terminal pis, registry-driven: entries with panePid == None
/// (the extension found no tmux pane for this process) whose tty is NOT an
/// rmux pane tty — a failed tty lookup would leave panePid null even for a
/// pane-resident pi, so the tty cross-check keeps those in the rmux bucket.
/// Returns (pid, cwd, session_path). This replaces the `ps comm=pi` scan as
/// the primary terminal-pi enumeration: the registry is the single source of
/// truth (enumerate + attribute + liveness all from one place).
// 全量进程行:本地实时 ps,远程读同步快照。格式 "pid tty etime command"。
// 远程快照只含 pi 进程(同步时 grep),足够运行状态判定。
fn ps_lines() -> Vec<String> {
    if crate::remote::current_host().is_some() {
        return read_remote_ps_snapshot(&pi_agent_dir()).map(|s| s.processes.into_iter()
            .map(|(pid, p)| format!("{pid} {} {} {}", p.tty, p.etime, p.command)).collect())
            .unwrap_or_default();
    }
    // list_projects, list_sessions and list_running execute back-to-back in a
    // single refresh. Share one process snapshot instead of spawning/scanning
    // `ps` three or more times.
    let source = inventory_source();
    type PsCache = Option<(std::time::Instant, InventorySource, Vec<String>)>;
    static CACHE: OnceLock<Mutex<PsCache>> = OnceLock::new();
    // Serialize cold misses as well as hits; equivalent concurrent readers share one fill.
    let mut cache = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
    {
        if let Some((at, prev_source, lines)) = cache.as_ref() {
            if *prev_source == source && at.elapsed() < std::time::Duration::from_secs(2) {
                return lines.clone();
            }
        }
    }
    let lines: Vec<String> = inventory_command("ps")
        .args(["-eo", "pid=,tty=,etime=,command="])
        .env("PATH", full_path())
        .output()
        .map(|o| {
            String::from_utf8_lossy(&o.stdout)
                .lines()
                .map(|s| s.to_string())
                .collect()
        })
        .unwrap_or_default();
    *cache =
        Some((std::time::Instant::now(), source, lines.clone()));
    lines
}

/// 某个 pid 的进程行(pid tty etime command)。
/// remote: read from the synced ps snapshot (host pids never appear in the
/// local ps — using it here made every remote pane look dead).
fn pid_lines_for_lookup() -> Vec<String> {
    ps_lines()
}

fn pid_line(pid: u32) -> Option<String> {
    pid_lines_for_lookup().into_iter().find(|l| {
        l.split_whitespace()
            .next()
            .and_then(|p| p.parse::<u32>().ok())
            == Some(pid)
    })
}

/// pid -> (etime_secs, command). ONE `ps -p` call for many pids.
/// Per-pid full `ps -axo` scans (pid_line) were the dominant cost of the
/// runtime map: with a populated registry the reuse-guard alone spawned a
/// full ps per entry (~190ms each → 5s total for rmux_runtime_map).
fn batch_ps(pids: &[u32]) -> HashMap<u32, (i64, String)> {
    let mut out = HashMap::new();
    if pids.is_empty() {
        return out;
    }
    if crate::remote::current_host().is_some() {
        return read_remote_ps_snapshot(&pi_agent_dir()).map(|s| s.batch(pids)).unwrap_or_default();
    }
    let wanted: HashSet<u32> = pids.iter().copied().filter(|p| *p > 0).collect();
    if wanted.is_empty() { return out; }
    let list = wanted.iter().map(|p| p.to_string()).collect::<Vec<_>>().join(",");
    let Ok(res) = inventory_command("ps")
        .args(["-p", &list, "-o", "pid=,etime=,command="])
        .env("PATH", full_path())
        .output()
    else {
        return out;
    };
    for line in String::from_utf8_lossy(&res.stdout).lines() {
        let mut it = line.split_whitespace();
        let (Some(pid_s), Some(etime_s)) = (it.next(), it.next()) else { continue };
        let Ok(pid) = pid_s.parse::<u32>() else { continue };
        if !wanted.contains(&pid) { continue; }
        let Some(etime) = parse_etime(etime_s).filter(|e| *e >= 0) else { continue };
        let cmd: String = it.collect::<Vec<_>>().join(" ");
        if !cmd.is_empty() { out.insert(pid, (etime, cmd)); }
    }
    out
}

/// Legacy targeted lookup; bulk inventory uses batch_ps instead.
#[allow(dead_code)]
pub fn pid_alive(pid: u32) -> bool {
    if crate::remote::current_host().is_some() {
        return pid_line(pid).is_some();
    }
    inventory_command("kill")
        .args(["-0", &pid.to_string()])
        .status()
        .map(|s| s.success())
        .unwrap_or(false)
}

fn local_pane_ttys() -> HashSet<String> {
    type PaneCache = Option<(std::time::Instant, InventorySource, HashSet<String>)>;
    static CACHE: OnceLock<Mutex<PaneCache>> = OnceLock::new();
    let source = inventory_source();
    if source.remote { return HashSet::new(); }
    let mut cache = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
    if let Some((at, previous, ttys)) = cache.as_ref() {
        if *previous == source && at.elapsed() < std::time::Duration::from_secs(2) {
            return ttys.clone();
        }
    }
    let mut pane_ttys: HashSet<String> = HashSet::new();
    if let Ok(res) = inventory_command("rmux")
        .args(["list-panes", "-a", "-F", "#{pane_tty}"])
        .env("PATH", full_path())
        .output()
    {
        for line in String::from_utf8_lossy(&res.stdout).lines() {
            let t = line.trim().trim_start_matches("/dev/");
            if !t.is_empty() {
                pane_ttys.insert(t.to_string());
            }
        }
    }
    *cache = Some((std::time::Instant::now(), source, pane_ttys.clone()));
    pane_ttys
}

fn registry_terminal_pis() -> Vec<(u32, String, String)> {
    registry_terminal_pis_with_registry(&runtime_registry())
}

fn registry_terminal_pis_with_registry(registry: &HashMap<u32, RuntimeEntry>) -> Vec<(u32, String, String)> {
    if crate::remote::current_host().is_some() {
        let source = inventory_source();
        return remote_terminal_inventory(&source.root, registry);
    }
    let pane_ttys = local_pane_ttys();
    let mut out = Vec::new();
    for e in registry.values() {
        if e.pane_pid.is_some() {
            continue;
        }
        if !e.tty.is_empty() && pane_ttys.contains(&e.tty) {
            continue; // actually pane-resident (lookup failed at start)
        }
        out.push((e.pid, e.cwd.clone(), e.session_path.clone()));
    }
    out
}

pub fn session_has_live_terminal_pi(session_path: &str) -> bool {
    if crate::remote::current_host().is_some() {
        return registry_terminal_pis().iter().any(|(_, _, path)| path == session_path);
    }
    let path = Path::new(session_path);
    if session_file_running(path) {
        return true;
    }
    // pid 注册表直连:存在 pane_pid 为空的注册表条目指向本会话(终端 pi)
    if runtime_registry()
        .values()
        .any(|e| e.session_path == session_path && e.pane_pid.is_none())
    {
        return true;
    }
    let cwd = session_header(session_path)
        .map(|d| d.cwd)
        .unwrap_or_default();
    let reg_pids: HashSet<u32> = registry_terminal_pis().iter().map(|(p, _, _)| *p).collect();
    let term_n = alive_terminal_pis()
        .iter()
        .filter(|(p, c)| *c == cwd && !reg_pids.contains(p))
        .count();
    if term_n == 0 {
        return false;
    }
    let Some(dir) = path.parent() else {
        return false;
    };
    let rmux_map = rmux_runtime_map();
    let mut mains: Vec<(i64, String)> = Vec::new();
    if let Ok(fd) = fs::read_dir(dir) {
        for f in fd.flatten() {
            let p = f.path();
            let name = f.file_name().to_string_lossy().to_string();
            if !name.ends_with(".jsonl") || name.contains("subagent-task-") {
                continue;
            }
            let spath = p.to_string_lossy().into_owned();
            if rmux_map.get(&spath).map(|r| !r.dead).unwrap_or(false) {
                continue;
            }
            let mt = fmetadata(&p).map(|m| m.mtime).unwrap_or(0);
            mains.push((mt, spath));
        }
    }
    mains.sort_by_key(|a| std::cmp::Reverse(a.0));
    mains.iter().take(term_n).any(|(_, p)| p == session_path)
}

// agent_settled/idle ends a TURN, not a TUI process. Only use worker-log
// completion to correct a historical fallback lacking any live Pi evidence.
fn pane_pi_liveness(dead: bool, exact: bool, task_alive: bool, worker: bool,
    terminal: bool, pane_command: Option<&str>) -> Option<bool> {
    if dead { return Some(false); }
    if exact || task_alive { return Some(true); }
    if !worker && pane_command.is_some_and(is_pi_command) { return Some(true); }
    if worker && terminal && pane_command.is_some_and(|cmd| !is_pi_command(cmd)) {
        return Some(false);
    }
    None // missing snapshot, unregistered shell/SDK runner: NOT dead
}

// rmux window/session names are user text, not necessarily ASCII UUIDs.
fn trailing_id12(name: &str) -> Option<String> {
    let suffix = name.get(name.len().checked_sub(12)?..)?;
    let bytes = suffix.as_bytes();
    (bytes[8] == b'-' && bytes[..8].iter().all(u8::is_ascii_hexdigit)
        && bytes[9..].iter().all(u8::is_ascii_hexdigit)).then(|| suffix.to_string())
}

fn window_id8(name: &str) -> Option<&str> {
    name.strip_prefix('s')?.get(..8)
        .filter(|id| id.bytes().all(|b| b.is_ascii_hexdigit()))
}

fn insert_runtime(out: &mut HashMap<String, RmuxRuntime>, path: String, rt: RmuxRuntime) {
    if out.get(&path).is_some_and(|old| runtime_rank(old.dead, old.pi_alive)
        >= runtime_rank(rt.dead, rt.pi_alive)) { return; }
    out.insert(path, rt);
}

pub fn rmux_runtime_map() -> HashMap<String, RmuxRuntime> {
    rmux_runtime_map_with_evidence(None, None)
}

fn rmux_runtime_map_with_evidence(
    registry: Option<&HashMap<u32, RuntimeEntry>>, alive: Option<&HashSet<String>>,
) -> HashMap<String, RmuxRuntime> {
    let source = inventory_source();
    type RmuxCache = Option<(std::time::Instant, InventorySource, HashMap<String, RmuxRuntime>)>;
    static CACHE: OnceLock<Mutex<RmuxCache>> = OnceLock::new();
    // Serialize cold misses as well as hits; equivalent concurrent readers share one fill.
    let mut cache = CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
    {
        if let Some((at, prev_source, res)) = cache.as_ref() {
            if *prev_source == source && at.elapsed() < std::time::Duration::from_secs(2) {
                return res.clone();
            }
        }
    }
    let mut out = HashMap::new();
    let owned_registry;
    let registry = match registry {
        Some(registry) => registry,
        None => { owned_registry = runtime_registry(); &owned_registry }
    };
    let res: std::process::Output = if crate::remote::current_host().is_some() {
        // 远程:读同步时的 rmux 快照(格式与本地 list-panes 一致)
        let snap = crate::remote::agent_root().join("rmux_snapshot.txt");
        match fs::read_to_string(snap) {
            Ok(t) if parse_remote_panes(&t).is_some() => std::process::Output {
                status: std::process::ExitStatus::default(),
                stdout: t.into_bytes(),
                stderr: Vec::new(),
            },
            _ => {
                *cache = Some((std::time::Instant::now(), source, out.clone()));
                return out;
            }
        }
    } else {
        match inventory_command("rmux")
            .args(["list-panes", "-a", "-F", "#{session_name}:#{window_name}.#{pane_index} #{pane_pid} #{pane_dead} #{@pi_session}"])
            .env("PATH", full_path())
            .output()
        {
            Ok(o) => o,
            Err(_) => {
                *cache = Some((std::time::Instant::now(), source, out.clone()));
                return out;
            }
        }
    };

    // ---------- batched process liveness / etime / command ----------
    // local: ONE `ps -p <all pane pids>` covers liveness + etime + command
    // (previously: kill -0 per pane + a full ps scan per registry entry and
    // per bare pane — measured 5s on this machine). remote: snapshot-based
    // pid_alive, no subprocesses.
    let remote = crate::remote::current_host().is_some();
    let mut pane_pids: Vec<u32> = Vec::new();
    for line in String::from_utf8_lossy(&res.stdout).lines() {
        if let Some(pid) = line.split_whitespace().nth(1).and_then(|s| s.parse::<u32>().ok()) {
            pane_pids.push(pid);
        }
    }
    let ps_info = batch_ps(&pane_pids);
    // attached clients: ONE `rmux list-clients -F` call (this rmux lists ALL
    // clients by default — unlike tmux, it has no `-a` flag, which errors).
    // Was one `list-clients -t <session>` subprocess per session (~32 spawns).
    // remote: the snapshot carries no client info, so attached stays false
    // (previously it queried the LOCAL rmux, which was wrong anyway).
    let mut attached_sess: HashSet<String> = HashSet::new();
    if !remote {
        if let Ok(cres) = inventory_command("rmux")
            .args(["list-clients", "-F", "#{client_session}"])
            .env("PATH", full_path())
            .output()
        {
            for line in String::from_utf8_lossy(&cres.stdout).lines() {
                let t = line.trim();
                if !t.is_empty() {
                    attached_sess.insert(t.to_string());
                }
            }
        }
    }

    // Build id8 -> path, id12 -> path and taskId -> path indexes lazily and
    // cache them by project directory mtimes (only file add/remove changes them).
    type FilenameMaps = (HashMap<String, String>, HashMap<String, String>, HashMap<String, String>);
    fn sessions_dir_stamps(root: &Path) -> Vec<(PathBuf, Option<std::time::SystemTime>)> {
        let mut stamps = Vec::new();
        let root_mt = fs::metadata(root).ok().and_then(|m| m.modified().ok());
        stamps.push((root.to_path_buf(), root_mt));
        if let Ok(rd) = fs::read_dir(root) {
            for dir in rd.flatten() {
                let p = dir.path();
                if p.is_dir() {
                    let mt = fs::metadata(&p).ok().and_then(|m| m.modified().ok());
                    stamps.push((p, mt));
                }
            }
        }
        stamps.sort_by(|a, b| a.0.cmp(&b.0));
        stamps
    }
    fn build_filename_maps(root: &Path) -> FilenameMaps {
        let mut id8_map: HashMap<String, String> = HashMap::new();
        let mut id12_map: HashMap<String, String> = HashMap::new();
        let mut task_map: HashMap<String, String> = HashMap::new();
        if let Ok(rd) = fs::read_dir(root) {
            for dir in rd.flatten() {
                if let Ok(entries) = fs::read_dir(dir.path()) {
                    for f in entries.flatten() {
                        let name = f.file_name().to_string_lossy().to_string();
                        if !name.ends_with(".jsonl") {
                            continue;
                        }
                        let p = f.path().to_string_lossy().into_owned();
                        if name.contains("subagent-") {
                            // <ts>_subagent-task-<taskId>.jsonl (or _subagent-<taskId>)
                            let tail = &name[name.rfind("subagent-").unwrap() + "subagent-".len()..];
                            if let Some(tid) = extract_task_id(tail) {
                                task_map.entry(tid).or_insert_with(|| p.clone());
                            }
                        } else if let Some(pos) = name.find('_') {
                            // main session: <ts>_<uuid>.jsonl -> id8 from the uuid part
                            let id_part = &name[pos + 1..];
                            if id_part.len() >= 13 && id_part.as_bytes()[8] == b'-' {
                                let id8 = &id_part[..8];
                                if id8.chars().all(|c| c.is_ascii_hexdigit()) {
                                    // id8 prefix collision (two sessions sharing the
                                    // first 8 chars): keep the freshest mtime — the
                                    // window's pi was created for the most recent one
                                    match id8_map.get(id8) {
                                        Some(existing) => {
                                            let new_mt = fmetadata(&f.path()).map(|m| m.mtime).unwrap_or(0);
                                            let old_mt = fmetadata(Path::new(existing)).map(|m| m.mtime).unwrap_or(0);
                                            if new_mt > old_mt {
                                                id8_map.insert(id8.to_string(), p.clone());
                                            }
                                        }
                                        None => {
                                            id8_map.insert(id8.to_string(), p.clone());
                                        }
                                    }
                                    // id12 ("019fec06-2f1", dash at byte 8): window
                                    // names pi-<cwd>-<id12> carry this exactly.
                                    let Some(id12) = id_part.get(..12).filter(|id| {
                                        id.as_bytes()[9..].iter().all(u8::is_ascii_hexdigit)
                                    }) else { continue };
                                    match id12_map.get(id12) {
                                        Some(existing) => {
                                            let new_mt = fmetadata(&f.path()).map(|m| m.mtime).unwrap_or(0);
                                            let old_mt = fmetadata(Path::new(existing)).map(|m| m.mtime).unwrap_or(0);
                                            if new_mt > old_mt {
                                                id12_map.insert(id12.to_string(), p.clone());
                                            }
                                        }
                                        None => {
                                            id12_map.insert(id12.to_string(), p.clone());
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
        (id8_map, id12_map, task_map)
    }
    fn cached_filename_maps() -> FilenameMaps {
        type MapsCache = Option<(PathBuf, Vec<(PathBuf, Option<std::time::SystemTime>)>, FilenameMaps)>;
        static MAPS_CACHE: OnceLock<Mutex<MapsCache>> = OnceLock::new();
        let root = sessions_dir();
        let stamps = sessions_dir_stamps(&root);
        let mut cache = MAPS_CACHE.get_or_init(|| Mutex::new(None)).lock().unwrap();
        if let Some((prev_root, prev_stamps, maps)) = cache.as_ref() {
            if *prev_root == root && *prev_stamps == stamps {
                return maps.clone();
            }
        }
        let maps = build_filename_maps(&root);
        *cache = Some((root, stamps, maps.clone()));
        maps
    }
    let filename_maps_cell: std::cell::OnceCell<FilenameMaps> = std::cell::OnceCell::new();
    let get_filename_maps = || filename_maps_cell.get_or_init(cached_filename_maps);

    let owned_alive;
    let alive_tasks = match alive {
        Some(alive) => alive,
        None => { owned_alive = alive_task_ids(); &owned_alive }
    };
    // Identity-proven live panes outrank unknown/historical locations.
    let add = |path: String, target: String, sess: &str, pid: u32, dead: bool, out: &mut HashMap<String, RmuxRuntime>| {
        let exact = registry.values().any(|e| e.session_path == path
            && (e.pid == pid || e.pane_pid == Some(pid)));
        let task = Path::new(&path).file_name().and_then(|n| n.to_str()).and_then(task_id_from_filename)
            .or_else(|| extract_task_id(&target));
        let terminal = task.as_ref().is_some_and(|t| matches!(last_task_event(
            &pi_agent_dir().join("agent-logs").join(format!("task-{t}.jsonl"))), LastTaskEvent::Terminal));
        let task_alive = task.as_ref().is_some_and(|t| alive_tasks.contains(t));
        let cmd = ps_info.get(&pid).map(|(_, cmd)| cmd.as_str());
        let pi_alive = if agy_transcript_conversation(&path).is_some() {
            agy_pane_liveness(dead, exact, &path, cmd)
        } else {
            pane_pi_liveness(dead, exact, task_alive, task.is_some(), terminal, cmd)
        };
        let rt = RmuxRuntime { target, attached: attached_sess.contains(sess), dead, pi_alive };
        insert_runtime(out, path, rt);
    };

    for line in String::from_utf8_lossy(&res.stdout).lines() {
        let mut parts = line.splitn(4, ' ');
        let (target, pid_s) = (parts.next().unwrap_or("").trim(), parts.next().unwrap_or("").trim());
        let dead = parts.next().unwrap_or("").trim() == "1";
        let opt = parts.next().unwrap_or("").trim().to_string();
        let Ok(pid) = pid_s.parse::<u32>() else { continue };
        let sess = target.split(':').next().unwrap_or("").to_string();
        // pid 注册表直连(最硬证据):pane 的 pid 或 pane_pid 在注册表里 →
        // 直接归属该会话,胜过任何选项/窗口名/启发式。会话文件必须仍存在
        // (被 /new 删除的会话不应吞掉真实归属,落到下方兜底)。
        if let Some(entry) = registry.get(&pid) {
            if Path::new(&entry.session_path).is_file() {
                add(entry.session_path.clone(), target.to_string(), &sess, pid, dead, &mut out);
                continue;
            }
        }
        if let Some(entry) = registry.values().find(|e| e.pane_pid == Some(pid)) {
            if Path::new(&entry.session_path).is_file() {
                add(entry.session_path.clone(), target.to_string(), &sess, pid, dead, &mut out);
                continue;
            }
        }
        // AGY keeps its exact conversation id in argv. This also recognizes
        // manually opened panes and overrides a stale option after resuming
        // a different conversation. Never resolve local AGY paths for remote panes.
        if !remote {
            if let Some(id) = ps_info.get(&pid).and_then(|(_, cmd)| agy_command_conversation(cmd)) {
                let path = crate::agy::agy_dir().join("brain").join(id)
                    .join(".system_generated/logs/transcript.jsonl");
                if path.is_file() {
                    add(path.to_string_lossy().into_owned(), target.to_string(), &sess, pid, dead, &mut out);
                    continue;
                }
            }
        }
        let win = target.split(':').nth(1).unwrap_or("").to_string();
        // Desktop-created sessions carry the id12 at the end of the SESSION
        // name (`pi-<cwd>-<id12>`) while some older layouts put it in the
        // window name. Check both. This is an important fallback when a
        // foreign terminal pi has polluted @pi_session.
        let win_id12 = trailing_id12(&win).or_else(|| trailing_id12(&sess));
        // remote snapshots record the HOST-side absolute path (~/.pi/agent/...);
        // map it into our local cache dir so is_file() and the map key match
        // the paths the UI passes (cache-relative session_path).
        let opt_effective: String = if remote {
            remote_session_path(&opt, &source.root).unwrap_or_default()
        } else {
            opt.clone()
        };
        let opt_is_file = !opt_effective.is_empty() && Path::new(&opt_effective).is_file();
        let opt_matches_win = opt_is_file && win_id12.as_ref().map_or(false, |w| {
            let id = agy_transcript_conversation(&opt).map(str::to_string).or_else(|| {
                Path::new(&opt).file_name().and_then(|n| n.to_str())
                    .and_then(|n| n.find('_').map(|pos| n[pos + 1..].to_string()))
            });
            id.is_some_and(|uuid| uuid.get(..12) == Some(w.as_str()))
        });
        // authoritative: the window records which session it was created for
        // (set by ensure_rmux_window). this beats the id8-prefix heuristic,
        // which misattributes windows when two sessions share the first 8
        // chars of their uuid. A conflicting option is treated as absent.
        if opt_is_file && (win_id12.is_none() || opt_matches_win) {
            add(opt_effective.clone(), target.to_string(), &sess, pid, dead, &mut out);
            continue;
        }
        // name-based id12 lookup (option missing or polluted by a foreign pi)
        if let Some(id12) = &win_id12 {
            if let Some(p) = get_filename_maps().1.get(id12) {
                add(p.clone(), target.to_string(), &sess, pid, dead, &mut out);
                continue;
            }
            // the window names a session whose file no longer exists; the
            // recorded option is still a valid file — prefer it over the weak
            // cwd/freshness heuristics below
            if opt_is_file {
                add(opt_effective.clone(), target.to_string(), &sess, pid, dead, &mut out);
                continue;
            }
        }
        // Open TUI main: window s<id8>
        if let Some(id8) = window_id8(&win) {
            if let Some(p) = get_filename_maps().0.get(id8) {
                add(p.clone(), target.to_string(), &sess, pid, dead, &mut out);
            }
            continue;
        }
        // subagent: window <agent>-<taskId>
        if let Some(tid) = extract_task_id(&win) {
            if let Some(p) = get_filename_maps().2.get(&tid) {
                add(p.clone(), target.to_string(), &sess, pid, dead, &mut out);
                continue;
            }
        }
        // fallback: pi scrubs its argv to just "pi", so pane command lines can
        // not reveal the session. For a bare `pi` pane (e.g. the `pim` helper
        // creates sessions named pi-<proj> with a generic window name), map by
        // the pane's cwd -> the freshest main session of that project.
        // local: cmd/etime come from the batched ps call; remote: snapshot.
        let bare_cmd: Option<(i64, String)> = if remote {
            pid_line(pid).map(|l| {
                let cmd = l.split_whitespace().nth(3).unwrap_or("").to_string();
                (0i64, cmd)
            })
        } else {
            ps_info.get(&pid).cloned()
        };
        if let Some((etime, cmd)) = bare_cmd {
            if cmd.trim() == "pi" {
                if let Some(p) = pane_cwd_session(&pid, (etime > 0).then_some(etime), &out) {
                    add(p, target.to_string(), &sess, pid, dead, &mut out);
                    continue;
                }
            }
            for tok in cmd.split_whitespace() {
                if tok == "--session" {
                    continue;
                }
                let clean = tok.trim_matches('\'');
                if clean.ends_with(".jsonl") && clean.contains("sessions/") {
                    let path = if remote { remote_session_path(clean, &source.root) } else { Some(clean.to_string()) };
                    if let Some(path) = path {
                        add(path, target.to_string(), &sess, pid, dead, &mut out);
                    }
                    break;
                }
            }
        }
    }
    *cache =
        Some((std::time::Instant::now(), source, out.clone()));
    out
}

/// Map a bare `pi` pane (cwd known, session not discoverable from argv or the
/// window name) to a main session of its project that is not already claimed
/// by another rmux pane.
///
/// pi resumes the latest session as of launch, so we pick the session whose
/// mtime is closest to the pane pi's start time. A plain "current freshest"
/// rule breaks when a DIFFERENT pi (e.g. a terminal one) is actively writing
/// its own session right now: that session would win by mtime but is not the
/// one this pane is running.
fn pane_cwd_session(
    pid: &u32,
    etime: Option<i64>, // from the batched ps call; None -> snapshot-based lookup
    already: &HashMap<String, RmuxRuntime>,
) -> Option<String> {
    if crate::remote::current_host().is_some() { return None; }
    let cwd = lsof_cwd(*pid)?;
    let dir = sessions_dir().join(encode_dir_name(&cwd));
    let start = match etime {
        Some(e) => {
            let now = std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .ok()?
                .as_secs() as i64;
            now - e
        }
        None => process_start_epoch(*pid)?,
    };
    let mut best: Option<(i64, String)> = None; // (|created - start|, path)
    if let Ok(fd) = fs::read_dir(&dir) {
        for f in fd.flatten() {
            let name = f.file_name().to_string_lossy().to_string();
            if !name.ends_with(".jsonl") || name.contains("subagent-") {
                continue;
            }
            let p = f.path().to_string_lossy().into_owned();
            if already.contains_key(&p) {
                continue;
            }
            // filename leading timestamp <ts>_<uuid>.jsonl is the session
            // CREATION time — the pi starts it at that instant. file mtime is
            // the LAST write: it misleads once the session is used later (an
            // active session's mtime is far from start) or a decoy session
            // (created moments before, never written) wins by luck.
            let created = name
                .split('_')
                .next()
                .and_then(parse_filename_ts)
                .unwrap_or_else(|| fmetadata(&f.path()).map(|m| m.mtime).unwrap_or(0));
            let dist = (created - start).abs();
            if best.as_ref().map(|(b, _)| dist < *b).unwrap_or(true) {
                best = Some((dist, p));
            }
        }
    }
    best.map(|(_, p)| p)
}

/// Parse the session filename timestamp "2026-08-11T13-18-24-851Z" (dashes)
/// into an epoch, normalizing to parse_iso_ts's "T13:18:24.851Z" (colons).
fn parse_filename_ts(s: &str) -> Option<i64> {
    let t = s.find('T')?;
    let date = &s[..t];
    let rest = s[t + 1..].trim_end_matches('Z');
    let parts: Vec<&str> = rest.split('-').collect();
    if parts.len() != 4 {
        return None;
    }
    parse_iso_ts(&format!("{}T{}:{}:{}.{}Z", date, parts[0], parts[1], parts[2], parts[3]))
}

/// Epoch seconds when the process started. macOS `ps` has no `etimes`, so we
/// parse `etime` (formats: MM:SS, HH:MM:SS, D-HH:MM:SS).
fn process_start_epoch(pid: u32) -> Option<i64> {
    let line = pid_line(pid)?;
    let secs = parse_etime(line.split_whitespace().nth(2)?)?;
    let now = if crate::remote::current_host().is_some() {
        remote_process_observed_at()?
    } else {
        std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).ok()?.as_secs() as i64
    };
    Some(now - secs)
}

/// 目录指纹:所有 jsonl 文件的 (mtime,size)。文件内容变化(写入)不更新
/// 目录 mtime,必须逐文件 stat;258+ 文件的 stat ~10ms,比全扫(4s+)快得多。
#[allow(dead_code)]
fn dir_fingerprint(dir: &std::path::Path) -> Option<Vec<(String, i64, u64)>> {
    let mut v = Vec::new();
    for f in fs::read_dir(dir).ok()?.flatten() {
        let md = fmetadata(&f.path())?;
        v.push((f.file_name().to_string_lossy().into_owned(), md.mtime_ns, md.size));
    }
    v.sort();
    Some(v)
}

type SessionFingerprint = Vec<(String, i64, u64)>;
struct SessionListEntry {
    at: std::time::Instant,
    source: InventorySource,
    project: String,
    fingerprint: SessionFingerprint,
    running: HashSet<String>,
    result: Vec<SessionMeta>,
}
#[derive(Default)]
struct SessionListsCache(std::collections::VecDeque<SessionListEntry>);
impl SessionListsCache {
    fn get(&mut self, source: &InventorySource, project: &str,
        fp: Option<&SessionFingerprint>, running: &HashSet<String>) -> Option<Vec<SessionMeta>> {
        let position = self.0.iter().position(|entry| &entry.source == source && entry.project == project)?;
        let entry = self.0.remove(position)?;
        // MRU touches must NOT extend the original inventory freshness window.
        let valid = entry.at.elapsed() < std::time::Duration::from_secs(2)
            && Some(&entry.fingerprint) == fp && &entry.running == running;
        let result = valid.then(|| entry.result.clone());
        if valid { self.0.push_back(entry); }
        result
    }
    fn put(&mut self, source: InventorySource, project: &str, fp: SessionFingerprint,
        running: HashSet<String>, result: Vec<SessionMeta>) {
        self.0.retain(|entry| entry.source != source || entry.project != project);
        if self.0.len() >= 8 { self.0.pop_front(); }
        self.0.push_back(SessionListEntry { at: std::time::Instant::now(), source,
            project: project.to_owned(), fingerprint: fp, running, result });
    }
}

fn read_dir_with_meta(dir: &Path) -> Option<(SessionFingerprint, Vec<(String, PathBuf, Fmeta)>)> {
    let mut fp = Vec::new();
    let mut jsonls = Vec::new();
    for f in fs::read_dir(dir).ok()?.flatten() {
        let path = f.path();
        let md = fmetadata(&path)?;
        let fname = f.file_name().to_string_lossy().into_owned();
        fp.push((fname.clone(), md.mtime_ns, md.size));
        if fname.ends_with(".jsonl") {
            jsonls.push((fname, path, md));
        }
    }
    fp.sort();
    Some((fp, jsonls))
}

pub fn list_sessions(project_key: &str) -> Vec<SessionMeta> {
    let root = sessions_dir();
    let dir = root.join(project_key);
    static LIST_CACHE: OnceLock<Mutex<SessionListsCache>> = OnceLock::new();
    let source = inventory_source();
    // Hold the miss gate through collection. No list reader calls list_sessions;
    // equivalent concurrent requests cannot publish duplicate fills.
    let mut cache = LIST_CACHE.get_or_init(|| Mutex::new(SessionListsCache::default())).lock().unwrap();
    let dir_data = read_dir_with_meta(&dir);
    let fp = dir_data.as_ref().map(|(fp, _)| fp);
    let running = running_set().lock().map(|s| s.clone()).unwrap_or_default();
    if let Some(result) = cache.get(&source, project_key, fp, &running) { return result; }
    #[cfg(test)] switching_tests::record("session_miss");
    #[cfg(test)] let mut timing = perf_tests::PhaseTimer::new();
    let mut out = Vec::new();
    let evidence = ListEvidence::read(source.clone(), agent_state_fingerprint());
    #[cfg(test)] timing.mark("evidence");
    let alive = &evidence.alive;
    let rmux_map = &evidence.rmux;
    let (_, _, mirrors_by_uuid, parent_by_uuid) = &evidence.workers.index;

    let mut real_ids: HashSet<String> = HashSet::new();
    if let Some((_, files)) = &dir_data {
        let mut mirrors: Vec<&(String, PathBuf, Fmeta)> = Vec::new();
        let push_meta = |path: &Path, fname: &str, md: &Fmeta, out: &mut Vec<SessionMeta>| -> Option<String> {
            let mut m = parse_meta_with_md(path, fname, md, &running, &evidence.workers, alive)?;
            let id = m.id.clone();
            let runtime = rmux_map.get(&m.path);
            apply_rmux_runtime(&mut m, runtime);
            if m.is_subagent {
                m.running = running.contains(&m.path);
                m.sleeping = false;
                m.interrupted = false;
                // A header-only task ID is a display alias, not evidence
                // of ownership of an arbitrary same-named log.
                if let Some(tid) = evidence.workers.index.1.get(&m.id).and_then(|ts| pick_task(ts, alive)) {
                    match task_status(tid, alive) {
                        TaskStatus::Running => m.running = true,
                        TaskStatus::Sleeping => m.sleeping = true,
                        TaskStatus::Interrupted => m.interrupted = true,
                        _ => {}
                    }
                }
                if runtime.is_some_and(RmuxRuntime::is_live) {
                    m.running = !m.sleeping;
                    m.interrupted = false;
                }
            } else {
                // An idle TUI may have a location but no active turn.
                m.running = running.contains(&m.path) || main_file_running_with_md(path, md, rmux_map, &evidence.registered_paths);
            }
            out.push(m);
            Some(id)
        };
        for item in files {
            let (fname, path, md) = item;
            if fname.contains("subagent-task-") {
                mirrors.push(item);
                continue;
            }
            if let Some(id) = push_meta(path, fname, md, &mut out) {
                real_ids.insert(id);
            }
        }
        for (fname, path, md) in mirrors {
            let info = cached_mirror_info(path, md, false);
            if let Some(id) = info.id {
                if real_ids.contains(&id) {
                    let spath = path.to_string_lossy().into_owned();
                    if let Some(runtime) = rmux_map.get(&spath) {
                        let mut stub = SessionMeta {
                            path: spath,
                            id,
                            cwd: String::new(),
                            name: None,
                            first_message: None,
                            last_message: None,
                            created_iso: String::new(),
                            created_at: 0,
                            updated_at: md.mtime,
                            model: None,
                            is_subagent: true,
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
                            rmux_dead: false,
                            rmux_pi_alive: None,
                            term_alive: false,
                            size: md.size,
                            engine: Some("pi".to_string()),
                        };
                        apply_rmux_runtime(&mut stub, Some(runtime));
                        out.push(stub);
                    }
                    continue;
                }
            }
            let _ = push_meta(path, fname, md, &mut out);
        }
    }
    // alive terminal pis in this project -> term_alive (chip shows even when
    // the pi is idle). registered pis (pid registry, pane_pid == None) map
    // straight to their session; unregistered ones fall back to marking the
    // freshest non-rmux main sessions.
    let reg_term = registry_terminal_pis_with_registry(&evidence.registry);
    let reg_pids: HashSet<u32> = reg_term.iter().map(|(p, _, _)| *p).collect();
    let term_alive = alive_terminal_pis();
    let mut direct_term: Vec<String> = Vec::new();
    let mut fallback_n = 0;
    // 注册表驱动:注册过的终端 pi 直接按会话映射(不看 cwd,会话路径就是精确的)
    for (_, _, sess) in &reg_term {
        direct_term.push(sess.clone());
    }
    // ps 兜底:未注册的终端 pi 才走"最新非 rmux 会话"启发式
    for (pid, cwd) in &term_alive {
        if reg_pids.contains(pid) {
            continue;
        }
        if *cwd == decode_dir_name(project_key) {
            fallback_n += 1;
        }
    }
    if !direct_term.is_empty() {
        for m in out.iter_mut() {
            if direct_term.contains(&m.path) {
                m.term_alive = true;
            }
        }
    }
    if fallback_n > 0 {
        let mut cands: Vec<&mut SessionMeta> = out
            .iter_mut()
            .filter(|m| !m.is_subagent && !m.in_rmux && !m.term_alive)
            .collect();
        cands.sort_by_key(|a| std::cmp::Reverse(a.updated_at));
        for m in cands.into_iter().take(fallback_n) {
            m.term_alive = true;
        }
    }

    let (mut out, ambiguous_ids) = canonical_sessions(out);
    #[cfg(test)] timing.mark("pi-rows");

    // Parent linkage: prefer the durable extension's explicit
    // pi_subagent_parent marker. Text matching remains only for legacy logs
    // that predate that marker; reload prompts often differ enough to make a
    // heuristic association missing or, worse, attach to the wrong main.
    let parent_calls = legacy_parent_calls(&out, &parent_by_uuid, || {
        collect_parent_calls(project_key)
    });
    #[cfg(test)] timing.mark("legacy-parent-scan");
    let match_text_by_uuid = if parent_calls.is_empty() {
        HashMap::new()
    } else {
        legacy_mirror_prompts(&out, parent_by_uuid, mirrors_by_uuid)
    };
    link_session_parents(
        project_key,
        &mut out,
        &parent_by_uuid,
        &ambiguous_ids,
        &match_text_by_uuid,
        &parent_calls,
    );

    if !source.remote && crate::agy::is_agy_available() {
        let cwd = decode_dir_name(project_key);
        let agy_sessions = crate::agy::list_agy_sessions_with_runtime(&cwd, rmux_map);
        out.extend(agy_sessions);
    }
    if !source.remote {
        crate::kiro::append_existing(&mut out);
    }

    out.sort_by(|a, b| {
        b.updated_at.cmp(&a.updated_at).then_with(|| a.path.cmp(&b.path))
    });
    if let Some((f, _)) = dir_data {
        cache.put(source, project_key, f, running, out.clone());
    }
    out
}

// Explicit missing/conflicting parents are authoritative too. Only marker-less
// workers need the expensive legacy transcript scan; ordinary mains never do.
fn legacy_parent_calls(
    sessions: &[SessionMeta],
    parents: &HashMap<String, Option<String>>,
    collect: impl FnOnce() -> Vec<ParentCall>,
) -> Vec<ParentCall> {
    if sessions.iter().any(|m| m.is_subagent && m.fork.is_none() && !parents.contains_key(&m.id)) {
        collect()
    } else {
        Vec::new()
    }
}

fn legacy_mirror_prompts(
    sessions: &[SessionMeta],
    parents: &HashMap<String, Option<String>>,
    mirrors: &HashMap<String, Vec<PathBuf>>,
) -> HashMap<String, Vec<String>> {
    let mut prompts = HashMap::<String, Vec<String>>::new();
    for m in sessions {
        if !m.is_subagent || m.fork.is_some() || parents.contains_key(&m.id) {
            continue;
        }
        let Some(paths) = mirrors.get(&m.id) else { continue; };
        for path in paths {
            let Some(md) = fmetadata(path) else { continue; };
            let info = cached_mirror_info(path, &md, true);
            // The file may have been replaced since the global index was read.
            if info.id.as_deref() != Some(m.id.as_str()) {
                continue;
            }
            if let Some(text) = info.first_msg {
                let entry = prompts.entry(m.id.clone()).or_default();
                if !entry.contains(&text) {
                    entry.push(text);
                }
            }
        }
    }
    prompts
}

fn link_session_parents(
    project_key: &str,
    sessions: &mut [SessionMeta],
    parent_by_uuid: &HashMap<String, Option<String>>,
    ambiguous_ids: &HashSet<String>,
    match_text_by_uuid: &HashMap<String, Vec<String>>,
    parent_calls: &[ParentCall],
) {
    let explicit_paths = explicit_parent_paths(sessions, parent_by_uuid, ambiguous_ids);
    let parent_sig = parent_calls_signature(parent_calls);
    for m in sessions.iter_mut() {
        if !m.is_subagent {
            continue;
        }
        // The UI also resolves attempts via the parent UUID; suppress that
        // route as well as the path when real files are ambiguous.
        if ambiguous_ids.contains(&m.id) { continue; }
        if let Some(parent_id) = parent_by_uuid.get(&m.id) {
            m.parent_session_id = parent_id.as_ref().filter(|p| !ambiguous_ids.contains(*p)).cloned();
            m.parent_session_path = explicit_paths.get(&m.id).cloned();
            // An explicit marker is authoritative. If its parent file is not
            // in the synced session tree, or lineage is unsafe, do not guess.
            continue;
        }
        // A fork discovered between inventory and list reads must never
        // fall through to legacy text matching.
        if m.fork.is_some() { continue; }
        let match_texts = match_text_by_uuid
            .get(&m.id)
            .cloned()
            .filter(|v| !v.is_empty())
            .or_else(|| m.first_message.clone().map(|f| vec![f]));
        if let Some(texts) = match_texts {
            for fm in texts {
                if let Some(p) =
                    match_parent_cached(project_key, &m.id, &fm, parent_sig, parent_calls)
                {
                    m.parent_session_path = Some(p);
                    break;
                }
            }
        }
    }
}

// Latest reload wins; equally recent contradictory markers stay authoritative
// but unresolved, rather than letting read_dir order select a parent.
fn record_parent_claim(
    claims: &mut HashMap<String, (i64, Option<String>)>,
    child: String,
    mtime: i64,
    parent: String,
) {
    match claims.get_mut(&child) {
        Some((old_mtime, old_parent)) if mtime == *old_mtime => {
            if old_parent.as_ref() != Some(&parent) {
                *old_parent = None;
            }
        }
        Some((old_mtime, _)) if mtime < *old_mtime => {}
        _ => {
            claims.insert(child, (mtime, Some(parent)));
        }
    }
}

fn canonical_sessions(mut out: Vec<SessionMeta>) -> (Vec<SessionMeta>, HashSet<String>) {
    // dedupe: same uuid can have a mirror (subagent-task-*) and a real session
    // file (normal name). Prefer the real one (fuller history). The rmux map
    // may key the pane by the mirror path OR the real path (registry points
    // wherever the pi's getSessionFile landed); carry the rmux state over
    // regardless of which file is processed first — scan order is arbitrary.
    // Multiple mirrors are expected after reload; multiple distinct real files
    // for one UUID cannot identify a unique parent. Keep a stable display entry,
    // but never use that UUID for explicit lineage.
    let mut real_paths: HashMap<String, HashSet<String>> = HashMap::new();
    for m in &out {
        if !m.path.contains("subagent-task-") {
            real_paths
                .entry(m.id.clone())
                .or_default()
                .insert(m.path.clone());
        }
    }
    let ambiguous_ids = real_paths
        .into_iter()
        .filter_map(|(id, paths)| (paths.len() > 1).then_some(id))
        .collect();
    // Equal-sized duplicates and equal-ranked runtime evidence must not depend
    // on filesystem enumeration order. Existing real/size preferences remain.
    out.sort_by(|a, b| a.path.cmp(&b.path));
    let mut by_id: HashMap<String, SessionMeta> = HashMap::new();
    for m in out {
        if !by_id.contains_key(&m.id) {
            by_id.insert(m.id.clone(), m);
            continue;
        }
        let (cur_is_real, cur_in_rmux, cur_attached, cur_dead, cur_pi_alive, cur_size, cur_target) = {
            let c = by_id.get(&m.id).unwrap();
            (
                !c.path.contains("subagent-task-"),
                c.in_rmux,
                c.rmux_attached,
                c.rmux_dead,
                c.rmux_pi_alive,
                c.size,
                c.rmux_target.clone(),
            )
        };
        let m_is_real = !m.path.contains("subagent-task-");
        if cur_is_real && !m_is_real {
            // keep the real; if the mirror carries rmux state the real lacks,
            // merge it over (mirror processed second)
            if m.in_rmux
                && (!cur_in_rmux
                    || runtime_rank(m.rmux_dead, m.rmux_pi_alive)
                        > runtime_rank(cur_dead, cur_pi_alive))
            {
                let c = by_id.get_mut(&m.id).unwrap();
                c.in_rmux = true;
                c.rmux_target = m.rmux_target.clone();
                c.rmux_attached = m.rmux_attached;
                c.rmux_dead = m.rmux_dead;
                c.rmux_pi_alive = m.rmux_pi_alive;
            }
        } else if !cur_is_real && m_is_real {
            // replace the mirror with the real, carrying rmux state over
            // (mirror processed first)
            let mut real = m;
            if cur_in_rmux
                && (!real.in_rmux
                    || runtime_rank(cur_dead, cur_pi_alive)
                        > runtime_rank(real.rmux_dead, real.rmux_pi_alive))
            {
                real.in_rmux = true;
                real.rmux_target = cur_target;
                real.rmux_attached = cur_attached;
                real.rmux_dead = cur_dead;
                real.rmux_pi_alive = cur_pi_alive;
            }
            by_id.insert(real.id.clone(), real);
        } else if m.size > cur_size {
            by_id.insert(m.id.clone(), m);
        }
    }
    (by_id.into_values().collect(), ambiguous_ids)
}

// Resolve immediate parents against ALL canonical sessions, including workers.
// Walk only explicit worker edges: missing ancestors may be unsynced, but self
// links, cycles (including chains entering one), and ambiguous UUIDs/claims
// cannot produce trusted paths. No heuristic fallback is performed here.
fn explicit_parent_paths(
    sessions: &[SessionMeta],
    parents: &HashMap<String, Option<String>>,
    ambiguous_ids: &HashSet<String>,
) -> HashMap<String, String> {
    let by_id: HashMap<&str, &SessionMeta> = sessions.iter().map(|m| (m.id.as_str(), m)).collect();
    let mut safe: HashMap<&str, bool> = HashMap::new();
    let mut paths = HashMap::new();
    for m in sessions
        .iter()
        .filter(|m| m.is_subagent && parents.contains_key(&m.id))
    {
        let mut chain = HashSet::new();
        let mut id = m.id.as_str();
        let valid = loop {
            if let Some(valid) = safe.get(id) {
                break *valid;
            }
            if ambiguous_ids.contains(id) || !chain.insert(id) {
                break false;
            }
            match by_id.get(id) {
                Some(session) if session.is_subagent => match parents.get(id) {
                    Some(Some(parent)) => {
                        id = parent;
                    }
                    Some(None) => break false,
                    None => break true,
                },
                _ => break true,
            }
        };
        for id in chain {
            safe.insert(id, valid);
        }
        if valid {
            if let Some(Some(parent)) = parents.get(&m.id) {
                if let Some(parent_session) = by_id.get(parent.as_str()) {
                    paths.insert(m.id.clone(), parent_session.path.clone());
                }
            }
        }
    }
    paths
}

const MAX_TASK_ALIASES: usize = 64;

fn parse_meta_with_md(
    path: &Path,
    fname: &str,
    md: &Fmeta,
    running: &HashSet<String>,
    workers: &SubagentInventory,
    alive: &HashSet<String>,
) -> Option<SessionMeta> {
    // Reapply current evidence even on file-cache hits. Logs and mirrors
    // can arrive, resume, or disappear independently of the canonical file.
    let mut m = file_meta(path, md)?;
    m.running = running.contains(&m.path);
    let (uuids, tasks_by_uuid, _, _) = &workers.index;
    m.is_subagent = m.fork.is_some() || fname.contains("subagent-task-") || uuids.contains(&m.id);
    if m.is_subagent {
        let tasks = tasks_by_uuid.get(&m.id).map(Vec::as_slice).unwrap_or_default();
        let original = m.fork.as_ref().and_then(|f| f.task_id.strip_prefix("task-"));
        m.task_id = pick_task(tasks, alive).cloned()
            .or_else(|| task_id_from_filename(fname))
            .or_else(|| original.map(str::to_owned));
        // Keep the fork's assignment and current attempt even on very long
        // reload chains, then fill remaining slots with the newest aliases.
        let tail_runs = std::mem::take(&mut m.task_ids);
        let aliases = original.into_iter().chain(m.task_id.as_deref())
            .chain(tasks.iter().rev().map(String::as_str))
            .chain(tail_runs.iter().rev().map(String::as_str));
        for alias in aliases {
            if alias.is_empty() || alias.len() > 256 || m.task_ids.iter().any(|s| s == alias) {
                continue;
            }
            m.task_ids.push(alias.to_owned());
            if m.task_ids.len() == MAX_TASK_ALIASES { break; }
        }
        if let Some(title) = m.task_ids.iter().find_map(|t| {
            let (child, title) = workers.titles.get(t)?;
            (child == &m.id).then(|| title.clone())
        }) {
            m.first_message = Some(title);
        } else if m.fork.is_some() || m.first_message.as_deref().is_some_and(|s| {
            (s.starts_with('@') || s.starts_with("<file ")) && s.contains("pi-worker-task-")
        }) {
            m.first_message = None;
        }
    }
    Some(m)
}

fn file_meta(path: &Path, md: &Fmeta) -> Option<SessionMeta> {
    type MetaCache = HashMap<PathBuf, (i64, u64, SessionMeta)>;
    static META_CACHE: OnceLock<Mutex<MetaCache>> = OnceLock::new();
    let key = abs_cache_key(path)?;
    let cache = META_CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some((mt, sz, meta)) = cache.lock().unwrap().get(&key) {
        if md.mtime_ns == *mt && md.size == *sz {
            return Some(meta.clone());
        }
    }
    let ((id, cwd, created_iso, name, first_msg, model), fork) = read_head(fs::File::open(path).ok()?);
    if id.is_empty() { return None; }
    let (last_message, task_ids) = read_tail(path, md.size, &id, fork.as_ref()).unwrap_or_default();
    let meta = SessionMeta {
        path: path.to_string_lossy().into_owned(),
        id,
        cwd,
        name,
        first_message: first_msg,
        last_message,
        created_at: parse_iso_ts(&created_iso).unwrap_or(md.mtime),
        created_iso,
        updated_at: md.mtime,
        model,
        is_subagent: false,
        task_id: None,
        task_ids,
        fork,
        parent_session_id: None,
        parent_session_path: None,
        message_count: 0,
        running: false,
        sleeping: false,
        interrupted: false,
        in_rmux: false,
        rmux_target: None,
        rmux_attached: false,
        rmux_dead: false,
        rmux_pi_alive: None,
        term_alive: false,
        size: md.size,
        engine: Some("pi".to_string()),
    };
    cache.lock().unwrap().insert(key, (md.mtime_ns, md.size, meta.clone()));
    Some(meta)
}

// ---------------------------------------------------------------------------
// Parent linkage: the pi-subagent-durable tool result does not record the
// taskId, so we match the subagent's first user message ("Task: ...") against
// the parent session's `subagent` tool call `task` text. Prefix/containment
// + length ratio gives exact matches (score 1.0) in the common case; orphans
// land in the dedicated subagent section.
// ---------------------------------------------------------------------------

#[derive(Clone)]
struct ParentCall {
    path: String,
    task: String, // normalized
    alpha_id: Option<String>,
}

fn normalize_text(s: &str) -> String {
    s.split_whitespace().collect::<Vec<_>>().join(" ")
}

struct ParentProjectCache {
    dir: PathBuf,
    files: HashMap<String, (i64, u64)>,
    calls: Vec<ParentCall>,
}
type ParentProjectsCache = std::collections::VecDeque<ParentProjectCache>;

fn collect_parent_calls(project_key: &str) -> Vec<ParentCall> {
    // Eight recently browsed source/project directories, not one global slot.
    // The absolute key isolates remote hosts and relative-root cwd changes.
    static CACHE: OnceLock<Mutex<ParentProjectsCache>> = OnceLock::new();
    let mut cache = CACHE.get_or_init(|| Mutex::new(ParentProjectsCache::new())).lock().unwrap();
    let dir = sessions_dir().join(project_key);
    let key = if dir.is_absolute() { dir.clone() } else {
        let Ok(cwd) = std::env::current_dir() else { return Vec::new() };
        cwd.join(&dir)
    };
    let mut cur: HashMap<String, (i64, u64)> = HashMap::new();
    if let Ok(fd) = fs::read_dir(&dir) {
        for f in fd.flatten() {
            let fname = f.file_name().to_string_lossy().to_string();
            if !fname.ends_with(".jsonl") || fname.contains("subagent-task-") {
                continue;
            }
            if let Some(md) = fmetadata(&f.path()) {
                cur.insert(f.path().to_string_lossy().into_owned(), (md.mtime_ns, md.size));
            }
        }
    }
    refresh_parent_project(&mut cache, key, cur, scan_file_for_parent_calls)
}

fn refresh_parent_project(
    cache: &mut ParentProjectsCache,
    dir: PathBuf,
    cur: HashMap<String, (i64, u64)>,
    mut scan: impl FnMut(&Path, &mut Vec<ParentCall>),
) -> Vec<ParentCall> {
    // Remove the selected entry and reinsert at the MRU end even on a hit.
    let previous = cache.iter().position(|p| p.dir == dir).and_then(|i| cache.remove(i));
    let (prev_map, old_calls) = match previous {
        Some(previous) if previous.files == cur => {
            let calls = previous.calls.clone();
            cache.push_back(previous);
            return calls;
        }
        Some(previous) => (previous.files, previous.calls),
        None => (HashMap::new(), Vec::new()),
    };
    // Preserve the existing incremental semantics: retain calls only for
    // unchanged files, drop changed/deleted calls, and rescan changed files.
    let mut out: Vec<ParentCall> = old_calls.into_iter()
        .filter(|pc| prev_map.get(&pc.path) == cur.get(&pc.path)).collect();
    for (path, md) in &cur {
        if prev_map.get(path) != Some(md) {
            scan(Path::new(path), &mut out);
        }
    }
    if cache.len() >= 8 { cache.pop_front(); }
    cache.push_back(ParentProjectCache { dir, files: cur, calls: out.clone() });
    out
}

fn scan_file_for_parent_calls(path: &Path, out: &mut Vec<ParentCall>) {
    let Ok(data) = fs::read(path) else { return };
    let text = String::from_utf8_lossy(&data);
    // Mixed legacy/new projects may still require this existing scan. Never
    // attribute subagent tool calls copied from a source to the fork itself.
    let inherited = text.lines().next().filter(|line| line.len() <= 16 * 1024)
        .and_then(|line| serde_json::from_str::<Value>(line).ok())
        .and_then(|header| parse_fork(&header))
        .map_or(0, |fork| fork.inherited_entry_count.saturating_add(1));
    for line in text.lines().skip(inherited) {
        if !line.contains("subagent") || !line.contains("toolCall") || !line.contains("assistant") {
            continue;
        }
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let Some(m) = v.get("message") else { continue };
        if m.get("role").and_then(|x| x.as_str()) != Some("assistant") {
            continue;
        }
        let Some(content) = m.get("content").and_then(|x| x.as_array()) else {
            continue;
        };
        for c in content {
            if c.get("type").and_then(|x| x.as_str()) != Some("toolCall") {
                continue;
            }
            if c.get("name").and_then(|x| x.as_str()) != Some("subagent") {
                continue;
            }
            let args = c.get("arguments").cloned().unwrap_or(Value::Null);
            extract_tasks(&args, out, path);
        }
    }
}

fn push_parent_call(out: &mut Vec<ParentCall>, path: &Path, task: &str) {
    let task = normalize_text(task);
    let alpha_id = extract_alpha_id(&task);
    out.push(ParentCall {
        path: path.to_string_lossy().to_string(),
        task,
        alpha_id,
    });
}

fn extract_tasks(args: &Value, out: &mut Vec<ParentCall>, path: &Path) {
    match args {
        Value::String(s) => {
            if let Ok(v) = serde_json::from_str::<Value>(s) {
                extract_tasks(&v, out, path);
            }
        }
        Value::Object(map) => {
            if let Some(t) = map.get("task").and_then(|x| x.as_str()) {
                push_parent_call(out, path, t);
            }
            if let Some(tasks) = map.get("tasks").and_then(|x| x.as_array()) {
                for t in tasks {
                    if let Some(s) = t.get("task").and_then(|x| x.as_str()) {
                        push_parent_call(out, path, s);
                    }
                }
            }
        }
        _ => {}
    }
}

fn parent_calls_signature(calls: &[ParentCall]) -> u64 {
    use std::hash::{Hash, Hasher};
    // read_dir order is unspecified, so combine per-call hashes in an
    // order-independent way; unchanged calls then keep cache hits.
    calls.iter().fold(0u64, |signature, call| {
        let mut hasher = std::collections::hash_map::DefaultHasher::new();
        call.path.hash(&mut hasher);
        call.task.hash(&mut hasher);
        signature.wrapping_add(hasher.finish())
    })
}

fn match_parent_cached(
    project_key: &str,
    session_id: &str,
    first_message: &str,
    calls_sig: u64,
    calls: &[ParentCall],
) -> Option<String> {
    use std::hash::{Hash, Hasher};
    type MatchCache = HashMap<(String, String, u64, u64), Option<String>>;
    static CACHE: OnceLock<Mutex<MatchCache>> = OnceLock::new();
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    first_message.hash(&mut hasher);
    let text_sig = hasher.finish();
    let key = (
        project_key.to_string(),
        session_id.to_string(),
        calls_sig,
        text_sig,
    );
    {
        let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
        if let Some(result) = cache.get(&key) {
            return result.clone();
        }
    }
    let result = match_parent(first_message, calls);
    let mut cache = CACHE.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap();
    if cache.len() > 65536 {
        cache.clear();
    }
    cache.insert(key, result.clone());
    result
}

fn match_parent(first_message: &str, calls: &[ParentCall]) -> Option<String> {
    let body = first_message
        .split_once("Task:")
        .map(|(_, r)| r)
        .unwrap_or(first_message);
    let body = normalize_text(body);
    if body.is_empty() {
        return None;
    }
    let body_alpha = extract_alpha_id(&body);
    let mut best: Option<(f64, String)> = None;
    for c in calls {
        if c.task.is_empty() {
            continue;
        }
        let best_score = best.as_ref().map(|(s, _)| *s).unwrap_or(0.0);
        if best_score >= 1.0 {
            break;
        }
        let a = &c.task;
        let b = &body;
        let mut score = 0.0f64;
        // alpha id (e.g. blQqQL86) present in both -> strong signal
        if let Some(pid) = &c.alpha_id {
            if body_alpha.as_deref() == Some(pid.as_str()) {
                score = 1.0;
            }
        }
        if score < 1.0 {
            let (short, long) = if a.len() <= b.len() { (a, b) } else { (b, a) };
            let ratio = short.len() as f64 / long.len() as f64;
            if ratio >= 0.55 && ratio > best_score && long.contains(short.as_str()) {
                score = ratio;
            }
            // lcp / 50.0 >= 0.55 requires lcp >= 28 chars (>= 28 UTF-8 bytes).
            if a.len() >= 28 && b.len() >= 28 && a.as_bytes()[..28] == b.as_bytes()[..28] {
                let lcp = a.chars().zip(b.chars()).take(50).take_while(|(x, y)| x == y).count();
                score = score.max((lcp as f64 / 50.0).min(1.0));
            }
        }
        if score >= 0.55 && best.as_ref().map(|(s, _)| score > *s).unwrap_or(true) {
            best = Some((score, c.path.clone()));
        }
    }
    best.map(|(_, p)| p)
}

/// Extract an 8-char alpha id right after "alpha"/"Alpha" (WorldQuant style).
fn extract_alpha_id(s: &str) -> Option<String> {
    let lower = s.to_lowercase();
    for (i, m) in lower.match_indices("alpha") {
        let rest = &s[i + m.len()..];
        let rest = rest.trim_start_matches([':', ' ', '　']);
        let rest = rest.trim_start();
        let token: String = rest.chars().take_while(|c| c.is_ascii_alphanumeric()).collect();
        if token.len() >= 8 && token.len() <= 12 {
            return Some(token);
        }
    }
    None
}

#[allow(dead_code)]
fn common_prefix_len(a: &str, b: &str) -> usize {
    a.chars().zip(b.chars()).take_while(|(x, y)| x == y).count()
}

struct Fmeta {
    mtime: i64,
    mtime_ns: i64,
    created: i64,
    size: u64,
}

fn fmetadata(path: &Path) -> Option<Fmeta> {
    let md = fs::metadata(path).ok()?;
    let modified = md.modified().ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .unwrap_or_default();
    let mtime = modified.as_secs() as i64;
    // macOS birthtime via created() (falls back to mtime where unavailable)
    let created = md
        .created()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_secs() as i64)
        .unwrap_or(mtime);
    Some(Fmeta {
        mtime,
        mtime_ns: modified.as_nanos() as i64,
        created,
        size: md.len(),
    })
}

type HeadMeta = (String, String, String, Option<String>, Option<String>, Option<String>);

#[cfg(test)]
fn scan_head_reader(reader: impl std::io::Read) -> HeadMeta {
    read_head(reader).0
}

/// Read at most 256 KiB / 41 rows, stopping when the existing essentials exist.
fn read_head(reader: impl std::io::Read) -> (HeadMeta, Option<ForkInfo>) {
    let mut id = String::new();
    let mut cwd = String::new();
    let mut created = String::new();
    let mut name = None;
    let mut first_msg = None;
    let mut model = None;

    // Put Take *inside* BufReader so read-ahead cannot exceed the old byte cap.
    // Small buffering avoids reading 256 KiB when the first few rows suffice.
    use std::io::{BufRead, BufReader};
    let mut reader = BufReader::with_capacity(8 * 1024, reader.take(256 * 1024));
    let mut row = Vec::new();
    for _ in 0..=40 {
        if !id.is_empty() && !cwd.is_empty() && !created.is_empty() && first_msg.is_some() {
            break;
        }
        row.clear();
        match reader.read_until(b'\n', &mut row) {
            Ok(0) => break,
            Ok(_) => {}
            Err(_) => return Default::default(),
        }
        // Match str::lines, including CRLF, lossy UTF-8, and the final fragment
        // at EOF/the byte cap. Never extend a clipped JSON row beyond the cap.
        if row.last() == Some(&b'\n') {
            row.pop();
            if row.last() == Some(&b'\r') { row.pop(); }
        }
        let line = String::from_utf8_lossy(&row);
        if line.trim().is_empty() {
            continue;
        }
        let v: Value = match serde_json::from_str(&line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        match v.get("type").and_then(|t| t.as_str()).unwrap_or("") {
            "session" => {
                id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                cwd = v.get("cwd").and_then(|x| x.as_str()).unwrap_or("").to_string();
                created = v
                    .get("timestamp")
                    .and_then(|x| x.as_str())
                    .unwrap_or("")
                    .to_string();
                if let Some(fork) = parse_fork(&v) {
                    // The first user prompt belongs to the context source.
                    // Don't walk a potentially enormous prefix to find @task.md.
                    return ((id, cwd, created, name, None, None), Some(fork));
                }
            }
            "session_info" => {
                name = v.get("name").and_then(|x| x.as_str()).map(|s| s.to_string());
            }
            "message" => {
                if let Some(m) = v.get("message") {
                    let role = m.get("role").and_then(|x| x.as_str()).unwrap_or("");
                    if role == "user" {
                        if first_msg.is_none() {
                            first_msg = text_of_message(m, 140);
                        }
                    } else if role == "assistant" && model.is_none() {
                        model = m.get("model").and_then(|x| x.as_str()).map(|s| s.to_string());
                    }
                }
            }
            "model_change" if model.is_none() => {
                model = v.get("modelId").and_then(|x| x.as_str()).map(|s| s.to_string());
            }
            _ => {}
        }
    }
    ((id, cwd, created, name, first_msg, model), None)
}

/// Extract readable text preview from a message object.
pub fn text_of_message(m: &Value, max: usize) -> Option<String> {
    let content = m.get("content")?;
    let mut out = String::new();
    match content {
        Value::String(s) => out.push_str(s),
        Value::Array(arr) => {
            for c in arr {
                if let Some(t) = c.get("text").and_then(|x| x.as_str()) {
                    out.push_str(t);
                    out.push(' ');
                } else if let Some(th) = c.get("thinking").and_then(|x| x.as_str()) {
                    out.push_str(th);
                    out.push(' ');
                }
            }
        }
        _ => {}
    }
    let out = out.trim().to_string();
    if out.is_empty() {
        return None;
    }
    let mut chars: Vec<char> = out.chars().collect();
    if chars.len() > max {
        chars.truncate(max);
        chars.push('…');
    }
    Some(chars.into_iter().collect())
}

/// Reuse the existing 16 KiB preview window. If logs have not synced yet,
/// recent canonical run markers can still provide display aliases. A marker
/// alone never grants process ownership, changes the parent, or selects a log.
fn read_tail(
    path: &Path, size: u64, id: &str, fork: Option<&ForkInfo>,
) -> Option<(Option<String>, Vec<String>)> {
    use std::io::{Read, Seek, SeekFrom};
    let start = size.saturating_sub(16 * 1024);
    let mut file = fs::File::open(path).ok()?;
    if start > 0 { file.seek(SeekFrom::Start(start)).ok()?; }
    let mut buf = Vec::with_capacity((size - start) as usize);
    file.take(size - start).read_to_end(&mut buf).ok()?;
    let text = String::from_utf8_lossy(&buf);
    let text = if start > 0 { text.split_once('\n')?.1 } else { &text };
    let preview = |v: &Value| -> Option<String> {
        let m = v.get("message")?;
        let icon = match m.get("role")?.as_str()? {
            "user" => "👤",
            "assistant" => "🤖",
            _ => return None,
        };
        Some(format!("{icon}: {}", text_of_message(m, 160)?))
    };
    // Keep the inexpensive reverse lookup on the ordinary session hot path.
    let Some(fork) = fork else {
        let last = text.lines().rev().find_map(|line| {
            let v = serde_json::from_str::<Value>(line).ok()?;
            if v.get("type")?.as_str()? != "message" { return None; }
            preview(&v)
        });
        return Some((last, Vec::new()));
    };
    let mut last = None;
    let mut attempts = Vec::new();
    let mut inherited = if start == 0 { fork.inherited_entry_count } else { 0 };
    for line in text.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else { continue; };
        let kind = v.get("type").and_then(Value::as_str);
        if kind == Some("session") { continue; }
        if kind != Some("message") {
            inherited = 0;
            if kind == Some("custom") && v.get("customType").and_then(Value::as_str) == Some("subagent-run-v1")
                && v.pointer("/data/sessionId").and_then(Value::as_str) == Some(id)
                && v.pointer("/data/parentSessionId").and_then(Value::as_str) == Some(fork.parent_session_id.as_str())
            {
                if let Some(alias) = v.pointer("/data/taskId").and_then(Value::as_str).and_then(durable_task_suffix) {
                    attempts.push(alias.to_owned());
                }
            }
            continue;
        }
        if inherited > 0 {
            inherited -= 1;
            continue;
        }
        if let Some(text) = preview(&v) {
            last = Some(text);
        }
    }
    Some((last, attempts))
}

// ---------------------------------------------------------------------------
// Detail parsing
// ---------------------------------------------------------------------------

pub fn session_detail(path: &str) -> Result<SessionDetail, String> {
    if crate::kiro::is_local_log(Path::new(path)) {
        return detail::page(path, detail::DetailPageRequest::default());
    }
    // Explicit legacy/export path: never retain an unbounded full-detail cache.
    let data = fs::read(path).map_err(|e| format!("Failed to read session file: {e}"))?;
    let text = String::from_utf8_lossy(&data);

    let mut header_id = String::new();
    let mut cwd = String::new();
    let mut created = String::new();
    let mut entries: Vec<Entry> = Vec::new();
    let mut index_by_id: HashMap<String, usize> = HashMap::new();
    let mut children: HashMap<Option<String>, Vec<usize>> = HashMap::new();

    let mut tokens: u64 = 0;
    let mut msg_count = 0usize;
    let mut model: Option<String> = None;
    let mut provider: Option<String> = None;
    let mut thinking_level: Option<String> = None;
    let mut context_tokens: Option<u64> = None;
    let mut cost_total = 0.0f64;
    let mut fork = None;
    let mut initial_request = None;
    let mut saw_assistant = false;

    let is_agy = crate::agy::is_agy_path(path);
    if is_agy {
        if let Some(id) = crate::agy::conversation_id_from_path(path) {
            header_id = id.clone();
            cwd = crate::agy::lookup_workspace_cwd(&id).unwrap_or_default();
        }
        model = Some("gemini".to_string());
        provider = Some("google".to_string());
    }

    let mut pending_agy_tools: std::collections::VecDeque<(String, String)> =
        std::collections::VecDeque::new();

    for line in text.lines() {
        if line.trim().is_empty() {
            continue;
        }
        let v: Value = match serde_json::from_str(line) {
            Ok(v) => v,
            Err(_) => continue,
        };
        let t = v.get("type").and_then(|x| x.as_str()).unwrap_or("").to_string();
        if t == "session" {
            if !is_agy && entries.is_empty() {
                fork = parse_fork(&v);
            }
            header_id = v.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
            cwd = v.get("cwd").and_then(|x| x.as_str()).unwrap_or("").to_string();
            created = v
                .get("timestamp")
                .and_then(|x| x.as_str())
                .unwrap_or("")
                .to_string();
            continue;
        }
        let entry = parse_entry(&t, &v);
        if entry.is_none() {
            continue;
        }
        let mut entry = entry.unwrap();
        if crate::agy_history::is_step(&t, &v) {
            crate::agy_history::link_previous(&mut entry, entries.last());
        }
        if is_agy {
            if created.is_empty() {
                if let Some(ts) = &entry.ts {
                    created = ts.clone();
                }
            }
            if entry.role.as_deref() == Some("assistant") {
                for block in &entry.content {
                    if let ContentBlock::ToolCall { id, name, .. } = block {
                        pending_agy_tools.push_back((id.clone(), name.clone()));
                    }
                }
            } else if entry.role.as_deref() == Some("toolResult") {
                if let Some((call_id, tool_name)) = pending_agy_tools.pop_front() {
                    entry.tool_call_id = Some(call_id);
                    entry.tool_name = Some(tool_name);
                }
            }
            let in_tok = v.get("input_tokens").and_then(Value::as_u64).unwrap_or(0);
            let out_tok = v.get("output_tokens").and_then(Value::as_u64).unwrap_or(0);
            let cache_tok = v.get("cache_read_tokens").and_then(Value::as_u64).unwrap_or(0);
            tokens += in_tok + out_tok;
            if in_tok + cache_tok > 0 {
                context_tokens = Some(in_tok + cache_tok);
            }
        }
        // The frozen prefix remains fully browsable, but its usage, model
        // and message count belong to the source, not to this worker.
        let inherited = fork.as_mut().is_some_and(|f| f.inherited(entries.len(), &t));
        if !inherited && entry.model.is_some() {
            model = entry.model.clone();
        }
        if t == "model_change" {
            if let Some(p) = v.get("provider").and_then(|x| x.as_str()) {
                provider = Some(p.to_string());
            }
        }
        if t == "thinking_level_change" {
            if let Some(lv) = v.get("thinkingLevel").and_then(|x| x.as_str()) {
                thinking_level = Some(lv.to_string());
            }
        }
        if !inherited && t == "message" {
            msg_count += 1;
            if let Some(m) = v.get("message") {
                if let Some(p) = m.get("provider").and_then(|x| x.as_str()) {
                    provider = Some(p.to_string());
                }
                // context size = input + cacheRead of the latest assistant reply
                if m.get("role").and_then(|x| x.as_str()) == Some("assistant") {
                    if !saw_assistant {
                        saw_assistant = true;
                        initial_request = m.get("usage").and_then(first_request);
                    }
                    if let Some(u) = m.get("usage") {
                        let input = u.get("input").and_then(|x| x.as_u64()).unwrap_or(0);
                        let cache = u.get("cacheRead").and_then(|x| x.as_u64()).unwrap_or(0);
                        let total = input.saturating_add(cache);
                        if total > 0 {
                            context_tokens = Some(total);
                        }
                    }
                }
                if let Some(u) = m.get("usage") {
                    if let Some(tot) = u.get("totalTokens").and_then(|x| x.as_u64()) {
                        tokens = tokens.saturating_add(tot);
                    }
                    if let Some(c) = u.get("cost").and_then(|c| c.get("total")).and_then(|x| x.as_f64()) {
                        cost_total += c;
                    }
                }
            }
        }
        if !inherited && (t == "message" || t == "compaction") {
            if let Some(u) = v.pointer("/usage/totalTokens").and_then(Value::as_u64) {
                tokens = tokens.saturating_add(u);
            }
        }
        let pid = entry.parent_id.clone();
        let idx = entries.len();
        index_by_id.insert(entry.id.clone(), idx);
        children.entry(pid).or_default().push(idx);
        entries.push(std::mem::replace(&mut entry, dummy_entry()));
    }

    // active branch: walk parent chain from the last entry
    let mut active = Vec::new();
    if let Some(leaf) = index_by_id.get(&entries.last().map(|e| e.id.clone()).unwrap_or_default()) {
        let mut cur = Some(*leaf);
        let mut chain = Vec::new();
        let mut seen = HashSet::new();
        while let Some(i) = cur {
            if !seen.insert(i) { break; }
            chain.push(i);
            cur = entries[i].parent_id.as_ref().and_then(|p| index_by_id.get(p)).copied();
        }
        chain.reverse();
        active = chain;
    }

    if let Some(fork) = &mut fork {
        fork.inherited_entry_count = fork.inherited_entry_count.min(entries.len());
    }
    let task_id = if is_agy {
        None
    } else {
        subagent_index().1.get(&header_id).and_then(|tasks| tasks.last().cloned())
            .or_else(|| fork.as_ref()?.task_id.strip_prefix("task-").map(str::to_owned))
    };
    let (mtime, size) = fmetadata(Path::new(path))
        .map(|m| (m.mtime, m.size))
        .unwrap_or((0, 0));
    let stats = Stats {
        first_request: initial_request,
        token_count: tokens,
        message_count: msg_count,
        model: model.clone(),
        provider,
        thinking_level,
        context_tokens,
        context_limit: model.as_deref().and_then(model_context_window),
        cost_total,
    };
    let detail = SessionDetail {
        page: None,
        id: header_id,
        cwd,
        created_iso: created,
        path: path.to_string(),
        engine: if is_agy { Some("agy".to_string()) } else { None },
        task_id,
        fork,
        stats,
        entries,
        active,
        size,
        updated_at: mtime,
    };
    Ok(detail)
}

fn dummy_entry() -> Entry {
    Entry {
        body_ref: None,
        labeled: None,
        kind: String::new(),
        id: String::new(),
        parent_id: None,
        ts: None,
        role: None,
        content: vec![],
        model: None,
        tool_name: None,
        tool_call_id: None,
        is_error: None,
        summary: None,
        name: None,
        label: None,
    }
}

fn parse_entry(t: &str, v: &Value) -> Option<Entry> {
    if crate::agy_history::is_step(t, v) {
        return crate::agy::parse_agy_step(v);
    }
    let id = v.get("id").and_then(|x| x.as_str())?.to_string();
    let parent_id = v.get("parentId").and_then(|x| x.as_str()).map(|s| s.to_string());
    let ts = v
        .get("timestamp")
        .map(|x| match x {
            Value::String(s) => s.clone(),
            Value::Number(n) => n.to_string(),
            _ => String::new(),
        })
        .filter(|s| !s.is_empty());

    let mut e = Entry {
        body_ref: None,
        labeled: None,
        kind: t.to_string(),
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
    };

    match t {
        "message" => {
            let m = v.get("message")?;
            e.role = m.get("role").and_then(|x| x.as_str()).map(|s| s.to_string());
            e.model = m.get("model").and_then(|x| x.as_str()).map(|s| s.to_string());
            match e.role.as_deref() {
                Some("user") | Some("custom") => {
                    e.content = parse_content(m.get("content"), None);
                }
                Some("assistant") => {
                    e.content = parse_content(m.get("content"), None);
                }
                Some("toolResult") => {
                    e.tool_name = m.get("toolName").and_then(|x| x.as_str()).map(|s| s.to_string());
                    e.tool_call_id = m
                        .get("toolCallId")
                        .and_then(|x| x.as_str())
                        .map(|s| s.to_string());
                    e.is_error = m.get("isError").and_then(|x| x.as_bool());
                    e.content = parse_content(m.get("content"), None);
                }
                Some("bashExecution") => {
                    let cmd = m.get("command").and_then(|x| x.as_str()).unwrap_or("").to_string();
                    let out = m
                        .get("output")
                        .and_then(|x| x.as_str())
                        .unwrap_or("")
                        .to_string();
                    let code = m.get("exitCode").and_then(|x| x.as_i64());
                    let truncated = m.get("truncated").and_then(|x| x.as_bool()).unwrap_or(false);
                    e.content.push(ContentBlock::Bash {
                        command: cmd,
                        output: out,
                        exit_code: code,
                        truncated,
                    });
                }
                _ => {}
            }
        }
        "model_change" => {
            e.model = v.get("modelId").and_then(|x| x.as_str()).map(|s| s.to_string());
            e.name = v.get("provider").and_then(|x| x.as_str()).map(|s| s.to_string());
        }
        "thinking_level_change" => {
            e.name = v.get("thinkingLevel").and_then(|x| x.as_str()).map(|s| s.to_string());
        }
        "compaction" => {
            e.summary = v.get("summary").and_then(|x| x.as_str()).map(|s| s.to_string());
            e.name = v
                .get("tokensBefore")
                .and_then(|x| x.as_u64())
                .map(|n| n.to_string());
        }
        "branch_summary" => {
            e.summary = v.get("summary").and_then(|x| x.as_str()).map(|s| s.to_string());
        }
        "custom_message" => {
            e.name = v.get("customType").and_then(|x| x.as_str()).map(|s| s.to_string());
            e.summary = v
                .get("content")
                .and_then(|x| x.as_str())
                .map(|s| s.to_string());
            e.content = parse_content(v.get("content"), None);
        }
        "session_info" => {
            e.name = v.get("name").and_then(|x| x.as_str()).map(|s| s.to_string());
        }
        "label" => {
            e.label = v.get("label").and_then(|x| x.as_str()).map(|s| s.to_string());
            e.name = v.get("targetId").and_then(|x| x.as_str()).map(|s| s.to_string());
        }
        _ => {}
    }
    Some(e)
}

fn parse_content(content: Option<&Value>, _ctx: Option<&str>) -> Vec<ContentBlock> {    let mut out = Vec::new();
    let content = match content {
        Some(c) => c,
        None => return out,
    };
    match content {
        Value::String(s) => {
            if !s.is_empty() {
                out.push(ContentBlock::Text { text: s.clone() });
            }
        }
        Value::Array(arr) => {
            for c in arr {
                let t = c.get("type").and_then(|x| x.as_str()).unwrap_or("");
                match t {
                    "text" => {
                        if let Some(s) = c.get("text").and_then(|x| x.as_str()) {
                            out.push(ContentBlock::Text { text: s.to_string() });
                        }
                    }
                    "thinking" => {
                        if let Some(s) = c.get("thinking").and_then(|x| x.as_str()) {
                            out.push(ContentBlock::Thinking { thinking: s.to_string() });
                        }
                    }
                    "toolCall" => {
                        let id = c.get("id").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        let name = c.get("name").and_then(|x| x.as_str()).unwrap_or("").to_string();
                        let args = c.get("arguments").map(|a| a.to_string()).unwrap_or_default();
                        out.push(ContentBlock::ToolCall {
                            id,
                            name,
                            arguments: args,
                        });
                    }
                    "image" => {
                        let mime = c
                            .get("mimeType")
                            .and_then(|x| x.as_str())
                            .unwrap_or("image/png")
                            .to_string();
                        out.push(ContentBlock::Image { mime_type: mime });
                    }
                    _ => {}
                }
            }
        }
        _ => {}
    }
    out
}

#[cfg(test)]
#[path = "sessions_switching_tests.rs"]
mod switching_tests;

#[cfg(test)]
#[path = "sessions_performance_tests.rs"]
mod performance_regression_tests;

#[cfg(test)]
#[path = "sessions/durable_tests.rs"]
mod durable_viewer;

#[cfg(test)]
mod nested_lineage_tests {
    use super::*;

    const TASK: &str = "a distinctive legacy task with enough text for an exact parent match";

    fn session(id: &str, path: &str, is_subagent: bool) -> SessionMeta {
        SessionMeta {
            id: id.into(),
            path: path.into(),
            cwd: "/fixture".into(),
            name: None,
            first_message: Some(TASK.into()),
            last_message: None,
            created_iso: String::new(),
            created_at: 0,
            updated_at: 0,
            model: None,
            is_subagent,
            task_id: is_subagent.then(|| format!("task-{id}")),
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
            rmux_dead: false,
            rmux_pi_alive: None,
            term_alive: false,
            size: 100,
            engine: Some("pi".to_string()),
        }
    }

    fn parents(edges: &[(&str, &str)]) -> HashMap<String, Option<String>> {
        edges
            .iter()
            .map(|(child, parent)| (child.to_string(), Some(parent.to_string())))
            .collect()
    }

    fn link(raw: Vec<SessionMeta>, parents: &HashMap<String, Option<String>>) -> Vec<SessionMeta> {
        let (mut sessions, ambiguous) = canonical_sessions(raw);
        // Every worker could text-match this main. Explicit missing/invalid
        // markers must suppress that tempting legacy guess.
        let calls = vec![ParentCall {
            path: "/fixture/main.jsonl".into(),
            task: TASK.into(),
            alpha_id: None,
        }];
        link_session_parents(
            "nested-lineage-fixture",
            &mut sessions,
            parents,
            &ambiguous,
            &HashMap::new(),
            &calls,
        );
        sessions
    }

    fn get<'a>(sessions: &'a [SessionMeta], id: &str) -> &'a SessionMeta {
        sessions.iter().find(|s| s.id == id).unwrap()
    }

    #[test]
    fn main_worker_grandchild_uses_immediate_worker_path() {
        let edges = parents(&[("worker", "main"), ("grandchild", "worker")]);
        let raw = vec![
            session("main", "/fixture/main.jsonl", false),
            session("worker", "/fixture/worker.jsonl", true),
            session("grandchild", "/fixture/grandchild.jsonl", true),
        ];
        for raw in [raw.clone(), raw.into_iter().rev().collect()] {
            let linked = link(raw, &edges);
            assert_eq!(
                get(&linked, "worker").parent_session_path.as_deref(),
                Some("/fixture/main.jsonl")
            );
            let grandchild = get(&linked, "grandchild");
            assert_eq!(grandchild.parent_session_id.as_deref(), Some("worker"));
            assert_eq!(
                grandchild.parent_session_path.as_deref(),
                Some("/fixture/worker.jsonl")
            );
            assert_eq!(
                serde_json::to_value(grandchild).unwrap()["parentSessionPath"],
                "/fixture/worker.jsonl"
            );
            assert!(get(&linked, "main").parent_session_path.is_none());
        }
    }

    #[test]
    fn absent_self_cycles_and_incoming_chains_do_not_guess() {
        let edges = parents(&[
            ("absent", "missing"),
            ("self", "self"),
            ("a", "b"),
            ("b", "a"),
            ("incoming", "a"),
            ("self-child", "self"),
            ("ordinary", "main"),
        ]);
        let mut raw = vec![session("main", "/fixture/main.jsonl", false)];
        for id in [
            "absent",
            "self",
            "a",
            "b",
            "incoming",
            "self-child",
            "ordinary",
        ] {
            raw.push(session(id, &format!("/fixture/{id}.jsonl"), true));
        }
        for raw in [raw.clone(), raw.into_iter().rev().collect()] {
            let linked = link(raw, &edges);
            for id in ["absent", "self", "a", "b", "incoming", "self-child"] {
                assert!(
                    get(&linked, id).parent_session_path.is_none(),
                    "unsafe path for {id}"
                );
                assert_eq!(get(&linked, id).parent_session_id, edges[id]);
            }
            assert_eq!(
                get(&linked, "ordinary").parent_session_path.as_deref(),
                Some("/fixture/main.jsonl")
            );
        }
    }

    #[test]
    fn available_parent_is_linked_even_when_ancestor_is_not_synced() {
        let linked = link(
            vec![
                session("worker", "/fixture/worker.jsonl", true),
                session("grandchild", "/fixture/grandchild.jsonl", true),
            ],
            &parents(&[("worker", "missing-main"), ("grandchild", "worker")]),
        );
        assert!(get(&linked, "worker").parent_session_path.is_none());
        assert_eq!(
            get(&linked, "grandchild").parent_session_path.as_deref(),
            Some("/fixture/worker.jsonl")
        );
    }

    #[test]
    fn mirror_prefers_canonical_real_parent_and_preserves_runtime_merge() {
        let mut mirror = session("worker", "/fixture/subagent-task-old.jsonl", true);
        mirror.size = 500;
        mirror.in_rmux = true;
        mirror.rmux_target = Some("fixture:worker.0".into());
        mirror.rmux_pi_alive = Some(true);
        let raw = vec![
            session("main", "/fixture/main.jsonl", false),
            mirror,
            session("worker", "/fixture/subagent-task-new.jsonl", true),
            session("worker", "/fixture/worker.jsonl", true),
            session("grandchild", "/fixture/grandchild.jsonl", true),
        ];
        let edges = parents(&[("worker", "main"), ("grandchild", "worker")]);
        for raw in [raw.clone(), raw.into_iter().rev().collect()] {
            let linked = link(raw, &edges);
            assert_eq!(linked.len(), 3);
            let worker = get(&linked, "worker");
            assert_eq!(worker.path, "/fixture/worker.jsonl");
            assert!(worker.in_rmux);
            assert_eq!(worker.rmux_target.as_deref(), Some("fixture:worker.0"));
            assert_eq!(worker.rmux_pi_alive, Some(true));
            assert_eq!(
                get(&linked, "grandchild").parent_session_path.as_deref(),
                Some(worker.path.as_str())
            );
        }
    }

    #[test]
    fn ambiguous_real_uuid_cannot_supply_or_receive_explicit_lineage() {
        let raw = vec![
            session("main", "/fixture/main.jsonl", false),
            session("worker", "/fixture/z-worker.jsonl", true),
            session("worker", "/fixture/a-worker.jsonl", true),
            session("grandchild", "/fixture/grandchild.jsonl", true),
        ];
        let edges = parents(&[("worker", "main"), ("grandchild", "worker")]);
        for raw in [raw.clone(), raw.into_iter().rev().collect()] {
            let linked = link(raw, &edges);
            assert_eq!(get(&linked, "worker").path, "/fixture/a-worker.jsonl");
            assert!(get(&linked, "worker").parent_session_path.is_none());
            assert!(get(&linked, "worker").parent_session_id.is_none());
            assert!(get(&linked, "grandchild").parent_session_path.is_none());
            assert!(get(&linked, "grandchild").parent_session_id.is_none());
        }
    }

    #[test]
    fn tied_parent_claims_are_authoritative_but_newer_reload_can_resolve() {
        for order in [["main", "other"], ["other", "main"]] {
            let mut claims = HashMap::new();
            for parent in order {
                record_parent_claim(&mut claims, "worker".into(), 10, parent.into());
            }
            record_parent_claim(&mut claims, "worker".into(), 9, "main".into());
            record_parent_claim(&mut claims, "worker".into(), 10, "main".into());
            assert_eq!(claims["worker"], (10, None));
            let parents = claims
                .iter()
                .map(|(child, (_, parent))| (child.clone(), parent.clone()))
                .collect();
            let raw = vec![
                session("main", "/fixture/main.jsonl", false),
                session("worker", "/fixture/worker.jsonl", true),
                session("grandchild", "/fixture/grandchild.jsonl", true),
            ];
            let mut edges: HashMap<String, Option<String>> = parents;
            edges.insert("grandchild".into(), Some("worker".into()));
            let linked = link(raw.clone(), &edges);
            assert!(get(&linked, "worker").parent_session_id.is_none());
            assert!(get(&linked, "worker").parent_session_path.is_none());
            assert!(get(&linked, "grandchild").parent_session_path.is_none());
            record_parent_claim(&mut claims, "worker".into(), 11, "main".into());
            edges.insert("worker".into(), claims["worker"].1.clone());
            assert_eq!(
                get(&link(raw, &edges), "worker")
                    .parent_session_path
                    .as_deref(),
                Some("/fixture/main.jsonl")
            );
        }
    }

    #[test]
    fn performance_collector_skips_mains_and_authoritative_claims() {
        let main = session("main", "/fixture/main.jsonl", false);
        let worker = session("worker", "/fixture/worker.jsonl", true);
        for raw in [vec![], vec![main.clone()]] {
            assert!(legacy_parent_calls(&raw, &HashMap::new(), || panic!("unneeded scan")).is_empty());
        }
        for claim in [Some("main".into()), Some("missing".into()), Some("worker".into()), None] {
            let edges = HashMap::from([("worker".into(), claim)]);
            let raw = vec![main.clone(), worker.clone()];
            assert!(legacy_parent_calls(&raw, &edges, || panic!("explicit scan")).is_empty());
            let linked = link(raw, &edges);
            if edges["worker"].as_deref() != Some("main") {
                assert!(get(&linked, "worker").parent_session_path.is_none());
            }
        }
    }

    #[test]
    fn performance_collector_keeps_mixed_legacy_and_orphan_matching() {
        let raw = vec![
            session("main", "/fixture/main.jsonl", false),
            session("explicit", "/fixture/explicit.jsonl", true),
            session("legacy", "/fixture/legacy.jsonl", true),
        ];
        let edges = HashMap::from([("explicit".into(), None)]);
        let collected = std::cell::Cell::new(0);
        let calls = legacy_parent_calls(&raw, &edges, || {
            collected.set(collected.get() + 1);
            vec![ParentCall { path: "/fixture/main.jsonl".into(), task: TASK.into(), alpha_id: None }]
        });
        assert_eq!(collected.get(), 1);
        let (mut linked, ambiguous) = canonical_sessions(raw);
        link_session_parents("mixed-performance-fixture", &mut linked, &edges, &ambiguous, &HashMap::new(), &calls);
        assert!(get(&linked, "explicit").parent_session_path.is_none());
        assert_eq!(get(&linked, "legacy").parent_session_path.as_deref(), Some("/fixture/main.jsonl"));
        linked.iter_mut().find(|s| s.id == "legacy").unwrap().first_message = Some("unrelated orphan task".into());
        linked.iter_mut().find(|s| s.id == "legacy").unwrap().parent_session_path = None;
        link_session_parents("mixed-performance-fixture", &mut linked, &edges, &ambiguous, &HashMap::new(), &calls);
        assert!(get(&linked, "legacy").parent_session_path.is_none());
    }

    #[test]
    fn legacy_mirror_prompts_keep_cross_project_reloads_and_explicit_precedence() {
        let root = std::env::temp_dir().join(format!("viewer-mirrors-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()));
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) { let _ = fs::remove_dir_all(&self.0); }
        }
        let _cleanup = Cleanup(root.clone());
        let source = InventorySource { root: root.clone(), sessions: root.join("sessions"),
            remote: false, ps: None, rmux: None };
        let other = source.sessions.join("--other--");
        fs::create_dir_all(&other).unwrap();
        let write_mirror = |file: &str, id: &str, prompt: &str| {
            let path = other.join(file);
            let header = serde_json::json!({"type":"session", "id":id, "cwd":"/other"});
            let prompt = serde_json::json!({"type":"message", "message":{"role":"user", "content":prompt}});
            fs::write(&path, format!("{header}\n{prompt}\n")).unwrap();
            path
        };
        let original = write_mirror("01_subagent-task-original.jsonl", "legacy", TASK);
        let repeat = write_mirror("02_subagent-task-repeat.jsonl", "legacy", TASK);
        let reload = write_mirror("03_subagent-task-reload.jsonl", "legacy", "independent reload text");
        write_mirror("04_subagent-task-explicit.jsonl", "explicit", TASK);
        write_mirror("05_subagent-task-unselected.jsonl", "unselected", TASK);
        let (_, tasks, mut mirrors, _) = build_subagent_index(&source).index;
        assert_eq!(tasks["legacy"].len(), 3);
        assert_eq!(mirrors["legacy"].len(), 3);
        // Fix fixture order independent of filesystem enumeration. A replaced
        // mirror path may no longer belong to the UUID from the index.
        let replaced = write_mirror("06_subagent-task-replaced.jsonl", "replacement", "wrong task");
        mirrors.insert("legacy".into(), vec![reload, replaced, original, repeat]);
        let edges = HashMap::from([("explicit".into(), None)]);
        let mut legacy = session("legacy", "/fixture/legacy.jsonl", true);
        legacy.first_message = Some("different real-session prompt".into());
        let mut rows = vec![session("main", "/fixture/main.jsonl", false), legacy,
            session("explicit", "/fixture/explicit.jsonl", true)];
        let texts = legacy_mirror_prompts(&rows, &edges, &mirrors);
        assert_eq!(texts.len(), 1);
        assert_eq!(texts["legacy"], ["independent reload text", TASK]);
        let calls = [ParentCall { path: "/fixture/main.jsonl".into(), task: TASK.into(), alpha_id: None }];
        link_session_parents("deferred-mirror-fixture", &mut rows, &edges, &HashSet::new(), &texts, &calls);
        assert_eq!(get(&rows, "legacy").parent_session_path.as_deref(), Some("/fixture/main.jsonl"));
        assert!(get(&rows, "explicit").parent_session_path.is_none());
    }

    #[test]
    fn legacy_matching_and_ordinary_main_behavior_are_unchanged() {
        let raw = vec![
            session("main", "/fixture/main.jsonl", false),
            session("legacy", "/fixture/legacy.jsonl", true),
        ];
        // Main metadata must not become a worker edge, even if a stray claim exists.
        let linked = link(raw, &parents(&[("main", "main")]));
        assert!(get(&linked, "main").parent_session_id.is_none());
        assert!(get(&linked, "main").parent_session_path.is_none());
        assert_eq!(
            get(&linked, "legacy").parent_session_path.as_deref(),
            Some("/fixture/main.jsonl")
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_iso() {
        assert_eq!(parse_iso_ts("2026-08-10T02:43:05.649Z"), Some(1786329785));
        assert_eq!(parse_iso_ts("1785814651241"), Some(1785814651));
        assert_eq!(parse_iso_ts(""), None);
    }

    #[test]
    fn test_agent_log_preamble_after_reload_metadata() {
        let path = std::env::temp_dir().join(format!(
            "pi-session-viewer-preamble-{}-{}.jsonl",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::write(
            &path,
            concat!(
                "{\"type\":\"pi_subagent_task\",\"taskId\":\"task-new\"}\n",
                "{\"type\":\"session\",\"id\":\"child-session\"}\n",
                "{\"type\":\"pi_subagent_parent\",\"parentId\":\"main-session\"}\n"
            ),
        )
        .unwrap();
        assert_eq!(
            agent_log_preamble(&path).parsed,
            (Some("child-session".into()), Some("main-session".into()))
        );
        let _ = fs::remove_file(path);
    }

    #[test]
    fn test_list_and_detail() {
        let projects = list_projects();
        assert!(!projects.is_empty(), "expected sessions on this machine");
        let mut saw_main = false;
        let mut saw_sub = false;
        // one project is enough for a smoke test
        if let Some(p) = projects.first() {
            let sessions = list_sessions(&p.key);
            assert!(!sessions.is_empty());
            for s in &sessions {
                if s.is_subagent {
                    saw_sub = true;
                    assert!(s.task_id.is_some(), "subagent must carry a task id");
                } else {
                    saw_main = true;
                }
            }
            // detail parse on the newest main session
            if let Some(main) = sessions.iter().find(|s| !s.is_subagent) {
                let d = session_detail(&main.path).expect("parse detail");
                assert!(!d.active.is_empty());
                assert_eq!(d.id, main.id);
                assert!(d.stats.message_count >= 1);
                let mut has_user = false;
                for &i in &d.active {
                    if d.entries[i].role.as_deref() == Some("user") {
                        has_user = true;
                    }
                }
                assert!(has_user, "active branch should contain a user message");
            }
        }
        assert!(saw_main && saw_sub, "expected both main and subagent sessions");
    }

    #[test]
    fn test_subagent_parent_link() {
        // Text-based linkage: most subagents resolve to a parent main session.
        let projects = list_projects();
        let mut subs = 0usize;
        let mut linked = 0usize;
        for p in projects {
            let sessions = list_sessions(&p.key);
            for s in sessions.iter().filter(|s| s.is_subagent) {
                subs += 1;
                if s.parent_session_path.is_some() {
                    linked += 1;
                }
            }
        }
        assert!(subs > 0);
        // observed ~74% direct match; require most to resolve
        assert!(linked * 100 / subs >= 50, "linkage rate too low: {linked}/{subs}");
    }

    #[test]
    fn test_real_subagent_file_detected() {
        // Real pi session files spawned by the subagent extension (normal
        // filenames) must be flagged is_subagent; mirror + real pair for the
        // same uuid must be deduped to a single entry.
        let projects = list_projects();
        let mut found_real_sub = false;
        for p in projects {
            let sessions = list_sessions(&p.key);
            let mut counts: HashMap<&str, usize> = HashMap::new();
            for s in &sessions {
                *counts.entry(s.id.as_str()).or_insert(0) += 1;
                if s.is_subagent && !s.path.contains("subagent-task-") {
                    found_real_sub = true;
                }
            }
            for (id, n) in counts {
                assert!(n == 1, "uuid {id} appears {n} times (dedupe failed)");
            }
        }
        assert!(found_real_sub, "expected a real-file subagent to be detected");
    }

}










#[cfg(test)]
mod vfy9 {
    use super::*;
    #[test]
    fn dump() {
        let ss = list_sessions("--Users-wenliu-Code-python-quantnight--");
        for s in ss.iter().filter(|x| x.id.starts_with("019ff59a") || x.id.starts_with("019ff0f9")) {
            println!("S id={} sub={} running={} inRmux={} dead={} attached={} term={}", &s.id[..13], s.is_subagent, s.running, s.in_rmux, s.rmux_dead, s.rmux_attached, s.term_alive);
        }
    }
}

#[cfg(test)]
mod vfya {
    use super::*;
    #[test]
    fn dump() {
        let ss = list_sessions("--Users-wenliu-Code-python-quantnight--");
        for s in ss.iter().take(25) {
            let chip = if s.in_rmux { format!("rmux({})", if s.rmux_dead {"dead"} else if s.rmux_attached {"att"} else {"det"}) } else if s.term_alive { "term".to_string() } else { "-".to_string() };
            println!("S {} sub={} run={} chip={} {}", &s.id[..13], s.is_subagent, s.running, chip, s.path.rsplit('/').next().unwrap_or(""));
        }
    }
}


#[cfg(test)]
mod vfyc {
    use super::*;
    #[test]
    fn dump() {
        let ss = list_sessions("--Users-wenliu-Code-python-quantnight--");
        println!("total sessions: {}", ss.len());
        for s in ss.iter().filter(|x| x.id.starts_with("019ff58e") || x.id.starts_with("019ff597") || x.id.starts_with("019ff59a")) {
            println!("S {} name={:?} run={} inRmux={} term={} sub={}", &s.id[..13], s.name, s.running, s.in_rmux, s.term_alive, s.is_subagent);
        }
    }
}

#[cfg(test)]
mod vfyd {
    use super::*;
    #[test]
    fn dump() {
        let ss = list_sessions("--Users-wenliu-Code-python-quantnight--");
        for s in ss.iter().filter(|x| x.task_id.is_some()) {
            if let Some(tid) = &s.task_id {
                if tid.contains("msqyudp") || tid.contains("msqynf") {
                    println!("S {} task={} run={} sleep={} intr={} inRmux={} dead={} attached={}", &s.id[..13], tid, s.running, s.sleeping, s.interrupted, s.in_rmux, s.rmux_dead, s.rmux_attached);
                }
            }
        }
    }
}

#[cfg(test)]
mod vfye {
    use super::*;
    #[test]
    fn dump() {
        let m = rmux_runtime_map();
        for (k, v) in &m {
            let short: String = k.rsplit('/').next().unwrap_or(&k).chars().take(45).collect();
            println!("MAP {} -> {} dead={}", short, v.target, v.dead);
        }
        println!("---");
        // 找 fd33/fd47/fd1b 相关的所有会话文件
        let dir = sessions_dir().join("--Users-wenliu-Code-python-quantnight--");
        if let Ok(fd) = fs::read_dir(&dir) {
            for f in fd.flatten() {
                let name = f.file_name().to_string_lossy().to_string();
                if name.contains("019ff92b") {
                    println!("FILE {}", name);
                }
            }
        }
    }
}

#[cfg(test)]
mod vfyf {
    use super::*;
    #[test]
    fn dump() {
        let ss = list_sessions("--Users-wenliu-Code-python-quantnight--");
        for s in ss.iter().filter(|x| x.id.starts_with("019ff92b")) {
            println!("S {} task={:?} run={} sleep={} intr={} inRmux={} dead={} attached={}", &s.id[..13], s.task_id, s.running, s.sleeping, s.interrupted, s.in_rmux, s.rmux_dead, s.rmux_attached);
        }
    }
}


#[cfg(test)]
mod remote_tests {
    use super::*;

    // 会改全局 CURRENT_HOST;并行会污染其他 sessions 测试,默认跳过。
    // 手动验证:cargo test remote_ -- --ignored
    #[test]
    #[ignore]
    fn remote_pi_agent_dir_switch() {
        crate::remote::set_current_host(Some("mac-mini".into()));
        let d = sessions_dir();
        let s = d.to_string_lossy().into_owned();
        assert!(
            s.contains(".pi/remote/mac-mini/agent/sessions"),
            "sessions_dir 未切换到远程缓存: {s}"
        );
        assert!(
            pi_agent_dir().to_string_lossy().contains(".pi/remote/mac-mini/agent"),
            "pi_agent_dir 未切换到远程缓存"
        );
        // restore
        crate::remote::set_current_host(None);
        assert!(!sessions_dir().to_string_lossy().contains(".pi/remote"));
    }

    #[test]
    #[ignore]
    fn remote_ps_lines_reads_snapshot() {
        // 写入一个假的 ps 快照,验证远程时 ps_lines 读它
        crate::remote::set_current_host(Some("test-host".into()));
        let root = crate::remote::agent_root();
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(
            root.join("ps_snapshot.txt"),
            "12345 ttys001 01:02 pi --session foo.jsonl\n",
        )
        .unwrap();
        let lines = ps_lines();
        assert!(lines.len() == 1 && lines[0].contains("pi"), "{lines:?}");
        assert!(pid_alive(12345));
        assert!(!pid_alive(99999));
        // cleanup
        let _ = std::fs::remove_dir_all(crate::remote::remote_agent_dir("test-host"));
        crate::remote::set_current_host(None);
    }

    #[test]
    #[ignore]
    fn remote_runtime_registry_uses_snapshot_and_cache_path() {
        crate::remote::set_current_host(Some("test-runtime-host".into()));
        let root = crate::remote::agent_root();
        let rel = "sessions/--Users-test-project--/test_session.jsonl";
        let cached_session = root.join(rel);
        std::fs::create_dir_all(cached_session.parent().unwrap()).unwrap();
        std::fs::create_dir_all(root.join("runtime")).unwrap();
        std::fs::write(
            &cached_session,
            "{\"type\":\"session\",\"version\":3,\"id\":\"test-session\",\"cwd\":\"/Users/test/project\"}\n",
        )
        .unwrap();
        std::fs::write(root.join("ps_snapshot.txt"), "4242 ttys001 01:02 pi\n").unwrap();
        std::fs::write(
            root.join("runtime/4242.jsonl"),
            format!(
                "{{\"type\":\"pi_runtime\",\"pid\":4242,\"panePid\":4343,\"sessionPath\":\"/Users/test/.pi/agent/{rel}\",\"cwd\":\"/Users/test/project\",\"startedAt\":0,\"tty\":\"ttys001\"}}"
            ),
        )
        .unwrap();
        std::fs::write(
            root.join("rmux_snapshot.txt"),
            "pi-Users-test-project-test-sessio:main.0 4343 0 /Users/test/.pi/agent/sessions/--Users-other--/wrong.jsonl\n",
        )
        .unwrap();
        let registry = runtime_registry();
        let entry = registry.get(&4242).expect("remote pid should be alive via snapshot");
        assert_eq!(entry.session_path, cached_session.to_string_lossy());
        assert!(root.join("runtime/4242.jsonl").is_file(), "cache registry must not be deleted");
        let map = rmux_runtime_map();
        let rt = map
            .get(&cached_session.to_string_lossy().into_owned())
            .expect("live pane root should map through registered child pi");
        assert!(!rt.dead);
        let _ = std::fs::remove_dir_all(crate::remote::remote_agent_dir("test-runtime-host"));
        crate::remote::set_current_host(None);
    }
}

#[cfg(test)]
mod perf_tests {
    use super::*;

    pub(super) struct PhaseTimer(Option<std::time::Instant>);

    impl PhaseTimer {
        pub(super) fn new() -> Self {
            Self(std::env::var_os("PI_VIEWER_DIAGNOSTIC_PROJECT").map(|_| std::time::Instant::now()))
        }

        pub(super) fn mark(&mut self, phase: &str) {
            if let Some(start) = self.0.as_mut() {
                let now = std::time::Instant::now();
                println!("targeted list phase={phase} ms={}", (now - *start).as_millis());
                *start = now;
            }
        }
    }

    // Opt-in, count/timing only, and one selected project. Point AGY_CLI_HOME
    // at a nonexistent directory for a Pi-only probe (no live SQLite access).
    #[test]
    #[ignore]
    fn time_targeted_session_list() {
        let Ok(key) = std::env::var("PI_VIEWER_DIAGNOSTIC_PROJECT") else { return; };
        assert!(key.starts_with("--") && !key.contains(['/', '\\']));
        for pass in 0..3 {
            let start = std::time::Instant::now();
            let rows = list_sessions(&key);
            println!("targeted list pass={pass} rows={} ms={}", rows.len(), start.elapsed().as_millis());
        }
    }

    #[test]
    #[ignore]
    fn time_list_projects() {
        let t0 = std::time::Instant::now();
        let ps = list_projects();
        println!("list_projects 1st: {} in {:?}", ps.len(), t0.elapsed());
        let t0b = std::time::Instant::now();
        let _ = list_projects();
        println!("list_projects 2nd: {:?}", t0b.elapsed());
        let t0c = std::time::Instant::now();
        let _ = subagent_index();
        println!("subagent_index: {:?}", t0c.elapsed());
        let t0d = std::time::Instant::now();
        let _ = collect_parent_calls("--Users-wenliu-Code-python-quantnight--");
        println!("collect_parent_calls: {:?}", t0d.elapsed());
        let t1 = std::time::Instant::now();
        let ss = list_sessions("--Users-wenliu-Code-python-quantnight--");
        println!("list_sessions 1st: {} in {:?}", ss.len(), t1.elapsed());
        let t1b = std::time::Instant::now();
        let _ = list_sessions("--Users-wenliu-Code-python-quantnight--");
        println!("list_sessions 2nd: {:?}", t1b.elapsed());
    }
}

// Pure mock regressions only: these tests never call rmux, ps, SSH, or Pi.
#[cfg(test)]
mod runtime_tests;

#[cfg(test)]
mod agy_runtime_tests;

#[cfg(test)]
mod adaptation_tests {
    use super::*;

    #[test]
    fn native_and_adapter_tool_names_survive_jsonl_parsing() {
        for name in ["codemode", "tool_search", "mcp__demo__read", "mcpScript", "mcp__quant_night"] {
            let entry = parse_entry("message", &serde_json::json!({"id":"mock", "type":"message", "message":{
                "role":"assistant", "content":[{"type":"toolCall", "id":"call", "name":name,
                    "arguments":{"code":"return tools.mcp__demo__read({})"}}]
            }})).unwrap();
            match &entry.content[0] {
                ContentBlock::ToolCall { name: parsed, arguments, .. } => {
                    assert_eq!(parsed, name);
                    assert!(arguments.contains("mcp__demo__read"));
                }
                _ => panic!("tool call was not preserved"),
            }
        }
    }

    #[test]
    fn shell_print_wrapper_is_not_a_worker_process() {
        let task = "muabcdef-1234";
        assert!(command_task_ids(&format!("/bin/bash -c 'pi --session /agent-logs/task-{task}.jsonl; read answer'")).is_empty());
        assert!(command_task_ids(&format!("tee /agent-logs/task-{task}.jsonl")).is_empty());
        assert!(command_task_ids(&format!("pi 'inspect /agent-logs/task-{task}.jsonl'")).is_empty());
        assert!(command_task_ids(&format!("pi --session /agent-logs/task-{task}.jsonl")).contains(task));
        assert!(command_task_ids(&format!("node /pkg/pi-coding-agent/dist/cli.js --append-system-prompt /tmp/pi-task-{task}.md")).contains(task));
    }

    #[test]
    fn ended_wrapper_keeps_location_without_pi_liveness() {
        assert_eq!(pane_pi_liveness(false, false, false, true, true, Some("/bin/bash -c read")), Some(false));
        assert_eq!(pane_pi_liveness(true, false, false, true, true, None), Some(false));
        // A live private PID slot or direct task process wins over a settled log.
        assert_eq!(pane_pi_liveness(false, true, false, true, true, Some("bash")), Some(true));
        assert_eq!(pane_pi_liveness(false, false, true, true, true, Some("bash")), Some(true));
    }

    #[test]
    fn idle_tui_and_degraded_unknown_do_not_become_dead() {
        assert_eq!(pane_pi_liveness(false, false, false, false, true, Some("pi")), Some(true));
        assert_eq!(pane_pi_liveness(false, true, false, false, true, Some("bash")), Some(true));
        // Missing ps snapshot (remote excludes pane shells), unknown SDK wrapper,
        // or unregistered worker TUI: no proof of process death.
        assert_eq!(pane_pi_liveness(false, false, false, true, true, None), None);
        assert_eq!(pane_pi_liveness(false, false, false, true, true, Some("pi")), None);
        assert_eq!(pane_pi_liveness(false, false, false, false, false, Some("node custom-sdk.js")), None);
    }

    #[test]
    fn precise_live_runtime_wins_over_stale_locations_in_both_orders() {
        let make = |target: &str, dead, pi_alive| RmuxRuntime { target: target.into(), attached: false, dead, pi_alive };
        for reverse in [false, true] {
            let mut panes = vec![make("stale", false, Some(false)), make("unknown", false, None),
                make("live", false, Some(true)), make("dead", true, Some(false))];
            if reverse { panes.reverse(); }
            let mut map = HashMap::new();
            for pane in panes { insert_runtime(&mut map, "session".into(), pane); }
            assert_eq!(map["session"].target, "live");
        }
    }

    #[test]
    fn ended_or_unknown_rmux_does_not_count_file_freshness_as_running() {
        for pi_alive in [None, Some(false)] {
            let mut map = HashMap::new();
            insert_runtime(&mut map, "/mock/session.jsonl".into(), RmuxRuntime {
                target: "history".into(), attached: false, dead: false, pi_alive,
            });
            assert!(!main_file_running(Path::new("/mock/session.jsonl"), &map));
            assert!(!map["/mock/session.jsonl"].dead); // attachable location != dead pane
        }
    }
}

#[cfg(test)]
mod running_diagnostics {
    use super::*;

    #[test]
    fn pending_main_outlives_mtime_but_needs_exact_live_pi() {
        assert!(inferred_main_running(Some(true), Some(true), false));
        assert!(!inferred_main_running(Some(false), Some(true), true));
        assert!(!inferred_main_running(None, Some(true), false));
        assert!(inferred_main_running(None, Some(true), true));
        assert!(!inferred_main_running(Some(true), Some(false), true));
        assert!(!inferred_main_running(Some(true), Some(false), false));
    }

    #[test]
    fn message_roles_classify_pending_and_finished_turns() {
        let message = |role: &str, stop: &str| serde_json::json!({"type":"message","message":{"role":role,"stopReason":stop,"content":[]}});
        for role in ["user", "toolResult"] { assert_eq!(message_turn_pending(&message(role,"")), Some(true)); }
        assert_eq!(message_turn_pending(&message("assistant","toolUse")), Some(true));
        for stop in ["stop", "error", "aborted", "length"] { assert_eq!(message_turn_pending(&message("assistant",stop)), Some(false)); }
        assert_eq!(message_turn_pending(&serde_json::json!({"type":"custom"})), None);
    }

    #[test]
    fn modern_worker_titles_are_anchored_not_shell_mentions() {
        let task = "mut3mcp5-fzwx";
        assert!(command_task_ids(&format!("pi-subagent-task-{task}    ")).contains(task));
        for cmd in [format!("bash -c pi-subagent-task-{task}"),format!("tee pi-subagent-task-{task}"),"pi-subagent-task-".into(),"pi-subagent-task-a-!!!".into()] {
            assert!(command_task_ids(&cmd).is_empty());
        }
    }

    #[test]
    fn successful_exit_marker_does_not_hide_settlement_but_crash_does() {
        let settled = r#"{"type":"agent_settled"}"#;
        let tail = format!("{settled}\n{{\"type\":\"pi_subagent_exit\",\"exitCode\":0}}\n");
        assert_eq!(task_tail_event_value(&tail).unwrap()["type"], "agent_settled");
        let crash = format!("{settled}\n{{\"type\":\"pi_subagent_exit\",\"exitCode\":137}}\n");
        assert_eq!(task_tail_event_value(&crash).unwrap()["type"], "pi_subagent_exit");
        assert!(task_tail_event_value("partial JSON").is_none());
    }

    #[test]
    fn remote_snapshot_uses_a_fixed_source_clock() {
        let text = "---TIME---\n101000\n---PS---\n4242 tty001 16:40 pi-subagent-task-test-abcd\n";
        let captured = snapshot_source_time(text).unwrap();
        let started = 100000;
        let elapsed = 1000;
        assert!(elapsed >= captured - started - 300);
        // A moving desktop clock would incorrectly reject this same PID.
        assert!(elapsed < captured + 301 - started - 300);
        assert_eq!(snapshot_source_time("4242 tty001 16:40 pi\n"), None);
    }

    // Read-only opt-in: no prompts, config writes, cleanup, attach or model calls.
    #[test]
    #[ignore]
    fn live_running_inventory() {
        let registry = runtime_registry();
        let map = rmux_runtime_map();
        println!("DIAG runtime={} rmux={} host={:?}", registry.len(), map.len(), crate::remote::current_host());
        for e in registry.values() {
            let rt = map.get(&e.session_path);
            println!("DIAG identity pid={} pane={:?} id={:?} fresh={} map={:?}",
                e.pid, e.pane_pid, session_id(&e.session_path), session_file_running(Path::new(&e.session_path)),
                rt.map(|r| (&r.target,r.dead,r.pi_alive)));
        }
        if let Ok(key) = std::env::var("PI_VIEWER_DIAGNOSTIC_PROJECT") {
            let rows = list_sessions(&key);
            let live: Vec<_> = rows.iter().filter(|s| s.running).collect();
            println!("DIAG sessionRunning={}", live.len());
            for s in live { println!("DIAG running id={} sub={} piAlive={:?}",s.id,s.is_subagent,s.rmux_pi_alive); }
        }
    }
}

#[path = "session_detail.rs"]
pub mod detail;

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SessionHeader {
    pub id: String,
    pub cwd: String,
    pub created_iso: String,
}

/// Header only: terminal/attach/send must not load transcript bodies.
pub fn session_header(path: &str) -> Result<SessionHeader, String> {
    let line = first_line(Path::new(path)).ok_or("Cannot read session header")?;
    let v: Value = serde_json::from_str(&line).map_err(|e| e.to_string())?;
    if v.get("type").and_then(Value::as_str) != Some("session") {
        return Err("Invalid session header".into());
    }
    Ok(SessionHeader {
        id: v.get("id").and_then(Value::as_str).unwrap_or("").into(),
        cwd: v.get("cwd").and_then(Value::as_str).unwrap_or("").into(),
        created_iso: v.get("timestamp").and_then(Value::as_str).unwrap_or("").into(),
    })
}

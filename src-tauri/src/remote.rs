//! Remote browsing uses a host-qualified local cache. Selection is cache-first;
//! historical sync is incremental rsync, but still enumerates all allowed history.
//! Captured runtime status is not live telemetry or an atomic history snapshot.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, Read};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex, OnceLock};

pub const REMOTE_BASE: &str = ".pi/remote";

#[derive(Default)]
struct SourceSelection { host: Option<String>, epoch: u64 }
static CURRENT_HOST: OnceLock<Mutex<SourceSelection>> = OnceLock::new();
thread_local! {
    static READ_SOURCE: RefCell<Option<Option<String>>> = const { RefCell::new(None) };
}
fn source_state() -> &'static Mutex<SourceSelection> {
    CURRENT_HOST.get_or_init(|| Mutex::new(SourceSelection::default()))
}

pub fn current_host() -> Option<String> {
    READ_SOURCE.with(|source| source.borrow().clone())
        .unwrap_or_else(|| source_state().lock().unwrap().host.clone())
}

/// Capture one source for a complete blocking traversal, including helper reads.
/// Nested calls restore their previous context even during unwinding.
pub fn with_current_source<T>(read: impl FnOnce() -> T) -> T {
    struct Restore(Option<Option<String>>);
    impl Drop for Restore {
        fn drop(&mut self) { READ_SOURCE.with(|s| *s.borrow_mut() = self.0.take()); }
    }
    let captured = current_host();
    let old = READ_SOURCE.with(|s| s.replace(Some(captured)));
    let _restore = Restore(old);
    read()
}

pub fn set_current_host(host: Option<String>) {
    let mut source = source_state().lock().unwrap();
    source.epoch = source.epoch.wrapping_add(1);
    source.host = host;
}

/// App launch approval cannot survive a source switch (even Local → remote → Local).
#[cfg(target_os = "macos")]
pub(crate) fn local_source_epoch() -> Option<u64> {
    let source = source_state().lock().ok()?;
    source.host.is_none().then_some(source.epoch)
}

pub fn begin_source_selection() -> u64 {
    let mut source = source_state().lock().unwrap();
    source.epoch = source.epoch.wrapping_add(1);
    source.epoch
}
fn commit_source(host: Option<String>, epoch: u64) -> Result<(), String> {
    let mut source = source_state().lock().unwrap();
    if source.epoch != epoch { return Err("Source selection superseded".into()); }
    source.host = host;
    Ok(())
}

fn select_source_with(
    host: Option<String>, epoch: u64,
    usable: impl FnOnce(&str) -> bool,
    sync: impl FnOnce(&str) -> Result<(), String>,
) -> Result<(), String> {
    if let Some(h) = &host {
        validate_host(h)?;
        if !usable(h) { sync(h)?; }
    }
    commit_source(host, epoch)
}
pub fn select_source(host: Option<String>, epoch: u64) -> Result<(), String> {
    select_source_with(host, epoch, |h| usable_cache(&remote_agent_dir(h)), sync_remote)
}

pub fn agent_root() -> PathBuf {
    match current_host() {
        Some(h) => remote_agent_dir(&h),
        None => PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()))
            .join(".pi").join("agent"),
    }
}
pub fn remote_agent_dir(host: &str) -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()))
        .join(REMOTE_BASE).join(host).join("agent")
}
pub fn remote_hosts_path() -> PathBuf {
    PathBuf::from(std::env::var("HOME").unwrap_or_else(|_| "/tmp".into()))
        .join(".pi-session-viewer.json")
}
pub fn list_remote_hosts() -> Vec<String> {
    let Ok(data) = std::fs::read_to_string(remote_hosts_path()) else { return vec![] };
    serde_json::from_str::<serde_json::Value>(&data).ok()
        .and_then(|v| v.get("remoteHosts").and_then(|x| x.as_array()).cloned())
        .unwrap_or_default().iter().filter_map(|v| v.as_str())
        .filter(|h| validate_host(h).is_ok()).map(str::to_string).collect()
}

// SSH aliases must not escape the cache namespace or become command options.
fn validate_host(host: &str) -> Result<(), String> {
    if host.is_empty() || host.len() > 200 || !host.as_bytes()[0].is_ascii_alphanumeric()
        || !host.chars().all(|c| c.is_ascii_alphanumeric() || "._-@".contains(c))
        || host.matches('@').count() > 1 || host.ends_with('@') {
        return Err("Invalid remote host alias".into());
    }
    Ok(())
}
fn ssh_master_args() -> Vec<String> {
    ["-o", "ConnectTimeout=10", "-o", "BatchMode=yes", "-o", "StrictHostKeyChecking=yes", "-o", "ControlMaster=auto",
     "-o", "ControlPersist=600", "-o", "ControlPath=/tmp/pi-remote-%r@%h:%p"]
        .into_iter().map(str::to_string).collect()
}

/// Deliberately never return remote stderr/argv (which may contain credentials).
fn run_command(name: &str, args: &[String]) -> Result<String, String> {
    let seconds = if name == "rsync" { 30 * 60 } else { 30 };
    run_command_bounded(name, args, std::time::Duration::from_secs(seconds))
}
pub(crate) fn run_command_bounded(name: &str, args: &[String], timeout: std::time::Duration) -> Result<String, String> {
    use std::process::Stdio;
    let mut child = std::process::Command::new(name).args(args)
        .stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn()
        .map_err(|_| "Remote command could not be started".to_string())?;
    let mut stdout = child.stdout.take().unwrap();
    let mut stderr = child.stderr.take().unwrap();
    let (send, receive) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let mut data = Vec::new(); let mut buf = [0u8; 8192]; let mut overflow = false;
        let result = loop {
            match stdout.read(&mut buf) {
                Ok(0) => break if overflow { Err("Remote command output exceeded limit".to_string()) } else { Ok(data) },
                Ok(n) => {
                    if data.len() + n <= 8 * 1024 * 1024 { data.extend_from_slice(&buf[..n]); }
                    else { overflow = true; }
                }
                Err(_) => break Err("Remote command output unavailable".into()),
            }
        };
        let _ = send.send(result);
    });
    // Drain, but never retain/export stderr or command arguments.
    std::thread::spawn(move || { let _ = std::io::copy(&mut stderr, &mut std::io::sink()); });
    let deadline = std::time::Instant::now() + timeout;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if std::time::Instant::now() < deadline => std::thread::sleep(std::time::Duration::from_millis(20)),
            _ => {
                let _ = child.kill(); let _ = child.wait();
                return Err("Remote command timed out or became unavailable".into());
            }
        }
    };
    if !status.success() { return Err("Remote command failed".into()); }
    let output = receive.recv_timeout(std::time::Duration::from_secs(2))
        .map_err(|_| "Remote command output did not close".to_string())??;
    String::from_utf8(output).map_err(|_| "Remote command returned invalid UTF-8".into())
}
pub fn ssh_run(host: &str, cmd: &str) -> Result<String, String> {
    validate_host(host)?;
    let mut args = ssh_master_args();
    args.push(host.into()); args.push(remote_command(cmd));
    run_command("ssh", &args)
}

const MANIFEST: &str = ".viewer-last-sync.json";
const INITIALIZING: &str = ".viewer-initializing";

/// Legacy populated caches remain browsable, but have unknown sync timestamp.
/// A failed new initial sync is never adopted merely because rsync left files.
fn usable_cache(root: &Path) -> bool {
    if root.join(INITIALIZING).exists() { return false; }
    let sessions = root.join("sessions");
    if !std::fs::symlink_metadata(&sessions).is_ok_and(|m| m.file_type().is_dir()) { return false; }
    let Ok(projects) = std::fs::read_dir(sessions) else { return false };
    // An initialized remote may have no history yet (fresh Pi install).
    // Only a completed sync proves emptiness; partial initial files do not.
    if last_success(root).is_some() { return true; }
    for project in projects.flatten() {
        let name = project.file_name();
        if !name.to_string_lossy().starts_with("--")
            || !project.file_type().is_ok_and(|t| t.is_dir()) { continue; }
        let Ok(files) = std::fs::read_dir(project.path()) else { continue };
        for file in files.flatten() {
            let path = file.path();
            if path.extension().is_none_or(|e| e != "jsonl")
                || std::fs::symlink_metadata(&path).is_ok_and(|m| !m.file_type().is_file()) { continue; }
            let Ok(file) = std::fs::File::open(path) else { continue };
            let mut line = String::new();
            if std::io::BufReader::new(file.take(16 * 1024)).read_line(&mut line).is_err() { continue; }
            let Ok(v) = serde_json::from_str::<serde_json::Value>(&line) else { continue };
            if v["type"] == "session" && v["id"].as_str().is_some_and(|id| !id.is_empty()) {
                return true;
            }
        }
    }
    false
}
fn last_success(root: &Path) -> Option<u64> {
    serde_json::from_str::<serde_json::Value>(&std::fs::read_to_string(root.join(MANIFEST)).ok()?)
        .ok()?.get("lastSuccessAt")?.as_u64()
}

#[derive(Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteSyncStatus {
    pub host: String,
    pub phase: String,
    pub last_success_at: Option<u64>,
    pub error: Option<String>,
    pub usable_cache: bool,
}
struct Completion { result: Mutex<Option<Result<(), String>>>, changed: Condvar }
struct HostState { active: Option<Arc<Completion>>, status: RemoteSyncStatus }
struct HostEntry { state: Mutex<HostState> }
static SYNC_HOSTS: OnceLock<Mutex<HashMap<PathBuf, Arc<HostEntry>>>> = OnceLock::new();
fn host_entry(host: &str, root: &Path) -> Arc<HostEntry> {
    SYNC_HOSTS.get_or_init(|| Mutex::new(HashMap::new())).lock().unwrap()
        .entry(root.to_path_buf()).or_insert_with(|| Arc::new(HostEntry {
            state: Mutex::new(HostState { active: None, status: RemoteSyncStatus {
                host: host.into(), phase: "idle".into(), last_success_at: last_success(root),
                error: None, usable_cache: usable_cache(root),
            }}),
        })).clone()
}
pub fn sync_status(host: &str) -> Result<RemoteSyncStatus, String> {
    validate_host(host)?;
    let root = remote_agent_dir(host);
    let entry = host_entry(host, &root);
    let status = entry.state.lock().unwrap().status.clone();
    Ok(status)
}
fn phase(entry: &HostEntry, value: &str) {
    entry.state.lock().unwrap().status.phase = value.into();
}

/// Include managed leaf files, never arbitrary resource support trees or secrets.
/// Excluded receiver files are protected; DO NOT add --delete-excluded.
fn rsync_args(host: &str, dst: &Path) -> Vec<String> {
    let mut args: Vec<String> = ["-az", "--no-links", "--delete", "--delay-updates", "--timeout=60",
        "--filter=P /ps_snapshot.txt", "--filter=P /rmux_snapshot.txt",
        "--filter=P /.viewer-last-sync.json", "--filter=P /.viewer-initializing",
        "--exclude=.git/", "--exclude=packages/", "--exclude=artifacts/", "--exclude=npm/",
        "--include=/sessions/", "--include=/sessions/--*/", "--include=/sessions/--*/*.jsonl",
        "--include=/agent-logs/", "--include=/agent-logs/task-*.jsonl",
        "--include=/runtime/", "--include=/runtime/*.jsonl",
        "--include=/agents/", "--include=/agents/*.md",
        "--include=/skills/", "--include=/skills/*/", "--include=/skills/*/SKILL.md",
        "--exclude=*"] .into_iter().map(str::to_string).collect();
    args.push("-e".into()); args.push(format!("ssh {}", ssh_master_args().join(" ")));
    args.push(format!("{host}:.pi/agent/")); args.push(dst.to_string_lossy().into_owned());
    args
}
// SSH/detached shells need not load interactive profiles (common on WSL).
// Prefer the installed host runtime, never assume the MacBook PATH remotely.
pub(crate) const REMOTE_PATH: &str = r#"export PATH="$HOME/.local/bin:$HOME/bin:/opt/homebrew/bin:/usr/local/bin:$PATH"; "#;

fn remote_command(command: &str) -> String {
    format!("{REMOTE_PATH}{command}")
}

const SNAPSHOT_COMMAND: &str = r#"echo '---TIME---'; date +%s; echo '---PS---';
ps -eo pid=,tty=,etime=,command= | grep -E '[p]i([ -]|$)' || true
echo '---RMUX---'
if panes=$(LC_ALL=C rmux list-panes -a -F '#{session_name}:#{window_name}.#{pane_index} #{pane_pid} #{pane_dead} #{@pi_session}' 2>&1); then
    [ -z "$panes" ] || printf '%s
' "$panes"
else
    case "$panes" in
        'no server running on '*|'no sessions') ;;
        *) exit 1 ;;
    esac
fi"#;

fn split_snapshot(snap: &str) -> Result<(&str, &str), String> {
    let (ps, rmux) = snap.split_once("---RMUX---\n").ok_or("Invalid runtime snapshot")?;
    let mut lines = ps.lines();
    if lines.next() != Some("---TIME---")
        || lines.next().and_then(|s| s.parse::<u64>().ok()).is_none_or(|n| n == 0)
        || lines.next() != Some("---PS---") {
        return Err("Invalid runtime snapshot".into());
    }
    // Do not echo invalid captured process strings into UI errors.
    let mut pids = std::collections::HashSet::new();
    for line in lines.filter(|s| !s.trim().is_empty()) {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() < 4 || !fields[0].parse::<u32>().is_ok_and(|p| p > 0 && pids.insert(p))
            || !valid_etime(fields[2]) {
            return Err("Invalid process snapshot".into());
        }
    }
    for line in rmux.lines().filter(|s| !s.trim().is_empty()) {
        let fields: Vec<_> = line.split_whitespace().collect();
        if fields.len() < 3 || !fields[0].rsplit_once('.').is_some_and(|(w, i)| w.contains(':') && i.parse::<u32>().is_ok())
            || !fields[1].parse::<u32>().is_ok_and(|p| p > 0) || !["0", "1"].contains(&fields[2]) {
            return Err("Invalid pane snapshot".into());
        }
    }
    Ok((ps, rmux))
}
fn valid_etime(value: &str) -> bool {
    let time = if let Some((days, rest)) = value.split_once('-') {
        if days.parse::<u64>().is_err() { return false; }
        rest
    } else { value };
    let parts: Vec<_> = time.split(':').collect();
    (1..=3).contains(&parts.len()) && parts.iter().all(|p| !p.is_empty() && p.parse::<u64>().is_ok())
}
fn write_atomic(root: &Path, name: &str, data: &[u8]) -> Result<(), String> {
    // One writer per root. Each file is atomically replaced, not the pair/tree.
    let temp = root.join(format!("{name}.viewer-next"));
    std::fs::write(&temp, data).map_err(|_| "Cache write failed".to_string())?;
    std::fs::rename(&temp, root.join(name)).map_err(|_| "Cache publish failed".to_string())
}
fn perform_sync(
    host: &str, root: &Path, entry: &HostEntry,
    run: &mut impl FnMut(&str, &[String]) -> Result<String, String>,
) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|_| "Cache directory unavailable".to_string())?;
    if !entry.state.lock().unwrap().status.usable_cache {
        std::fs::write(root.join(INITIALIZING), b"initial sync incomplete\n")
            .map_err(|_| "Cache initialization failed".to_string())?;
    }
    phase(entry, "syncing-history");
    run("rsync", &rsync_args(host, root)).map_err(|_| "History sync failed; cache may be partially updated".to_string())?;
    phase(entry, "capturing-snapshots");
    let mut args = ssh_master_args(); args.push(host.into()); args.push(remote_command(SNAPSHOT_COMMAND));
    let snap = run("ssh", &args).map_err(|_| "Runtime capture failed; prior snapshots retained".to_string())?;
    let (ps, rmux) = split_snapshot(&snap)?;
    write_atomic(root, "ps_snapshot.txt", ps.as_bytes())?;
    write_atomic(root, "rmux_snapshot.txt", rmux.as_bytes())?;
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH)
        .map_err(|_| "Local clock unavailable".to_string())?.as_secs();
    write_atomic(root, MANIFEST, serde_json::json!({"host":host,"lastSuccessAt":now}).to_string().as_bytes())?;
    if root.join(INITIALIZING).exists() {
        std::fs::remove_file(root.join(INITIALIZING)).map_err(|_| "Cache readiness publish failed".to_string())?;
    }
    Ok(())
}
fn sync_remote_at(
    host: &str, root: &Path,
    mut run: impl FnMut(&str, &[String]) -> Result<String, String>,
) -> Result<(), String> {
    validate_host(host)?;
    let entry = host_entry(host, root);
    let (completion, owner) = {
        let mut state = entry.state.lock().unwrap();
        if let Some(active) = &state.active { (active.clone(), false) }
        else {
            let active = Arc::new(Completion { result: Mutex::new(None), changed: Condvar::new() });
            state.active = Some(active.clone());
            state.status.phase = "syncing-history".into(); state.status.error = None;
            (active, true)
        }
    };
    if !owner {
        let mut result = completion.result.lock().unwrap();
        while result.is_none() { result = completion.changed.wait(result).unwrap(); }
        return result.as_ref().unwrap().clone();
    }
    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| perform_sync(host, root, &entry, &mut run)))
        .unwrap_or_else(|_| Err("Remote sync interrupted".into()));
    {
        let mut state = entry.state.lock().unwrap();
        state.status.phase = if result.is_ok() { "ready" } else { "error" }.into();
        state.status.error = result.clone().err();
        if result.is_ok() { state.status.last_success_at = last_success(root); }
        state.status.usable_cache = usable_cache(root);
        *completion.result.lock().unwrap() = Some(result.clone());
        state.active = None;
    }
    completion.changed.notify_all();
    result
}

/// Historical sync remains incremental but enumerates all allowed histories.
/// Selection of usable cached sessions never needs to call this first.
pub fn sync_remote(host: &str) -> Result<(), String> {
    sync_remote_at(host, &remote_agent_dir(host), run_command)
}

const ATTACH_SSH: &str = "ssh -t -o BatchMode=yes -o StrictHostKeyChecking=yes";

fn remote_attach_inner(cwd: &str, target: &str) -> String {
    format!("{REMOTE_PATH}cd {} && rmux attach -t {}", shell_quote(cwd), shell_quote(target))
}

/// Build the local-terminal command that attaches to a session on the host.
pub fn remote_attach_cmd(host: &str, cwd: &str, target: &str) -> String {
    format!("{ATTACH_SSH} {} {}", shell_quote(host), shell_quote(&remote_attach_inner(cwd, target)))
}

/// Identify local terminal devices holding a live SSH attach for this host and
/// window. `ps` sees SSH's remote command as one unquoted argument, not the
/// outer-shell escaping in `remote_attach_cmd`. Accept a plain session attach
/// as well (e.g. opening an SSH link from chat), but never a different window.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn remote_attach_ttys(ps: &str, host: &str, cwd: &str, target: &str) -> Vec<String> {
    if validate_host(host).is_err() || target.is_empty() {
        return Vec::new();
    }
    let session = target.split(':').next().unwrap_or(target);
    let matches = [remote_attach_inner(cwd, target), remote_attach_inner(cwd, session)];
    let expected_prefix = format!("{} {host} ", ATTACH_SSH.strip_prefix("ssh ").unwrap());
    ps.lines().filter_map(|line| {
        let (tty, rest) = line.trim_start().split_once(char::is_whitespace)?;
        let tty = tty.strip_prefix("/dev/").unwrap_or(tty);
        let suffix = tty.strip_prefix("ttys")?;
        if suffix.is_empty() || !suffix.bytes().all(|c| c.is_ascii_digit()) { return None; }
        let (exe, args) = rest.trim_start().split_once(char::is_whitespace)?;
        if !matches!(exe, "ssh" | "/usr/bin/ssh") { return None; }
        let remote_command = args.strip_prefix(&expected_prefix)?;
        matches.iter().any(|s| s == remote_command).then(|| format!("/dev/{tty}"))
    }).collect()
}

fn shell_quote(s: &str) -> String {
    if s.chars().all(|c| c.is_ascii_alphanumeric() || "-_./=:@".contains(c)) {
        s.to_string()
    } else {
        format!("'{}'", s.replace('\'', "'\\''"))
    }
}

// ---------------------------------------------------------------------------
// Session transfer (local -> remote)
// ---------------------------------------------------------------------------

pub(crate) fn validate_transfer_host(host: &str) -> Result<(), String> {
    validate_host(host)?;
    if !list_remote_hosts().iter().any(|configured| configured == host) {
        return Err("Choose a configured remote destination".into());
    }
    Ok(())
}

pub(crate) fn local_transfer_path(path: &str) -> Result<PathBuf, String> {
    use crate::sessions;
    if crate::remote::current_host().is_some() {
        return Err("Transfer is only available from the Local source".into());
    }
    let root = sessions::sessions_dir();
    let input = Path::new(path);
    if !input.is_absolute() || !input.starts_with(&root) || input.extension().is_none_or(|e| e != "jsonl") {
        return Err("Expected a local Pi session".into());
    }
    let canonical = input.canonicalize().map_err(|_| "Local session is unavailable")?;
    let canonical_root = root.canonicalize().map_err(|_| "Local session directory is unavailable")?;
    if !canonical.starts_with(canonical_root) || !canonical.is_file()
        || canonical.file_name().is_some_and(|file| file.to_string_lossy().contains("subagent-task-"))
    {
        return Err("Choose a local Pi main session".into());
    }
    sessions::session_header(canonical.to_str().ok_or("Invalid session path")?)?;
    Ok(canonical)
}

fn remote_dir_expr(path: &str) -> Result<String, String> {
    if path.trim() != path || path.chars().any(char::is_control) {
        return Err("Invalid remote working directory".into());
    }
    if let Some(rest) = path.strip_prefix("~/") {
        Ok(format!(r#""$HOME"/{}"#, shell_quote(rest)))
    } else if path.starts_with('/') {
        Ok(shell_quote(path))
    } else {
        Err("Use an existing absolute remote directory or ~/…".into())
    }
}

/// Unique, private local staging. Upload literal filenames; never use sh/globs
/// or create a temporary directory named from an untrusted transcript ID.
struct TransferStage(PathBuf);
impl TransferStage {
    fn create(token: &str) -> Result<Self, String> {
        let dir = std::env::temp_dir().join(format!("piv-transfer-{token}"));
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&dir).map_err(|e| format!("Cannot stage transfer: {e}"))?;
        Ok(Self(dir))
    }
}
impl Drop for TransferStage {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn stage_transcript(source: &Path, dest: &Path, cwd: &str) -> Result<(), String> {
    use std::io::Write;
    let mut reader = std::io::BufReader::new(std::fs::File::open(source).map_err(|_| "Cannot read local session")?);
    let mut head = String::new();
    (&mut reader).take(16 * 1024).read_line(&mut head).map_err(|_| "Cannot read session header")?;
    if !head.ends_with('\n') { return Err("Incomplete or oversized Pi session header".into()); }
    let mut header: serde_json::Value = serde_json::from_str(&head).map_err(|_| "Invalid Pi session header")?;
    if header.get("type").and_then(|v| v.as_str()) != Some("session")
        || header.get("id").and_then(|v| v.as_str()).is_none() {
        return Err("Invalid Pi session header".into());
    }
    header["cwd"] = serde_json::Value::String(cwd.to_owned());
    let mut opts = std::fs::OpenOptions::new();
    opts.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        opts.mode(0o600);
    }
    let mut out = std::io::BufWriter::new(opts.open(dest).map_err(|_| "Cannot stage session file")?);
    serde_json::to_writer(&mut out, &header).map_err(|_| "Cannot stage session header")?;
    out.write_all(b"\n").map_err(|_| "Cannot stage session header")?;
    // Keep historical content, including tool output and original path mentions,
    // byte-for-byte. Only the resumption workspace in the header changes.
    std::io::copy(&mut reader, &mut out).map_err(|_| "Cannot stage session history")?;
    out.flush().map_err(|_| "Cannot flush staged session".into())
}

pub fn transfer_session_to_remote(host: &str, session_path: &str, remote_cwd: &str, prompt: &str) -> Result<String, String> {
    validate_transfer_host(host)?;
    if prompt.trim_start().starts_with('@') {
        return Err("The first message cannot start with @ (Pi interprets it as an attachment)".into());
    }
    let p = local_transfer_path(session_path)?;
    let header = crate::sessions::session_header(session_path)?;
    if header.id.is_empty() || header.id.len() > 80
        || !header.id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
        || crate::sessions::is_subagent_uuid(&header.id)
    {
        return Err("Choose a local Pi main session with a valid ID".into());
    }
    let dir_expr = remote_dir_expr(remote_cwd)?;
    let probe = ssh_run(host, &format!(
        "command -v pi >/dev/null && command -v rmux >/dev/null && cd {dir_expr} && pwd -P"
    )).map_err(|_| format!("Cannot prepare {host}: check SSH, Pi, RMUX and that the remote project directory exists"))?;
    let cwd = probe.trim_end_matches('\n');
    if !cwd.starts_with('/') || cwd.chars().any(char::is_control) {
        return Err("Remote host did not return an absolute working directory".into());
    }

    let filename = p.file_name().and_then(|f| f.to_str()).ok_or("Invalid session filename")?;
    let slug = crate::sessions::encode_dir_name(cwd);
    let dest_dir = format!(".pi/agent/sessions/{slug}");
    let clean: String = cwd.trim_start_matches('/').chars()
        .map(|c| if c.is_ascii_alphanumeric() || matches!(c, '-' | '_') { c } else { '-' })
        .take(120).collect();
    let sess_name = format!("pi-{clean}-{}", header.id.chars().take(12).collect::<String>());
    let session = shell_quote(&sess_name);
    let command = format!(r#"{REMOTE_PATH}exec pi --session "$HOME"/{}"#,
        shell_quote(&format!("{dest_dir}/{filename}")));
    let command = if prompt.trim().is_empty() { command } else {
        format!("{command} -- {}", shell_quote(prompt))
    };
    let mut random = [0u8; 16];
    getrandom::fill(&mut random).map_err(|_| "Cannot allocate a private transfer stage")?;
    let token: String = random.iter().map(|b| format!("{b:02x}")).collect();
    let local = TransferStage::create(&token)?;

    // Preserve legacy same-ID mirror copying. This never migrates a live
    // worker or automatically sends a message to restart any task.
    let mut files = vec![p.clone()];
    if let Some(parent) = p.parent() {
        for entry in std::fs::read_dir(parent).map_err(|_| "Cannot list session directory")?.flatten() {
            let path = entry.path();
            if !entry.file_type().is_ok_and(|t| t.is_file())
                || path.extension().is_none_or(|e| e != "jsonl")
                || !path.file_name().is_some_and(|f| f.to_string_lossy().contains("subagent-task-"))
            {
                continue;
            }
            if crate::sessions::session_header(path.to_str().unwrap_or(""))
                .is_ok_and(|h| h.id == header.id)
            {
                files.push(path);
            }
        }
    }
    let names = files.iter().map(|f| f.file_name().and_then(|name| name.to_str())
        .filter(|name| !name.chars().any(char::is_control)).ok_or("Invalid session filename"))
        .collect::<Result<Vec<_>, _>>()?;
    for (f, name) in files.iter().zip(&names) {
        stage_transcript(f, &local.0.join(name), cwd)?;
    }

    let stage = format!(".pi/agent/.viewer-upload-{token}");
    let remote_stage = format!(r#""$HOME"/{}"#, shell_quote(&stage));
    let dest = format!(r#""$HOME"/{}"#, shell_quote(&dest_dir));
    ssh_run(host, &format!("umask 077; mkdir -p \"$HOME/.pi/agent\" && mkdir {remote_stage}"))?;
    let result = (|| {
        let mut args = ssh_master_args();
        args.push("--".into());
        args.extend(names.iter().map(|file| local.0.join(file).to_string_lossy().into_owned()));
        args.push(format!("{host}:{stage}/"));
        run_command_bounded("scp", &args, std::time::Duration::from_secs(300))
            .map_err(|_| format!("Could not upload staged history to {host}"))?;
        let names = names.iter().map(|name| shell_quote(name)).collect::<Vec<_>>().join(" ");
        // Never overwrite a preexisting transcript or replace another pane.
        // Atomic hard-link publication (same filesystem) enforces no-clobber
        // even if a competing process creates a file after the preflight.
        let publish = format!(
            r#"umask 077; dest={dest}; src={remote_stage}; mkdir -p "$dest" || exit 1;
if rmux has-session -t {session} >/dev/null 2>&1; then echo EXISTS; exit 0; fi;
for f in {names}; do if [ -e "$dest/$f" ] || [ -L "$dest/$f" ]; then echo EXISTS; exit 0; fi; done;
for f in {names}; do ln "$src/$f" "$dest/" || exit 1; done;
if rmux new-session -d -s {session} -c {} {}; then echo STARTED; else echo COPIED; fi"#,
            shell_quote(cwd), shell_quote(&command),
        );
        let final_status = ssh_run(host, &publish)
            .map_err(|_| "Transfer could not finish; inspect the target before retrying".to_owned())?;
        match final_status.lines().last() {
            Some("STARTED") => Ok(sess_name),
            Some("EXISTS") => Err(format!("Session already exists on {host}; nothing overwritten")),
            Some("COPIED") => Err(format!("History copied to {host}, but RMUX did not start. Refresh that host and use Open TUI")),
            _ => Err("Unknown transfer result; inspect the target before retrying".into()),
        }
    })();
    // Cleanup is scoped to the single random staging path owned by this call.
    // A lost connection may leave only that private staging directory behind.
    let _ = ssh_run(host, &format!("rm -rf -- {remote_stage}"));
    result
}

#[cfg(test)]
#[path = "remote_connect_tests.rs"]
mod remote_connect_tests;

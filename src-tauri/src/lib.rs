mod agent;
pub mod agy;
mod agy_history;
mod config;
mod data_access;
mod local_links;
mod web_links;
mod remote;
mod sessions;

use std::path::PathBuf;
use std::sync::Arc;
use tauri::async_runtime::spawn_blocking;

// ---- async command wrappers -------------------------------------------------
// Tauri v2 runs SYNC commands on the main thread (the wry IPC callback), so
// every list_projects / list_sessions / session_detail call froze the whole
// UI for seconds. All blocking work now runs on the blocking thread pool via
// spawn_blocking — same principle as agy_bridge.py's asyncio.to_thread: never
// block the event loop / UI thread.

// A failed inventory is not an empty inventory. Returning an IPC error lets
// the frontend retain previous rows and show the existing error/retry UI.
async fn inventory_task<T: Send + 'static>(
    name: &'static str, read: impl FnOnce() -> T + Send + 'static,
) -> Result<T, String> {
    spawn_blocking(move || remote::with_current_source(read))
        .await.map_err(|e| format!("{name} task failed: {e}"))
}

fn inventory_count(name: &str, count: usize) {
    if std::env::var("PI_VIEWER_DIAGNOSTICS").as_deref() == Ok("1") {
        eprintln!("viewer inventory {name}: {count}");
    }
}

#[tauri::command]
async fn list_projects() -> Result<Vec<sessions::Project>, String> {
    let projects = inventory_task("list_projects", sessions::list_projects).await?;
    inventory_count("projects", projects.len());
    Ok(projects)
}

#[tauri::command]
async fn list_sessions(project_key: String) -> Result<Vec<sessions::SessionMeta>, String> {
    let sessions = inventory_task("list_sessions", move || sessions::list_sessions(&project_key)).await?;
    inventory_count("sessions", sessions.len());
    Ok(sessions)
}

#[tauri::command]
async fn session_detail(path: String) -> Result<sessions::SessionDetail, String> {
    spawn_blocking(move || remote::with_current_source(|| sessions::session_detail(&path)))
        .await
        .map_err(|e| format!("session_detail task failed: {e}"))?
}

/// Bounded recent branch page; full history search and filters run off-thread.
#[tauri::command]
async fn session_detail_page(
    path: String,
    request: Option<sessions::detail::DetailPageRequest>,
) -> Result<sessions::SessionDetail, String> {
    spawn_blocking(move || {
        remote::with_current_source(|| sessions::detail::page(&path, request.unwrap_or_default()))
    })
    .await
    .map_err(|e| format!("session_detail_page task failed: {e}"))?
}

#[tauri::command]
async fn session_entry_body(
    path: String,
    generation: String,
    entry_id: String,
    record_offset: Option<u64>,
    offset: Option<u64>,
    max_bytes: Option<usize>,
) -> Result<sessions::detail::EntryBodyChunk, String> {
    spawn_blocking(move || {
        remote::with_current_source(|| {
            sessions::detail::body(
                &path,
                &generation,
                &entry_id,
                record_offset,
                offset.unwrap_or(0),
                max_bytes.unwrap_or(65536),
            )
        })
    })
    .await
    .map_err(|e| format!("session_entry_body task failed: {e}"))?
}

/// One source snapshot covers the complete configuration inventory.
#[tauri::command]
async fn list_config() -> Result<config::ConfigView, String> {
    spawn_blocking(|| remote::with_current_source(config::list_config))
        .await
        .map_err(|e| format!("list_config task failed: {e}"))
}

/// Explicit read-only skill text; no opener, command execution or model send.
#[tauri::command]
async fn read_config_skill(file: String) -> Result<config::SkillDocument, String> {
    spawn_blocking(move || remote::with_current_source(|| config::read_config_skill(&file)))
        .await
        .map_err(|e| format!("read_config_skill task failed: {e}"))?
}

#[tauri::command]
async fn pi_version() -> Result<String, String> {
    spawn_blocking(|| {
        let bin = sessions::resolve_pi_bin().ok_or("pi executable not found")?;
        let out = std::process::Command::new(bin)
            .arg("--version")
            .env("PATH", sessions::full_path())
            .output()
            .map_err(|e| format!("{e}"))?;
        Ok(String::from_utf8_lossy(&out.stdout).trim().to_string())
    })
    .await
    .map_err(|e| e.to_string())?
}

#[tauri::command]
fn pi_bin_path() -> Option<String> {
    sessions::resolve_pi_bin()
}

#[tauri::command]
async fn export_session_html(session_path: String) -> Result<String, String> {
    spawn_blocking(move || export_session_html_sync(&session_path))
        .await
        .map_err(|e| e.to_string())?
}

fn export_session_html_sync(session_path: &str) -> Result<String, String> {
    let bin = sessions::resolve_pi_bin().ok_or("pi executable not found")?;
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    let downloads = std::path::Path::new(&home).join("Downloads");
    let out_dir = if downloads.is_dir() {
        downloads
    } else {
        std::path::PathBuf::from(&home)
    };
    let is_agy = agy::is_agy_path(session_path);
    let mut temp_jsonl: Option<std::path::PathBuf> = None;
    let (id, export_input) = if is_agy {
        let nanos = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        let tmp = std::env::temp_dir().join(format!(
            "pi-agy-export-{}-{nanos}.jsonl",
            std::process::id()
        ));
        let conv_id = agy::write_agy_as_pi_jsonl(session_path, &tmp)?;
        let input = tmp.to_string_lossy().to_string();
        temp_jsonl = Some(tmp);
        (conv_id, input)
    } else {
        let id = sessions::session_id(session_path).unwrap_or_else(|| "session".into());
        (id, session_path.to_string())
    };
    let short: String = id.chars().take(8).collect();
    let prefix = if is_agy { "agy-session" } else { "pi-session" };
    let out = out_dir.join(format!("{prefix}-{short}.html"));

    let result = std::process::Command::new(&bin)
        .arg("--export")
        .arg(&export_input)
        .arg(&out)
        .env("PATH", sessions::full_path())
        .output();
    if let Some(tmp) = temp_jsonl {
        let _ = std::fs::remove_file(tmp);
    }
    let result = result.map_err(|e| format!("Failed to run pi --export: {e}"))?;
    if !result.status.success() {
        return Err(format!(
            "pi --export failed: {}",
            String::from_utf8_lossy(&result.stderr).trim()
        ));
    }
    // open the exported HTML in the default browser
    let _ = open_file(&out);
    Ok(out.to_string_lossy().to_string())
}

fn open_file(p: &std::path::Path) -> std::io::Result<()> {
    #[cfg(target_os = "macos")]
    {
        std::process::Command::new("open").arg(p).spawn()?;
    }
    #[cfg(target_os = "linux")]
    {
        std::process::Command::new("xdg-open").arg(p).spawn()?;
    }
    #[cfg(target_os = "windows")]
    {
        std::process::Command::new("cmd").args(["/c", "start", ""]).arg(p).spawn()?;
    }
    Ok(())
}

/// Delete a session file (plus its mirror/task-log when it is a subagent).
/// Uses the `trash` CLI when available (like pi /resume Ctrl+D), otherwise
/// falls back to a permanent delete.
#[tauri::command]
async fn delete_session(path: String) -> Result<(), String> {
    spawn_blocking(move || delete_session_sync(&path))
        .await
        .map_err(|e| e.to_string())?
}

fn delete_session_sync(path: &str) -> Result<(), String> {
    // 远程:把缓存路径映射回主机真实路径(~/.pi/remote/<host>/agent -> ~/.pi/agent)
    let remote_host = remote::current_host();
    let map_remote = |p: &std::path::Path| -> std::path::PathBuf {
        if let Some(h) = &remote_host {
            let base = remote::remote_agent_dir(h);
            let rel = p.strip_prefix(&base).unwrap_or(p);
            let home = std::env::var("HOME").unwrap_or_else(|_| "/tmp".into());
            return std::path::PathBuf::from(home).join(".pi").join("agent").join(rel);
        }
        p.to_path_buf()
    };
    let id = sessions::session_id(&path).unwrap_or_default();
    let mut files: Vec<std::path::PathBuf> = Vec::new();
    if std::path::Path::new(&path).is_file() {
        files.push(std::path::PathBuf::from(&path));
    }
    // related files sharing the same session uuid (mirror) + agent-log task file
    let (_, task_by_uuid, _, _) = sessions::subagent_index();
    if !id.is_empty() {
        if let Ok(rd) = std::fs::read_dir(sessions::sessions_dir()) {
            for e in rd.flatten() {
                let dir = e.path();
                if !dir.is_dir() {
                    continue;
                }
                if let Ok(fd) = std::fs::read_dir(&dir) {
                    for f in fd.flatten() {
                        let fp = f.path();
                        if !fp.is_file() {
                            continue;
                        }
                        if sessions::session_id(&fp.to_string_lossy()).as_deref() == Some(id.as_str())
                            && fp.to_string_lossy() != path
                        {
                            files.push(fp);
                        }
                    }
                }
            }
        }
        if let Some(task_ids) = task_by_uuid.get(&id) {
            if let Some(task_id) = task_ids.first() {
                let log = sessions::pi_agent_dir()
                    .join("agent-logs")
                    .join(format!("task-{task_id}.jsonl"));
                if log.is_file() {
                    files.push(log);
                }
            }
        }
    }
    if let Some(host) = &remote_host {
        // 远程:映射回主机路径,ssh rm -f 全部
        let targets: Vec<String> = files.iter().map(|f| map_remote(f).to_string_lossy().into_owned()).collect();
        if !targets.is_empty() {
            remote::ssh_run(host, &format!("rm -f {}", targets.iter().map(|t| shell_quote(t)).collect::<Vec<_>>().join(" ")))?;
        }
        // 同时删本地缓存副本
        for f in files {
            let _ = std::fs::remove_file(&f);
        }
        return Ok(());
    }
    for f in files {
        let status = std::process::Command::new("trash")
            .arg(&f)
            .status();
        match status {
            Ok(s) if s.success() => {}
            _ => {
                // trash CLI unavailable/failed -> permanent delete
                std::fs::remove_file(&f)
                    .map_err(|e| format!("Failed to delete {}: {e}", f.display()))?;
            }
        }
    }
    Ok(())
}

/// Unique rmux session name derived from the FULL project path (avoids
/// collisions between same-named projects in different directories):
/// /Users/a/Code/python/quantnight -> pi-Users-a-Code-python-quantnight
fn rmux_session_name(cwd: &str, id: &str) -> String {
    let encoded = cwd.trim_start_matches('/').replace('/', "-");
    let clean: String = encoded
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '-' })
        .collect();
    // one rmux session PER pi session: attaching one window used to re-target
    // the whole project session (every client jumped to the last-attached
    // window). the session name now carries id12 (uuid chars 0..12, includes
    // the 8th-char dash) so each pi has its own session and attach is isolated.
    let id12: String = id.chars().take(12).collect();
    format!(
        "pi-{}-{}",
        if clean.is_empty() { "default" } else { &clean },
        if id12.is_empty() { "s" } else { &id12 }
    )
}

fn rmux_bin() -> Option<String> {
    if let Ok(b) = std::env::var("RMUX_BIN") {
        if !b.is_empty() {
            return Some(b);
        }
    }
    let home = std::env::var("HOME").unwrap_or_else(|_| ".".into());
    for cand in [
        "/opt/homebrew/bin/rmux",
        "/usr/local/bin/rmux",
        &format!("{home}/.local/bin/rmux"),
    ] {
        if std::path::Path::new(cand).is_file() {
            return Some(cand.to_string());
        }
    }
    if let Ok(path) = std::env::var("PATH") {
        for dir in path.split(':') {
            let p = std::path::Path::new(dir).join("rmux");
            if p.is_file() {
                return Some(p.to_string_lossy().to_string());
            }
        }
    }
    None
}

fn rmux_available() -> bool {
    rmux_bin().is_some()
}

#[cfg(target_os = "macos")]
fn unquote_shell_single(s: &str) -> String {
    if let Some(inner) = s.strip_prefix('\'').and_then(|x| x.strip_suffix('\'')) {
        inner.replace("'\\''", "'")
    } else {
        s.to_string()
    }
}

#[cfg(target_os = "macos")]
fn focus_existing_rmux_tab(target: &str) -> Option<String> {
    let rmux = rmux_bin()?;
    let session_name = target.split(':').next().unwrap_or("");
    if session_name.is_empty() {
        return None;
    }
    let out = std::process::Command::new(&rmux)
        .args(["list-clients", "-F", "#{client_tty} #{client_session}"])
        .env("PATH", sessions::full_path())
        .output()
        .ok()?;
    if !out.status.success() {
        return None;
    }
    let mut client_tty = None;
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let mut parts = line.split_whitespace();
        if let (Some(tty), Some(sess)) = (parts.next(), parts.next()) {
            if sess == session_name && !tty.is_empty() {
                client_tty = Some(tty.to_string());
                break;
            }
        }
    }
    let tty = client_tty?;
    if target.contains(':') {
        let _ = std::process::Command::new(&rmux)
            .args(["select-window", "-t", target])
            .env("PATH", sessions::full_path())
            .status();
    }
    let esc_tty = apple_escape(&tty);
    let script = format!(
        r#"tell application "Terminal"
  repeat with w in windows
    repeat with t in tabs of w
      if tty of t is "{esc_tty}" then
        set selected of t to true
        set index of w to 1
        activate
        return "FOCUSED"
      end if
    end repeat
  end repeat
  return "NOT_FOUND"
end tell"#
    );
    let res = std::process::Command::new("osascript")
        .arg("-e")
        .arg(&script)
        .output()
        .ok()?;
    if res.status.success() && String::from_utf8_lossy(&res.stdout).trim() == "FOCUSED" {
        Some("focused existing attached Terminal tab".to_string())
    } else {
        None
    }
}

/// Run a Terminal (or iTerm) window executing `cmd` via AppleScript (new window).
fn open_terminal_window(cmd: &str) -> Result<String, String> {
    #[cfg(not(target_os = "macos"))]
    {
        std::process::Command::new("sh").args(["-c", cmd]).spawn()
            .map_err(|e| format!("Failed to open terminal: {e}"))?;
        return Ok("spawned".to_string());
    }
    #[cfg(target_os = "macos")]
    {
        let app = if std::path::Path::new("/Applications/iTerm.app/Contents/MacOS/iTerm2").is_file() {
            "iTerm"
        } else {
            "Terminal"
        };
        let run = |script: &str| -> Result<(), String> {
            let out = std::process::Command::new("osascript")
                .arg("-e")
                .arg(script)
                .output()
                .map_err(|e| format!("Failed to open terminal: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            Ok(())
        };
        let esc = apple_escape(cmd);
        if app == "iTerm" {
            let script = format!(
                r#"tell application "iTerm2"
  activate
  if (count of windows) = 0 then create window with default profile
  tell current window
    create tab with default profile
    tell current session to write text "{esc}"
  end tell
end tell"#
            );
            run(&script)?;
            return Ok("opened in a new tab".to_string());
        }
        // If this is a local rmux attach and a Terminal tab is already attached
        // to that rmux session, focus that tab instead of opening another one.
        if let Some(rest) = cmd.strip_prefix("rmux attach -t ") {
            let target = unquote_shell_single(rest.trim());
            if !target.is_empty() {
                if let Some(msg) = focus_existing_rmux_tab(&target) {
                    return Ok(msg);
                }
            }
        }
        // Reuse an existing idle Terminal tab (or open the first window if none
        // exists) in a single AppleScript call without sleeps or new windows.
        let reuse_script = format!(
            r#"tell application "Terminal"
  if (count of windows) = 0 then
    do script "{esc}"
    activate
    return "OPENED_NEW_WINDOW"
  end if
  if busy of selected tab of front window is false then
    do script "{esc}" in selected tab of front window
    activate
    return "REUSED_FRONT_TAB"
  end if
  repeat with t in tabs of front window
    if busy of t is false then
      set selected of t to true
      do script "{esc}" in t
      activate
      return "REUSED_FRONT_WINDOW_TAB"
    end if
  end repeat
  repeat with w in windows
    repeat with t in tabs of w
      if busy of t is false then
        set selected of t to true
        set index of w to 1
        do script "{esc}" in t
        activate
        return "REUSED_IDLE_WINDOW_TAB"
      end if
    end repeat
  end repeat
  return "ALL_BUSY"
end tell"#
        );
        if let Ok(o) = std::process::Command::new("osascript")
            .arg("-e")
            .arg(&reuse_script)
            .output()
        {
            if o.status.success() {
                match String::from_utf8_lossy(&o.stdout).trim() {
                    "OPENED_NEW_WINDOW" => {
                        return Ok("opened a new window (Terminal had no window to tab into)".to_string());
                    }
                    "REUSED_FRONT_TAB" | "REUSED_FRONT_WINDOW_TAB" | "REUSED_IDLE_WINDOW_TAB" => {
                        return Ok("opened in an existing idle tab".to_string());
                    }
                    _ => {}
                }
            }
        }
        // Terminal.app: Cmd+T opens a new tab (handled by the app itself, so it
        // is safe even when the front tab runs the pi TUI in raw mode); then the
        // command runs in that fresh idle tab. Needs Accessibility for the
        // keystroke; falls back to a plain new window when unavailable.
        //
        // IMPORTANT: activate + keystroke + do script must run as SEPARATE
        // osascript invocations — in one script the keystroke lands before
        // Terminal is frontmost and silently does nothing (observed: it fell
        // back to a new window every time).
        let run_term = |script: &str| -> Result<(), String> {
            let out = std::process::Command::new("osascript")
                .arg("-e")
                .arg(script)
                .output()
                .map_err(|e| format!("osascript failed: {e}"))?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).trim().to_string());
            }
            Ok(())
        };
        let count_of = |expr: &str| -> u32 {
            std::process::Command::new("osascript")
                .arg("-e")
                .arg(format!("tell application \"Terminal\" to return {expr}"))
                .output()
                .ok()
                .and_then(|o| String::from_utf8_lossy(&o.stdout).trim().parse::<u32>().ok())
                .unwrap_or(0)
        };
        // The stable tab-open-helper binary posts Cmd+T (Terminal creates a
        // fresh idle tab which becomes the front tab) and activates Terminal
        // itself. Trust its success — re-verifying tab counts here raced and
        // double-opened a window.
        // runtime: <exe>/../Resources/resources/tab-open-helper; dev: source dir
        let helper = std::env::current_exe()
            .ok()
            .and_then(|exe| {
                exe.parent()
                    .map(|p| p.join("../Resources/resources/tab-open-helper"))
            })
            .filter(|p| p.is_file())
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .join("resources")
                    .join("tab-open-helper")
            });
        let run_after_tab = || -> Result<String, String> {
            // tab-open-helper already waits 500ms after Cmd+T; allow a brief settle
            std::thread::sleep(std::time::Duration::from_millis(150));
            run_term(&format!(r#"tell application "Terminal" to do script "{esc}" in front window"#))?;
            Ok("opened in a new tab".to_string())
        };
        if helper.is_file() {
            match std::process::Command::new(&helper).output() {
                Ok(o) if o.status.success() => return run_after_tab(),
                Ok(o) => {
                    let why = format!(
                        "{} {}",
                        String::from_utf8_lossy(&o.stdout).trim(),
                        String::from_utf8_lossy(&o.stderr).trim()
                    )
                    .trim()
                    .to_string();
                    // helper denied (e.g. 1002) -> plain new window, explain why
                    run_term(&format!(r#"tell application "Terminal" to do script "{esc}""#))?;
                    return Ok(format!(
                        "opened a new window (tab failed: {why}) — enable Accessibility for pi-session-viewer (System Settings → Privacy & Security → Accessibility)"
                    ));
                }
                Err(e) => {
                    run_term(&format!(r#"tell application "Terminal" to do script "{esc}""#))?;
                    return Ok(format!(
                        "opened a new window (tab failed: helper error {e}) — enable Accessibility for pi-session-viewer"
                    ));
                }
            }
        }
        // no helper bundled: fall back to in-process osascript keystroke
        let _ = run_term(r#"tell application "Terminal" to activate"#);
        std::thread::sleep(std::time::Duration::from_millis(400));
        let before = count_of("count of tabs of front window");
        for _ in 0..2 {
            let _ = run_term(r#"tell application "System Events" to keystroke "t" using command down"#);
            std::thread::sleep(std::time::Duration::from_millis(500));
            if count_of("count of tabs of front window") > before {
                return run_after_tab();
            }
        }
        run_term(&format!(r#"tell application "Terminal" to do script "{esc}""#))?;
        Ok("opened a new window (could not create a tab — enable Accessibility for pi-session-viewer)".to_string())
    }
}

/// Ensure a pi session runs in an rmux window named `s<id8>` of the project
/// session. Creates the session/window when missing; reuses when present.
/// Returns the rmux session name. None if rmux is unavailable.
fn ensure_rmux_window(
    cwd: &str,
    id: &str,
    session_path: &str,
    cmd: &str,
) -> Result<Option<String>, String> {
    if !rmux_available() || cwd.is_empty() {
        return Ok(None);
    }
    let rmux = rmux_bin().unwrap();
    // one session per pi session: sess = pi-<encoded-cwd>-<id12>, window = "main"
    let sess = rmux_session_name(cwd, id);
    let win = "main";
    let run = |args: &[&str]| -> std::process::Output {
        std::process::Command::new(&rmux)
            .args(args)
            .env("PATH", sessions::full_path())
            .output()
            .unwrap_or_else(|_| std::process::Output { status: std::process::ExitStatus::default(), stdout: Vec::new(), stderr: Vec::new() })
    };

    let session_exists = run(&["has-session", "-t", &sess]).status.success();
    let win_alive = if session_exists {
        let pid_out = run(&["list-panes", "-t", &format!("{sess}:{win}"), "-F", "#{pane_pid}"]);
        let pid = String::from_utf8_lossy(&pid_out.stdout).trim().parse::<u32>().ok();
        match pid {
            Some(p) => std::process::Command::new("kill")
                .args(["-0", &p.to_string()])
                .env("PATH", sessions::full_path())
                .status()
                .map(|s| s.success())
                .unwrap_or(false),
            None => false,
        }
    } else {
        false
    };
    // reuse only when this session actually runs the requested pi session;
    // otherwise kill and recreate (id collisions or stale sessions)
    let session_runs_other = if session_exists && win_alive {
        let map = sessions::rmux_runtime_map();
        let target = format!("{sess}:{win}");
        match map
            .iter()
            .find(|(_, v)| v.target.starts_with(&target))
            .map(|(k, _)| k)
        {
            Some(p) => p != session_path,
            None => false, // unmapped: freshly created or unknown — reuse
        }
    } else {
        false
    };
    if !win_alive || session_runs_other {
        let _ = run(&["kill-session", "-t", &sess]);
        let out = run(&[
            "new-session",
            "-d",
            "-s",
            &sess,
            "-n",
            win,
            cmd,
        ]);
        if !out.status.success() {
            return Err(format!(
                "rmux failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            ));
        }
        // record which pi session this rmux session runs (window-level user
        // option; -w is required — plain set-option scopes @ to the SESSION)
        let _ = run(&["set-option", "-w", "-t", &format!("{sess}:{win}"), "@pi_session", session_path]);
    }
    Ok(Some(format!("{sess}:{win}")))
}

/// Detach all terminals from an rmux session (from the app side). The session
/// keeps running; the attached terminal just drops back to its shell prompt.
#[tauri::command]
async fn detach_from_rmux(session_path: String) -> Result<(), String> {
    spawn_blocking(move || detach_from_rmux_sync(&session_path))
        .await
        .map_err(|e| e.to_string())?
}

fn detach_from_rmux_sync(session_path: &str) -> Result<(), String> {
    if let Some(host) = remote::current_host() {
        let map = sessions::rmux_runtime_map();
        let rt = map.get(session_path).ok_or("session is not running in an rmux window on this host")?;
        if rt.dead { return Err("the rmux pane is dead — nothing to detach".into()); }
        let sess = rt.target.split(':').next().unwrap_or("").to_string();
        if sess.is_empty() { return Err("invalid rmux target".into()); }
        remote::ssh_run(&host, &format!("rmux detach-client -s {}", shell_quote(&sess)))?;
        return Ok(());
    }
    let rmux = rmux_bin().ok_or("rmux is not installed")?;
    let map = sessions::rmux_runtime_map();
    let rt = map
        .get(session_path)
        .ok_or("session is not running in an rmux window")?;
    if rt.dead {
        return Err("the rmux pane is dead (pi exited) — nothing to detach".into());
    }
    let sess = rt.target.split(':').next().unwrap_or("").to_string();
    if sess.is_empty() {
        return Err("invalid rmux target".into());
    }
    let out = std::process::Command::new(&rmux)
        .args(["detach-client", "-s", &sess])
        .env("PATH", sessions::full_path())
        .output()
        .map_err(|e| format!("failed to run rmux detach-client: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "rmux detach failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

/// Kill (close) the rmux session running this pi session. The whole session
/// dies — any live pi process in it is terminated and the window is removed
/// (no remain-on-exit since the session itself is destroyed). Caller must
/// confirm: this is a hard stop, unlike Detach which keeps the pi running.
#[tauri::command]
async fn kill_rmux_session(session_path: String) -> Result<(), String> {
    spawn_blocking(move || kill_rmux_session_sync(&session_path))
        .await
        .map_err(|e| e.to_string())?
}

fn kill_rmux_session_sync(session_path: &str) -> Result<(), String> {
    if let Some(host) = remote::current_host() {
        let map = sessions::rmux_runtime_map();
        let rt = map.get(session_path).ok_or("session is not running in an rmux window on this host")?;
        let sess = rt.target.split(':').next().unwrap_or("").to_string();
        if sess.is_empty() { return Err("invalid rmux target".into()); }
        remote::ssh_run(&host, &format!("rmux kill-session -t {}", shell_quote(&sess)))?;
        return Ok(());
    }
    let rmux = rmux_bin().ok_or("rmux is not installed")?;
    let map = sessions::rmux_runtime_map();
    let rt = map
        .get(session_path)
        .ok_or("session is not running in an rmux window")?;
    let sess = rt.target.split(':').next().unwrap_or("").to_string();
    if sess.is_empty() {
        return Err("invalid rmux target".into());
    }
    let out = std::process::Command::new(&rmux)
        .args(["kill-session", "-t", &sess])
        .env("PATH", sessions::full_path())
        .output()
        .map_err(|e| format!("failed to run rmux kill-session: {e}"))?;
    if !out.status.success() {
        return Err(format!(
            "rmux kill-session failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        ));
    }
    Ok(())
}

/// Cached sources select without network I/O; unseen sources require initial sync.
#[tauri::command]
async fn set_remote_host(host: Option<String>) -> Result<(), String> {
    let epoch = remote::begin_source_selection();
    spawn_blocking(move || remote::select_source(host, epoch))
        .await
        .map_err(|_| "Source selection task failed".to_string())?
}

/// Configured remote hosts (ssh aliases from ~/.pi-session-viewer.json).
#[tauri::command]
fn list_remote_hosts() -> Vec<String> {
    remote::list_remote_hosts()
}

/// Current source host (None = local).
#[tauri::command]
fn get_remote_host() -> Option<String> {
    remote::current_host()
}

/// Capture the requested host so a source switch cannot redirect pending sync.
/// Omitted host retains the existing current-source API behavior.
#[tauri::command]
async fn refresh_remote(host: Option<String>) -> Result<(), String> {
    let host = host.or_else(remote::current_host);
    spawn_blocking(move || match host {
        Some(h) => remote::sync_remote(&h),
        None => Ok(()),
    })
    .await
    .map_err(|_| "Remote refresh task failed".to_string())?
}

#[tauri::command]
async fn remote_sync_status(host: String) -> Result<remote::RemoteSyncStatus, String> {
    spawn_blocking(move || remote::sync_status(&host))
        .await
        .map_err(|_| "Remote status task failed".to_string())?
}

/// Transfer a local session (+ its subagent sessions) to a remote host and
/// start `pi --session` there inside a detached rmux session. Returns the
/// rmux session name on the host.
#[tauri::command]
async fn transfer_session_to_remote(
    session_path: String,
    host: String,
    remote_cwd: String,
    prompt: String,
) -> Result<String, String> {
    spawn_blocking(move || remote::with_current_source(|| {
        remote::validate_transfer_host(&host)?;
        let canonical = remote::local_transfer_path(&session_path)?;
        let canonical = canonical.to_str().ok_or("Invalid session path")?;
        for path in [session_path.as_str(), canonical] {
            if sessions::running_set().lock().map_err(|_| "Cannot check local session state")?.contains(path)
                || sessions::session_has_live_terminal_pi(path)
            {
                return Err("Close the running local session before transferring it".into());
            }
            if canonical == session_path { break; }
        }
        remote::transfer_session_to_remote(&host, canonical, &remote_cwd, &prompt)
    })).await.map_err(|e| e.to_string())?
}

/// Open the session in a terminal. With rmux installed, the pi process runs in
/// a persistent rmux session (`pi-<encoded-cwd>`), so the tab can be closed
/// anytime and the agent keeps running; reattach via `pim` or the Attach button.
/// Without rmux, falls back to a plain `pi --session` window.
#[tauri::command]
async fn open_in_terminal(session_path: String) -> Result<String, String> {
    spawn_blocking(move || open_in_terminal_sync(&session_path))
        .await
        .map_err(|e| e.to_string())?
}

/// Start `pi --session <file>` in a detached rmux session on the remote host.
/// The desktop-side cache path is translated back to the host-side real path
/// (~/.pi/agent/...). Returns the rmux session name.
fn start_remote_pi(host: &str, cwd: &str, session_path: &str) -> Result<String, String> {
    let cache_root = remote::agent_root();
    let rel = PathBuf::from(session_path)
        .strip_prefix(&cache_root)
        .map_err(|_| format!("session is not in the {host} cache: {session_path}"))?
        .to_string_lossy()
        .into_owned();
    let id = sessions::session_id(session_path).unwrap_or_default();
    let encoded = cwd.trim_start_matches('/').replace('/', "-");
    let clean: String = encoded
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .collect();
    let id12: String = id.chars().take(12).collect();
    let sess_name = format!("pi-{clean}-{id12}");
    // Reuse an existing remote rmux session only when at least one pane is
    // alive. With remain-on-exit, `has-session` also succeeds for a dead pane;
    // returning it here made Open TUI attach to the retained crash screen
    // forever instead of restarting pi from the original JSONL. Remove an
    // all-dead session before creating its replacement under the same name.
    let target = shell_quote(&sess_name);
    let check = remote::ssh_run(
        host,
        &format!(
            "if rmux has-session -t {target} 2>/dev/null; then \
             if rmux list-panes -t {target} -F '#{{pane_dead}}' 2>/dev/null | grep -q '^0$'; then \
             echo ALIVE; else rmux kill-session -t {target} 2>/dev/null || true; echo DEAD; fi; fi"
        ),
    )?;
    if check.lines().any(|line| line.trim() == "ALIVE") {
        return Ok(sess_name);
    }
    // This command is passed through two shells: ssh's remote shell and then
    // the shell rmux starts for the pane. Keep $HOME quoted for expansion by
    // the *second* shell; shell_quote(&inner) below protects it from the first.
    // Quoting the whole "$HOME/..." as a literal made pi resolve it relative
    // to cwd (e.g. /project/$HOME/.pi/agent/...) and silently start a different
    // session outside the tree synced by the desktop.
    let sess_file = format!("\"$HOME\"/.pi/agent/{}", shell_quote(&rel));
    let inner = format!(
        "{}cd {} && pi --session {}",
        remote::REMOTE_PATH,
        shell_quote(cwd),
        sess_file
    );
    remote::ssh_run(
        host,
        &format!(
            "rmux new-session -d -s {} -c {} {}",
            shell_quote(&sess_name),
            shell_quote(cwd),
            shell_quote(&inner)
        ),
    )?;
    Ok(sess_name)
}

fn open_in_terminal_sync(session_path: &str) -> Result<String, String> {
    if let Some(host) = remote::current_host() {
        let cwd = sessions::session_header(session_path)
            .map(|d| d.cwd)
            .unwrap_or_default();
        // alive in a remote rmux pane → attach by rmux SESSION NAME (never
        // pass the jsonl path as target). Not running → start a detached
        // `pi --session` in a new rmux session on the host, then attach.
        let sess = match existing_rmux_session(session_path) {
            Some(s) => Some(s),
            None => {
                remote::sync_remote(&host)?;
                existing_rmux_session(session_path)
            }
        };
        let sess = match sess {
            Some(s) => s,
            None => start_remote_pi(&host, &cwd, session_path)?,
        };
        let cmd = remote::remote_attach_cmd(&host, &cwd, &sess);
        return open_terminal_window(&cmd);
    }
    // already alive in an rmux pane (incl. pim sessions with short names)?
    // attach to that pane's session — never spawn a second pi.
    if let Some(sess) = existing_rmux_session(session_path) {
        return open_terminal_window(&format!("rmux attach -t {}", shell_quote(&sess)));
    }
    if crate::agy::is_agy_path(session_path) {
        let (cwd, id, cmd) = crate::agy::build_agy_tui_command(session_path)?;
        if let Some(sess) = ensure_rmux_window(&cwd, &id, session_path, &cmd)? {
            return open_terminal_window(&format!("rmux attach -t {}", shell_quote(&sess)));
        }
        return open_terminal_window(&cmd);
    }
    let bin = sessions::resolve_pi_bin().ok_or("pi executable not found")?;
    let cwd = sessions::session_header(session_path)
        .map(|d| d.cwd)
        .unwrap_or_default();
    let id = sessions::session_id(session_path).unwrap_or_default();
    let cmd = format!(
        "cd {} && {} --session {}",
        shell_quote(&cwd),
        shell_quote(&bin),
        shell_quote(session_path)
    );
    if let Some(sess) = ensure_rmux_window(&cwd, &id, session_path, &cmd)? {
        return open_terminal_window(&format!("rmux attach -t {}", shell_quote(&sess)));
    }
    open_terminal_window(&cmd)
}


/// If a session already runs alive in an rmux pane, return the rmux SESSION
/// name from its mapped target (e.g. "pi-quantnight" — pim creates short
/// names the standard pi-<encoded-cwd> lookup can't find). Dead panes are
/// ignored so the caller can recreate.
fn existing_rmux_session(session_path: &str) -> Option<String> {
    let map = sessions::rmux_runtime_map();
    let rt = map.get(session_path)?;
    if rt.dead {
        return None;
    }
    rmux_window_target(&rt.target)
}

// Attach is a location action: dead panes and ended shells are still useful
// historical views. Open TUI retains its separate restart/reuse behavior.
fn historical_rmux_session(session_path: &str) -> Option<String> {
    let map = sessions::rmux_runtime_map();
    rmux_window_target(&map.get(session_path)?.target)
}

fn rmux_window_target(target: &str) -> Option<String> {
    let window = target.rsplit_once('.').map(|(w, _)| w).unwrap_or(target);
    (!window.is_empty()).then(|| window.to_string())
}
/// Attach to the rmux session a session belongs to (pi-agents for subagents,
/// pi-<project> for main sessions).
#[tauri::command]
async fn attach_session(session_path: String) -> Result<String, String> {
    spawn_blocking(move || attach_session_sync(&session_path))
        .await
        .map_err(|e| e.to_string())?
}

fn attach_session_sync(session_path: &str) -> Result<String, String> {
    let is_agy = crate::agy::is_agy_path(session_path);
    let cwd = if is_agy {
        let id = crate::agy::conversation_id_from_path(session_path).unwrap_or_default();
        let c = crate::agy::lookup_workspace_cwd(&id).unwrap_or_default();
        if c.is_empty() {
            std::env::var("HOME").unwrap_or_else(|_| ".".into())
        } else {
            c
        }
    } else {
        sessions::session_header(session_path)
            .map(|d| d.cwd)
            .unwrap_or_default()
    };
    if let Some(host) = remote::current_host() {
        // 远程:ssh -t 到主机 attach 对应 rmux target(经同步缓存的 map)。
        // 快照是 sync 时抓的——新起的 pane(如刚转移的 session)不在其中,
        // 所以找不到时先重新 sync 一次再查,仍无则报错。
        let sess = match historical_rmux_session(session_path) {
            Some(s) => Some(s),
            None => {
                remote::sync_remote(&host)?;
                historical_rmux_session(session_path)
            }
        }
        .ok_or("session is not running in an rmux window on this host")?;
        let cmd = remote::remote_attach_cmd(&host, &cwd, &sess);
        let msg = open_terminal_window(&cmd)?;
        return Ok(format!("attached to {sess} on {host} ({msg})"));
    }
    let id = if is_agy {
        crate::agy::conversation_id_from_path(session_path).unwrap_or_default()
    } else {
        sessions::session_id(session_path).unwrap_or_default()
    };
    let sess = if let Some(s) = historical_rmux_session(session_path) {
        // already alive in an rmux pane (incl. pim short-name sessions)
        s
    } else if !is_agy && (session_path.contains("subagent-task-") || sessions::is_subagent_uuid(&id)) {
        // subagents live in pi-agents; attach directly (may not exist)
        "pi-agents".to_string()
    } else if is_agy {
        let (_, _, cmd) = crate::agy::build_agy_tui_command(session_path)?;
        match ensure_rmux_window(&cwd, &id, session_path, &cmd)? {
            Some(s) => s,
            None => {
                let msg = open_terminal_window(&cmd)?;
                return Ok(format!("opened agy in terminal ({msg})"));
            }
        }
    } else {
        // main sessions: refuse to spawn a duplicate pi when the session is
        // already alive in a terminal window (two pis appending the same
        // jsonl corrupts it). rmux-active sessions fall through to reuse.
        if sessions::session_has_live_terminal_pi(session_path) {
            return Ok("already running in a terminal window — no duplicate created".to_string());
        }
        // main sessions: ensure the rmux window (create if not running), then attach
        let cmd = format!(
            "cd {} && {} --session {}",
            shell_quote(&cwd),
            shell_quote(&sessions::resolve_pi_bin().unwrap_or_else(|| "pi".into())),
            shell_quote(session_path)
        );
        match ensure_rmux_window(&cwd, &id, session_path, &cmd)? {
            Some(s) => s,
            None => "pi-agents".to_string(),
        }
    };
    // no per-session client guard: list-clients is session-scoped, so it would
    // block attaching a DIFFERENT window of the same rmux session (e.g.
    // 019fe979 and 019fee76-14ae live in one session with different windows).
    // tmux supports multiple clients; each attach targets its own window.
    let msg = open_terminal_window(&format!("rmux attach -t {}", shell_quote(&sess)))?;
    Ok(format!("attached to {sess} ({msg})"))
}

/// shell single-quote a string (paths with spaces/special chars)
fn shell_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

/// escape a string for embedding inside a double-quoted AppleScript string
fn apple_escape(s: &str) -> String {
    s.replace('\\', "\\\\").replace('"', "\\\"")
}

/// Status of a session file for the frontend: "running" | "sleeping" |
/// "finished" | "unknown". Wraps sessions::session_status off-thread.
#[tauri::command]
async fn session_status(path: String) -> String {
    spawn_blocking(move || remote::with_current_source(|| sessions::session_status(path)))
        .await
        .unwrap_or_else(|_| "unknown".into())
}

/// Lightweight snapshot of currently running sessions across ALL projects.
#[tauri::command]
async fn list_running() -> Result<Vec<sessions::RunningSession>, String> {
    inventory_task("list_running", sessions::list_running).await
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .manage(Arc::new(agent::AgentState::default()))
        .invoke_handler(tauri::generate_handler![
            list_projects,
            list_sessions,
            session_detail,
            session_detail_page,
            session_entry_body,
            pi_bin_path,
            pi_version,
            export_session_html,
            local_links::open_local_file,
            local_links::reveal_local_file,
            web_links::open_web_url,
            web_links::reveal_web_url,
            open_in_terminal,
            attach_session,
            detach_from_rmux,
            kill_rmux_session,
            delete_session,
            set_remote_host,
            list_remote_hosts,
            get_remote_host,
            refresh_remote,
            remote_sync_status,
            transfer_session_to_remote,
            session_status,
            list_running,
            list_config,
            read_config_skill,
            data_access::list_authorized_directories,
            data_access::choose_authorized_directory,
            data_access::remove_authorized_directory,
            data_access::authorized_directory_entries,
            data_access::import_authorized_file,
            data_access::list_imported_data_files,
            data_access::remove_imported_data_file,
            agent::send_message,
            agent::abort_message,
        ])
        .run(tauri::generate_context!())
        .expect("error while running pi-session-viewer");
}

#[cfg(test)]
mod adaptation_tests {
    use super::*;
    #[test]
    fn historical_attach_keeps_exact_window_target() {
        assert_eq!(rmux_window_target("pi-agents:worker-task-muabcdef-1234.0"),
            Some("pi-agents:worker-task-muabcdef-1234".into()));
        assert_eq!(rmux_window_target(""), None);
    }
}

#[cfg(test)]
mod inventory_error_tests {
    use super::*;

    #[test]
    fn worker_failure_is_an_error_not_an_empty_session_list() {
        tauri::async_runtime::block_on(async {
            let empty = inventory_task("synthetic", Vec::<String>::new).await;
            assert!(empty.unwrap().is_empty());
            let failure = inventory_task("synthetic", || -> Vec<String> {
                panic!("synthetic inventory failure");
            }).await;
            assert!(failure.unwrap_err().contains("synthetic task failed"));
        });
    }
}

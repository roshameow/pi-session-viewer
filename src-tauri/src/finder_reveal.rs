//! Sidebar "Open in Finder" actions. The renderer only names a listed project
//! (by key) or a listed session (project key + path); the backend resolves the
//! real location from its own inventory, so arbitrary paths are never opened.
//! Remote sources are refused: their paths do not exist on this Mac.

use crate::{local_links, remote, sessions};
use std::path::{Path, PathBuf};
use std::process::Command;
use tauri::async_runtime::spawn_blocking;

#[tauri::command]
pub async fn reveal_project_in_finder(project_key: String) -> Result<String, String> {
    // One captured source covers the Local check and the inventory lookup, so a
    // concurrent source switch cannot resolve a remote row as a local path.
    spawn_blocking(move || remote::with_current_source(|| {
        ensure_local()?;
        let cwd = sessions::list_projects()
            .into_iter()
            .find(|p| p.key == project_key)
            .map(|p| p.cwd)
            .ok_or("Project is no longer listed")?;
        open_folder_with(Path::new(&cwd), local_links::run_opener)
    }))
    .await
    .map_err(|e| format!("Finder task failed: {e}"))?
}

#[tauri::command]
pub async fn reveal_session_in_finder(project_key: String, session_path: String) -> Result<String, String> {
    spawn_blocking(move || remote::with_current_source(|| {
        ensure_local()?;
        let listed = sessions::list_sessions(&project_key)
            .iter()
            .any(|s| s.path == session_path);
        if !listed {
            return Err("Session is no longer listed".into());
        }
        reveal_file_with(Path::new(&session_path), local_links::run_opener)
    }))
    .await
    .map_err(|e| format!("Finder task failed: {e}"))?
}

fn ensure_local() -> Result<(), String> {
    if remote::current_host().is_some() {
        return Err("Open in Finder is unavailable for remote sources".into());
    }
    Ok(())
}

fn canonical(path: &Path) -> Result<PathBuf, String> {
    let canonical = path
        .canonicalize()
        .map_err(|e| format!("Path is unavailable: {e}"))?;
    canonical.to_str().ok_or("Path is not UTF-8")?;
    Ok(canonical)
}

fn to_string(path: PathBuf) -> String {
    path.to_string_lossy().into_owned()
}

/// Opens the directory as a Finder window (never via the default handler, so
/// a directory that happens to be a bundle is not launched).
fn open_folder_with(
    path: &Path,
    opener: impl FnOnce(Command) -> Result<(), String>,
) -> Result<String, String> {
    let dir = canonical(path)?;
    if !dir.is_dir() {
        return Err("Project folder no longer exists".into());
    }
    opener(folder_command(&dir)?)?;
    Ok(to_string(dir))
}

/// Selects the session file in its Finder folder (`open -R`).
fn reveal_file_with(
    path: &Path,
    opener: impl FnOnce(Command) -> Result<(), String>,
) -> Result<String, String> {
    let file = canonical(path)?;
    if !file.is_file() {
        return Err("Session file no longer exists".into());
    }
    opener(local_links::reveal_command(&file)?)?;
    Ok(to_string(file))
}

fn folder_command(dir: &Path) -> Result<Command, String> {
    #[cfg(target_os = "macos")]
    {
        let mut command = Command::new("/usr/bin/open");
        command.args(["-b", "com.apple.finder", "--"]).arg(dir);
        Ok(command)
    }
    #[cfg(not(target_os = "macos"))]
    {
        let _ = dir;
        Err("Open in Finder is unsupported on this platform".into())
    }
}

#[cfg(all(test, target_os = "macos"))]
mod finder_reveal_tests {
    use super::*;

    fn args(command: &Command) -> Vec<String> {
        command.get_args().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    fn fixture(name: &str) -> (PathBuf, PathBuf) {
        let root = std::env::temp_dir().join(format!("finder-reveal-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&root).unwrap();
        let root = root.canonicalize().unwrap();
        let file = root.join("s.jsonl");
        std::fs::write(&file, "{}\n").unwrap();
        (root, file)
    }

    #[test]
    fn folder_opens_in_finder_and_file_is_revealed() {
        let (root, file) = fixture("ok");
        let mut seen = Vec::new();
        let out = open_folder_with(&root, |c| {
            seen.push(args(&c));
            Ok(())
        })
        .unwrap();
        assert_eq!(out, root.to_string_lossy());
        let out = reveal_file_with(&file, |c| {
            seen.push(args(&c));
            Ok(())
        })
        .unwrap();
        assert_eq!(out, file.to_string_lossy());
        assert_eq!(seen[0], vec!["-b", "com.apple.finder", "--", root.to_str().unwrap()]);
        assert_eq!(seen[1], vec!["-R", "--", file.to_str().unwrap()]);
        let _ = std::fs::remove_dir_all(&root);
    }

    #[test]
    fn wrong_kind_or_missing_path_never_invokes_opener() {
        let (root, file) = fixture("bad");
        let never = |_: Command| -> Result<(), String> { panic!("opener must not run") };
        assert!(open_folder_with(&file, never).is_err());
        assert!(reveal_file_with(&root, never).is_err());
        assert!(open_folder_with(&root.join("missing"), never).is_err());
        assert!(reveal_file_with(&root.join("missing.jsonl"), never).is_err());
        let _ = std::fs::remove_dir_all(&root);
    }
}

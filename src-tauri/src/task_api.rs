//! Read-only task IPC. Neither a JSONL parentSession path nor a title is a
//! capability: callers supply inventory paths, checked against one source.
use crate::{remote, sessions, sessions::detail::tasks};
use serde::Deserialize;
use std::path::Path;
use tauri::async_runtime::spawn_blocking;

fn checked_path<'a>(path: &'a str, root: &Path) -> Result<&'a str, String> {
    let input = Path::new(path);
    let invalid = "Expected a canonical Pi session in the selected source";
    if !input.is_absolute()
        || !input.starts_with(root)
        || input
            .components()
            .any(|c| matches!(c, std::path::Component::ParentDir))
        || input.extension().is_none_or(|e| e != "jsonl")
        || input
            .file_name()
            .is_none_or(|s| s.to_string_lossy().contains("subagent-task-"))
    {
        return Err(invalid.into());
    }
    let actual = input.canonicalize().map_err(|_| invalid)?;
    if !actual.starts_with(root.canonicalize().map_err(|_| invalid)?)
        || !input.symlink_metadata().is_ok_and(|m| m.is_file())
    {
        return Err(invalid.into());
    }
    Ok(path)
}

#[tauri::command]
pub async fn session_task_tree(
    path: String,
    generation: String,
    branch_leaf_id: Option<String>,
) -> Result<tasks::TaskTree, String> {
    spawn_blocking(move || {
        remote::with_current_source(|| {
            let path = checked_path(&path, &sessions::sessions_dir())?;
            tasks::tree(path, &generation, branch_leaf_id.as_deref())
        })
    })
    .await
    .map_err(|e| format!("session_task_tree task failed: {e}"))?
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TaskOwner {
    path: String,
    generation: String,
    branch_leaf_id: Option<String>,
}

fn read_recall(
    root: &Path,
    path: &str,
    request: tasks::RecallRequest,
    owner: Option<TaskOwner>,
) -> Result<tasks::RecallPage, String> {
    let path = checked_path(path, root)?;
    // A task ID alone cannot address another conversation. Check both the
    // selected owner's branch and the corresponding worker run marker.
    match (&request.task_id, &owner) {
        (Some(id), Some(parent)) => {
            let parent_path = checked_path(&parent.path, root)?;
            let tree = tasks::tree(
                parent_path,
                &parent.generation,
                parent.branch_leaf_id.as_deref(),
            )?;
            if request.parent_session_id.as_ref() != Some(&tree.session_id)
                || !tree
                    .nodes
                    .iter()
                    .any(|n| n.task_id.as_ref() == Some(id) || n.attempts.contains(id))
            {
                return Err("Worker not found on this task branch".into());
            }
        }
        (None, None) if request.generation.is_some() => {}
        _ => return Err("Invalid task source".into()),
    }
    let page = tasks::recall(path, request)?;
    // A worker may take longer to index than the owner. Reject a changed
    // dispatch chain even if the worker snapshot itself is unchanged.
    if let Some(parent) = owner {
        if sessions::detail::current_generation(&parent.path)? != parent.generation {
            return Err("STALE_DETAIL: task owner changed; refresh history".into());
        }
    }
    Ok(page)
}

#[tauri::command]
pub async fn session_task_recall(
    path: String,
    request: tasks::RecallRequest,
    owner: Option<TaskOwner>,
) -> Result<tasks::RecallPage, String> {
    spawn_blocking(move || {
        remote::with_current_source(|| {
            read_recall(&sessions::sessions_dir(), &path, request, owner)
        })
    })
    .await
    .map_err(|e| format!("session_task_recall task failed: {e}"))?
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;
    use std::{fs, path::PathBuf};

    struct Root(PathBuf);
    impl Drop for Root {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    #[test]
    fn worker_requires_its_controller_branch_and_selected_source() {
        let temp = Root(std::env::temp_dir().join(
            format!("pi-task-ipc-{}-{}", std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()),
        ));
        fs::create_dir(&temp.0).unwrap();
        let root = temp.0.join("source-a");
        fs::create_dir(&root).unwrap();
        let write = |path: &Path, values: &[serde_json::Value]| {
            fs::write(
                path,
                values.iter().map(|v| format!("{v}\n")).collect::<String>(),
            )
            .unwrap();
        };
        let main = root.join("main.jsonl");
        let worker = root.join("worker.jsonl");
        write(
            &main,
            &[
                json!({"type":"session","id":"main","cwd":"/fixture"}),
                json!({"type":"message","id":"root","message":{"role":"user","content":"Start"}}),
                json!({"type":"custom","customType":"subagent-tree-v1","id":"old","parentId":"root",
                "data":{"action":"worker","nodeId":null,"ownerSessionId":"main","taskId":"task-old-1"}}),
                json!({"type":"custom","customType":"subagent-tree-v1","id":"retry","parentId":"old",
                "data":{"action":"worker","nodeId":null,"ownerSessionId":"main","taskId":"task-new-2","resumesTaskId":"task-old-1"}}),
            ],
        );
        write(
            &worker,
            &[
                json!({"type":"session","id":"worker","cwd":"/fixture"}),
                json!({"type":"custom","customType":"subagent-run-v1","id":"run",
                "data":{"parentSessionId":"main","sessionId":"worker","taskId":"task-old-1"}}),
                json!({"type":"message","id":"answer","parentId":"run","message":{"role":"assistant","stopReason":"stop","content":"First attempt"}}),
                json!({"type":"custom","customType":"subagent-end-v1","id":"end","parentId":"answer","data":{"taskId":"task-old-1"}}),
                json!({"type":"message","id":"later","parentId":"end","message":{"role":"assistant","stopReason":"stop","content":"Unrelated"}}),
            ],
        );
        let gen = sessions::detail::page(main.to_str().unwrap(), Default::default())
            .unwrap()
            .page
            .unwrap()
            .generation;
        let owner = |leaf: &str| {
            Some(TaskOwner {
                path: main.to_str().unwrap().into(),
                generation: gen.clone(),
                branch_leaf_id: Some(leaf.into()),
            })
        };
        let read = |parent: &str, target: &Path, owner| {
            let request = serde_json::from_value(json!({
                "taskId":"task-old-1","parentSessionId":parent,"sessionId":"worker","view":"history"
            }))
            .unwrap();
            read_recall(&root, target.to_str().unwrap(), request, owner)
        };
        let good = read("main", &worker, owner("retry")).unwrap();
        assert_eq!(good.rows.len(), 1);
        assert_eq!(good.rows[0].text, "First attempt");
        assert!(read("main", &worker, owner("root")).is_err());
        assert!(read("other", &worker, owner("old")).is_err());
        assert!(read("main", &worker, None).is_err());
        for path in [
            root.join("mirror_subagent-task-old-1.jsonl"),
            temp.0.join("other-source.jsonl"),
        ] {
            fs::copy(&worker, &path).unwrap();
            assert!(read("main", &path, owner("retry")).is_err());
        }
        #[cfg(unix)]
        {
            let link = root.join("alias.jsonl");
            std::os::unix::fs::symlink(&worker, &link).unwrap();
            assert!(read("main", &link, owner("old")).is_err());
        }
        fs::write(&main, "{}\n").unwrap();
        assert!(read("main", &worker, owner("old")).is_err());
    }
}

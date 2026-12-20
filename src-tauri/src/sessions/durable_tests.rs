//! Synthetic worker discovery, source separation and usage accounting.
use super::*;
use serde_json::json;

fn header(id: &str) -> Value {
    json!({"type":"session","version":3,"id":id,"timestamp":"2026-01-01T00:00:00Z","cwd":"/fixture"})
}

fn fork_header() -> Value {
    let mut value = header("child");
    value["parentSession"] = json!("/not/a/local/path.jsonl");
    value["subagentFork"] = json!({
        "version":1, "childId":"child", "taskId":"task-aaa-01", "parentSessionId":"owner",
        "sourceSessionId":"prior", "sourceEntryId":"source-leaf", "sourceTaskId":"task-prior-01",
        "inheritedEntryCount":2, "cacheGroup":"not-an-identity"
    });
    value
}

#[test]
fn validates_header_identity_and_usage() {
    let h = fork_header();
    let parsed = serde_json::to_value(parse_fork(&h).unwrap()).unwrap();
    assert_eq!(parsed["sourceSessionId"], "prior");
    assert_eq!(parsed["parentSessionId"], "owner");
    assert_eq!(parsed["sourceEntryId"], "source-leaf");
    assert!(parsed.get("cacheGroup").is_none());
    for (field, invalid) in [
        ("version", json!(2)),
        ("childId", json!("other")),
        ("parentSessionId", json!("child")),
        ("sourceSessionId", json!("")),
        ("sourceTaskId", json!("../log")),
        ("taskId", json!("../task-aaa-01")),
        ("inheritedEntryCount", json!(-1)),
        ("inheritedEntryCount", json!(1.25)),
        ("inheritedEntryCount", json!(0)),
    ] {
        let mut bad = h.clone();
        bad["subagentFork"][field] = invalid;
        assert!(parse_fork(&bad).is_none(), "{field}");
    }
    let mut same = h;
    same["subagentFork"]["sourceSessionId"] = json!("owner");
    same["subagentFork"]
        .as_object_mut()
        .unwrap()
        .remove("sourceTaskId");
    assert!(parse_fork(&same).unwrap().source_task_id.is_none());
    assert!(first_request(&json!({"totalTokens":12})).is_none());
    assert!(first_request(&json!({"input":1,"cacheRead":-1})).is_none());
    assert!(first_request(&json!({"input":4})).is_none());
    assert_eq!(
        first_request(&json!({"input":4, "cacheRead":0}))
            .unwrap()
            .cache_read,
        0
    );
}

fn sync_preamble(task: &str) -> String {
    format!(
        "{}\n{}\n{}\n{}\n",
        header("synthetic"),
        json!({"type":"pi_subagent_task","taskId":"task-aaa-01","task":task,"context":"fork"}),
        json!({"type":"pi_subagent_parent","parentId":"owner"}),
        json!({"type":"pi_subagent_launch","mode":"sync"})
    )
}

#[test]
fn bounded_sync_preamble_and_fork_head() {
    use std::io::Cursor;
    let intro = sync_preamble(&"界".repeat(300));
    let partial = agent_log_preamble_reader(intro.as_bytes()).unwrap();
    assert!(
        partial.parsed.0.is_none(),
        "do not index a synthetic session"
    );
    let data = format!("{intro}{}\n{}", header("child"), "x".repeat(200_000));
    let mut reader = Cursor::new(data.as_bytes());
    let log = agent_log_preamble_reader(&mut reader).unwrap();
    assert_eq!(log.parsed, (Some("child".into()), Some("owner".into())));
    assert_eq!(log.task.unwrap().1, format!("{}…", "界".repeat(140)));
    assert_eq!(reader.position(), 4096);
    let data = format!("{intro}{}{}\n", "{}\n".repeat(64), header("child"));
    assert!(agent_log_preamble_reader(data.as_bytes())
        .unwrap()
        .parsed
        .0
        .is_none());
    let data = format!("{}\n{}", fork_header(), "x".repeat(300_000));
    let mut reader = Cursor::new(data.as_bytes());
    let (head, fork) = read_head(&mut reader);
    assert!(head.4.is_none() && fork.is_some());
    assert_eq!(reader.position(), 8192);
}

fn write_rows(path: &Path, rows: &[Value]) {
    let text: String = rows.iter().map(|row| format!("{row}\n")).collect();
    fs::write(path, text).unwrap();
}

#[test]
fn inventory_and_legacy_detail() {
    // Use a separate process so neither HOME nor the source selection
    // affects any other test. Only synthetic remote snapshot paths exist.
    const CHILD: &str = "PI_VIEWER_DURABLE_FIXTURE";
    if std::env::var_os(CHILD).is_none() {
        let root = std::env::temp_dir().join(format!(
            "viewer-fork-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&root).unwrap();
        struct Cleanup(PathBuf);
        impl Drop for Cleanup {
            fn drop(&mut self) {
                let _ = fs::remove_dir_all(&self.0);
            }
        }
        let _cleanup = Cleanup(root.clone());
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sessions::durable_viewer::inventory_and_legacy_detail",
                "--nocapture",
            ])
            .env(CHILD, &root)
            .env("HOME", &root)
            .env("PI_CODING_AGENT_DIR", root.join("agent"))
            .env("PI_CODING_AGENT_SESSION_DIR", root.join("agent/sessions"))
            .env("PI_VIEWER_TEST_COMMAND_DIR", root.join("no-commands"))
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&result.stdout);
        assert!(
            result.status.success() && stdout.contains("1 passed"),
            "{stdout}\n{}",
            String::from_utf8_lossy(&result.stderr)
        );
        return;
    }
    assert_eq!(std::env::var_os(CHILD), std::env::var_os("HOME"));
    crate::remote::set_current_host(Some("synthetic-a".into()));
    let dir = sessions_dir().join("--fixture--");
    let logs = pi_agent_dir().join("agent-logs");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&logs).unwrap();
    let owner = dir.join("owner.jsonl");
    let child = dir.join("child.jsonl");
    write_rows(&owner, &[header("owner")]);
    write_rows(&dir.join("prior.jsonl"), &[header("prior")]);
    let mut rows = vec![
        fork_header(),
        json!({"type":"message","id":"a","message":{"role":"user","content":"inherited prompt"}}),
        json!({"type":"message","id":"b","parentId":"a","message":{"role":"assistant",
            "usage":{"input":999,"totalTokens":999,"cost":{"total":100}},
            "content":[{"type":"toolCall","name":"subagent","arguments":{"task":"not a child call"}}]}}),
        json!({"type":"custom","id":"run","parentId":"b","customType":"subagent-run-v1",
            "data":{"sessionId":"child","parentSessionId":"owner","taskId":"task-aaa-01"}}),
        json!({"type":"message","id":"c","parentId":"run","message":{"role":"user","content":"@/tmp/pi-worker-task-aaa-01/task.md"}}),
        json!({"type":"message","id":"d","parentId":"c","message":{"role":"assistant",
            "usage":{"input":4,"cacheRead":8,"cacheWrite":3,"totalTokens":20,"cost":{"total":0.5}}}}),
        json!({"type":"message","id":"e","parentId":"d","message":{"role":"assistant",
            "usage":{"input":50,"totalTokens":60,"cost":{"total":0.25}}}}),
    ];
    write_rows(&child, &rows);
    let mut calls = Vec::new();
    scan_file_for_parent_calls(&child, &mut calls);
    assert!(
        calls.is_empty(),
        "inherited calls cannot claim legacy children"
    );
    let row = || {
        list_sessions("--fixture--")
            .into_iter()
            .find(|m| m.id == "child")
            .unwrap()
    };
    let initial = row();
    assert!(initial.is_subagent && initial.first_message.is_none());
    assert_eq!(initial.task_ids, ["aaa-01"]);
    assert_eq!(initial.parent_session_path.as_deref(), owner.to_str());
    assert_eq!(initial.fork.unwrap().source_session_id, "prior");
    let detail = session_detail(child.to_str().unwrap()).unwrap();
    assert_eq!(detail.task_id.as_deref(), Some("aaa-01"));
    assert_eq!(detail.entries.len(), 6);
    assert_eq!(detail.active.len(), 6);
    assert_eq!(detail.stats.message_count, 3);
    assert_eq!(detail.stats.token_count, 80);
    assert_eq!(detail.stats.cost_total, 0.75);
    assert_eq!(detail.stats.context_tokens, Some(50));
    assert_eq!(
        serde_json::to_value(&detail.stats).unwrap()["firstRequest"],
        json!({"input":4,"cacheRead":8,"cacheWrite":3})
    );

    // The canonical file does not change when the original log arrives
    // and a separate attempt with a mirror is discovered.
    fs::write(
        logs.join("task-aaa-01.jsonl"),
        format!(
            "{}{}\n",
            sync_preamble("Worker assignment"),
            header("child")
        ),
    )
    .unwrap();
    write_rows(
        &logs.join("task-bbb-02.jsonl"),
        &[
            json!({"type":"pi_subagent_task","taskId":"task-bbb-02","task":"Reload"}),
            json!({"type":"pi_subagent_parent","parentId":"owner"}),
            header("child"),
        ],
    );
    write_rows(
        &dir.join("02_subagent-task-bbb-02.jsonl"),
        &[header("child")],
    );
    let resumed = row();
    assert_eq!(resumed.path, child.to_string_lossy());
    assert_eq!(resumed.task_ids, ["aaa-01", "bbb-02"]);
    assert_eq!(resumed.first_message.as_deref(), Some("Worker assignment"));
    assert_eq!(resumed.parent_session_id.as_deref(), Some("owner"));
    assert!(!is_subagent_uuid("synthetic"));
    let projects = list_projects();
    assert_eq!(
        (projects[0].session_count, projects[0].subagent_count),
        (3, 1)
    );

    let mut workers = build_subagent_index(&inventory_source());
    let tasks = workers.index.1.get_mut("child").unwrap();
    tasks.extend((0..200).map(|n| format!("resume-{n}")));
    let live = HashSet::from(["resume-1".to_owned()]);
    let meta = parse_meta_with_md(
        &child,
        "child.jsonl",
        &fmetadata(&child).unwrap(),
        &HashSet::new(),
        &workers,
        &live,
    )
    .unwrap();
    assert_eq!(meta.task_id.as_deref(), Some("resume-1"));
    assert_eq!(meta.task_ids.len(), MAX_TASK_ALIASES);
    assert!(meta.task_ids.contains(&"aaa-01".into()) && meta.task_ids.contains(&"resume-1".into()));

    // Clamp malformed counts to the prefix boundary and do not substitute
    // a later reply for an unmetered first assistant request.
    rows[0]["subagentFork"]["inheritedEntryCount"] = json!(9999);
    rows[5]["message"]["usage"] = Value::Null;
    write_rows(&child, &rows);
    let detail = session_detail(child.to_str().unwrap()).unwrap();
    assert_eq!(detail.fork.unwrap().inherited_entry_count, 2);
    assert_eq!(detail.stats.token_count, 60);
    assert!(detail.stats.first_request.is_none());

    for (attempt, parent) in [("task-resume-03", "owner"), ("task-foreign-04", "foreign")] {
        rows.push(
            json!({"type":"custom","id":attempt,"customType":"subagent-run-v1",
            "data":{"sessionId":"child","parentSessionId":parent,"taskId":attempt}}),
        );
    }
    write_rows(&child, &rows);
    assert_eq!(row().task_ids, ["aaa-01", "bbb-02", "resume-03"]);

    // Equally recent explicit claims conflict. Neither the fork's
    // original controller nor its (available) source may resolve the tie.
    let other_log = logs.join("task-bbb-02.jsonl");
    write_rows(
        &other_log,
        &[
            json!({"type":"pi_subagent_parent","parentId":"prior"}),
            header("child"),
        ],
    );
    let stamp = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    for path in [logs.join("task-aaa-01.jsonl"), other_log] {
        fs::OpenOptions::new()
            .write(true)
            .open(path)
            .unwrap()
            .set_times(fs::FileTimes::new().set_modified(stamp))
            .unwrap();
    }
    let index = subagent_index();
    assert_eq!(index.3["child"], None);

    crate::remote::set_current_host(Some("synthetic-b".into()));
    let other = sessions_dir().join("--fixture--");
    fs::create_dir_all(&other).unwrap();
    write_rows(
        &other.join("child.jsonl"),
        &[
            header("child"),
            json!({"type":"message","id":"u","message":{"role":"user","content":"separate main"}}),
        ],
    );
    let main = row();
    assert!(!main.is_subagent && main.task_ids.is_empty() && main.fork.is_none());
    assert_eq!(main.first_message.as_deref(), Some("separate main"));
}

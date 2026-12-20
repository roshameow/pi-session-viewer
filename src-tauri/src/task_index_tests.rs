//! Synthetic JSONL only. No session discovery, launcher, or worker processes.
use super::*;
use serde_json::json;
use std::io::Write;
use std::sync::atomic::{AtomicU64, Ordering};

struct Fixture(PathBuf);
impl Fixture {
    fn new(entries: &[Value]) -> Self {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let path = std::env::temp_dir().join(format!(
            "pi-tasks-synthetic-{}-{}.jsonl",
            std::process::id(),
            SEQ.fetch_add(1, Ordering::Relaxed)
        ));
        let mut file = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .unwrap();
        writeln!(
            file,
            "{}",
            json!({"type":"session","version":3,"id":"main","cwd":"/synthetic"})
        )
        .unwrap();
        let mut parent = Value::Null;
        for e in entries {
            let mut e = e.clone();
            if e["type"] != "session" && e["id"].is_string() {
                e.as_object_mut()
                    .unwrap()
                    .entry("parentId")
                    .or_insert(parent);
                parent = e["id"].clone();
            }
            writeln!(file, "{e}").unwrap();
        }
        Self(path)
    }
    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
    fn tree(&self, leaf: Option<&str>) -> TaskTree {
        tree(self.path(), &current_generation(self.path()).unwrap(), leaf).unwrap()
    }
    fn recall(&self, request: Value) -> Result<RecallPage, String> {
        recall(self.path(), serde_json::from_value(request).unwrap())
    }
    fn scope(&self, id: &str, view: &str) -> RecallPage {
        self.recall(json!({"sessionId":"main","nodeId":id,"view":view}))
            .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

fn marker(id: &str, kind: &str, data: Value) -> Value {
    json!({"type":"custom","customType":kind,"id":id,"data":data})
}
fn event(id: &str, mut data: Value) -> Value {
    data["ownerSessionId"] = json!("main");
    marker(id, "subagent-tree-v1", data)
}
fn open(id: &str) -> Value {
    event(id, json!({"action":"open","nodeId":null,"title":"Scope"}))
}
fn msg(id: &str, role: &str, content: impl Serialize) -> Value {
    json!({"type":"message","id":id,"message":{"role":role,"content":content,"stopReason":"stop"}})
}
fn result(id: &str, name: &str, call: &str, text: &str) -> Value {
    json!({"type":"message","id":id,"message":{"role":"toolResult","toolName":name,"toolCallId":call,"isError":false,"content":text}})
}
fn ids(page: &RecallPage) -> Vec<&str> {
    page.rows.iter().map(|r| r.entry_id.as_str()).collect()
}

#[test]
fn task_branch_anchors_reopen_and_attempts() {
    let f = Fixture::new(&[
        event(
            "root",
            json!({"action":"worker","nodeId":null,"taskId":"task-root-1"}),
        ),
        open("parent"),
        event(
            "a",
            json!({"action":"open","nodeId":"parent","title":"Design\n  API"}),
        ),
        msg("one", "assistant", "First interval"),
        event(
            "bad",
            json!({"action":"next","nodeId":"a","summary":"not atomic","title":" "}),
        ),
        event(
            "b",
            json!({"action":"next","nodeId":"a","summary":"first","title":"Other"}),
        ),
        msg("gap", "assistant", "Not design"),
        event(
            "launch",
            json!({"action":"worker","nodeId":"a","taskId":"task-old-1","agent":"test"}),
        ),
        event(
            "moved",
            json!({"action":"worker","nodeId":"b","taskId":"task-wrong-1","resumesTaskId":"task-old-1"}),
        ),
        event(
            "resume",
            json!({"action":"worker","nodeId":"a","taskId":"task-new-2","resumesTaskId":"task-old-1","task":"Retry","context":"fork","agent":"test"}),
        ),
        event("unrelated", json!({"action":"reopen","nodeId":"a"})),
        event(
            "closeb",
            json!({"action":"close","nodeId":"b","summary":"done"}),
        ),
        event("again", json!({"action":"reopen","nodeId":"a"})),
        msg("two", "assistant", "Second interval"),
        marker(
            "copy",
            "subagent-tree-v1",
            json!({"ownerSessionId":"other","action":"close","nodeId":"a","summary":"foreign"}),
        ),
        event(
            "finish",
            json!({"action":"close","nodeId":"a","summary":"final"}),
        ),
        msg("outside", "user", "new unrelated request"),
    ]);
    let midway = f.tree(Some("b"));
    assert_eq!(midway.active_id.as_deref(), Some("b"));
    assert_eq!(midway.nodes[1].status, "open");
    assert_eq!(
        midway.nodes[2].end_entry_id.as_deref(),
        Some(midway.nodes[3].start_entry_id.as_str())
    );
    let reopened = f.tree(Some("again"));
    assert_eq!(reopened.active_id.as_deref(), Some("a"));
    assert!(reopened.nodes[2].end_entry_id.is_none() && reopened.nodes[2].summary.is_none());
    let tree = f.tree(None);
    assert_eq!(tree.nodes.len(), 5);
    assert_eq!(tree.active_id.as_deref(), Some("parent"));
    let scope = &tree.nodes[2];
    assert_eq!(scope.title, "Design API");
    assert_eq!(scope.start_entry_id, "a");
    assert_eq!(scope.end_entry_id.as_deref(), Some("finish"));
    assert_eq!(scope.status, "closed");
    assert_eq!(scope.summary.as_deref(), Some("final"));
    let worker = &tree.nodes[4];
    assert_eq!(worker.parent_id.as_deref(), Some("a"));
    assert_eq!(worker.task_id.as_deref(), Some("task-new-2"));
    assert_eq!(worker.attempts, ["task-old-1", "task-new-2"]);
    assert_eq!(worker.context, Some("fork"));
    assert_eq!(worker.start_entry_id, "resume");
    assert_eq!(ids(&f.scope("a", "history")), ["one", "two"]);
    assert_eq!(ids(&f.scope("a", "summary")), ["finish"]);
    assert_eq!(ids(&f.scope("b", "history")), ["gap"]);
    assert!(f
        .recall(json!({"sessionId":"main","nodeId":"b","branchLeafId":"one","view":"history"}))
        .is_err());
}

#[test]
fn task_worker_sync_header_boundaries_and_parent() {
    let run = |id: &str, task: &str| {
        marker(
            id,
            "subagent-run-v1",
            json!({"taskId":task,"parentSessionId":"parent","sessionId":"worker"}),
        )
    };
    let f = Fixture::new(&[
        // First synthetic header is not the worker. No lookup by cwd or task prefix.
        json!({"type":"pi_subagent_task","taskId":"task-first-1"}),
        json!({"type":"session","version":3,"id":"worker","subagentFork":{"version":1,"childId":"worker","sourceSessionId":"source","parentSessionId":"parent","inheritedEntryCount":1,"taskId":"task-first-1"}}),
        msg("inherited", "assistant", "Earlier parent answer"),
        run("start1", "task-first-1"),
        msg("answer1", "assistant", "First"),
        marker(
            "end1",
            "subagent-end-v1",
            json!({"taskId":"task-first-1","aborted":false}),
        ),
        msg("manual", "assistant", "After end"),
        run("start2", "task-second-2"),
        msg("answer2", "assistant", "Second"),
        run("start3", "task-third-3"),
        msg("answer3", "assistant", "Partial"),
        marker(
            "end3",
            "subagent-end-v1",
            json!({"taskId":"task-third-3","aborted":true}),
        ),
    ]);
    let req = |id: &str, view: &str| json!({"sessionId":"worker","parentSessionId":"parent","taskId":id,"view":view});
    let index = index(f.path()).unwrap();
    assert_eq!(index.id, "worker");
    let fork = index.fork.as_ref().unwrap();
    assert_eq!(fork.parent_session_id, "parent");
    assert_eq!(fork.inherited_entry_count, 1);
    assert_eq!(
        index.records[1].meta.name.as_deref(),
        Some("subagent-run-v1")
    );
    let first = f.recall(req("task-first-1", "history")).unwrap();
    assert_eq!(ids(&first), ["answer1"]);
    assert_eq!(first.session_id, "worker");
    assert_eq!(
        ids(&f.recall(req("task-second-2", "history")).unwrap()),
        ["answer2"]
    );
    let last = f.recall(req("task-third-3", "summary")).unwrap();
    assert_eq!(ids(&last), ["answer3"]);
    assert!(last.rows[0].label.contains("Interrupted"));
    assert!(f.recall(req("task-first", "history")).is_err());
    for (key, value) in [
        ("parentSessionId", "other"),
        ("sessionId", "main"),
        ("nodeId", "start1"),
        ("generation", "stale"),
    ] {
        let mut request = req("task-first-1", "history");
        request[key] = json!(value);
        assert!(f.recall(request).is_err());
    }
}

#[test]
fn task_worker_v1_requires_exact_owner_and_header() {
    let run = |owner: &str, child: &str| {
        json!({"type":"custom","id":"run","customType":"subagent-run-v1",
        "data":{"taskId":"task-abc-123","sessionId":child,"parentSessionId":owner}})
    };
    let request = json!({"sessionId":"main","taskId":"task-abc-123","parentSessionId":"parent","view":"history"});
    let worker = Fixture::new(&[
        run("parent", "main"),
        msg("reply", "assistant", "visible"),
        marker(
            "end",
            "subagent-end-v1",
            json!({"taskId":"task-abc-123","aborted":false}),
        ),
    ]);
    assert_eq!(ids(&worker.recall(request.clone()).unwrap()), ["reply"]);
    let mut missing = request.clone();
    missing.as_object_mut().unwrap().remove("parentSessionId");
    assert!(worker.recall(missing).is_err());
    for event in [
        run("parent-other", "main"),
        run("parent", "other"),
        run("main", "main"),
        marker(
            "run",
            "subagent-run-v2",
            json!({"taskId":"task-abc-123","sessionId":"main","parentSessionId":"parent"}),
        ),
    ] {
        assert!(Fixture::new(&[event]).recall(request.clone()).is_err());
    }
    for (owner, task) in [("other", "task-abc-123"), ("parent", "task-other-123")] {
        let conflict = Fixture::new(&[
            json!({"type":"session","version":3,"id":"main","subagentFork":{"version":1,"childId":"main",
                "sourceSessionId":"source","parentSessionId":owner,"inheritedEntryCount":1,"taskId":task}}),
            msg("inherited", "user", "prefix"),
            run("parent", "main"),
        ]);
        assert!(conflict.recall(request.clone()).is_err());
    }
}

#[test]
fn task_omissions_and_sensitive_fields_precede_search() {
    let f = Fixture::new(&[
        open("a"),
        msg("s", "system", "MASK"),
        msg("edited", "user", "MASK"),
        msg(
            "hidden",
            "assistant",
            json!([{"type":"thinking","thinking":"MASK"},{"type":"text","text":"MASK","hidden":true},
            {"type":"text","text":"Decision: keep this\nnot a decision\n- 决策：测试","textSignature":"MASK"},
            {"type":"toolCall","id":"call","name":"read","arguments":{"path":"/synthetic/.env.local"}},
            {"type":"toolCall","id":"command","name":"bash","arguments":{"command":"MASK"}}]),
        ),
        result("credential", "read", "call", "MASK"),
        result("secret", "bash", "command", "Authorization: Bearer MASK"),
        result("other", "subagent_recall", "x", "MASK"),
        result("omitted", "bash", "y", "MASK"),
        json!({"type":"message","id":"excluded","message":{"role":"user","excludeFromContext":true,"content":"MASK"}}),
        json!({"type":"message","id":"invisible","message":{"role":"user","display":false,"content":"MASK"}}),
        msg("final", "assistant", "决定：完成"),
        event(
            "close",
            json!({"action":"close","nodeId":"a","summary":"token=MASK"}),
        ),
        json!({"type":"context_edit","id":"edit1","targetId":"edited","replacement":{"content":"MASK"}}),
        json!({"type":"context_edit","id":"edit2","targetId":"omitted","replacement":null}),
    ]);
    for view in ["history", "evidence", "decisions", "files", "summary"] {
        let page = f.scope("a", view);
        assert!(!serde_json::to_string(&page).unwrap().contains("MASK"));
        assert!(f
            .recall(json!({"sessionId":"main","view":view,"nodeId":"a","query":"mask"}))
            .unwrap()
            .rows
            .is_empty());
    }
    assert_eq!(
        ids(&f.scope("a", "decisions")),
        ["hidden", "hidden", "final"]
    );
    assert_eq!(f.scope("a", "summary").rows[0].text, WITHHELD);
    assert!(!serde_json::to_string(&f.tree(None))
        .unwrap()
        .contains("MASK"));
}

#[test]
fn task_files_and_evidence_preserve_turns_and_anchors() {
    let mut tool = result("nested", "codemode", "x", "tool output");
    tool["message"]["nestedCalls"] = json!({"calls":[{"name":"edit","arguments":{"path":"nested.rs","edits":["MASK"]},"status":"error"}]});
    tool["message"]["details"] = json!({"secret":"MASK"});
    let f = Fixture::new(&[
        open("a"),
        msg(
            "call",
            "assistant",
            json!([{"type":"toolCall","name":"write","id":"a","arguments":{"file_path":"a.rs","content":"MASK"}},
            {"type":"toolCall","name":"read","id":"b","arguments":{"path":"b.rs"}},
            {"type":"toolCall","name":"edit","id":"c","arguments":{"path":"c.rs"}}]),
        ),
        result("readResult", "read", "b", "read output"),
        result("written", "write", "a", "saved"),
        msg("second", "assistant", "next turn"),
        result("late", "edit", "c", "late result"),
        tool,
        msg("final", "assistant", "finished"),
    ]);
    let files = f.scope("a", "files");
    assert_eq!(ids(&files), ["call", "call", "call", "nested"]);
    assert_eq!(files.rows[0].text, "a.rs");
    assert_eq!(files.rows[0].label, "write → [written] (ok)");
    assert_eq!(files.rows[1].label, "read → [readResult] (ok)");
    assert_eq!(files.rows[2].label, "edit (attempted)");
    assert_eq!(files.rows[3].label, "nested edit (error)");
    let evidence = f.scope("a", "evidence");
    assert_eq!(ids(&evidence), ["readResult", "written", "late", "nested"]);
    assert!(!serde_json::to_string(&evidence).unwrap().contains("MASK"));
    let summary = f.scope("a", "summary");
    assert_eq!(ids(&summary), ["final"]);
    assert_eq!(summary.rows[0].label, "Final assistant answer");
}

#[test]
fn task_generation_branch_and_literal_page_boundaries() {
    let f = Fixture::new(&[
        open("a"),
        msg("first", "user", "a+b[3]?"),
        msg("old", "assistant", "abandoned"),
        json!({"type":"message","id":"new","parentId":"first","message":{"role":"assistant","content":format!("{}A+B[3]?{}","界".repeat(2500),"字".repeat(2500))}}),
        msg("huge", "user", "x".repeat(MESSAGE_LIMIT as usize + 1)),
        marker(
            "other",
            "other-extension",
            json!({"body":"x".repeat(40_000)}),
        ),
    ]);
    let generation = f.tree(None).generation;
    let req = |offset| json!({"sessionId":"main","generation":generation,"nodeId":"a","view":"history","query":"A+b[3]?","limit":1,"offset":offset});
    let one = f.recall(req(0)).unwrap();
    assert_eq!(one.next_offset, Some(1));
    assert_eq!(ids(&one), ["first"]);
    let two = f.recall(req(1)).unwrap();
    assert_eq!(ids(&two), ["new"]);
    assert!(two.rows[0].text.contains("A+B[3]?") && two.rows[0].text.starts_with('…'));
    assert!(two.truncated && two.next_offset.is_none());
    assert_eq!(
        ids(&f
            .recall(json!({"sessionId":"main","nodeId":"a","view":"history","branchLeafId":"old"}))
            .unwrap()),
        ["first", "old"]
    );
    writeln!(fs::OpenOptions::new().append(true).open(&f.0).unwrap(),"{}",json!({"type":"custom","customType":"subagent-tree-v1","id":"oversize","parentId":"other","data":{"body":"x".repeat(MARKER_LIMIT as usize)}})).unwrap();
    assert!(tree(f.path(), &generation, None).is_err());
    assert!(f.recall(req(1)).is_err());
    assert!(f.tree(None).truncated);
    assert!(f
        .recall(json!({"sessionId":"main","nodeId":"a","view":"history"}))
        .is_err());
}

#[test]
fn task_historical_anchor_respects_later_edits_not_sibling_events() {
    let f = Fixture::new(&[
        open("scope"),
        msg("shared", "user", "on both branches"),
        msg("old", "assistant", "withheld"),
        event(
            "then",
            json!({"action":"close","nodeId":"scope","summary":"old summary"}),
        ),
        json!({"type":"context_edit","id":"redacted","targetId":"old","replacement":null}),
        json!({"type":"context_edit","id":"summaryEdit","targetId":"then","replacement":null}),
        json!({"type":"context_edit","id":"sibling","parentId":"shared","targetId":"shared","replacement":null}),
        msg("current", "assistant", "different history"),
    ]);
    let req =
        |view: &str| json!({"sessionId":"main","nodeId":"scope","branchLeafId":"then","view":view});
    assert_eq!(ids(&f.recall(req("history")).unwrap()), ["shared"]);
    assert!(f.recall(req("summary")).unwrap().rows.is_empty());
    assert!(f.tree(Some("then")).nodes[0].summary.is_none());
    assert_eq!(ids(&f.scope("scope", "history")), ["current"]);
}

#[test]
fn task_tree_transport_keeps_active_path_and_recent_leaves() {
    let mut events = vec![open("parent")];
    for n in 0..450 {
        events.push(event(&format!("e{n}"), json!({"action":"worker","nodeId":"parent","taskId":format!("task-item-{n}"),"task":"界".repeat(160)})));
    }
    let f = Fixture::new(&events);
    let tree = f.tree(None);
    assert!(tree.truncated);
    assert!(serialized_size(&tree).unwrap() <= MAX_BYTES);
    assert_eq!(tree.nodes.first().unwrap().id, "parent");
    assert_eq!(
        tree.nodes.last().unwrap().task_id.as_deref(),
        Some("task-item-449")
    );
    assert_eq!(tree.active_id.as_deref(), Some("parent"));
}

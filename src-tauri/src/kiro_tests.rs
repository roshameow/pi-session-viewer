use super::*;
use crate::sessions::detail::{body, page, DetailPageRequest};
use serde_json::json;
use std::collections::HashSet;
use std::io::Write;

const ID: &str = "sess_11111111-2222-4333-8444-555555555555";
const WS: &str = "/fixture/work-with-hyphens";
static SEQ: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

struct Fixture(PathBuf);
impl Fixture {
    fn new() -> Self {
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!(
            "kiro-read-{}-{}",
            std::process::id(),
            SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed)
        ));
        fs::create_dir(&root).unwrap();
        let dir = root.join("abcdef0123456789").join(ID);
        fs::create_dir_all(&dir).unwrap();
        TEST_ROOT.with(|r| r.replace(Some(root)));
        let f = Self(dir.join(TRANSCRIPT));
        f.meta(ID, WS, "Fixture");
        f.append(
            "start",
            json!({"type":"session_start","content":"not-chat"}),
        );
        f.append("u1", json!({"type":"user","content":"hello 世界"}));
        f
    }
    fn path(&self) -> &str {
        self.0.to_str().unwrap()
    }
    fn meta(&self, id: &str, cwd: &str, title: &str) {
        fs::write(
            self.0.with_file_name("session.json"),
            json!({
                "id":id,"title":title,"workspacePaths":[cwd],"modelId":"sample",
                "createdAt":"2026-01-01T00:00:00.000Z"
            })
            .to_string(),
        )
        .unwrap();
    }
    fn append(&self, id: &str, payload: Value) {
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.0)
            .unwrap();
        writeln!(
            f,
            "{}",
            json!({"id":id,"timestamp":"2026-01-01T12:01:00.000Z","payload":payload})
        )
        .unwrap();
    }
    fn query(&self, q: &str) -> crate::sessions::SessionDetail {
        page(
            self.path(),
            DetailPageRequest {
                query: Some(q.into()),
                ..Default::default()
            },
        )
        .unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        TEST_ROOT.with(|r| r.take());
        let temp = self.0.ancestors().nth(3).unwrap();
        assert!(temp
            .file_name()
            .unwrap()
            .to_string_lossy()
            .starts_with("kiro-read-"));
        fs::remove_dir_all(temp).unwrap();
    }
}

fn project(cwd: &str) -> Project {
    Project {
        key: crate::sessions::encode_dir_name(cwd),
        cwd: cwd.into(),
        session_count: 1,
        subagent_count: 0,
        updated_at: 0,
        running_count: 0,
        rmux_count: 0,
        term_count: 0,
    }
}

#[test]
fn only_existing_exact_workspaces_receive_rows() {
    let f = Fixture::new();
    let mut projects = [project(WS), project("/fixture/work/with/hyphens")];
    assert_eq!(projects[0].key, projects[1].key);
    count_existing(&mut projects);
    assert_eq!(
        (projects[0].session_count, projects[1].session_count),
        (2, 1)
    );
    let mut rows = vec![];
    append_existing(&mut rows);
    assert!(rows.is_empty());
    let mut row = fixture_main(WS);
    row.cwd = projects[1].cwd.clone();
    rows.push(row);
    append_existing(&mut rows);
    assert_eq!(rows.len(), 1);
    rows[0].cwd = WS.into();
    append_existing(&mut rows);
    assert_eq!(rows.len(), 2);
    let s = &rows[1];
    assert_eq!(s.name.as_deref(), Some("Fixture"));
    assert_eq!(s.id, ID);
    assert_eq!(s.engine.as_deref(), Some("kiro"));
    assert!(!s.is_subagent && !s.running && !s.in_rmux && !s.term_alive);
    assert_eq!(s.path, f.path());
}

#[test]
fn transcript_paging_search_and_interleaved_tools() {
    let f = Fixture::new();
    f.append("r",json!({"type":"assistant","operationType":"Reasoning","content":"analysis","reasoningSignature":"hidden-field"}));
    f.append(
        "meta",
        json!({"type":"session_metadata","key":"contextUsage","value":{"usagePercentage":12.5}}),
    );
    for name in ["a", "b"] {
        f.append(name,json!({"type":"tool_call","toolCallId":name,"toolName":format!("tool-{name}"),"args":{"path":"needle"}}));
    }
    f.append(
        "rb",
        json!({"type":"tool_result","toolCallId":"b","success":false,"content":"failed"}),
    );
    f.append(
        "ra",
        json!({"type":"tool_result","toolCallId":"a","success":true,"content":"ok"}),
    );
    f.append(
        "out",
        json!({"type":"assistant","operationType":"Say","content":"done"}),
    );
    f.append(
        "usage",
        json!({"type":"usage_summary","promptTurnSummaries":[{"usage":0.9}]}),
    );
    f.append(
        "u2",
        json!({"type":"user","source":"steer","content":"continue"}),
    );
    let d = f.query("");
    assert_eq!(d.engine.as_deref(), Some("kiro"));
    assert_eq!(d.cwd, WS);
    assert_eq!(d.stats.model.as_deref(), Some("sample"));
    assert_eq!(d.stats.message_count, 8);
    assert_eq!(d.stats.token_count, 0);
    assert_eq!(d.stats.cost_total, 0.0);
    assert!(d.stats.first_request.is_none());
    assert_eq!(d.active.len(), 8);
    assert!(
        matches!(&d.entries[1].content[0],ContentBlock::Thinking {thinking} if thinking=="analysis")
    );
    assert!(
        matches!(&d.entries[2].content[0],ContentBlock::ToolCall {arguments,..} if arguments.contains("needle"))
    );
    assert_eq!(d.entries[4].tool_name.as_deref(), Some("tool-b"));
    assert_eq!(d.entries[4].is_error, Some(true));
    assert_eq!(d.entries[5].tool_name.as_deref(), Some("tool-a"));
    assert_eq!(d.entries[6].parent_id.as_deref(), Some("ra"));
    let meta = d.page.unwrap();
    assert_eq!(meta.tool_pairs.len(), 2);
    assert!(meta
        .tool_pairs
        .iter()
        .any(|p| p.call_entry_id == "a" && p.result_entry_id == "ra"));
    assert_eq!(f.query("NEEDLE").entries.len(), 2);
    assert_eq!(f.query("世界").entries.len(), 1);
    assert!(f.query("not-chat").entries.is_empty());
    assert!(f.query("hidden-field").entries.is_empty());
    for (filter, count) in [("user-only", 2), ("no-tools", 4)] {
        let p = page(
            f.path(),
            DetailPageRequest {
                filter: Some(filter.into()),
                ..Default::default()
            },
        )
        .unwrap();
        assert_eq!(p.entries.len(), count);
    }
}

#[test]
fn large_result_and_generation_bound_to_both_files() {
    let f = Fixture::new();
    f.append(
        "big",
        json!({
            "type": "tool_result", "toolCallId": "a",
            "content": format!("{}END-OF-BODY", "界".repeat(100000))
        }),
    );
    let d = f.query("end-of-body");
    assert_eq!(d.entries.len(), 1);
    let r = d.entries[0].body_ref.as_ref().unwrap();
    assert!(r.preview && r.byte_length > 260000);
    assert!(serde_json::to_vec(&d).unwrap().len() <= 256 * 1024);
    let chunk = body(
        f.path(),
        &r.generation,
        "big",
        Some(r.record_offset),
        0,
        8192,
    )
    .unwrap();
    assert!(!chunk.complete && chunk.data.len() <= 8192);
    let cursor = page(
        f.path(),
        DetailPageRequest {
            limit: Some(1),
            ..Default::default()
        },
    )
    .unwrap()
    .page
    .unwrap()
    .previous_cursor;
    assert!(cursor.is_some());
    let req = || DetailPageRequest {
        cursor: cursor.clone(),
        ..Default::default()
    };
    assert_eq!(page(f.path(), req()).unwrap().entries[0].id, "u1");
    f.meta(ID, WS, "Renamed");
    assert!(page(f.path(), req())
        .err()
        .unwrap()
        .contains("STALE_DETAIL"));
    assert!(body(f.path(), &r.generation, "big", None, 0, 1000).is_err());
    f.append(
        "new",
        json!({"type":"assistant","operationType":"Say","content":"new"}),
    );
    assert_eq!(f.query("").entries.last().unwrap().id, "new");
}

#[test]
fn invalid_sidecars_links_and_action_attempts_fail_closed() {
    let f = Fixture::new();
    assert!(reject_action(f.path()).is_err());
    assert!(crate::delete_session_sync(f.path()).is_err());
    assert!(crate::open_in_terminal_sync(f.path()).is_err());
    assert!(crate::attach_session_sync(f.path()).is_err());
    assert!(crate::export_session_html_sync(f.path()).is_err());
    assert!(f.0.is_file());
    assert!(reject_action("/fixture/sessions/ordinary.jsonl").is_ok());
    f.meta("different", WS, "bad");
    assert!(page(f.path(), Default::default()).is_err());
    f.meta(ID, "/invalid/../workspace", "bad");
    assert!(page(f.path(), Default::default()).is_err());
    let meta = f.0.with_file_name("session.json");
    fs::write(&meta, vec![b' '; HEADER_LIMIT as usize + 1]).unwrap();
    assert!(page(f.path(), Default::default()).is_err());
    #[cfg(unix)]
    {
        fs::remove_file(&meta).unwrap();
        std::os::unix::fs::symlink(&f.0, &meta).unwrap();
        assert!(page(f.path(), Default::default()).is_err());
        fs::remove_file(meta).unwrap();
        f.meta(ID, WS, "ok");
        let alias = f.0.with_file_name("alias.jsonl");
        std::os::unix::fs::symlink(&f.0, &alias).unwrap();
        assert!(page(alias.to_str().unwrap(), Default::default()).is_err());
    }
}

fn fixture_main(cwd: &str) -> SessionMeta {
    SessionMeta {
        path: "/fixture/main.jsonl".into(),
        id: "main".into(),
        cwd: cwd.into(),
        name: None,
        first_message: None,
        last_message: None,
        created_iso: String::new(),
        created_at: 0,
        updated_at: 0,
        model: None,
        is_subagent: false,
        task_id: None,
        task_ids: vec![],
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
        size: 0,
        engine: None,
    }
}

#[test]
#[ignore = "explicit local read check; set PI_VIEWER_KIRO_VERIFY_ID and PI_VIEWER_KIRO_VERIFY_ROOT"]
fn local_read_check() {
    // Opt-in: only aggregate counts leave the reader; do not print content, paths or IDs.
    let id = std::env::var("PI_VIEWER_KIRO_VERIFY_ID").unwrap();
    assert!(session_id(&id));
    let root = PathBuf::from(std::env::var_os("PI_VIEWER_KIRO_VERIFY_ROOT").unwrap())
        .canonicalize()
        .unwrap();
    TEST_ROOT.with(|r| r.replace(Some(root)));
    let mut hits = Vec::new();
    inventory(|h, p, _, _| {
        if h.id == id {
            hits.push((h, p));
        }
    });
    assert_eq!(hits.len(), 1);
    let (h, path) = hits.pop().unwrap();
    let mut projects = [project(&h.cwd)];
    count_existing(&mut projects);
    let mut rows = vec![fixture_main(&h.cwd)];
    append_existing(&mut rows);
    assert_eq!(rows.len(), projects[0].session_count);
    assert!(rows
        .iter()
        .any(|r| r.id == id && r.path == path.to_string_lossy()));
    let path = path.to_str().unwrap();
    let mut seen = HashSet::new();
    let mut calls = HashSet::new();
    let mut results = HashSet::new();
    let mut pairs = HashSet::new();
    let (mut cursor, mut pages, mut thinking, mut say, mut users) = (None, 0, 0, 0, 0);
    loop {
        let detail = page(
            path,
            DetailPageRequest {
                cursor,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(detail.id == id && detail.engine.as_deref() == Some("kiro"));
        let m = detail.page.unwrap();
        assert_eq!(m.branch_entries, m.total_entries);
        assert_eq!(m.malformed_lines, 0);
        assert!(m.payload_bytes <= 256 * 1024);
        pairs.extend(m.tool_pairs.into_iter().map(|p| p.tool_call_id));
        for e in detail.entries {
            assert!(seen.insert(e.id));
            match e.role.as_deref() {
                Some("user") => users += 1,
                Some("toolResult") => {
                    results.insert(e.tool_call_id.unwrap());
                }
                _ => {
                    for b in e.content {
                        match b {
                            ContentBlock::ToolCall { id, .. } => {
                                calls.insert(id);
                            }
                            ContentBlock::Thinking { .. } => thinking += 1,
                            ContentBlock::Text { .. } => say += 1,
                            _ => {}
                        }
                    }
                }
            }
        }
        pages += 1;
        cursor = m.previous_cursor;
        if cursor.is_none() {
            assert_eq!(seen.len(), m.total_entries);
            break;
        }
    }
    assert_eq!(pairs.len(), calls.intersection(&results).count());
    println!(
        "Read-only Kiro: pages={pages}, visible={}, user={users}, assistant_text={say}, thinking={thinking}, calls={}, results={}, paired={}",
        seen.len(), calls.len(), results.len(), pairs.len()
    );
    TEST_ROOT.with(|r| r.take());
}

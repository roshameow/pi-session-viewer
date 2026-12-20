//! Only synthetic fixtures. No user inventory, model registry or runtime probes.
use super::*;

fn header(count: u64) -> Value {
    json!({"type":"session","version":3,"id":"child","cwd":"/fixture",
        "subagentFork":{"version":1,"taskId":"task-new-123","childId":"child",
            "parentSessionId":"main","sourceSessionId":"reviewer","sourceTaskId":"task-prior-123",
            "sourceEntryId":"other-leaf","inheritedEntryCount":count,
            "provider":"fixture","cacheGroup":"private-hint","model":"synthetic"}})
}

fn assistant(id: &str, parent: &str, cache: u64, cost: f64) -> Value {
    let mut entry = msg(id, Some(parent), "assistant", id);
    entry["message"]["usage"] = json!({"input":20,"cacheRead":cache,"cacheWrite":5,
        "output":2,"totalTokens":cache + 27,"cost":{"total":cost}});
    entry
}

#[test]
fn folded_prefix_is_not_rebilled_but_new_cache_reads_are() {
    let f = Fixture::new();
    f.write(&[
        header(2),
        msg(
            "q",
            None,
            "user",
            &format!("{}old-needle", "x".repeat(80000)),
        ),
        assistant("past", "q", 10000, 17.0),
        json!({"id":"mark","parentId":"past","type":"custom","customType":"subagent-run-v1",
               "data":{"sessionId":"child","parentSessionId":"main","taskId":"task-new-123"}}),
        msg("own", Some("mark"), "user", "Independent request"),
        assistant("first", "own", 75, 0.125),
        assistant("last", "first", 500, 0.25),
        json!({"id":"compact","type":"compaction","parentId":"last","usage":{"totalTokens":4}}),
    ]);
    let d = f.page(req("default"));
    assert_eq!(d.id, "child");
    assert_eq!(d.task_id.as_deref(), Some("new-123"));
    let fork = d.fork.as_ref().unwrap();
    assert_eq!(fork.source_session_id, "reviewer");
    assert_eq!(fork.parent_session_id, "main");
    assert_eq!(fork.source_entry_id.as_deref(), Some("other-leaf"));
    assert_eq!(fork.source_task_id.as_deref(), Some("task-prior-123"));
    assert_eq!(d.stats.message_count, 3);
    assert_eq!(d.stats.token_count, 102 + 527 + 4);
    assert_eq!(d.stats.cost_total, 0.375);
    assert_eq!(d.stats.context_tokens, Some(520));
    let first = d.stats.first_request.as_ref().unwrap();
    assert_eq!(
        (first.input, first.cache_write, first.cache_read),
        (20, 5, 75)
    );
    assert_eq!(d.entries[0].id, "own");
    let payload = serde_json::to_string(&d).unwrap();
    assert!(!payload.contains("private-hint") && !payload.contains("old-needle"));
    let p = d.page.unwrap();
    assert_eq!((p.inherited_entries, p.inherited_returned), (2, 0));
    assert_eq!(p.inherited_leaf_id.as_deref(), Some("past"));
    assert!(!p.has_more && !p.inherited_included);
    assert_eq!(p.payload_bytes, payload.len());

    // Search can find the inherited tail even beyond a bounded preview.
    let found = f.page(DetailPageRequest {
        query: Some("old-needle".into()),
        ..req("default")
    });
    assert_eq!(found.entries[0].id, "q");
    assert!(found.entries[0].body_ref.as_ref().unwrap().preview);
    assert_eq!(found.page.unwrap().inherited_returned, 1);
    assert_eq!(found.stats.token_count, d.stats.token_count);

    let selected = f.page(DetailPageRequest {
        branch_leaf_id: Some("past".into()),
        entry_id: Some("past".into()),
        ..req("all")
    });
    assert_eq!(selected.entries.len(), 2);
    let page = selected.page.unwrap();
    assert_eq!(page.branch_leaf_id.as_deref(), Some("past"));
    assert!(page.inherited_included);
    assert_eq!(page.inherited_returned, 2);

    let expanded = f.page(DetailPageRequest {
        limit: Some(5),
        include_inherited: Some(true),
        ..req("all")
    });
    let cursor = expanded.page.unwrap().previous_cursor.unwrap();
    assert!(super::page(
        f.path(),
        DetailPageRequest {
            cursor: Some(cursor.clone()),
            ..req("all")
        }
    )
    .is_err());
    let prefix = f.page(DetailPageRequest {
        cursor: Some(cursor),
        include_inherited: Some(true),
        ..req("all")
    });
    assert_eq!(prefix.page.unwrap().inherited_returned, 2);
    assert_eq!(prefix.stats.cost_total, 0.375);
}

#[test]
fn invalid_fork_falls_back_and_a_missing_first_usage_is_not_fabricated() {
    let f = Fixture::new();
    let mut invalid = header(1);
    invalid["subagentFork"]["childId"] = json!("not-this-session");
    f.write(&[
        invalid,
        msg("user", None, "user", "plain"),
        msg("a", Some("user"), "assistant", "no telemetry"),
        assistant("b", "a", 240, 0.5),
    ]);
    let d = f.page(req("default"));
    assert!(d.fork.is_none());
    assert!(d.stats.first_request.is_none());
    assert_eq!(d.stats.token_count, 267);
    assert_eq!(d.entries.len(), 3);
    assert_eq!(d.page.unwrap().inherited_entries, 0);
}

#[test]
fn oversized_fork_count_cannot_hide_new_run_and_mixed_tool_pairs() {
    let f = Fixture::new();
    f.write(&[header(999),
        json!({"id":"a","type":"message","message":{"role":"assistant","content":[{"type":"toolCall","id":"same","name":"read","arguments":{}}]}}),
        json!({"id":"run","type":"custom","customType":"subagent-run-v1","parentId":"a"}),
        json!({"id":"r","parentId":"run","type":"message","message":{"role":"toolResult","toolCallId":"same","content":"unrelated"}}),
        assistant("b","r",0,0.25)]);
    let d = f.page(DetailPageRequest {
        include_inherited: Some(true),
        ..req("all")
    });
    assert!(d.page.unwrap().tool_pairs.is_empty());
    assert_eq!(d.fork.unwrap().inherited_entry_count, 1);
    assert_eq!(d.stats.message_count, 2);
    assert_eq!(d.stats.first_request.unwrap().cache_read, 0);
    assert_eq!(d.entries[1].name.as_deref(), Some("subagent-run-v1"));
}

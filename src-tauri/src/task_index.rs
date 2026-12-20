//! Read-only projection of durable v1 markers in ONE already selected Pi session.
//! Never follow a parent path, use an agent log, or infer ownership from a prompt.
use super::*;
use std::ops::Range;

const MARKER_LIMIT: u64 = 32 * 1024;
const MARKER_BUDGET: u64 = 8 * 1024 * 1024;
const MESSAGE_LIMIT: u64 = 256 * 1024;
const SCAN_BUDGET: u64 = 16 * 1024 * 1024;
const UNAVAILABLE: &str = "Task source unavailable for this session and branch";
const WITHHELD: &str = "[sensitive text withheld]";

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskTree {
    pub session_id: String,
    pub generation: String,
    pub active_id: Option<String>,
    pub truncated: bool,
    pub nodes: Vec<TaskNode>,
}

#[derive(Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TaskNode {
    pub id: String,
    pub parent_id: Option<String>,
    pub kind: &'static str,
    pub title: String,
    pub status: &'static str,
    pub summary: Option<String>,
    pub start_entry_id: String,
    pub end_entry_id: Option<String>,
    pub task_id: Option<String>,
    pub agent: Option<String>,
    pub context: Option<&'static str>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub attempts: Vec<String>,
    // Positions in the selected branch, not file offsets. Closed gaps are NOT work.
    #[serde(skip)]
    spans: Vec<Range<usize>>,
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct RecallRequest {
    pub session_id: String,
    pub generation: Option<String>,
    pub branch_leaf_id: Option<String>,
    pub parent_session_id: Option<String>,
    pub node_id: Option<String>,
    pub task_id: Option<String>,
    pub view: String,
    pub offset: Option<usize>,
    pub limit: Option<usize>,
    pub query: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecallRow {
    pub entry_id: String,
    pub label: String,
    pub text: String,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RecallPage {
    pub session_id: String,
    pub generation: String,
    pub rows: Vec<RecallRow>,
    pub next_offset: Option<usize>,
    pub truncated: bool,
}

fn valid_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 128
        && !s.starts_with(['.', ':'])
        && s.bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b':'))
}

fn with_branch<T>(
    path: &str,
    generation: Option<&str>,
    leaf: Option<&str>,
    session: Option<&str>,
    read: impl FnOnce(&Index, &mut File, &[usize]) -> Result<T, String>,
) -> Result<T, String> {
    if let Some(expected) = generation {
        if current_generation(path)? != expected {
            return Err(stale());
        }
    }
    let ix = index(path)?;
    if generation.is_some_and(|expected| ix.generation != expected) {
        return Err(stale());
    }
    if ix.kiro
        || !valid_id(&ix.id)
        || session.is_some_and(|id| id != ix.id)
        || crate::agy::is_agy_path(&ix.path.to_string_lossy())
        || ix
            .path
            .file_name()
            .is_some_and(|s| s.to_string_lossy().contains("subagent-task-"))
        || ix.by_id.len() != ix.records.len()
        || ix.malformed != 0
    {
        return Err(UNAVAILABLE.into());
    }
    let mut file = File::open(&ix.path).map_err(|_| UNAVAILABLE)?;
    validate(&ix.path, &file, &ix.fp)?;
    let chain = branch(&ix, leaf)?;
    // Unlike the detail renderer we cannot use a partial ancestry or a cycle to
    // authorize history; a missing boundary or context_edit may change the slice.
    if chain
        .first()
        .is_some_and(|&i| ix.records[i].meta.parent_id.is_some())
        || chain.windows(2).any(|pair| pair[0] >= pair[1])
    {
        return Err(UNAVAILABLE.into());
    }
    let inherited = ix.fork.as_ref().map_or(0, |f| f.inherited_entry_count);
    let own = chain.partition_point(|&i| i < inherited);
    let result = read(&ix, &mut file, &chain[own..]);
    validate(&ix.path, &file, &ix.fp)?;
    if fs::canonicalize(path).map_err(|_| stale())? != ix.path {
        return Err(stale());
    }
    result
}

// The requested leaf can be a historical fork anchor rather than a current tip.
// Later edits descending from that exact anchor can only remove visibility; do
// not import events or message content from any continuation or sibling branch.
fn edits<'a>(ix: &'a Index, chain: &[usize]) -> Result<HashSet<&'a str>, String> {
    let mut edited = HashSet::new();
    let Some(&tip) = chain.last() else {
        return Ok(edited);
    };
    let mut descendants = vec![false; ix.records.len() - tip];
    descendants[0] = true;
    for (i, record) in ix.records.iter().enumerate().skip(tip + 1) {
        if let Some(&parent) = record.meta.parent_id.as_ref().and_then(|p| ix.by_id.get(p)) {
            descendants[i - tip] = parent >= tip && parent < i && descendants[parent - tip];
        }
    }
    let later = (tip + 1..ix.records.len()).filter(|&i| descendants[i - tip]);
    for i in chain.iter().copied().chain(later) {
        let m = &ix.records[i].meta;
        if m.kind == "context_edit" {
            edited.insert(m.name.as_deref().ok_or(UNAVAILABLE)?);
        }
    }
    Ok(edited)
}

fn read_record(file: &mut File, record: &Record, limit: u64) -> Result<Vec<u8>, String> {
    if record.len > limit {
        return Err(UNAVAILABLE.into());
    }
    let mut bytes = vec![0; record.len as usize];
    file.seek(SeekFrom::Start(record.offset))
        .and_then(|_| file.read_exact(&mut bytes))
        .map_err(|_| UNAVAILABLE)?;
    Ok(bytes)
}

// The index already knows the customType. Only read a matching allowlisted payload.
#[derive(Deserialize)]
struct Custom<T> {
    data: T,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Run {
    task_id: String,
    session_id: String,
    parent_session_id: String,
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct End {
    task_id: String,
    #[serde(default)]
    aborted: bool,
}

// Missing nodeId is not the explicit null that denotes Main.
fn missing_node() -> Option<String> {
    Some(String::new())
}
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Event {
    owner_session_id: String,
    action: String,
    #[serde(default = "missing_node")]
    node_id: Option<String>,
    title: String,
    summary: String,
    task_id: String,
    resumes_task_id: String,
    agent: String,
    task: String,
    context: String,
}

#[derive(Default)]
struct Replay {
    active: Option<String>,
    scopes: HashMap<String, usize>,
    workers: HashMap<String, usize>,
    nodes: Vec<TaskNode>,
    truncated: bool,
}

impl Replay {
    fn apply(&mut self, id: &str, at: usize, end: usize, event: Event) {
        if !valid_id(id) {
            return;
        }
        let parent = event.node_id;
        match event.action.as_str() {
            "worker" => {
                let task = event.task_id;
                if !valid_id(&task)
                    || self.workers.contains_key(&task)
                    || parent
                        .as_ref()
                        .is_some_and(|p| !self.scopes.contains_key(p))
                {
                    return;
                }
                // The marker records the captured scope. It may have closed while
                // dispatch was awaiting a worker. Never reparent it to active.
                let pos = if let Some(&pos) = self.workers.get(&event.resumes_task_id) {
                    if self.nodes[pos].parent_id != parent {
                        return;
                    }
                    pos
                } else {
                    self.nodes.push(TaskNode {
                        id: format!("worker:{task}"),
                        kind: "worker",
                        parent_id: parent,
                        status: "delegated",
                        ..Default::default()
                    });
                    self.nodes.len() - 1
                };
                let worker = &mut self.nodes[pos];
                worker.start_entry_id = id.into();
                worker.agent = Some(
                    if valid_id(&event.agent) && event.agent.len() <= 64 && !sensitive(&event.agent)
                    {
                        event.agent
                    } else {
                        "_worker".into()
                    },
                );
                worker.context = Some(if event.context == "fork" {
                    "fork"
                } else {
                    "clean"
                });
                worker.title = snippet(&event.task, 160);
                if worker.title.is_empty() {
                    worker.title = task.clone();
                }
                worker.task_id = Some(task.clone());
                worker.attempts.push(task.clone());
                self.workers.insert(task, pos);
            }
            "reopen" => {
                let Some(&pos) = parent.as_ref().and_then(|p| self.scopes.get(p)) else {
                    return;
                };
                let node = &mut self.nodes[pos];
                if node.end_entry_id.is_none() || node.parent_id != self.active {
                    return;
                }
                node.spans.push(at + 1..end);
                node.end_entry_id = None;
                node.summary = None;
                node.status = "open";
                self.active = parent;
            }
            action @ ("open" | "close" | "next") if parent == self.active => {
                // Validate BOTH sides of `next` before mutating either side.
                let title = snippet(&event.title, 160);
                let summary = snippet(&event.summary, 800);
                if action != "close" && (title.is_empty() || self.scopes.contains_key(id)) {
                    return;
                }
                if action != "open" {
                    let Some(&pos) = parent.as_ref().and_then(|p| self.scopes.get(p)) else {
                        return;
                    };
                    if summary.is_empty() {
                        return;
                    }
                    let closing = &mut self.nodes[pos];
                    closing.summary = Some(summary);
                    closing.end_entry_id = Some(id.into());
                    closing.spans.last_mut().unwrap().end = at;
                    closing.status = "closed";
                    self.active = closing.parent_id.clone();
                }
                if action != "close" {
                    self.scopes.insert(id.into(), self.nodes.len());
                    self.nodes.push(TaskNode {
                        id: id.into(),
                        parent_id: self.active.clone(),
                        kind: "scope",
                        title,
                        status: "open",
                        start_entry_id: id.into(),
                        spans: vec![at + 1..end],
                        ..Default::default()
                    });
                    self.active = Some(id.into());
                }
            }
            _ => {}
        }
    }

    fn tree(mut self, ix: &Index) -> Result<TaskTree, String> {
        if let Some(&i) = self.active.as_ref().and_then(|id| self.scopes.get(id)) {
            self.nodes[i].status = "active";
        }
        let mut tree = TaskTree {
            session_id: ix.id.clone(),
            generation: ix.generation.clone(),
            active_id: self.active,
            truncated: self.truncated || ix.incomplete,
            nodes: Vec::new(),
        };
        // Parents precede children in insertion order. Prefer recent work but
        // keep its ancestors; never fabricate a Main parent for an omitted scope.
        let mut remaining = MAX_BYTES.saturating_sub(serialized_size(&tree)?);
        // A very deep chain that cannot fit must not repeatedly serialize all
        // its ancestors for every candidate leaf.
        let costs = self
            .nodes
            .iter()
            .map(|node| {
                let parent = node
                    .parent_id
                    .as_ref()
                    .and_then(|id| self.scopes.get(id))
                    .copied();
                serialized_size(node).map(|n| (n + 1, parent))
            })
            .collect::<Result<Vec<_>, _>>()?;
        let mut keep = vec![false; self.nodes.len()];
        let mut ancestry = Vec::new();
        let active = tree
            .active_id
            .as_ref()
            .and_then(|id| self.scopes.get(id))
            .copied();
        for pos in active.into_iter().chain((0..self.nodes.len()).rev()) {
            let mut next = Some(pos);
            let mut bytes = 0;
            ancestry.clear();
            while let Some(i) = next {
                if keep[i] {
                    break;
                }
                let (cost, parent) = costs[i];
                bytes += cost;
                if bytes > remaining {
                    break;
                }
                ancestry.push(i);
                next = parent;
            }
            if bytes > remaining {
                tree.truncated = true;
                continue;
            }
            for &i in &ancestry {
                keep[i] = true;
            }
            remaining -= bytes;
        }
        if active.is_some_and(|i| !keep[i]) {
            tree.active_id = None;
        }
        tree.nodes = self
            .nodes
            .into_iter()
            .zip(keep)
            .filter_map(|(n, k)| k.then_some(n))
            .collect();
        Ok(tree)
    }
}

#[derive(Default)]
struct Selection {
    spans: Vec<Range<usize>>,
    summary: Option<String>,
    anchor: String,
    aborted: bool,
}

// Replaying markers never requests a message body. For an exact worker attempt
// only the worker's own run/end markers are relevant, never its parent's tree.
fn markers(
    ix: &Index,
    file: &mut File,
    chain: &[usize],
    task: Option<&str>,
    expected_parent: Option<&str>,
) -> Result<(Replay, Selection), String> {
    let mut replay = Replay::default();
    let mut selected = Selection::default();
    let mut pending = false;
    // A fork header identifies the original launch, not every later resume.
    // It is an additional check, never a substitute for the requested owner.
    let mut original = ix.fork.as_ref();
    let mut budget = MARKER_BUDGET;
    let mut count = 0;
    for (at, &i) in chain.iter().enumerate() {
        let r = &ix.records[i];
        let kind = r.meta.name.as_deref();
        if r.meta.kind != "custom"
            || !matches!(
                (task, kind),
                (None, Some("subagent-tree-v1"))
                    | (Some(_), Some("subagent-run-v1" | "subagent-end-v1"))
            )
        {
            continue;
        }
        count += 1;
        if r.len > budget || count > 8192 {
            replay.truncated = true;
            break;
        }
        if r.len > MARKER_LIMIT {
            replay.truncated = true;
            continue;
        }
        budget -= r.len;
        let bytes = read_record(file, r, MARKER_LIMIT)?;
        let id = &r.meta.id;
        match (task, kind) {
            (None, Some("subagent-tree-v1")) => {
                if let Ok(Custom { data }) = serde_json::from_slice::<Custom<Event>>(&bytes) {
                    if data.owner_session_id == ix.id {
                        replay.apply(id, at, chain.len(), data);
                    }
                }
            }
            (Some(wanted), Some("subagent-run-v1")) => {
                if pending {
                    selected.spans[0].end = at;
                    pending = false;
                }
                let run = serde_json::from_slice::<Custom<Run>>(&bytes)
                    .map_err(|_| UNAVAILABLE)?
                    .data;
                if run.session_id != ix.id
                    || expected_parent != Some(run.parent_session_id.as_str())
                    || original.take().is_some_and(|fork| {
                        fork.parent_session_id != run.parent_session_id
                            || fork.task_id != run.task_id
                    })
                {
                    return Err(UNAVAILABLE.into());
                }
                if run.task_id == wanted {
                    if !selected.spans.is_empty() || !valid_id(id) {
                        return Err(UNAVAILABLE.into());
                    }
                    selected.spans.push(at + 1..chain.len());
                    selected.anchor = id.clone();
                    pending = true;
                }
            }
            (Some(wanted), Some("subagent-end-v1")) if pending => {
                let end = serde_json::from_slice::<Custom<End>>(&bytes)
                    .map_err(|_| UNAVAILABLE)?
                    .data;
                if end.task_id != wanted {
                    return Err(UNAVAILABLE.into());
                }
                selected.aborted = end.aborted;
                selected.spans[0].end = at;
                pending = false;
            }
            _ => {}
        }
    }
    Ok((replay, selected))
}

pub fn tree(
    path: &str,
    generation: &str,
    branch_leaf_id: Option<&str>,
) -> Result<TaskTree, String> {
    with_branch(
        path,
        Some(generation),
        branch_leaf_id,
        None,
        |ix, file, chain| {
            let mut replay = markers(ix, file, chain, None, None)?.0;
            let edited = edits(ix, chain)?;
            for n in &mut replay.nodes {
                if edited.contains(n.start_entry_id.as_str()) {
                    n.title = "[edited]".into();
                    n.agent = None;
                }
                if n.end_entry_id
                    .as_deref()
                    .is_some_and(|end| edited.contains(end))
                {
                    n.summary = None;
                }
            }
            replay.tree(ix)
        },
    )
}

// Withhold whole excerpts BEFORE searching or clipping. This is a conservative
// screen for recognizable secrets, not a claim that arbitrary prose is public.
fn sensitive(s: &str) -> bool {
    let lower = s.to_ascii_lowercase();
    let compact: String = lower
        .chars()
        .filter(|&c| !c.is_whitespace() && !matches!(c, '_' | '-' | '"' | '\'' | '\\'))
        .collect();
    if [
        "role:system",
        "type:thinking",
        "type:reasoning",
        "<think>",
        "</think>",
        "<thinking>",
        "</thinking>",
        "<analysis>",
        "</analysis>",
        "<system>",
        "</system>",
        "[workercloseout]",
        "[workerterminationgate]",
        "<projectinstructions",
        "<availabletools",
        "<systemprompt",
        "type:toolcall",
        "type:bashexecution",
        "role:bashexecution",
        "type:agentstart",
    ]
    .iter()
    .any(|&t| compact.contains(t))
    {
        return true;
    }
    if compact.split_inclusive([':', '=']).any(|piece| {
        let Some(prefix) = piece.strip_suffix([':', '=']) else {
            return false;
        };
        [
            "authorization",
            "headers",
            "header",
            "cookie",
            "credentials",
            "credential",
            "apikey",
            "accesskey",
            "privatekey",
            "password",
            "passwd",
            "secret",
            "token",
            "systemprompt",
            "thinkingsignature",
            "textsignature",
            "thoughtsignature",
            "command",
            "agentdetails",
        ]
        .iter()
        .any(|&k| prefix.ends_with(k))
    }) {
        return true;
    }
    if lower.contains("-----begin") && lower.contains("private key-----") {
        return true;
    }
    if lower.lines().any(|l| {
        let l = l.trim_start();
        l.starts_with("http/")
            || l.starts_with("user-agent:")
            || l.starts_with("content-type:")
            || (l.starts_with("x-")
                && l.split_once(':')
                    .is_some_and(|(key, _)| !key.contains(char::is_whitespace)))
    }) {
        return true;
    }
    if lower.split_whitespace().any(|word| {
        word == "bearer"
            || word.split_once("://").is_some_and(|(_, url)| {
                url.split('/').next().is_some_and(|host| host.contains('@'))
            })
    }) {
        return true;
    }
    lower
        .split(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')))
        .any(|word| {
            (word.starts_with("eyj") && word.contains(".eyj"))
                || [
                    "sk-",
                    "ghp_",
                    "gho_",
                    "ghu_",
                    "ghs_",
                    "ghr_",
                    "github_pat_",
                    "akia",
                    "xoxb-",
                    "xoxp-",
                ]
                .iter()
                .any(|&p| word.starts_with(p) && word.len() >= p.len() + 8)
        })
}

fn clean(s: &str) -> String {
    s.chars()
        .filter(|&c| {
            !matches!(c, '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
                && (!c.is_control() || matches!(c, '\t' | '\r' | '\n'))
        })
        .collect()
}

fn snippet(raw: &str, max: usize) -> String {
    let text = clean(raw);
    if sensitive(&text) {
        return WITHHELD.into();
    }
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    if text.chars().count() > max {
        excerpt(&text, max - 1, 0)
    } else {
        text
    }
}

fn excerpt(text: &str, max: usize, focus: usize) -> String {
    let start = focus.saturating_sub(max / 3);
    let mut iter = text.chars().skip(start);
    let middle = iter
        .by_ref()
        .take(max)
        .collect::<String>()
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut out = String::new();
    if start != 0 {
        out.push('…');
    }
    out.push_str(&middle);
    if iter.next().is_some() {
        out.push('…');
    }
    out
}

fn private_path(path: &str) -> bool {
    let path = path.trim().trim_start_matches('@').to_ascii_lowercase();
    path.split(['/', '\\']).any(|p| {
        matches!(
            p,
            ".netrc" | ".npmrc" | "auth.json" | "id_rsa" | "id_ed25519" | "_worker.md"
        ) || p.ends_with(".pem")
            || p.ends_with(".key")
            || [".env", "credential", "credentials", "secret", "secrets"]
                .iter()
                .any(|&k| {
                    p.strip_prefix(k)
                        .is_some_and(|rest| rest.is_empty() || rest.starts_with('.'))
                })
    })
}

fn restricted(name: &str) -> bool {
    let key = name.to_ascii_lowercase().replace(['_', '-'], "");
    !valid_id(name)
        || key.starts_with("subagent")
        || sensitive(name)
        || [
            "credential",
            "password",
            "secret",
            "apikey",
            "token",
            "header",
            "systemprompt",
            "agentdetails",
        ]
        .iter()
        .any(|&t| key.contains(t))
}

fn decision(line: &str) -> bool {
    let mut line = line.trim();
    if let Some(bullet) = line.strip_prefix(['-', '*']) {
        if !bullet.starts_with([' ', '\t']) {
            return false;
        }
        line = bullet.trim_start();
    }
    line.split_once([':', '：']).is_some_and(|(label, body)| {
        !body.trim().is_empty()
            && (label.trim_end().eq_ignore_ascii_case("decision")
                || matches!(label.trim_end(), "决定" | "决策"))
    })
}

// Entry is the normal bounded preview, but it deliberately doesn't encode
// display flags, end-of-turn evidence, or nested calls. Read only those fields
// from records small enough to inspect; never search the general detail index
// (whose search also covers thinking, tool arguments, and other hidden data).
#[derive(Default, Deserialize)]
struct PathArgs {
    #[serde(alias = "file_path")]
    path: Option<String>,
}
#[derive(Deserialize)]
struct NestedCall {
    name: String,
    status: Option<String>,
    arguments: Option<PathArgs>,
}
#[derive(Deserialize)]
struct Nested {
    calls: Vec<NestedCall>,
}
#[derive(Deserialize)]
struct GuardBlock {
    #[serde(rename = "type")]
    kind: String,
    hidden: Option<bool>,
    redacted: Option<bool>,
    text: Option<String>,
}
#[derive(Deserialize)]
#[serde(untagged)]
enum GuardContent {
    Plain(String),
    Blocks(Vec<GuardBlock>),
}
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Guard {
    hidden: Option<bool>,
    redacted: Option<bool>,
    exclude_from_context: Option<bool>,
    display: Option<bool>,
    stop_reason: Option<String>,
    end_turn: Option<bool>,
    nested_calls: Option<Nested>,
    content: Option<GuardContent>,
}
#[derive(Deserialize)]
struct Envelope {
    message: Guard,
}

struct Visible {
    entry: Arc<Entry>,
    text: String,
    nested: Vec<NestedCall>,
    final_answer: bool,
    interrupted: bool,
}

fn visible(
    ix: &Index,
    file: &mut File,
    i: usize,
    truncated: &mut bool,
) -> Result<Option<Visible>, String> {
    let r = &ix.records[i];
    if !valid_id(&r.meta.id) || r.len > MESSAGE_LIMIT {
        *truncated = true;
        return Ok(None);
    }
    let bytes = read_record(file, r, MESSAGE_LIMIT)?;
    let Ok(Envelope { message: guard }) = serde_json::from_slice::<Envelope>(&bytes) else {
        *truncated = true;
        return Ok(None);
    };
    if guard.hidden == Some(true)
        || guard.redacted == Some(true)
        || guard.exclude_from_context == Some(true)
        || guard.display == Some(false)
    {
        return Ok(None);
    }
    let mut mixed = false;
    let full = match guard.content {
        Some(GuardContent::Plain(s)) => s,
        Some(GuardContent::Blocks(parts)) => {
            let mut text = Vec::new();
            for part in parts {
                if part.hidden == Some(true) || part.redacted == Some(true) {
                    if part.kind == "toolCall" {
                        return Ok(None);
                    }
                    mixed = true;
                } else if part.kind == "text" {
                    if let Some(s) = part.text {
                        text.push(s);
                    }
                }
            }
            text.join("\n")
        }
        None => String::new(),
    };
    // The offset index already has call names and IDs. Only materialize a
    // second projection for the normal large-body preview or file arguments;
    // never populate the general parsed-body cache just to search prose.
    let need_args = r.meta.content.iter().any(|b| {
        matches!(b, ContentBlock::ToolCall { name, .. } if matches!(name.as_str(), "read" | "write" | "edit"))
    });
    let entry = if r.len > SMALL_RECORD || need_args {
        entry(ix, file, i).map_err(|_| UNAVAILABLE)?
    } else {
        Arc::new(r.meta.clone())
    };
    let full = clean(&full);
    *truncated |= entry.body_ref.is_some();
    let text = if sensitive(&full) {
        WITHHELD.into()
    } else if entry.body_ref.is_none() {
        full
    } else if mixed {
        // Projected blocks do not carry visibility.
        String::new()
    } else {
        clean(
            &entry
                .content
                .iter()
                .filter_map(|b| match b {
                    ContentBlock::Text { text } => Some(text.as_str()),
                    _ => None,
                })
                .collect::<Vec<_>>()
                .join("\n"),
        )
    };
    let reason = guard.stop_reason.as_deref();
    let final_answer = matches!(reason, Some("stop" | "end"))
        && guard.end_turn != Some(false)
        && !entry
            .content
            .iter()
            .any(|b| matches!(b, ContentBlock::ToolCall { .. }));
    Ok(Some(Visible {
        entry,
        text,
        nested: guard.nested_calls.map_or_else(Vec::new, |n| n.calls),
        final_answer,
        interrupted: matches!(reason, Some("aborted" | "error" | "length")),
    }))
}

struct Rows {
    page: RecallPage,
    query: String,
    skip: usize,
    matched: usize,
    limit: usize,
    remaining: usize,
}
impl Rows {
    fn push(&mut self, id: &str, label: &str, text: &str, max: usize) {
        if text.trim().is_empty() || self.page.next_offset.is_some() {
            return;
        }
        let mut focus = 0;
        if !self.query.is_empty() {
            if let Some(pos) = text.to_lowercase().find(&self.query) {
                // `pos` is a byte offset in the folded text, NOT the original.
                let mut bytes = 0;
                for c in text.chars() {
                    bytes += c.to_lowercase().map(char::len_utf8).sum::<usize>();
                    if bytes > pos {
                        break;
                    }
                    focus += 1;
                }
            } else if !format!("[{id}] {label}")
                .to_lowercase()
                .contains(&self.query)
            {
                return;
            }
        }
        self.matched += 1;
        if self.matched <= self.skip {
            return;
        }
        let excerpt = excerpt(text, max, focus);
        let size = id.len() + label.len() + excerpt.chars().count() + 4;
        if self.page.rows.len() >= self.limit || size > self.remaining {
            self.page.next_offset = Some(self.matched - 1);
            return;
        }
        self.remaining -= size;
        self.page.rows.push(RecallRow {
            entry_id: id.to_owned(),
            label: label.to_owned(),
            text: excerpt,
        });
    }
}

fn outcome(status: Option<bool>) -> &'static str {
    match status {
        Some(true) => "error",
        Some(false) => "ok",
        None => "unknown",
    }
}

// Keep call order, even when parallel results arrive in reverse. Duplicate
// identities and results from later turns are not evidence of success.
#[derive(Default)]
struct Turn {
    files: Vec<RecallRow>,
    pending: HashMap<String, Option<usize>>,
    blocked: HashSet<String>,
    withheld: bool,
    overflow: bool,
}
impl Turn {
    fn finish(&mut self, rows: &mut Rows) {
        rows.page.truncated |= self.overflow;
        for row in self.files.drain(..) {
            rows.push(&row.entry_id, &row.label, &row.text, 800);
        }
        self.pending.clear();
        // Restricted IDs stay blocked even for late results in a later turn.
        self.withheld = false;
    }
    fn withhold(&mut self, meta: &Entry) {
        self.withheld = true;
        for b in &meta.content {
            if let ContentBlock::ToolCall { id, .. } = b {
                self.blocked.insert(id.clone());
            }
        }
    }
    fn file(&mut self, id: &str, name: &str, path: Option<&str>, label: String) -> Option<usize> {
        if !matches!(name, "read" | "write" | "edit") {
            return None;
        }
        let path = path?;
        if path.len() > 4096 || self.files.len() >= 2048 {
            self.overflow = true;
            return None;
        }
        let path = clean(path);
        if path.trim().is_empty() || private_path(&path) || sensitive(&path) {
            return None;
        }
        self.files.push(RecallRow {
            entry_id: id.into(),
            label,
            text: path,
        });
        Some(self.files.len() - 1)
    }
    fn assistant(&mut self, e: &Entry, view: &str, rows: &mut Rows) {
        for b in &e.content {
            let ContentBlock::ToolCall {
                id,
                name,
                arguments,
            } = b
            else {
                continue;
            };
            let path = if matches!(name.as_str(), "read" | "write" | "edit") {
                serde_json::from_str::<PathArgs>(arguments)
                    .ok()
                    .and_then(|p| p.path)
            } else {
                None
            };
            if restricted(name)
                || path.as_deref().is_some_and(private_path)
                || (name == "read" && path.is_none())
            {
                self.blocked.insert(id.clone());
                continue;
            }
            if view == "history" {
                rows.push(&e.id, "assistant call", name, 800);
            }
            if view == "files" && !id.is_empty() {
                let pos = self.file(&e.id, name, path.as_deref(), format!("{name} (attempted)"));
                self.pending
                    .entry(id.clone())
                    .and_modify(|p| *p = None)
                    .or_insert(pos);
            } else if view == "files" {
                self.file(&e.id, name, path.as_deref(), format!("{name} (attempted)"));
            }
        }
    }
    fn result(&mut self, visible: &Visible, view: &str, rows: &mut Rows) {
        let e = &visible.entry;
        let name = e.tool_name.as_deref().unwrap_or("tool");
        let id = e.tool_call_id.as_deref().unwrap_or_default();
        if self.withheld || self.blocked.contains(id) || restricted(name) {
            return;
        }
        let status = outcome(e.is_error);
        if view == "files" {
            if let Some(Some(pos)) = self.pending.get(id).copied() {
                let file = &mut self.files[pos];
                if file.label == format!("{name} (attempted)") {
                    file.label = format!("{name} → [{}] ({status})", e.id);
                    self.pending.remove(id);
                }
            }
            for call in &visible.nested {
                let path = call
                    .arguments
                    .as_ref()
                    .and_then(|args| args.path.as_deref());
                let status = match call.status.as_deref() {
                    Some("ok") => "ok",
                    Some("error") => "error",
                    _ => "attempted",
                };
                self.file(
                    &e.id,
                    &call.name,
                    path,
                    format!("nested {} ({status})", call.name),
                );
            }
        } else if matches!(view, "evidence" | "history")
            && !visible.nested.iter().any(|call| {
                restricted(&call.name)
                    || (call.name == "read"
                        && call
                            .arguments
                            .as_ref()
                            .and_then(|args| args.path.as_deref())
                            .is_none_or(private_path))
            })
        {
            rows.push(
                &e.id,
                &format!("{name} result ({status})"),
                &visible.text,
                800,
            );
        }
    }
}

fn summary(
    ix: &Index,
    file: &mut File,
    chain: &[usize],
    selection: &Selection,
    edited: &HashSet<&str>,
    rows: &mut Rows,
) -> Result<(), String> {
    if let Some(summary) = &selection.summary {
        if !edited.contains(selection.anchor.as_str()) {
            rows.push(&selection.anchor, "Recorded summary", summary, 800);
        }
        return Ok(());
    }
    // New user input, hidden output and interruptions invalidate a prior answer.
    // A tool-use message or prose without a stop marker is not a conclusion.
    let mut tool_after = false;
    for span in selection.spans.iter().rev() {
        for &i in chain[span.clone()].iter().rev() {
            let m = &ix.records[i].meta;
            if m.kind != "message" {
                continue;
            }
            match m.role.as_deref() {
                Some("user") => return Ok(()),
                Some("toolResult") => tool_after = true,
                Some("assistant") => {
                    if edited.contains(m.id.as_str()) {
                        return Ok(());
                    }
                    if let Some(message) = visible(ix, file, i, &mut rows.page.truncated)? {
                        let label = if selection.aborted || message.interrupted {
                            "Interrupted · progress only"
                        } else if message.final_answer && !tool_after {
                            "Final assistant answer"
                        } else {
                            "Progress only"
                        };
                        rows.push(&m.id, label, &message.text, 4000);
                    }
                    return Ok(());
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn transcript(
    ix: &Index,
    file: &mut File,
    chain: &[usize],
    selection: &Selection,
    edited: &HashSet<&str>,
    view: &str,
    rows: &mut Rows,
) -> Result<(), String> {
    let mut budget = SCAN_BUDGET;
    let mut count = 0;
    let mut turn = Turn::default();
    for span in &selection.spans {
        for &i in &chain[span.clone()] {
            let r = &ix.records[i];
            let m = &r.meta;
            let role = m.role.as_deref().unwrap_or_default();
            if m.kind != "message" || !matches!(role, "user" | "assistant" | "toolResult") {
                continue;
            }
            if role != "toolResult" {
                turn.finish(rows);
            }
            if rows.page.next_offset.is_some() {
                return Ok(());
            }
            if edited.contains(m.id.as_str()) {
                if role == "assistant" {
                    turn.withhold(m);
                }
                continue;
            }
            if (role == "user" && matches!(view, "files" | "evidence"))
                || (role == "toolResult" && view == "decisions")
            {
                continue;
            }
            count += 1;
            if count > 10_000 || (r.len <= MESSAGE_LIMIT && r.len > budget) {
                rows.page.truncated = true;
                turn.finish(rows);
                return Ok(());
            }
            if r.len <= MESSAGE_LIMIT {
                budget -= r.len;
            }
            let Some(message) = visible(ix, file, i, &mut rows.page.truncated)? else {
                if role == "assistant" {
                    turn.withhold(m);
                }
                continue;
            };
            if role == "toolResult" {
                turn.result(&message, view, rows);
            } else {
                if view == "history" {
                    rows.push(&m.id, role, &message.text, 800);
                }
                if view == "decisions" {
                    for line in message.text.lines().filter(|s| decision(s)) {
                        rows.push(&m.id, role, line.trim(), 800);
                    }
                } else if role == "assistant" {
                    turn.assistant(&message.entry, view, rows);
                }
            }
        }
        // Calls/results may not pair across the closed part of a reopened task.
        turn.finish(rows);
    }
    Ok(())
}

pub fn recall(path: &str, request: RecallRequest) -> Result<RecallPage, String> {
    let node = request.node_id.as_deref();
    let task = request.task_id.as_deref();
    if node.is_some() == task.is_some()
        || !node.or(task).is_some_and(valid_id)
        || (node.is_some() && request.parent_session_id.is_some())
    {
        return Err("Provide exactly one exact task or scope ID".into());
    }
    if task.is_some()
        && !request
            .parent_session_id
            .as_deref()
            .is_some_and(|id| valid_id(id) && id != request.session_id)
    {
        return Err(UNAVAILABLE.into());
    }
    let view = request.view.as_str();
    let query = request.query.as_deref().unwrap_or_default();
    let limit = request.limit.unwrap_or(10);
    if !matches!(
        view,
        "summary" | "history" | "evidence" | "decisions" | "files"
    ) || query.chars().count() > 200
        || !(1..=20).contains(&limit)
    {
        return Err("Invalid task view, query or limit".into());
    }
    with_branch(
        path,
        request.generation.as_deref(),
        request.branch_leaf_id.as_deref(),
        Some(&request.session_id),
        |ix, file, chain| {
            let (replay, mut selection) =
                markers(ix, file, chain, task, request.parent_session_id.as_deref())?;
            // A skipped marker could have been an end or a branch transition.
            // Don't authorize any messages across a boundary we couldn't check.
            if replay.truncated {
                return Err(UNAVAILABLE.into());
            }
            if let Some(id) = node {
                let &pos = replay.scopes.get(id).ok_or(UNAVAILABLE)?;
                let scope = &replay.nodes[pos];
                selection.spans = scope.spans.clone();
                selection.anchor = scope
                    .end_entry_id
                    .clone()
                    .unwrap_or_else(|| scope.start_entry_id.clone());
                selection.summary = scope.summary.clone();
            }
            if selection.spans.is_empty() {
                return Err(UNAVAILABLE.into());
            }
            // Apply the whole branch's edits BEFORE choosing spans. Withhold both
            // omissions and replacements; never display/search the stale original.
            let edited = edits(ix, chain)?;
            let mut rows = Rows {
                page: RecallPage {
                    session_id: ix.id.clone(),
                    generation: ix.generation.clone(),
                    rows: Vec::new(),
                    next_offset: None,
                    truncated: ix.incomplete,
                },
                query: query.to_lowercase(),
                skip: request.offset.unwrap_or(0),
                matched: 0,
                limit,
                remaining: 12_000,
            };
            if view == "summary" {
                summary(ix, file, chain, &selection, &edited, &mut rows)?;
            } else {
                transcript(ix, file, chain, &selection, &edited, view, &mut rows)?;
            }
            if serialized_size(&rows.page)? > MAX_BYTES {
                return Err("Task page exceeds byte budget".into());
            }
            Ok(rows.page)
        },
    )
}

#[cfg(test)]
#[path = "task_index_tests.rs"]
mod tests;

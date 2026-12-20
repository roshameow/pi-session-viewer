import { useMemo, type KeyboardEvent } from "react";
import { resolveWorker } from "../taskLinks";
import type { SessionMeta, TaskNode, TaskTreeData } from "../types";
import { useScopedState } from "./sidebarPaging";
import "./TaskWorkbench.css";

function workerStatus(worker?: SessionMeta) {
  if (!worker) return "Unknown";
  if (worker.interrupted) return "Interrupted";
  if (worker.sleeping) return "Sleeping";
  if (worker.running || worker.termAlive || (worker.rmuxPiAlive && !worker.rmuxDead)) return "Live";
  // A retained pane with no process identity is neither live nor proof of an exit.
  if (worker.inRmux && !worker.rmuxDead && worker.rmuxPiAlive == null) return "Unknown";
  return "Ended";
}

export function TaskMeta({ node, worker }: { node: TaskNode; worker?: SessionMeta }) {
  const delegated = node.kind === "worker";
  const status = delegated ? workerStatus(worker)
    : node.status === "active" ? "Active" : node.status === "open" ? "Open" : "Closed";
  const context = node.context ?? (worker?.fork ? "fork" : null);
  return (
    <span className="task-meta">
      <span className="task-state" data-state={status}>{status}</span>
      {delegated && context && <span className="task-context" title={context === "fork"
        ? `Forked context${worker?.fork ? ` from ${worker.fork.sourceSessionId}` : ""}`
        : "Clean context"}>{context === "fork" ? "Fork" : "Clean"}</span>}
      <span className="task-kind">{delegated ? node.agent || "Worker" : "Local scope"}</span>
    </span>
  );
}

type Row = {
  node: TaskNode;
  level: number;
  position: number;
  siblings: number;
  children: number;
  guides: boolean[];
};

// Group in transcript order. Only the last few connector columns take up
// sidebar space, even for very deep branches; keyboard/ARIA depth stays exact.
function visibleRows(nodes: TaskNode[], collapsed: Set<string>) {
  const ids = new Set(nodes.map(node => node.id));
  const groups = new Map<string | null, TaskNode[]>();
  for (const node of nodes) {
    const parent = node.parentId && ids.has(node.parentId) ? node.parentId : null;
    if (!groups.has(parent)) groups.set(parent, []);
    groups.get(parent)!.push(node);
  }
  const stack: Row[] = [];
  function pushChildren(parent: string | null, level: number, guides: boolean[]) {
    const group = groups.get(parent) ?? [];
    for (let i = group.length - 1; i >= 0; i--) {
      const node = group[i];
      stack.push({ node, level, position: i + 1, siblings: group.length,
        children: groups.get(node.id)?.length ?? 0,
        guides: parent === null ? [] : [...guides, i + 1 < group.length].slice(-3) });
    }
  }
  const rows: Row[] = [];
  pushChildren(null, 1, []);
  while (stack.length) {
    const row = stack.pop()!;
    if (!ids.delete(row.node.id)) continue;
    rows.push(row);
    if (row.children && !collapsed.has(row.node.id)) {
      pushChildren(row.node.id, row.level + 1, row.guides);
    }
  }
  return rows;
}

export function TaskTree({ tree, sessions, selectedId, onSelect }: {
  tree: TaskTreeData;
  sessions: SessionMeta[];
  selectedId: string | null;
  onSelect: (node: TaskNode) => void;
}) {
  const [collapsed, setCollapsed] = useScopedState(tree.sessionId, () => new Set<string>());
  const [focusedId, setFocusedId] = useScopedState<string | null>(tree.sessionId, () => null);
  const rows = useMemo(() => visibleRows(tree.nodes, collapsed), [tree.nodes, collapsed]);
  const workers = useMemo(() => {
    const links = new Map<string, SessionMeta | undefined>();
    for (const node of tree.nodes) {
      if (node.kind === "worker") links.set(node.id, resolveWorker(sessions, tree.sessionId, node.taskId));
    }
    return links;
  }, [tree.nodes, tree.sessionId, sessions]);
  const tabStop = [focusedId, selectedId, tree.activeId].find(id => rows.some(row => row.node.id === id))
    ?? rows[0]?.node.id;
  const branches = rows.filter(row => row.children);
  const canExpand = branches.some(row => collapsed.has(row.node.id));

  function toggle(id: string) {
    setCollapsed(previous => {
      const next = new Set(previous);
      if (!next.delete(id)) next.add(id);
      return next;
    });
  }

  // Moving focus must not issue recall requests. Native Enter/Space selects.
  function navigate(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    if (event.altKey || event.ctrlKey || event.metaKey) return;
    const { node, children } = rows[index];
    let target = index;
    switch (event.key) {
      case "Home": target = 0; break;
      case "End": target = rows.length - 1; break;
      case "ArrowDown": target++; break;
      case "ArrowUp": target--; break;
      case "ArrowRight":
        if (children && collapsed.has(node.id)) toggle(node.id);
        else if (children) target++;
        break;
      case "ArrowLeft":
        if (children && !collapsed.has(node.id)) toggle(node.id);
        else target = rows.findIndex(row => row.node.id === node.parentId);
        break;
      default: return;
    }
    event.preventDefault();
    if (target !== index) {
      const items = event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>('[role="treeitem"]');
      items?.[target]?.focus();
    }
  }

  return (
    <section className="task-tree">
      <div className="task-tree-head">
        <strong>Task tree</strong>
        <span className="task-tree-count">{tree.nodes.length}{tree.truncated && "+"}</span>
        {branches.length > 0 && <button type="button" onClick={() =>
          setCollapsed(new Set(canExpand ? [] : branches.map(row => row.node.id)))}>
          {canExpand ? "Expand all" : "Collapse all"}
        </button>}
      </div>
      {tree.truncated && <div className="task-tree-note" role="status">Partial tree · some tasks may be missing</div>}
      {!rows.length ? <div className="task-tree-empty">
        {tree.truncated ? "No tasks in this partial tree" : "No tasks on this branch"}
      </div> : (
        <div className="task-tree-rows" role="tree" aria-label="Task tree">
          {rows.map(({ node, level, position, siblings, children, guides }, index) => {
            const expanded = children ? !collapsed.has(node.id) : undefined;
            const title = node.title || node.agent || node.id;
            return (
              <button key={node.id} type="button" role="treeitem" className="task-tree-row"
                aria-level={level} aria-posinset={position} aria-setsize={siblings}
                aria-selected={node.id === selectedId} aria-expanded={expanded}
                aria-current={node.id === tree.activeId ? "step" : undefined}
                tabIndex={node.id === tabStop ? 0 : -1}
                title={`${title}\n${node.kind === "worker" ? "Worker" : "Scope"} · ${node.taskId || node.id}`}
                onFocus={() => setFocusedId(node.id)} onKeyDown={event => navigate(event, index)}
                onClick={() => { setFocusedId(node.id); onSelect(node); }}>
                {guides.map((continues, i) => <span key={i} aria-hidden="true"
                  className={`task-guide${continues ? " continues" : ""}${i === guides.length - 1 ? " elbow" : ""}`} />)}
                <span className="task-tree-mark" aria-hidden="true"
                  title={children ? `${expanded ? "Collapse" : "Expand"} ${title}` : undefined}
                  onClick={children ? event => {
                    event.stopPropagation();
                    event.currentTarget.parentElement?.focus();
                    toggle(node.id);
                  } : undefined}>
                  {children ? <span className="task-chevron" /> : node.kind === "worker" ? (
                    <svg width="14" height="14" viewBox="0 0 16 16" fill="none" stroke="currentColor" strokeWidth="1.5">
                      <circle cx="4" cy="4" r="2" /><circle cx="12" cy="12" r="2" />
                      <path d="M4 6v3a3 3 0 0 0 3 3h3" />
                    </svg>
                  ) : <span className="task-scope-icon" />}
                </span>
                <span className="task-tree-label">
                  <span className="task-tree-title" dir="auto">{title}</span>
                  <TaskMeta node={node} worker={workers.get(node.id)} />
                </span>
                {expanded === false && <span className="task-tree-count" title="Direct children">{children}</span>}
              </button>
            );
          })}
        </div>
      )}
    </section>
  );
}

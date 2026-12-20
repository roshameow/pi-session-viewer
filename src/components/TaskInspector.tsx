import React, { useEffect, useRef, useState, type KeyboardEvent } from "react";
import type { RecallOptions, RecallPage, SessionMeta, TaskNode } from "../types";
import { TaskMeta } from "./TaskTree";
import "./TaskWorkbench.css";

type InspectorProps = {
  node: TaskNode;
  worker?: SessionMeta;
  workerFor: (taskId?: string) => SessionMeta | undefined;
  load: (params: RecallOptions) => Promise<RecallPage>;
  onJump: (entryId: string, taskId?: string) => void;
  onOpenWorker?: (taskId?: string) => void;
  onClose: () => void;
};

const views = ["summary", "history", "decisions", "files", "evidence"] as const;
type Selection = {
  view: RecallOptions["view"];
  taskId?: string;
  query: string;
  offsets: number[];
  generation?: string;
};

export function TaskInspector(props: InspectorProps) {
  // Clear the whole selection, including pending reads, before painting a new target.
  const { node, worker } = props;
  const target = JSON.stringify([node.kind, node.id, node.startEntryId, node.taskId, worker?.id, worker?.path]);
  return <Inspector key={target} {...props} />;
}

function Inspector({ node, worker, workerFor, load, onJump, onOpenWorker, onClose }: InspectorProps) {
  const id = React.useId();
  const disclosure = useRef<HTMLButtonElement>(null);
  const [expanded, setExpanded] = useState(true);
  const [draft, setDraft] = useState("");
  const delegated = node.kind === "worker";
  const attempts = [...new Set([...(node.attempts ?? []), node.taskId].filter((v): v is string => !!v))];
  const [selection, setSelection] = useState<Selection>({
    view: "summary", taskId: delegated ? node.taskId ?? undefined : undefined, query: "", offsets: [0],
  });
  const { view, taskId, query, offsets } = selection;
  const offset = offsets[offsets.length - 1];
  const earlierAttempt = delegated && taskId !== node.taskId;
  const target = workerFor(taskId);
  const linked = !delegated || !!target;
  const identity = JSON.stringify([target?.path, target?.id]);
  const [result, setResult] = useState<{ selection: Selection; identity: string; page?: RecallPage; error?: string }>();

  // Live session updates can replace the callback without changing the target.
  // Read only on selection, paging, submitted search or explicit refresh/retry.
  const loader = useRef(load);
  useEffect(() => { loader.current = load; }, [load]);
  useEffect(() => {
    if (!linked) return;
    let cancelled = false;
    async function read() {
      // A StrictMode mount immediately cleaned up needn't start an extra read.
      await Promise.resolve();
      if (cancelled) return;
      try {
        const page = await loader.current({ view, offset, limit: 10, generation: selection.generation,
          ...(query && { query }), ...(taskId && { taskId }) });
        if (!cancelled) setResult({ selection, identity, page });
      } catch (error) {
        if (!cancelled) setResult({ selection, identity, error: error instanceof Error ? error.message : String(error) });
      }
    }
    void read();
    return () => { cancelled = true; };
  }, [linked, identity, selection, view, offset, query, taskId]);

  const current = result?.selection === selection && result.identity === identity ? result : undefined;
  const busy = linked && !current;
  const page = current?.page;
  const next = page?.nextOffset;
  const hasNext = next != null && next > offset;
  const title = node.title || node.agent || node.id;

  function search(value: string) {
    setDraft(value);
    if (query !== value) setSelection({ view, taskId, query: value, offsets: [0] });
  }

  // Manual activation: arrowing through tabs never starts an expensive read.
  function navigateTabs(event: KeyboardEvent<HTMLButtonElement>, index: number) {
    let target: number;
    switch (event.key) {
      case "Home": target = 0; break;
      case "End": target = views.length - 1; break;
      case "ArrowLeft": target = (index + views.length - 1) % views.length; break;
      case "ArrowRight": target = (index + 1) % views.length; break;
      default: return;
    }
    event.preventDefault();
    event.currentTarget.parentElement?.querySelectorAll<HTMLButtonElement>('[role="tab"]')[target]?.focus();
  }

  return (
    <section className="task-inspector" aria-label="Task inspector" onKeyDown={event => {
      if (event.key !== "Escape" || event.nativeEvent.isComposing) return;
      event.stopPropagation();
      if (expanded) {
        setExpanded(false);
        disclosure.current?.focus();
      } else onClose();
    }}>
      <div className="task-inspector-head">
        <button type="button" className="task-disclosure" ref={disclosure} aria-expanded={expanded}
          title={title} aria-label={`${expanded ? "Collapse" : "Expand"} task inspector: ${title}`}
          onClick={() => setExpanded(!expanded)}>
          <span className="task-chevron" aria-hidden="true" />
          <strong dir="auto">{title}</strong>
        </button>
        {earlierAttempt ? <span className="task-meta">Earlier attempt</span> :
          <TaskMeta node={node} worker={worker} />}
        <button type="button" className="task-close" aria-label="Close task inspector" title="Close task inspector"
          onClick={onClose}>×</button>
      </div>
      {expanded && <>
        <div className="task-inspector-context">
          {delegated && attempts.length > 1 ? (
            <select aria-label="Worker attempt" title={taskId} value={taskId}
              onKeyDown={event => { if (event.key === "Escape") event.stopPropagation(); }}
              onChange={event => setSelection({ view, query, taskId: event.target.value, offsets: [0] })}>
              {attempts.map((attempt, index) => <option key={attempt} value={attempt}>
                {attempt === node.taskId ? "Latest" : `Attempt ${index + 1}`} · {attempt}
              </option>)}
            </select>
          ) : <code title={taskId || node.id}>{taskId || node.id}</code>}
          {/* Delegation belongs to the owner; only worker excerpts use the attempt ID. */}
          {!earlierAttempt && node.startEntryId && <button type="button" title={`Jump to ${node.startEntryId}`}
            onClick={() => onJump(node.startEntryId)}>{delegated ? "Delegation" : "Start"} ↗</button>}
          {!earlierAttempt && node.endEntryId && node.endEntryId !== node.startEntryId && <button type="button"
            title={`Jump to ${node.endEntryId}`} onClick={() => onJump(node.endEntryId!)}>End ↗</button>}
          {delegated && linked && onOpenWorker && <button type="button" className="task-open-worker"
            onClick={() => onOpenWorker(taskId)}>Open worker ↗</button>}
        </div>
        {!linked ? (
          <div className="task-results">
            <div className="task-message" role="status">No linked worker session. Worker history is unavailable.</div>
          </div>
        ) : <>
          <div className="task-inspector-tools">
            <div role="tablist" aria-label="Task recall" className="task-tabs">
              {views.map((name, index) => (
                <button type="button" key={name} id={`${id}-${name}`} role="tab" aria-selected={view === name}
                  tabIndex={view === name ? 0 : -1} aria-controls={`${id}-results`}
                  onKeyDown={event => navigateTabs(event, index)} onClick={() => {
                    if (name === view) return;
                    setDraft("");
                    setSelection({ view: name, taskId, query: "", offsets: [0] });
                  }}>{name[0].toUpperCase() + name.slice(1)}</button>
              ))}
            </div>
            {view !== "summary" && <form className="task-search" role="search" onSubmit={event => {
              event.preventDefault();
              search(draft);
            }}>
              <input type="search" placeholder="Find literal text…" aria-label="Find literal text in task excerpts"
                value={draft} maxLength={200} onChange={event => setDraft(event.target.value)}
                onKeyDown={event => {
                  if (event.key === "Escape" && !event.nativeEvent.isComposing && (draft || query)) {
                    event.stopPropagation();
                    search("");
                  }
                }} />
              {query && <button type="button" title={`Clear filter: ${query}`} onClick={() => search("")}>Clear</button>}
              <button type="submit" disabled={draft === query}>Find</button>
            </form>}
            <button type="button" className="task-refresh" title="Refresh excerpts" aria-label="Refresh excerpts"
              disabled={busy} onClick={() => setSelection({ view, query, taskId, offsets: [0] })}>↻</button>
          </div>
          <div key={JSON.stringify([view, taskId, query, offset])} className="task-results"
            id={`${id}-results`} role="tabpanel" aria-labelledby={`${id}-${view}`}
            tabIndex={0} aria-busy={busy}>
            {busy && <div className="task-message" role="status">Loading {view}…</div>}
            {current?.error !== undefined && <div className="task-message task-failure" role="alert">
              <span>Could not load {view}: {current.error}</span>
              <button type="button" onClick={() => setSelection({ ...selection })}>Retry</button>
            </div>}
            {/* An empty page may reflect a context edit: never fall back to node.summary. */}
            {page && !page.rows.length && <div className="task-message" role="status">
              {query ? "No matching excerpts." : `No ${view} available for this task.`}
            </div>}
            {page?.rows.map((row, index) => (
              <article className="task-excerpt" key={`${offset + index}:${row.entryId}`}>
                <div className="task-excerpt-head">
                  <strong dir="auto">{row.label}</strong>
                  {row.entryId && <button type="button" title={`Jump to entry ${row.entryId}`}
                    onClick={() => delegated ? onJump(row.entryId, taskId) : onJump(row.entryId)}>
                    {row.entryId} ↗
                  </button>}
                </div>
                <pre>{row.text}</pre>
              </article>
            ))}
          </div>
          {(hasNext || offsets.length > 1 || page?.truncated || query) && <div className="task-pages">
            <span className="task-page-status" role="status">
              Page {offsets.length}{page?.truncated && <span title="Results may be incomplete"> · Truncated</span>}
            </span>
            {query && <span className="task-query" title={query}>Matching “{query}”</span>}
            {(hasNext || offsets.length > 1) && <>
              <button type="button" disabled={busy || offsets.length === 1}
                onClick={() => setSelection({ ...selection, offsets: offsets.slice(0, -1) })}>Previous</button>
              <button type="button" disabled={!hasNext}
                onClick={() => { if (hasNext) setSelection({ ...selection, generation: page?.generation, offsets: [...offsets, next] }); }}>Next</button>
            </>}
          </div>}
        </>}
      </>}
    </section>
  );
}

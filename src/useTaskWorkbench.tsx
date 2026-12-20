import { useCallback, useEffect, useMemo, useState } from "react";
import type { api } from "./api";
import type { DetailPage, RecallOptions, SessionMeta, TaskNode, TaskTreeData } from "./types";
import { resolveSession, resolveWorker } from "./taskLinks";
import { TaskTree } from "./components/TaskTree";
import { TaskInspector } from "./components/TaskInspector";

type TaskClient = Pick<typeof api, "sessionTaskTree" | "sessionTaskRecall">;
type Result = { key: string; tree?: TaskTreeData; error?: string };

// The panel is a projection of one validated inventory row and one *committed*
// history page. Neither a pending search nor prepending pages changes its scope.
export function useTaskWorkbench({
  client, epoch, detail, sessions, valid, open, jump,
}: {
  client: TaskClient;
  epoch: number;
  detail: { id: string; path: string; page?: Pick<DetailPage, "generation" | "branchLeafId"> } | null;
  sessions: SessionMeta[];
  valid: (path: string) => boolean;
  open: (row: SessionMeta, entryId?: string) => void;
  jump: (entryId: string) => void;
}) {
  const path = detail?.path;
  const sessionId = detail?.id;
  const generation = detail?.page?.generation;
  const branchLeafId = detail?.page?.branchLeafId ?? undefined;
  const row = sessionId ? resolveSession(sessions, sessionId) : undefined;
  const enabled = !!(row && path && path === row.path && generation && valid(path));
  const [activeEpoch, setActiveEpoch] = useState<number | null>(null);
  const shown = enabled && activeEpoch === epoch;
  const [selection, select] = useState<{ branch: string; id: string } | null>(null);
  const [result, setResult] = useState<Result>();
  const [attempt, retry] = useState(0);
  const branch = JSON.stringify([epoch, sessionId, path, branchLeafId]);
  const key = JSON.stringify([branch, generation, attempt]);
  const owner = useMemo(() => shown && path && generation ? { path, generation, branchLeafId } : null,
    [shown, path, generation, branchLeafId]);
  const toggle = useCallback((show: boolean) => {
    setActiveEpoch(show ? epoch : null);
    if (!show) { select(null); setResult(undefined); }
  }, [epoch]);

  useEffect(() => {
    if (!owner || !valid(owner.path)) return;
    let current = true;
    client.sessionTaskTree(owner).then(tree => {
      if (!current || !valid(owner.path)) return;
      if (tree.generation !== owner.generation || tree.sessionId !== sessionId) {
        throw new Error("Session changed. Refresh history before opening tasks.");
      }
      setResult({ key, tree });
    }).catch(error => {
      if (current && valid(owner.path)) setResult({ key, error: String(error) });
    });
    return () => { current = false; };
  }, [client, key, owner, valid, sessionId]);

  const ready = shown && key === result?.key ? result : undefined;
  const tree = ready?.tree;
  const node = selection?.branch === branch ? tree?.nodes.find(n => n.id === selection.id) : undefined;
  const workerFor = useCallback((id?: string) => {
    if (node?.kind !== "worker" || !tree || (id && id !== node.taskId && !node.attempts?.includes(id))) return;
    return resolveWorker(sessions, tree.sessionId, id ?? node.taskId);
  }, [node, tree, sessions]);
  const worker = workerFor();
  const load = useCallback(async ({ taskId, ...options }: RecallOptions) => {
    if (!owner || !tree || !node || !valid(owner.path)) throw new Error("Task selection changed");
    const target = workerFor(taskId);
    if (node.kind === "worker" && (!target || !valid(target.path))) {
      throw new Error("No unique worker session for this attempt in the current project.");
    }
    const targetPath = target?.path ?? owner.path;
    const request = target ? {
      ...options, taskId: taskId ?? node.taskId!, sessionId: target.id, parentSessionId: tree.sessionId,
    } : {
      ...options, nodeId: node.id, sessionId: tree.sessionId, generation: owner.generation, branchLeafId: owner.branchLeafId,
    };
    const page = await client.sessionTaskRecall(targetPath, request, target ? owner : undefined);
    if (!valid(owner.path) || !valid(targetPath) || page.sessionId !== request.sessionId ||
        (request.generation && page.generation !== request.generation)) throw new Error("Task history changed");
    return page;
  }, [client, owner, tree, node, workerFor, valid]);

  const taskPanel = shown && row && (
    <>
      <div className="task-owner">
        <div>{row.name || row.firstMessage || row.id}</div>
        <span>{branchLeafId ? "Branch · " + branchLeafId : "Current branch"}</span>
        <button type="button" onClick={() => retry(v => v + 1)} aria-label="Reload task tree">Refresh</button>
      </div>
      {tree ? <TaskTree key={branch} tree={tree} sessions={sessions} selectedId={node?.id ?? null}
        onSelect={(n: TaskNode) => select({ branch, id: n.id })} />
        : <div className="empty" role="status">{ready?.error ?? "Reading task tree…"}</div>}
    </>
  );
  const inspector = node && (
    <TaskInspector key={JSON.stringify([branch, node.id])} node={node} worker={worker} workerFor={workerFor} load={load}
      onClose={() => select(null)}
      onOpenWorker={id => { const target = workerFor(id); if (target) open(target); }}
      onJump={(entryId: string, id?: string) => {
        if (!owner || !valid(owner.path)) return;
        if (node.kind === "scope" || (!id && node.startEntryId === entryId)) return jump(entryId);
        const target = workerFor(id);
        if (target) open(target, entryId);
      }} />
  );
  return { taskPanel, onTasksChange: enabled ? toggle : undefined, inspector };
}

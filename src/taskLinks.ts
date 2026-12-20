import type { ForkInfo, SessionMeta } from "./types";

// Logs store task IDs as suffixes; tree and fork events use full IDs. Never
// follow paths printed inside JSONL. Ambiguous IDs must stay unlinked.
function taskKey(value: string) {
  return value.replace(/^task-/, "");
}

type Lookup = Map<string, SessionMeta | null>;
const cache = new WeakMap<SessionMeta[], { byId: Lookup; workers: Lookup }>();

function add(map: Lookup, key: string, row: SessionMeta) {
  map.set(key, map.has(key) && map.get(key) !== row ? null : row);
}

function inventory(sessions: SessionMeta[]) {
  const known = cache.get(sessions);
  if (known) return known;
  const byId: Lookup = new Map(), workers: Lookup = new Map();
  for (const row of sessions) {
    if (row.engine === "agy" || row.engine === "kiro" || /subagent-task-[^/\\]*\.jsonl$/.test(row.path)) continue;
    add(byId, row.id, row);
    if (!row.isSubagent || !row.parentSessionId || row.parentSessionId === row.id) continue;
    for (const task of [row.taskId, row.fork?.taskId, ...(row.taskIds ?? [])]) {
      if (task) add(workers, taskKey(task), row);
    }
  }
  const index = { byId, workers };
  cache.set(sessions, index);
  return index;
}

export function resolveSession(sessions: SessionMeta[], id: string) {
  return inventory(sessions).byId.get(id) ?? undefined;
}

export function resolveWorker(sessions: SessionMeta[], ownerSessionId: string, taskId?: string | null) {
  if (!taskId) return;
  const { byId, workers } = inventory(sessions);
  const row = workers.get(taskKey(taskId));
  const parent = byId.get(ownerSessionId);
  return row && parent && row.parentSessionId === ownerSessionId &&
    row.parentSessionPath === parent.path && byId.get(row.id) === row ? row : undefined;
}

export function resolveForkSource(sessions: SessionMeta[], fork: ForkInfo) {
  const source = fork.sourceTaskId
    ? resolveWorker(sessions, fork.parentSessionId, fork.sourceTaskId)
    : resolveSession(sessions, fork.parentSessionId);
  return source?.id === fork.sourceSessionId ? source : undefined;
}

// Shared types mirroring the Rust backend (serde camelCase).

export interface AuthorizedDirectory {
  id: string;
  name: string;
  path: string;
  createdAt: number; // epoch milliseconds (data-access receipt)
}

export interface AuthorizedDirectoryEntry {
  name: string;
  relativePath: string;
  isDirectory: boolean;
  size: number;
}

export interface AuthorizedDirectoryPage {
  relativePath: string;
  entries: AuthorizedDirectoryEntry[];
  hasMore: boolean;
}

export interface ImportedDataFile {
  id: string;
  path: string; // private app-storage copy, not the protected source
  name: string;
  size: number;
  sourcePath: string;
}

export interface Project {
  key: string;
  cwd: string;
  sessionCount: number;
  subagentCount: number;
  updatedAt: number;
  runningCount: number;
  rmuxCount: number;
  termCount: number;
}

export interface ForkInfo {
  taskId: string;
  parentSessionId: string;
  sourceSessionId: string;
  sourceEntryId?: string | null;
  sourceTaskId?: string | null;
  inheritedEntryCount: number;
}

export interface TaskNode {
  id: string;
  parentId: string | null;
  kind: "scope" | "worker";
  title: string;
  status: "active" | "open" | "closed" | "delegated";
  summary?: string | null;
  startEntryId: string;
  endEntryId?: string | null;
  taskId?: string | null;
  agent?: string | null;
  context?: "fork" | "clean" | null;
  attempts?: string[];
}

export interface TaskTreeData {
  sessionId: string;
  generation: string;
  activeId: string | null;
  truncated: boolean;
  nodes: TaskNode[];
}

export interface TaskOwner {
  path: string;
  generation: string;
  branchLeafId?: string;
}

export interface RecallOptions {
  generation?: string;
  view: "summary" | "history" | "files" | "decisions" | "evidence";
  offset?: number;
  limit?: number;
  query?: string;
  taskId?: string;
}

export interface RecallRequest extends RecallOptions {
  sessionId: string;
  branchLeafId?: string;
  nodeId?: string;
  parentSessionId?: string;
}

export interface RecallPage {
  sessionId: string;
  generation: string;
  rows: { entryId: string; label: string; text: string }[];
  nextOffset: number | null;
  truncated: boolean;
}

export interface SessionMeta {
  path: string;
  id: string;
  cwd: string;
  name: string | null;
  firstMessage: string | null;
  lastMessage: string | null;
  createdIso: string;
  createdAt: number;
  updatedAt: number;
  model: string | null;
  isSubagent: boolean;
  taskId: string | null;
  taskIds?: string[];
  fork?: ForkInfo | null;
  parentSessionId: string | null;
  parentSessionPath: string | null;
  messageCount: number;
  running: boolean;
  sleeping: boolean;
  interrupted: boolean;
  inRmux: boolean;
  rmuxTarget: string | null;
  rmuxAttached: boolean;
  rmuxDead: boolean;
  rmuxPiAlive?: boolean | null; // null = location only; process identity unknown
  termAlive: boolean;
  size: number;
  engine?: string | null;
}

export type ContentBlock =
  | { kind: "text"; text: string }
  | { kind: "thinking"; thinking: string }
  | { kind: "toolCall"; id: string; name: string; arguments: string }
  | { kind: "bash"; command: string; output: string; exitCode: number | null; truncated: boolean }
  | { kind: "image"; mimeType: string };

export interface Entry {
  kind: string;
  id: string;
  parentId: string | null;
  ts: string | null;
  role: string | null;
  content: ContentBlock[];
  model: string | null;
  toolName: string | null;
  toolCallId: string | null;
  isError: boolean | null;
  summary: string | null;
  name: string | null;
  label: string | null;
  labeled?: boolean;
  bodyRef?: { generation: string; entryId: string; byteLength: number; recordOffset: number; preview: boolean };
}

export interface Stats {
  firstRequest?: { input: number; cacheRead: number; cacheWrite: number } | null;
  tokenCount: number;
  messageCount: number;
  model: string | null;
  provider: string | null;
  thinkingLevel: string | null;
  contextTokens: number | null;
  contextLimit: number | null;
  costTotal: number;
}

export interface DetailPageRequest {
  cursor?: string;
  limit?: number;
  maxBytes?: number;
  query?: string;
  filter?: "default" | "all" | "user-only" | "no-tools" | "labeled-only";
  entryId?: string;
  branchLeafId?: string;
  includeInherited?: boolean;
}

export interface DetailPage {
  generation: string;
  previousCursor: string | null;
  totalEntries: number;
  branchEntries: number;
  branchLeafId?: string | null;
  inheritedEntries?: number;
  inheritedReturned?: number;
  inheritedIncluded?: boolean;
  inheritedLeafId?: string | null;
  matchedEntries: number;
  returnedEntries: number;
  hasMore: boolean;
  incompleteTail: boolean;
  malformedLines: number;
  counters: { messages: number; user: number; assistant: number; toolResult: number; labeled: number };
  toolPairs: { toolCallId: string; callEntryId: string; resultEntryId: string }[];
  payloadBytes: number;
}

export interface EntryBodyChunk {
  generation: string;
  entryId: string;
  recordOffset: number;
  offset: number;
  nextOffset: number | null;
  totalBytes: number;
  data: string;
  encoding: "utf8-jsonl";
  complete: boolean;
}

export interface SessionDetail {
  id: string;
  cwd: string;
  createdIso: string;
  path: string;
  engine?: string | null;
  taskId: string | null;
  fork?: ForkInfo | null;
  stats: Stats;
  entries: Entry[];
  active: number[];
  page?: DetailPage;
  size: number;
  updatedAt: number;
}

export interface RunningSession {
  path: string;
  title: string;
  isSubagent: boolean;
  taskId: string | null;
  projectKey: string;
}

export interface McpServer {
  name: string;
  command: string;
  args: string[];
  env: string[];
  enabled: boolean | null;
  socket: string | null;
  url: string | null;
  source: string;
  configPath?: string;
  dialect?: string;
  disabled?: boolean | null;
  exposure?: string | null;
  toolExposure?: Record<string, string>;
  directTools?: unknown;
}

export interface AgentInfo {
  name: string;
  description: string;
  tools: string | null;
  file: string;
  source: string;
}

export interface SkillInfo {
  name: string;
  description: string;
  source: string;
  file: string;
}

export interface SkillDocument {
  file: string;
  content: string;
}

export interface ConfigView {
  mcp: McpServer[];
  agents: AgentInfo[];
  skills: SkillInfo[];
  host?: string | null;
  notes?: string[];
}

// --- pi `--mode json` wire events (subset we render) ---

export interface PiEvent {
  type: string;
  [key: string]: unknown;
}

// ready is the last completed full sync, not live/atomic telemetry.
export interface RemoteSyncStatus {
  host: string;
  phase: "idle" | "syncing-history" | "capturing-snapshots" | "ready" | "error";
  lastSuccessAt: number | null; // epoch seconds, like SessionMeta.updatedAt
  error: string | null;
  usableCache: boolean;
}

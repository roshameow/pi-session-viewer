import React, { useEffect, useMemo, useRef, useState } from "react";
import type { Project, SessionMeta } from "../types";
import { SESSION_PAGE_SIZE, sessionPage, useScopedState } from "./sidebarPaging";

const MIN_SIDEBAR = 200;
const MAX_SIDEBAR = 640;

function relTime(epochSec: number): string {
  if (!epochSec) return "";
  const diff = Date.now() / 1000 - epochSec;
  if (diff < 60) return "just now";
  if (diff < 3600) return `${Math.floor(diff / 60)}m ago`;
  if (diff < 86400) return `${Math.floor(diff / 3600)}h ago`;
  if (diff < 86400 * 30) return `${Math.floor(diff / 86400)}d ago`;
  return new Date(epochSec * 1000).toLocaleDateString();
}

async function copyText(text: string) {
  try {
    await navigator.clipboard.writeText(text);
  } catch {
    /* clipboard may be unavailable */
  }
}

function projectName(cwd: string): string {
  const parts = cwd.split("/").filter(Boolean);
  return parts.length ? parts[parts.length - 1] : cwd;
}

function SessionItem({
  s,
  depth,
  selected,
  onSelect,
  onContextMenu,
  runningSubs = 0,
  sleepingSubs = 0,
  interruptedSubs = 0,
  justFinished = false,
  hasSubs = false,
  subsCollapsed = false,
  onToggleSubs,
}: {
  s: SessionMeta;
  depth: number;
  selected: boolean;
  onSelect: (s: SessionMeta) => void;
  onContextMenu?: (s: SessionMeta, x: number, y: number) => void;
  runningSubs?: number;
  sleepingSubs?: number;
  interruptedSubs?: number;
  justFinished?: boolean;
  hasSubs?: boolean;
  subsCollapsed?: boolean;
  onToggleSubs?: () => void;
}) {
  const title = s.name || s.firstMessage || s.fork?.taskId || "(empty)";
  const status: "running" | "sleeping" | "interrupted" | "finished" = s.running
    ? "running"
    : s.isSubagent
      ? s.sleeping
        ? "sleeping"
        : s.interrupted
          ? "interrupted"
          : "finished"
      : "finished";
  const statusClass = s.running ? "status-running" : "";
  return (
    <button
      className={`session-item ${selected ? "selected" : ""} ${s.isSubagent ? "sub" : "main"} ${statusClass}`}
      style={{ paddingLeft: 8 + depth * 14 }}
      onClick={() => onSelect(s)}
      onContextMenu={(e) => {
        e.preventDefault();
        onContextMenu?.(s, e.clientX, e.clientY);
      }}
      onKeyDown={(e) => {
        if (!onContextMenu || !(e.key === "ContextMenu" || (e.shiftKey && e.key === "F10"))) return;
        e.preventDefault();
        const rect = e.currentTarget.getBoundingClientRect();
        onContextMenu(s, rect.left, rect.bottom);
      }}
      title={s.engine === "kiro" ? `Kiro CLI · read-only\n${s.cwd}\n${s.id}` : `${s.cwd}\n${s.path}\n${
        s.running
          ? s.inRmux
            ? `⛭ in rmux: ${s.rmuxTarget ?? ""} (closable tab)`
            : s.engine === "agy" && !s.termAlive
              ? "active; runtime location unknown"
              : "in terminal window"
          : "not running"
      }\n(right-click for options)`}
    >
      <div className="session-item-line1">
        <span className="session-title">{title}</span>
        {s.fork && <span className="runtime-chip fork-chip" title={`Inherited from ${s.fork.sourceSessionId} · ${s.fork.inheritedEntryCount} entries`}>Fork</span>}
        {s.engine === "agy" && <span className="engine-chip agy" title="Antigravity session">agy</span>}
        {s.engine === "kiro" && <span className="engine-chip kiro" title="Kiro CLI session · read-only">kiro</span>}
      </div>
      <div className="session-item-line2">
        <span className="session-time">{relTime(s.updatedAt)}</span>
        {(s.inRmux || s.termAlive || (s.running && s.engine !== "agy")) && (
          <span
            className={`runtime-chip ${s.inRmux ? "rmux" : "term"} ${
              s.inRmux ? (s.rmuxDead || s.rmuxPiAlive === false ? "dead" : s.rmuxPiAlive === null ? "unknown" : s.rmuxAttached ? "attached" : "detached") : ""
            }`}
            title={
              s.inRmux
                ? s.rmuxDead
                  ? `rmux · pane exited; retained historical location · id: ${s.id}`
                  : s.rmuxPiAlive === false
                    ? `rmux · worker ended; shell/window retained (Attach to browse) · id: ${s.id}`
                    : s.rmuxPiAlive === null
                      ? `rmux · historical location; agent process identity unknown · id: ${s.id}`
                  : s.rmuxAttached
                    ? `rmux · attached (${s.rmuxTarget ?? ""}) — detach: Ctrl+G or close the tab · id: ${s.id}`
                    : `rmux · detached (${s.rmuxTarget ?? ""}) — attach to view · id: ${s.id}`
                : `terminal window · agent process alive (closing the tab kills the agent) · id: ${s.id}`
            }
          >
            {s.inRmux
              ? s.rmuxDead
                ? "✕ rmux"
                : s.rmuxPiAlive === false
                  ? "ended rmux"
                  : s.rmuxPiAlive === null
                    ? "? rmux"
                : s.rmuxAttached
                  ? "● rmux"
                  : "○ rmux"
              : "● term"}
          </span>
        )}
        {status === "running" && <span className="sub-running-chip">running</span>}
        {status === "sleeping" && (
          <span className="sub-sleeping-chip" title="sleeping — will auto-continue">sleeping</span>
        )}
        {status === "interrupted" && (
          <span className="sub-interrupted-chip" title="interrupted — resumable via reload">interrupted</span>
        )}
        {status === "finished" && justFinished && (
          <span className="sub-finished-chip fresh">just finished</span>
        )}
        {status === "finished" && !justFinished && s.isSubagent && (
          <span className="sub-finished-chip">finished</span>
        )}
      </div>
    </button>
  );
}

function SessionPageControl({ shown, total, onMore }: {
  shown: number;
  total: number;
  onMore: () => void;
}) {
  if (total <= SESSION_PAGE_SIZE) return null;
  return <div className="subagent-parent">
    <div>Showing {shown} of {total} sessions (includes selected row when outside the page)</div>
    {shown < total && <button type="button" className="project-item" onClick={onMore}>
      Show up to {Math.min(SESSION_PAGE_SIZE, total - shown)} more ({total - shown} remaining)
    </button>}
  </div>;
}

export const Sidebar = React.memo(function Sidebar({
  projects,
  sessions,
  selectedProject,
  selectedSessionPath,
  taskPanel,
  onTasksChange,
  loadingSessions,
  onSelectProject,
  onSelectSession,
  onRefresh,
  onOpenTerminal,
  onRevealProject,
  onRevealSession,
  onDeleteSession,
  onDetachFromRmux,
  onKillRmuxSession,
  onTransferToRemote,
  onOpenConfig,
  showConfig,
  onOpenDataAccess,
  showDataAccess,
  finishedAt,
  remoteHosts,
  remoteHost,
  syncing,
  onSwitchSource,
}: {
  projects: Project[];
  sessions: SessionMeta[];
  selectedProject: string | null;
  selectedSessionPath: string | null;
  taskPanel?: React.ReactNode;
  onTasksChange?: (show: boolean) => void;
  loadingSessions: boolean;
  onSelectProject: (p: Project) => void;
  onSelectSession: (s: SessionMeta) => void;
  onRefresh: () => void;
  onOpenTerminal: (path: string) => void;
  onRevealProject?: (projectKey: string) => void;
  onRevealSession?: (path: string) => void;
  onDeleteSession: (path: string) => Promise<void> | void;
  onDetachFromRmux: (path: string) => Promise<void> | void;
  onKillRmuxSession: (path: string) => Promise<void> | void;
  onTransferToRemote: (path: string, host: string) => Promise<void> | void;
  onOpenConfig: () => void;
  showConfig: boolean;
  onOpenDataAccess?: () => void;
  showDataAccess?: boolean;
  finishedAt: Record<string, number>;
  remoteHosts: string[];
  remoteHost: string | null;
  syncing: boolean;
  onSwitchSource: (host: string | null) => Promise<void> | void;
}) {
  const [collapsedMain, setCollapsedMain] = useState(false);
  const [collapsedSub, setCollapsedSub] = useState(false);
  const [collapsedProjects, setCollapsedProjects] = useState(false);
  const sourceScope = JSON.stringify([remoteHost, selectedProject]);
  const [expandedGroups, setExpandedGroups] = useScopedState(sourceScope, () => new Set<string>());
  const [sessionQuery, setSessionQuery] = useScopedState(sourceScope, () => "");
  const pageScope = JSON.stringify([sourceScope, sessionQuery.trim().toLowerCase()]);
  const [mainLimit, setMainLimit] = useScopedState(pageScope, () => SESSION_PAGE_SIZE);
  const [subLimit, setSubLimit] = useScopedState(pageScope, () => SESSION_PAGE_SIZE);
  const [groupLimits, setGroupLimits] = useScopedState(pageScope, () => new Map<string, number>());
  const [ctxMenu, setCtxMenu] = useScopedState<{ x: number; y: number; s: SessionMeta } | null>(sourceScope, () => null);
  const [transferMenu, setTransferMenu] = useScopedState(sourceScope, () => false);
  const transferToggle = useRef<HTMLButtonElement>(null);
  const [confirmingKill, setConfirmingKill] = useState(false);
  const [remoteMenu, setRemoteMenu] = useState(false);
  const [projectMenu, setProjectMenu] = useScopedState<{ x: number; y: number; p: Project } | null>(sourceScope, () => null);
  const [confirmingDelete, setConfirmingDelete] = useState(false);

  // close the context menu on outside left-click / Escape
  useEffect(() => {
    if (!ctxMenu && !remoteMenu && !projectMenu) return;
    const close = () => {
      setCtxMenu(null);
      setProjectMenu(null);
      setConfirmingKill(false);
      setTransferMenu(false);
      setRemoteMenu(false);
    };
    const onKey = (e: KeyboardEvent) => {
      if (e.key !== "Escape" || e.defaultPrevented) return;
      if (ctxMenu && transferMenu) {
        setTransferMenu(false);
        transferToggle.current?.focus();
      } else close();
    };
    window.addEventListener("click", close);
    window.addEventListener("keydown", onKey);
    return () => {
      window.removeEventListener("click", close);
      window.removeEventListener("keydown", onKey);
    };
  }, [ctxMenu, remoteMenu, projectMenu, transferMenu, setCtxMenu, setProjectMenu, setTransferMenu]);

  // resizable sidebar width (persisted)
  const [sidebarWidth, setSidebarWidth] = useState<number>(() => {
    const saved = Number(localStorage.getItem("pi-sidebar-width"));
    return Number.isFinite(saved) && saved > 0
      ? Math.min(Math.max(saved, MIN_SIDEBAR), MAX_SIDEBAR)
      : 300;
  });
  const widthRef = useRef(sidebarWidth);
  widthRef.current = sidebarWidth;
  const draggingRef = useRef(false);
  const [dragging, setDragging] = useState(false);

  useEffect(() => {
    const onMove = (e: MouseEvent) => {
      if (!draggingRef.current) return;
      setSidebarWidth(Math.min(Math.max(e.clientX, MIN_SIDEBAR), MAX_SIDEBAR));
    };
    const onUp = () => {
      if (!draggingRef.current) return;
      draggingRef.current = false;
      setDragging(false);
      document.body.style.cursor = "";
      document.body.style.userSelect = "";
      localStorage.setItem("pi-sidebar-width", String(widthRef.current));
    };
    window.addEventListener("mousemove", onMove);
    window.addEventListener("mouseup", onUp);
    return () => {
      window.removeEventListener("mousemove", onMove);
      window.removeEventListener("mouseup", onUp);
    };
  }, []);

  const startDrag = (e: React.MouseEvent) => {
    e.preventDefault();
    draggingRef.current = true;
    setDragging(true);
    document.body.style.cursor = "col-resize";
    document.body.style.userSelect = "none";
  };

  const toggleGroup = (path: string) => {
    setExpandedGroups((prev) => {
      const next = new Set(prev);
      if (next.has(path)) next.delete(path);
      else next.add(path);
      return next;
    });
  };

  // Index unfiltered sessions: search must not hide a worker's parent label
  // or change whether it belongs to a direct-main group.
  const { mainPaths, sessionsByPath } = useMemo(() => {
    const mainPaths = new Set<string>();
    const sessionsByPath = new Map<string, SessionMeta>();
    for (const s of sessions) {
      if (!s.isSubagent) mainPaths.add(s.path);
      // Match the previous find() behavior if a caller supplies duplicates.
      if (!sessionsByPath.has(s.path)) sessionsByPath.set(s.path, s);
    }
    return { mainPaths, sessionsByPath };
  }, [sessions]);

  const { mainSessions, childrenMap, subagents, mainRmuxCount, mainTermCount, subRmuxCount } = useMemo(() => {
    const main: SessionMeta[] = [];
    const children = new Map<string, SessionMeta[]>();
    const subs: SessionMeta[] = [];
    let mainRmuxCount = 0;
    let mainTermCount = 0;
    let subRmuxCount = 0;
    const q = sessionQuery.trim().toLowerCase();
    const match = (s: SessionMeta) =>
      !q ||
      (s.name ?? "").toLowerCase().includes(q) ||
      (s.firstMessage ?? "").toLowerCase().includes(q) ||
      (s.lastMessage ?? "").toLowerCase().includes(q) ||
      (s.taskId ?? "").toLowerCase().includes(q) ||
      (s.engine === "kiro" && q === "kiro") ||
      s.id.toLowerCase().includes(q);
    for (const s of sessions) {
      if (!match(s)) continue;
      if (!s.isSubagent) {
        main.push(s);
        if (s.inRmux && !s.rmuxDead) mainRmuxCount++;
        if ((s.running || s.termAlive) && !s.inRmux) mainTermCount++;
        continue;
      }
      subs.push(s);
      if (s.inRmux && !s.rmuxDead) subRmuxCount++;
      if (s.parentSessionPath && mainPaths.has(s.parentSessionPath)) {
        const list = children.get(s.parentSessionPath) ?? [];
        list.push(s);
        children.set(s.parentSessionPath, list);
      }
    }
    return { mainSessions: main, childrenMap: children, subagents: subs, mainRmuxCount, mainTermCount, subRmuxCount };
  }, [sessions, sessionQuery, mainPaths]);

  const visibleMain = useMemo(() => sessionPage(mainSessions, mainLimit, selectedSessionPath),
    [mainSessions, mainLimit, selectedSessionPath]);
  const visibleSubs = useMemo(() => sessionPage(subagents, subLimit, selectedSessionPath),
    [subagents, subLimit, selectedSessionPath]);
  const selectedSession = selectedSessionPath ? sessionsByPath.get(selectedSessionPath) : undefined;
  const selectedInLists =
    (!collapsedMain && visibleMain.some((s) => s.path === selectedSessionPath)) ||
    (!collapsedSub && visibleSubs.some((s) => s.path === selectedSessionPath)) ||
    (!collapsedMain && visibleMain.some((s) => expandedGroups.has(s.path) &&
      (childrenMap.get(s.path) ?? []).some((sub) => sub.path === selectedSessionPath)));

  const justFinishedFn = (path: string): boolean => {
    // persists until the session is opened or the app restarts
    return !!finishedAt[path];
  };

  const parentTitle = (path: string | null): string | null => {
    if (!path) return null;
    const m = sessionsByPath.get(path);
    if (!m) return null;
    // A main session may have been created by an automated notification, so
    // firstMessage is often "[脚本通知] ..." and is a misleading parent label.
    // The explicit parent relationship is UUID-based; display that stable ID
    // (plus a user-assigned name when available) instead of message content.
    const shortId = m.id.slice(0, 8);
    return m.name ? `${m.name} · ${shortId}` : shortId;
  };

  return (
    <div className="sidebar" style={{ width: sidebarWidth }}>
      <div
        className={`sidebar-resizer ${dragging ? "dragging" : ""}`}
        onMouseDown={startDrag}
        title="Drag to resize"
      />
      <div className="sidebar-top">
        <span className="app-title">Pi Desktop</span>
        <button
          className={`icon-btn ${showConfig ? "active" : ""}`}
          title="MCP / Agents / Skills config"
          onClick={onOpenConfig}
        >
          <svg
            width="16"
            height="16"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            aria-hidden="true"
          >
            <line x1="4" y1="7" x2="20" y2="7" />
            <circle cx="9" cy="7" r="2.4" fill="var(--bg2)" />
            <line x1="4" y1="12" x2="20" y2="12" />
            <circle cx="15" cy="12" r="2.4" fill="var(--bg2)" />
            <line x1="4" y1="17" x2="20" y2="17" />
            <circle cx="7" cy="17" r="2.4" fill="var(--bg2)" />
          </svg>
        </button>
        {onOpenDataAccess && (
          <button
            type="button"
            className={`icon-btn ${showDataAccess ? "active" : ""}`}
            title="Data access / 数据目录"
            aria-label="Data access / 数据目录"
            aria-haspopup="dialog"
            aria-expanded={!!showDataAccess}
            onClick={onOpenDataAccess}
          >
            <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
              <path d="M3 7V5a2 2 0 0 1 2-2h5l2 3h7a2 2 0 0 1 2 2v11a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V7Z" />
              <rect x="9" y="12" width="6" height="5" rx="1" />
              <path d="M10 12v-2a2 2 0 0 1 4 0v2" />
            </svg>
          </button>
        )}
        {remoteHosts.length > 0 && (
          <div className="remote-btn-wrap">
            <button
              className={`icon-btn ${remoteHost ? "active" : ""}`}
              title={remoteHost ? `Browsing ${remoteHost} (remote) — click to switch source` : "Source: Local — click to browse a remote host"}
              onClick={(e) => {
                e.stopPropagation();
                setRemoteMenu(!remoteMenu);
              }}
            >
              <svg width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
                <circle cx="12" cy="12" r="3.2" />
                <circle cx="5" cy="6" r="2.4" />
                <circle cx="19" cy="6" r="2.4" />
                <circle cx="5" cy="18" r="2.4" />
                <circle cx="19" cy="18" r="2.4" />
                <path d="M6.8 7.4 10 10.5M17.2 7.4 14 10.5M6.8 16.6 10 13.5M17.2 16.6 14 13.5" />
              </svg>
            </button>
            {remoteMenu && (
              <div className="remote-menu" onClick={(e) => e.stopPropagation()}>
                <div className="remote-menu-title">source {syncing ? "· syncing…" : ""}</div>
                <button
                  className={`remote-menu-item ${!remoteHost ? "selected" : ""}`}
                  onClick={() => {
                    setRemoteMenu(false);
                    if (remoteHost) onSwitchSource(null);
                  }}
                >
                  ⌁ Local (this Mac)
                  {!remoteHost && <span className="remote-check">✓</span>}
                </button>
                {remoteHosts.map((h) => (
                  <button
                    key={h}
                    className={`remote-menu-item ${remoteHost === h ? "selected" : ""}`}
                    disabled={syncing}
                    onClick={() => {
                      setRemoteMenu(false);
                      if (remoteHost !== h) onSwitchSource(h);
                    }}
                  >
                    ⌁ {h} (remote)
                    {remoteHost === h && <span className="remote-check">✓</span>}
                  </button>
                ))}
                {remoteHost && (
                  <div className="remote-menu-hint">refresh ↻ re-syncs {remoteHost}</div>
                )}
              </div>
            )}
          </div>
        )}
        <button className="icon-btn" title="Refresh now (auto-refresh: 10s)" onClick={onRefresh}>
          <svg
            width="16"
            height="16"
            viewBox="0 0 24 24"
            fill="none"
            stroke="currentColor"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
            aria-hidden="true"
          >
            <path d="M21 12a9 9 0 1 1-2.64-6.36" />
            <path d="M21 3v6h-6" />
          </svg>
        </button>
      </div>

      {/* projects (collapsible) */}
      <div className="project-list">
        <div
          className={`section-head ${collapsedProjects ? "collapsed" : ""}`}
          onClick={() => setCollapsedProjects(!collapsedProjects)}
        >
          <span className="section-arrow">{collapsedProjects ? "▸" : "▾"}</span>
          <span>Projects</span>
          <span className="section-count">{projects.length}</span>
        </div>
        {!collapsedProjects && (
          <>
            {projects.map((p) => (
              <button
                key={p.key}
                className={`project-item ${selectedProject === p.key ? "selected" : ""}`}
                onClick={() => onSelectProject(p)}
                onContextMenu={(e) => {
                  e.preventDefault();
                  setCtxMenu(null);
                  setProjectMenu({ x: e.clientX, y: e.clientY, p });
                }}
                onKeyDown={(e) => {
                  if (!(e.key === "ContextMenu" || (e.shiftKey && e.key === "F10"))) return;
                  e.preventDefault();
                  const rect = e.currentTarget.getBoundingClientRect();
                  setCtxMenu(null);
                  setProjectMenu({ x: rect.left, y: rect.bottom, p });
                }}
                title={`${p.cwd}\n(right-click for options)`}
              >

                <span className="project-name">{projectName(p.cwd)}</span>
                <span
                  className="project-count"
                  title={`${p.sessionCount} sessions · ${p.subagentCount} subagents`}
                >
                  {p.sessionCount}
                </span>
                {p.runningCount > 0 && (
                  <span className="project-running" title={`${p.runningCount} session(s) running`}>
                    ● {p.runningCount}
                  </span>
                )}
                {p.rmuxCount > 0 && (
                  <span className="mini-chip rmux" title={`${p.rmuxCount} session(s) open in rmux`}>
                    rmux {p.rmuxCount}
                  </span>
                )}
                {p.termCount > 0 && (
                  <span className="mini-chip term" title={`${p.termCount} session(s) open in terminal`}>
                    term {p.termCount}
                  </span>
                )}
              </button>
            ))}
            {projects.length === 0 && <div className="empty">No pi sessions found</div>}
          </>
        )}
      </div>

      {/* Tasks are read lazily and scoped to the currently selected Pi branch. */}
      {selectedProject && onTasksChange && (
        <div className="sidebar-mode" role="group" aria-label="Browse project">
          <button type="button" aria-pressed={!taskPanel} onClick={() => onTasksChange(false)}>Sessions</button>
          <button type="button" aria-pressed={!!taskPanel} title="Logical tasks in the selected session"
            onClick={() => onTasksChange(true)}>Tasks</button>
        </div>
      )}
      {selectedProject && taskPanel && <div className="session-list task-panel">{taskPanel}</div>}
      {selectedProject && !taskPanel && (
        <div className="session-list">
          <input
            className="session-search"
            placeholder="Search sessions… (title / content)"
            value={sessionQuery}
            onChange={(e) => setSessionQuery(e.target.value)}
          />
          <div className="subagent-parent">
            Lists initially show {SESSION_PAGE_SIZE} sessions. Show more adds up to {SESSION_PAGE_SIZE} rows; search checks all sessions.
            {selectedSessionPath && " The selected session is kept visible."}
          </div>
          {loadingSessions && sessions.length > 0 && (
            <div className="subagent-parent" role="status">Showing recent list · refreshing…</div>
          )}
          {loadingSessions && sessions.length === 0 ? (
            <div className="empty" role="status">Loading sessions…</div>
          ) : (
            <>
              {selectedSession && !selectedInLists && (
                <>
                  <div className="subagent-parent">Selected session (outside search results or in a collapsed section)</div>
                  <SessionItem s={selectedSession} depth={0} selected onSelect={onSelectSession}
                    justFinished={justFinishedFn(selectedSession.path)}
                    onContextMenu={(s, x, y) => {
                      setConfirmingDelete(false);
                      setTransferMenu(false);
                      setProjectMenu(null);
                      setCtxMenu({ x, y, s });
                    }} />
                  {selectedSession.isSubagent && <div className="subagent-parent">
                    {parentTitle(selectedSession.parentSessionPath)
                      ? <>parent: {parentTitle(selectedSession.parentSessionPath)}</>
                      : <span className="orphan">no parent</span>}
                  </div>}
                </>
              )}
              {/* main sessions */}
              <div
                className={`section-head ${collapsedMain ? "collapsed" : ""}`}
                onClick={() => setCollapsedMain(!collapsedMain)}
              >
                <span className="section-arrow">{collapsedMain ? "▸" : "▾"}</span>
                <span>Main sessions</span>
                <span className="section-count">{mainSessions.length}</span>
                {mainRmuxCount > 0 && (
                  <span className="mini-chip rmux">
                    rmux {mainRmuxCount}
                  </span>
                )}
                {mainTermCount > 0 && (
                  <span className="mini-chip term">
                    term {mainTermCount}
                  </span>
                )}
              </div>
              {!collapsedMain &&
                visibleMain.map((s) => {
                  const subs = childrenMap.get(s.path) ?? [];
                  const runningSubs = subs.filter((x) => x.running).length;
                  const sleepingSubs = subs.filter((x) => x.sleeping).length;
                  const interruptedSubs = subs.filter((x) => x.interrupted).length;
                  const groupCollapsed = !expandedGroups.has(s.path);
                  const groupLimit = groupLimits.get(s.path) ?? SESSION_PAGE_SIZE;
                  const visibleChildren = groupCollapsed ? [] : sessionPage(subs, groupLimit, selectedSessionPath);
                  return (
                    <React.Fragment key={s.path}>
                      <SessionItem
                        s={s}
                        depth={0}
                        selected={selectedSessionPath === s.path}
                        onSelect={onSelectSession}
                        runningSubs={runningSubs}
                        hasSubs={subs.length > 0}
                        subsCollapsed={groupCollapsed}
                        onToggleSubs={() => toggleGroup(s.path)}
                        sleepingSubs={sleepingSubs}
                        interruptedSubs={interruptedSubs}
                        justFinished={justFinishedFn(s.path)}
                        onContextMenu={(s, x, y) => {
                          setConfirmingDelete(false);
                          setTransferMenu(false);
                          setProjectMenu(null);
                          setCtxMenu({ x, y, s });
                        }}
                      />
                      {subs.length > 0 && (
                        <div className={`subagent-group ${groupCollapsed ? "collapsed" : ""}`}>
                          <div
                            className="subagent-group-head"
                            onClick={() => toggleGroup(s.path)}
                            title={groupCollapsed ? "Expand" : "Collapse"}
                          >
                            <span className="section-arrow">{groupCollapsed ? "▸" : "▾"}</span>
                            <span>subagents</span>
                            <span className="subagent-count">{subs.length}</span>
                            {(runningSubs > 0 || sleepingSubs > 0 || interruptedSubs > 0) && (
                              <span className="subs-summary" title="subagents: running / sleeping / interrupted">
                                {runningSubs > 0 && <span className="sum run">● {runningSubs}</span>}
                                {sleepingSubs > 0 && <span className="sum sleep">◐ {sleepingSubs}</span>}
                                {interruptedSubs > 0 && <span className="sum intr">✕ {interruptedSubs}</span>}
                              </span>
                            )}
                          </div>
                          {!groupCollapsed &&
                            visibleChildren.map((sub) => (
                              <SessionItem
                                key={sub.path}
                                s={sub}
                                depth={0}
                                selected={selectedSessionPath === sub.path}
                                onSelect={onSelectSession}
                                onContextMenu={(sub, x, y) => {
                                  setConfirmingDelete(false);
                                  setProjectMenu(null);
                                  setCtxMenu({ x, y, s: sub });
                                }}
                                justFinished={justFinishedFn(sub.path)}
                              />
                            ))}
                          {!groupCollapsed && <SessionPageControl shown={visibleChildren.length} total={subs.length}
                            onMore={() => setGroupLimits((previous) => {
                              const next = new Map(previous);
                              next.set(s.path, groupLimit + SESSION_PAGE_SIZE);
                              return next;
                            })} />}
                        </div>
                      )}
                    </React.Fragment>
                  );
                })}

              {!collapsedMain && <SessionPageControl shown={visibleMain.length} total={mainSessions.length}
                onMore={() => setMainLimit((limit) => limit + SESSION_PAGE_SIZE)} />}

              {/* subagent sessions (dedicated section) */}
              <div
                className={`section-head sub ${collapsedSub ? "collapsed" : ""}`}
                onClick={() => setCollapsedSub(!collapsedSub)}
              >
                <span className="section-arrow">{collapsedSub ? "▸" : "▾"}</span>
                <span>Subagent sessions</span>
                <span className="section-count">{subagents.length}</span>
                {subRmuxCount > 0 && (
                  <span className="mini-chip rmux">
                    rmux {subRmuxCount}
                  </span>
                )}
              </div>
              {!collapsedSub &&
                visibleSubs.map((s) => {
                  const pt = parentTitle(s.parentSessionPath);
                  return (
                    <React.Fragment key={s.path}>
                      <SessionItem
                        s={s}
                        depth={0}
                        selected={selectedSessionPath === s.path}
                        onSelect={onSelectSession}
                        onContextMenu={(s, x, y) => {
                          setConfirmingDelete(false);
                          setConfirmingKill(false);
                          setTransferMenu(false);
                          setProjectMenu(null);
                          setCtxMenu({ x, y, s });
                        }}
                        justFinished={justFinishedFn(s.path)}
                      />
                      <div className="subagent-parent">
                        {pt ? <>parent: {pt}</> : <span className="orphan">no parent</span>}
                      </div>
                    </React.Fragment>
                  );
                })}

              {!collapsedSub && <SessionPageControl shown={visibleSubs.length} total={subagents.length}
                onMore={() => setSubLimit((limit) => limit + SESSION_PAGE_SIZE)} />}

              {mainSessions.length === 0 && subagents.length === 0 && (
                <div className="empty">
                  {sessionQuery.trim() ? "No matching sessions" : "No sessions"}
                </div>
              )}
            </>
          )}
        </div>
      )}

      {/* project right-click menu */}
      {projectMenu && (
        <div
          className="ctx-menu"
          style={{
            left: Math.max(4, Math.min(projectMenu.x, window.innerWidth - 288)),
            top: Math.max(4, Math.min(projectMenu.y, window.innerHeight - 120)),
          }}
          onClick={(e) => e.stopPropagation()}
        >
          <div className="ctx-title" title={projectMenu.p.cwd}>{projectName(projectMenu.p.cwd)}</div>
          {onRevealProject && <button
            className="ctx-item"
            disabled={!!remoteHost}
            title={remoteHost ? "Unavailable for remote sources" : projectMenu.p.cwd}
            onClick={() => {
              const key = projectMenu.p.key;
              setProjectMenu(null);
              onRevealProject(key);
            }}
          >
            <span>⌕</span> Open in Finder
          </button>}
          <button
            className="ctx-item"
            title={projectMenu.p.cwd}
            onClick={async () => {
              await copyText(projectMenu.p.cwd);
              setProjectMenu(null);
            }}
          >
            <span>⧉</span> Copy path
          </button>
        </div>
      )}

      {/* right-click context menu */}
      {ctxMenu && (
        <div
          className="ctx-menu"
          style={{
            left: Math.max(4, Math.min(ctxMenu.x, window.innerWidth - 288)),
            top: Math.max(4, Math.min(ctxMenu.y, window.innerHeight - (transferMenu ? 400 : 320))),
          }}
          onClick={(e) => e.stopPropagation()}
        >
          <div className="ctx-title" title={ctxMenu.s.path}>
            {(ctxMenu.s.isSubagent ? "[sub] " : "") +
              (ctxMenu.s.name || ctxMenu.s.firstMessage || "(empty)").slice(0, 42)}
          </div>
          {ctxMenu.s.engine !== "kiro" && <button
            className="ctx-item"
            onClick={() => {
              onOpenTerminal(ctxMenu.s.path);
              setCtxMenu(null);
            }}
          >
            <span>⛭</span> {ctxMenu.s.engine === "agy" ? "Open in agy TUI (terminal)" : "Open in pi TUI (terminal)"}
          </button>}
          {onRevealSession && <button
            className="ctx-item"
            disabled={!!remoteHost}
            title={remoteHost ? "Unavailable for remote sources" : ctxMenu.s.path}
            onClick={() => {
              const path = ctxMenu.s.path;
              setCtxMenu(null);
              onRevealSession(path);
            }}
          >
            <span>⌕</span> Open in Finder
          </button>}
          <button
            className="ctx-item"
            onClick={async () => {
              await copyText(ctxMenu.s.id);
              setCtxMenu(null);
            }}
          >
            <span>⧉</span> Copy session id
          </button>
          <button
            className="ctx-item"
            title={ctxMenu.s.path}
            onClick={async () => {
              await copyText(ctxMenu.s.path);
              setCtxMenu(null);
            }}
          >
            <span>⧉</span> Copy path
          </button>
          {ctxMenu.s.engine !== "kiro" && ctxMenu.s.inRmux && ctxMenu.s.rmuxAttached && !ctxMenu.s.rmuxDead && (
            <button
              className="ctx-item"
              title="Detach all terminals from this rmux session — the agent keeps running"
              onClick={() => {
                const p = ctxMenu.s.path;
                setCtxMenu(null);
                onDetachFromRmux(p);
              }}
            >
              <span>⊘</span> Detach from rmux
            </button>
          )}
          {ctxMenu.s.engine !== "kiro" && ctxMenu.s.inRmux && (
            <button
              className="ctx-item danger"
              title="Close the rmux session — terminates the agent process running inside (hard stop, unlike Detach; works for detached sessions too)"
              onClick={() => {
                if (!confirmingKill) {
                  setConfirmingKill(true);
                  return;
                }
                const p = ctxMenu.s.path;
                setCtxMenu(null);
                setConfirmingKill(false);
                onKillRmuxSession(p);
              }}
            >
              {confirmingKill ? (
                <span className="ctx-danger-text">⚠️ Confirm close (kills pi)?</span>
              ) : (
                <span>✕ Close rmux session</span>
              )}
            </button>
          )}
          {!ctxMenu.s.isSubagent && !remoteHost && ctxMenu.s.engine !== "agy" && ctxMenu.s.engine !== "kiro" && (
            <>
              <button
                ref={transferToggle}
                className="ctx-item"
                aria-expanded={transferMenu}
                disabled={!remoteHosts.length}
                title={remoteHosts.length ? "Choose where to copy this session" : "No remote hosts configured"}
                onClick={() => setTransferMenu(!transferMenu)}
              >
                <span aria-hidden="true">{transferMenu ? "▾" : "▸"}</span> Transfer to Remote…
              </button>
              {transferMenu && (
                <div className="ctx-host-list" role="group" aria-label="Transfer destination">
                  {remoteHosts.map(host => (
                    <button key={host} className="ctx-item" onClick={() => {
                      const path = ctxMenu.s.path;
                      setTransferMenu(false);
                      setCtxMenu(null);
                      void onTransferToRemote(path, host);
                    }}>{host}</button>
                  ))}
                </div>
              )}
            </>
          )}
          {ctxMenu.s.engine !== "kiro" && <button
            className={`ctx-item danger ${confirmingDelete ? "confirm" : ""}`}
            onClick={async () => {
              if (!confirmingDelete) {
                setConfirmingDelete(true);
                return;
              }
              const p = ctxMenu.s.path;
              setCtxMenu(null);
              try {
                await onDeleteSession(p);
              } catch {
                /* handled by App */
              }
            }}
          >
            {confirmingDelete ? (
              <span className="ctx-danger-text">⚠️ Confirm delete (to Trash)?</span>
            ) : (
              <span>🗑 Delete session</span>
            )}
          </button>}
        </div>
      )}
    </div>
  );
});

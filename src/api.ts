import { invoke } from "@tauri-apps/api/core";
import type { Channel } from "@tauri-apps/api/core";
import type { TaskTreeData, TaskOwner, RecallRequest, RecallPage, PiEvent, Project, RunningSession, SessionDetail, SessionMeta, ConfigView, SkillDocument, RemoteSyncStatus, DetailPageRequest, EntryBodyChunk, AuthorizedDirectory, AuthorizedDirectoryPage, ImportedDataFile } from "./types";

export const api = {
  listAuthorizedDirectories: () => invoke<AuthorizedDirectory[]>("list_authorized_directories"),
  chooseAuthorizedDirectory: () => invoke<AuthorizedDirectory | null>("choose_authorized_directory"),
  removeAuthorizedDirectory: (id: string) => invoke<void>("remove_authorized_directory", { id }),
  authorizedDirectoryEntries: (id: string, relativePath: string, offset = 0) =>
    invoke<AuthorizedDirectoryPage>("authorized_directory_entries", { id, relativePath, offset }),
  importAuthorizedFile: (id: string, relativePath: string) =>
    invoke<ImportedDataFile>("import_authorized_file", { id, relativePath }),
  listImportedDataFiles: () => invoke<ImportedDataFile[]>("list_imported_data_files"),
  removeImportedDataFile: (id: string) => invoke<void>("remove_imported_data_file", { id }),
  listProjects: () => invoke<Project[]>("list_projects"),
  listSessions: (projectKey: string) => invoke<SessionMeta[]>("list_sessions", { projectKey }),
  sessionDetailPage: (path: string, request: DetailPageRequest = {}) => invoke<SessionDetail>("session_detail_page", { path, request }),
  sessionTaskTree: (owner: TaskOwner) =>
    invoke<TaskTreeData>("session_task_tree", { ...owner }),
  sessionTaskRecall: (path: string, request: RecallRequest, owner?: TaskOwner) =>
    invoke<RecallPage>("session_task_recall", { path, request, owner }),
  sessionEntryBody: (path: string, generation: string, entryId: string, offset = 0, recordOffset?: number) =>
    invoke<EntryBodyChunk>("session_entry_body", { path, generation, entryId, recordOffset, offset, maxBytes: 65536 }),
  sessionDetail: (path: string) => invoke<SessionDetail>("session_detail", { path }),
  piBinPath: () => invoke<string | null>("pi_bin_path"),
  piVersion: () => invoke<string>("pi_version"),
  exportSession: (path: string) => invoke<string>("export_session_html", { sessionPath: path }),
  deleteSession: (path: string) => invoke<void>("delete_session", { path }),
  openWebUrl: (url: string) => invoke<void>("open_web_url", { url }),
  revealWebUrl: (url: string, sessionPath: string) => invoke<string>("reveal_web_url", { url, sessionPath }),
  openLocalFile: (href: string, sessionPath: string) => invoke<string>("open_local_file", { href, sessionPath }),
  revealLocalFile: (href: string, sessionPath: string) => invoke<string>("reveal_local_file", { href, sessionPath }),
  revealProjectInFinder: (projectKey: string) => invoke<string>("reveal_project_in_finder", { projectKey }),
  revealSessionInFinder: (projectKey: string, sessionPath: string) =>
    invoke<string>("reveal_session_in_finder", { projectKey, sessionPath }),
  openInTerminal: (path: string) => invoke<string>("open_in_terminal", { sessionPath: path }),
  attachSession: (path: string) => invoke<string>("attach_session", { sessionPath: path }),
  detachFromRmux: (path: string) => invoke<void>("detach_from_rmux", { sessionPath: path }),
  killRmuxSession: (path: string) => invoke<void>("kill_rmux_session", { sessionPath: path }),
  sessionStatus: (path: string) => invoke<string>("session_status", { path }),
  listRunning: () => invoke<RunningSession[]>("list_running"),
  listConfig: () => invoke<ConfigView>("list_config"),
  readConfigSkill: (file: string) => invoke<SkillDocument>("read_config_skill", { file }),
  setRemoteHost: (host: string | null) => invoke<void>("set_remote_host", { host }),
  transferSessionToRemote: (sessionPath: string, host: string, remoteCwd: string, prompt: string) =>
    invoke<string>("transfer_session_to_remote", { sessionPath, host, remoteCwd, prompt }),
  listRemoteHosts: () => invoke<string[]>("list_remote_hosts"),
  getRemoteHost: () => invoke<string | null>("get_remote_host"),
  refreshRemote: (host?: string | null) => invoke<void>("refresh_remote", { host: host ?? null }),
  remoteSyncStatus: (host: string) => invoke<RemoteSyncStatus>("remote_sync_status", { host }),
  sendMessage: (sessionPath: string, message: string, channel: Channel<PiEvent>) =>
    invoke<void>("send_message", { sessionPath, message, onEvent: channel }),
  abortMessage: (sessionPath: string) => invoke<void>("abort_message", { sessionPath }),
};

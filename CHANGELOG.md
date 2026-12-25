# Changelog

## 0.1.22 — 2026-12-25

- Add **Copy path** to the sidebar right-click menus. A project copies its working directory and a session copies its transcript file path. Copy path stays available on remote sources: a project copies the working directory on the remote host and a session copies its local cache path.
- Open the project menu even where Finder is unavailable (the demo shows only Copy path), and close it when the source changes. Keep the longer session menu inside the window when it opens near the bottom edge.

## 0.1.21 — 2026-12-25

- Add **Open in Finder** to the sidebar right-click menus. On a project it opens the working directory in a Finder window. On a session (main or subagent; Pi, AGY or Kiro) it selects the transcript file in Finder. The Menu key and Shift+F10 open the same menus.
- Resolve the target in the backend from the current project and session lists instead of accepting a path from the UI. Folders always open in Finder, never with the default handler. The item is disabled for remote sources, and a missing folder or file shows an error.

## 0.1.20 — 2026-12-20

- Read local Kiro CLI history in **Sessions** for matching existing workspaces. Search by title, session ID or `kiro`; page through messages, reasoning, tool calls and results paired by ID.
- Keep Kiro read-only. No additional projects, CLI launches, Pi task controls, transfers, deletion or session export. Do not present Kiro credits as token counts or dollar costs.

## 0.1.19 — 2026-12-20

- Clarify **First request** in the worker tooltip and docs: a fork starts counting after copied history. Distinguish a logged zero from unavailable counters. The percentage describes prompt tokens, not cost savings.
- Document compatibility with `pi-subagent-durable` 0.2.1. The plugin handles Codex cache routing; Desktop still reads the same v1 records. No migration or accounting changes.

## 0.1.18 — 2026-12-20

- Add an on-demand, read-only Tasks view for `pi-subagent-durable` 0.2.0 (v1 session records). Replay the selected branch, preserve reopened intervals and worker attempts, and inspect bounded excerpts with entry jumps.
- Distinguish fork sources from dispatch parents, recover real sync worker identities and assignment titles, fold copied history, and exclude inherited usage from session totals. Show first-request prompt cache reads separately. Extend the synthetic demo.

- Enable local file opening and Finder reveal for AGY transcripts. Validate the transcript in the configured AGY root and resolve relative links using the indexed workspace, then use the same opener as Pi.
- Make macOS Attach/Open TUI open a fresh tab like ⌘T in the existing window. Verify the visible tab group and address only the new TTY, including when macOS gives the tab its own AppleScript window ID. Never reuse an existing shell or fall back to a separate window.
- Open direct local macOS application bundles only after an explicit native confirmation that shows the real path. Keep generic document opening, installers, bundle internals, and remote links out of the launch route.
- When returning to a recently visited project, show its sidebar rows immediately while revalidating in the background. Keep snapshots bounded and scoped to the current source; never authorize sidebar actions from a cached-only row.
- Speed up Pi main-session inventory by reading mirror headers first and parsing legacy worker prompts only when selected rows need them for lineage. Preserve explicit parent precedence and legacy cross-project matches.
- List configured SSH destinations under Transfer to Remote. Support empty initialized remote caches, WSL user-installed Pi/RMUX paths, and checked staging of history without overwriting existing files. See [remote sources](docs/remote-sources.md).
- Preview local SVG links in the configured browser instead of forcing them into a text editor. On macOS, use native image/audio/movie types for media not in the portable format table. Preserve Markdown associations, forced-text source rules, canonical target checks, and executable/package rejection.

## 0.1.17 — 2026-11-16

- Fix an inventory panic when rmux window/session names contain Chinese, emoji or other multibyte text. Use checked UTF-8 slices for UUID suffix/prefix extraction and reject malformed timestamp shapes without indexing missing components.
- Return project/session/running inventory worker failures as IPC errors instead of successful empty arrays, allowing existing frontend error handling to retain prior rows. Add Unicode fake-CLI coverage and a worker-failure propagation regression.
- Add opt-in `PI_VIEWER_DIAGNOSTICS=1` aggregate project/session counts on stderr for installed-app acceptance; no session bodies, titles or paths are logged by this counter.

## 0.1.16 — 2026-11-16

- Fix older AGY messages disappearing from the viewer when transcript `step_index` values have gaps. Link AGY entries to the actual previous parsed record in both bounded and legacy readers instead of inventing `step_index - 1` parent IDs. Preserve indexed parent linkage when loading full/preview record bodies; Pi parent-id branches remain unchanged.
- Add synthetic coverage for gapped pagination, full-history search, switching away/back, appended checkpoints, mixed string IDs and large-body previews. This is a read-only viewer fix: it does not rewrite logs or alter AGY compaction. Older history remains byte-bounded and loaded on demand.

## 0.1.15 — 2026-11-16

- Unify Pi and AGY rmux location projection, confirmed-live checks, runtime ranking and deduplicated project counts in `sessions/runtime.rs`. Count a session only with mapped, identity-proven live runtime in a non-dead pane; a busy task alone is not rmux-location evidence, and Pi real/mirror files count once regardless of scan order.
- Hydrate local AGY sessions from the shared batched inventory. Recognize direct `agy --conversation <uuid>` processes, prefer exact conversation identity over stale window options, and display attached/detached/unknown/ended/dead rmux states. Keep AGY busy state independent, and do not infer terminal location from its busy flag. Remote AGY and non-rmux AGY terminal discovery remain unsupported.
- Add explicit maintainer macOS build, verify, install and update commands that pin the existing certificate and designated requirement, preserve the terminal helper bytes, verify signatures before/after installation, back up the previous app and relaunch. Do not create certificates, modify TCC/keychain settings or silently fall back to unsigned updates. Stable identity supports permission continuity, but is not a permanent TCC or notarization guarantee.
- Add synthetic cross-engine runtime/counting tests, isolated fake-CLI inventory coverage and AGY sidebar state regressions. Synchronize package, lockfile and application versions without dependency updates.

## 0.1.14 — 2026-11-07

- Support discovering and parsing Antigravity (`agy`) sessions alongside Pi sessions. Sessions from `~/.gemini/antigravity-cli/conversation_summaries.db` are automatically aggregated and grouped by workspace (`cwd`) into project session lists with an `AGY` engine badge.
- Parse AGY `transcript.jsonl` step flows (`USER_INPUT`, `PLANNER_RESPONSE`, `GENERIC`, `SYSTEM_MESSAGE`), strip `<USER_REQUEST>` prompt tags, deterministically pair tool calls with subsequent tool outputs, and project token usage, model stats, and thinking traces into the timeline.
- Add AGY TUI integration: launch and resume AGY sessions in the terminal with `cd <cwd> && agy --dangerously-skip-permissions --conversation <id>`, integrated with `rmux` multi-session management and Terminal/iTerm tabs via the sidebar right-click menu ("Open in agy TUI") and Thread header ("Open agy TUI").
- Present AGY sessions in desktop read-only mode with an informational notice, disabling Pi-only composer dispatches and HTML export while preserving full browsing, searching, and TUI handoff.

## 0.1.13 — 2026-10-31

- Make Config → Skills cards clickable and keyboard-accessible, opening an in-app read-only detail view with the source path, Markdown preview, exact raw source, Back/Escape and visible load/retry errors. Reading does not execute, enable or send a skill; preview images do not make automatic network requests.
- Load the full selected `SKILL.md` only on explicit selection/retry, with a 1 MiB UTF-8/regular-file limit and a current-source discovery allowlist. Keep metadata inventory separate from document-body loading, preserve duplicate names by file identity, use actual session-header CWDs for project skills, and reject remote cache symlinks escaping the cache.
- Move Config reads off the UI thread and isolate pending reads, errors and selections across source epochs, navigation and unmount. Remote views show cached global skills without probing local project paths; the inventory is not an authoritative list of skills enabled in a running Pi session.

## 0.1.12 — 2026-10-24

- Route desktop HTTP(S) links through the native system browser instead of relying on WebView new-window behavior. Preserve localhost ports, URL paths, queries, fragments and trailing slashes; never convert a development preview into a file URL.
- Add a separate guarded Finder action for loopback HTTP pages: resolve only inside the selected local session project, verify bounded server content against the candidate, tolerate only known Vite client/HMR transforms, and fail explicitly rather than guessing unrelated local paths. Ordinary remote-session web links remain openable; remote file mapping is disabled.
- Cover the HTTP model-viewer message shape in the real Markdown renderer, including left/middle click, explicit menu actions, error visibility and stale contexts. Separate server/page rendering evidence from native Safari/App dispatch acceptance; do not publish user session/model captures.

## 0.1.11 — 2026-10-11

- Respect the macOS file association for non-executable Markdown instead of forcing the plain-text editor; VS Code/Insiders opens Markdown when configured. HTML keeps its default-browser route and source scripts retain text-only safety.
- Add an explicit local-link context menu with native Reveal in Finder, using the same selected-session CWD, URI and source guards rather than WebKit navigation. Reveal does not launch the selected file; errors are visible and remote/preview paths stay disabled.
- Restyle full-body preview/load/cancel/release/download controls as compact themed message actions, preserving chunk validation, lossless download and on-demand memory behavior.

## 0.1.10 — 2026-10-11

- Open local HTML/HTM reports in the macOS system HTTPS default browser, not the text editor or the HTML extension's editor association. Follow Safari/other browser preference without hardcoding or changing system settings; return lookup/open errors instead of silent fallback.
- Keep the original report location for relative images/styles and browser-rendered JavaScript charts; no temporary copies, HTML rewriting, file servers or relaxed browser security. Other source scripts retain text-editor routing. Document missing-resource versus script-rendering causes and verification limits.

## 0.1.9 — 2026-10-11

- Open local Markdown file links through a click-only native command, resolving relative paths against the selected local session CWD instead of the WebView URL. Preserve URL sanitization for other protocols/images; report failures visibly and disable local opening in remote/preview contexts.
- On macOS, route supported source/text files to a text editor rather than executing scripts; retain ordinary document/folder handlers and reject unsafe executable targets. Linux uses default handlers for supported non-executable files and rejects scripts; Windows local opening is unsupported. No shell interpolation, automatic file reads/uploads or remote path fallback.
- Make copy deletion retryable when the managed file/directory has already been removed or a manifest update failed; preserve unrelated files and reject replacement symlinks.
- Compact the history summary beside search: loaded/matched counts and Latest remain visible; branch controls, role/file counts and full notices move into a disclosure. Incomplete/malformed history and failures remain signaled; pagination/search/filter semantics are unchanged.

## 0.1.8 — 2026-10-11

- Move the data-directory launcher into the sidebar beside Config, using the same compact icon-button styling, a folder-lock icon and accessible dialog state. Remove the main-pane toolbar; authorization/import behavior is unchanged.
- Keep sidebar controls fixed-size at narrow widths, with the title ellipsized instead of squeezing the icons.

## 0.1.7 — 2026-10-11

- Add an explicit macOS data-directory sharing panel: native folder selection, remembered read-only bookmark credentials, on-demand one-level browsing and bounded single-file copies into private app storage. Source authorization and copy deletion are separate actions.
- Insert only an explicitly selected copy's path into an idle local conversation draft, never send automatically. Recheck source/session epochs; local copy references are not carried into same-path remote drafts.
- Keep the source broker read-only with traversal/symlink/nonregular-file checks, bounded private manifests and exclusive copy creation. Bookmarks are not exposed to the frontend or model; opening the panel does not scan sources.
- This is not a filesystem sandbox or permanent allowlist for arbitrary Pi/Python tasks. Direct original-directory access can still prompt. Persistent protected-container access in this nonsandboxed build needs native verification; unsupported bookmark activation must fail without automatic path fallback or Full Disk Access escalation.

## 0.1.6 — 2026-10-10

- Ordinary detail selection/polling uses a generation-bound active-branch page: 100 entries and at most 256 KiB serialized response. Full branch filters/search/counters, old-page cursors, entry/branch navigation and tool peers remain available.
- Oversized entries are visibly incomplete previews; explicit UTF-8-aligned chunks preserve the original JSONL record, with cancellation/download/release. No silent code/evidence truncation or automatic giant-body hydration.
- Read-only streaming offsets/metadata replace retained full-message indexes. Arc index/parsed caches have 16 MiB/4 MiB estimated byte budgets; full-detail deep-clone cache is removed. Terminal/attach/send CWD paths use header-only lookup. Explicit whole-session export remains independent of downloaded pages.
- Linear tool pairing, debounced server search, lazy collapsed arguments and stable entry keys reduce frontend allocation/remount work. Source/detail epochs and changed-history refresh safety remain intact.
- First cold index still scans the file. Fixture/backend timings are not native GUI paint/typing guarantees; no session rewrite, history deletion or model/gate change.

## 0.1.5 — 2026-10-07

- Bound initial Sidebar DOM with 100-row progressive pages and explicit show-more; search still covers all loaded sessions, total counts/grouping/parent labels remain intact and off-page selection stays visible.
- Retain source/project-qualified session results in an eight-entry LRU with the original 2s freshness/fingerprint and desktop-running invalidation. Coalesce equivalent cold inventory fills and share request evidence rather than repeatedly cloning/probing per row.
- Guard source/project/detail replies with request generations, coalesce equivalent requests and stop canceled polls from publishing stale sessions, errors or completion toasts. Preserve source-qualified unsent drafts.
- Select usable remote cached history before background refresh; expose initial-sync readiness, cached timestamp, refresh phase/error and non-live-snapshot status. Bound/coalesce refresh and restrict sync to managed browsing files; preserve excluded cache files and existing SSH configuration.
- Pin each traversal to its source. Cache refresh is not a transactionally atomic history/runtime snapshot; partial failure is reported without claiming freshness or whole-tree completeness.
- Large directories can still take seconds on first cold load. Cache/backend fixtures are not installed GUI latency guarantees; no history pruning, worker/process termination or network-route changes.

## 0.1.4 — 2026-10-07

- Index Sidebar parent lookups instead of repeated per-worker session scans; retain nested worker labels and direct-main grouping.
- Read session headers incrementally within the original byte/line limits; collect full-transcript legacy parent calls only when an unmarked worker needs the fallback. Conflicting explicit lineage never invokes guessing.
- Reuse parsed bounded discovery preambles per file, and retain incremental legacy-parent caches for eight source-qualified projects; unchanged A→B→A switches no longer rescan A transcripts.
- Validate local runtime PID slots with one batched process lookup instead of per-slot subprocesses; preserve PID-reuse and private SDK owner checks.
- Read remote runtime/terminal/RMUX state exclusively from its captured source snapshots, never desktop process/TTY/CWD lookups. Scope result caches to their source and snapshot fingerprints; missing/corrupt evidence remains unknown.
- Keep source-build/development signing and the stable terminal helper unchanged. Remote state is still the latest synchronized snapshot, not live telemetry; no history pruning or forced Pi/worker cleanup.

## 0.1.3 — 2026-10-07

- Resolve explicit nested subagent parents against all canonical sessions, so a grandchild points to its worker parent rather than showing “no parent”. Keep real-session preference over mirrors.
- Leave missing, self/cyclic, or ambiguous explicit lineage unresolved without guessing; retain legacy text matching only when no explicit marker exists. Parent labels support workers; sidebar grouping remains direct children of main sessions.

- Synchronize application/package versions to 0.1.3 without dependency updates; retain the existing signing identity and stable terminal helper.

## 0.1.2 — 2026-10-04

- Infer yellow busy from verified Pi identity plus the last pending user / assistant toolUse / toolResult transcript message, not live SDK `isStreaming`; long thinking / tools no longer expire solely at 60 seconds without JSONL writes. Final assistant stop / error / abort stays idle.
- Keep UNKNOWN identity as a short fresh-transcript weak fallback; an explicitly dead Pi / retained shell stays false.
- Recognize anchored modern `pi-subagent-task-*` titles while rejecting shell mentions; skip normal `pi_subagent_exit(exitCode=0)` metadata when finding `agent_settled`.
- Capture remote host time alongside process snapshots, use fixed snapshot mtime for legacy age guards, and include modern worker titles in sync filtering. Remote state is still the latest manual sync, not real-time.
- Add five pure running regressions and an opt-in, project-scoped read-only inventory. Coverage does not guarantee auto-retry, compaction, oversized JSON, SSH degradation, or GUI / remote end-to-end behavior.
- Synchronize application / root lockfile versions to 0.1.2 without dependency changes; retain the existing development signing identity.

## 0.1.1 — 2026-10-04

- Inventory native MCP configuration from session cwd and retain legacy adapter options, with separate source, enablement, and exposure semantics.
- Preserve native MCP / codemode / tool_search rendering and match nested / parallel tool results by call ID; show full expanded arguments.
- Separate live Pi identity from retained RMUX location (`ended rmux` / unknown / exited pane), preserve historical Attach targets, and remove automatic browsing cleanup.
- Align Pi CLI continuation with session cwd and drain stderr concurrently to avoid startup pipe backpressure and display diagnostics.
- Add offline React SSR and Rust adaptation regressions, including a bounded fake CLI test; live integration is not claimed.
- Synchronize package, lockfile, Cargo and Tauri application versions without changing dependencies; ignore private artifacts.

## Earlier source updates

- Add a browser preview using synthetic parent and child sessions and the shared UI components.
- Document source-build requirements and current platform scope.
- Add an unsigned local-build configuration without changing the maintainer's signing setup.
- Move signing, internals and historical performance observations into development notes.

# Pi Desktop

[中文](README.md) · [Development notes](docs/development.md)

A desktop companion to the Pi TUI: attach for in-depth interaction; detach while the agent works and use the Desktop sidebar for an overview of projects, sessions and subagents.

## Real native walkthrough

![Pi Desktop native recording: overview → attach → TUI instructions → detach → overview (silent)](docs/assets/native-workflow.en.gif)

[19-second silent MP4](docs/assets/native-workflow.en.mp4) · [PNG cover](docs/assets/native-workflow.en.png) · [Demo details and verification](docs/native-walkthrough.md)

The complete loop: **overview → attach → TUI interaction → detach → overview**. Edited recordings of the real native UI and real Pi TUI / RMUX / model execution—not an SVG concept animation. The GIF is silent.

The workspace and seed history are synthetic examples. This demonstrates local multi-project use, not live remote state. Zooms, highlights and privacy masks are editorial; the final overview is a separate take after task completion, not evidence of continued execution. The recording uses an earlier UI; the current app and notes below describe the 0.1.9 sidebar authorization icon and compact history controls.

## Try a local demo

```bash
git clone https://github.com/roshameow/pi-session-viewer.git
cd pi-session-viewer
npm ci
npm run demo
```

Open `/demo.html`. The demo renders the actual sidebar and conversation components with synthetic sessions. It never reads your session directory or calls a model. Requires Node.js 22+.

## 0.1.22 Open in Finder or copy paths from the sidebar

Right-click a project in the sidebar: **Open in Finder** opens its working directory and **Copy path** copies that directory's path. On a session (main or subagent; Pi, AGY or Kiro), **Open in Finder** selects its transcript file in Finder and **Copy path** copies the file's path. The Menu key or Shift+F10 opens the same menus from the keyboard.

For Open in Finder, Desktop looks the path up in its current project and session lists rather than accepting a path from the UI, and always opens folders in Finder instead of the default handler. A missing folder or file shows an error. On a remote source Open in Finder is disabled, but Copy path still works: a project copies its working directory on the remote host, and a session copies the path of its local cache copy under `~/.pi/remote/<host>/agent/`.

## 0.1.20 Browse local Kiro CLI history

In **Local → existing workspace → Sessions**, search for `kiro`, a title, or a `sess_…` ID. Select a **KIRO** row to page through the conversation, search the transcript, expand reasoning, and inspect tool calls paired with their results by ID.

Desktop reads `session.json` and `messages.jsonl` under `~/.kiro/sessions/<workspace-hash>/<session-id>/`. It matches actual workspace paths without creating projects, running Kiro, rewriting logs, or treating credits as dollar costs. You can copy a Kiro session ID, but not send, resume, delete, transfer, or export the session from Desktop.

## 0.1.19 Logical tasks and forked context

Choose a Pi session and switch **Sessions → Tasks** in the sidebar. The selected history branch contains local scopes, nested work, and delegated workers. Choose a node to inspect its summary, history, explicit decisions, files or tool evidence. Entry IDs jump to the transcript; resumed workers keep an attempt selector. Inspection reads records only: no worker launch, model request or context edit.

- **Parent** is the dispatcher. **Source** is the conversation that supplied the inherited context. If Main launches B from A, Parent opens Main and Source opens A at the recorded fork point. Links require an unambiguous session in the current project.
- **Fork** expands copied history, folded by default but searchable. **New usage** excludes copied messages, tokens and cost, not the cache-read charges on new requests.
- **First request** looks only at the first new request after copied history. Hover for the breakdown. For example, `800 / 1,000 (80.0%)` means 800 prompt tokens were logged as cache reads, not an 80% request hit rate or cost saving. Check the numerator: Pi can log zero when the provider omits the count. Without a usable breakdown, the viewer shows `Cache data unavailable` rather than borrowing a later request.

**Checking fork reuse:** Open **Tasks → Open worker**, inspect **First request**, and check **Source**. [pi-subagent-durable 0.2.1](https://github.com/roshameow/pi-subagent-durable/blob/main/docs/reference.md#task-tree-fork-and-recall) fixes cache routing for supported Codex requests. Updating Desktop alone cannot change model requests or repair historical usage records.

Task and run boundaries require v1 records introduced by [pi-subagent-durable 0.2.0](https://github.com/roshameow/pi-subagent-durable). No historical markers are backfilled. Older sessions remain browsable under Sessions. In the synthetic demo try **Tasks → Document the task runner → Open worker → Source**. Cache figures there are simulated.

## Sidebar lists, remote hosts, and file previews

- **Main sessions in the sidebar:** Recently visited projects in the same source show their cached list while it refreshes. A first visit still needs an inventory scan. This does not change conversation-body loading.
- **Multiple remote hosts:** Switch between Mac and Windows/WSL sources in the sidebar. For a local Pi main session, choose **Transfer to Remote… → host**. See [remote setup and transfer](docs/remote-sources.md).
- **Local SVG and media:** SVG previews in the default browser; recognized image, audio, and video formats use their macOS associations. Source files still open as text. See [file opening rules](docs/local-file-links.md).

## 0.1.17 Unicode rmux names and empty inventories

Fix Chinese/emoji rmux names crashing inventory reads and making every project/session list appear empty. Worker failures now surface as errors instead of successful empty arrays. No session deletion or re-import is required.

## 0.1.16 AGY older-history display fix

Fix the viewer hiding older AGY messages when transcript step indexes have gaps. Entries now link in actual record order so older history remains pageable and searchable. Switching sessions does not delete disk history; earlier messages are still loaded on demand. This does not rewrite AGY logs or change compaction.

## 0.1.15 shared runtime state and stable signed updates

Pi and AGY share rmux collection, state projection, liveness checks and project counters. Local AGY sessions now show attached/detached/unknown/ended/dead rmux states while busy state remains separate from process lifetime. Project counts require an identity-proven live agent in a non-dead pane; Pi real/mirror files count once. Remote AGY and non-rmux AGY terminal discovery remain unsupported.

Maintainer updates use `npm run update:mac`: build with the existing pinned certificate, verify, back up the previous app, then install and relaunch. Do not overwrite the daily signed app with unsigned builds. First migration may still require authorization, and OS changes can affect TCC; stable signing is not a permanent-permission guarantee. See [development notes](docs/development.md).

## 0.1.14 Antigravity (AGY) sessions and TUI

- **Dual-engine session discovery**: Automatically index `~/.gemini/antigravity-cli/conversation_summaries.db`, extracting workspace URIs and grouping AGY sessions alongside Pi sessions by workspace directory (`cwd`) with an `AGY` engine badge.
- **Transcript and tool-pair parsing**: Parse AGY `transcript.jsonl` step streams, clean prompt `<USER_REQUEST>` wrappers, deterministically pair `tool_calls` with subsequent `GENERIC` execution results, and surface token counts, models, and thinking traces.
- **Seamless TUI handoff**: Resume AGY conversations in a terminal tab via "Open in agy TUI (terminal)" in the context menu or "Open agy TUI" in the session header, executing `cd <cwd> && agy --dangerously-skip-permissions --conversation <id>` with optional `rmux` session management.
- **Desktop read-only safety**: Render AGY sessions in read-only mode with a top notice banner, hiding Pi-specific input and HTML export controls while keeping full browsing, searching, and TUI handoff available.

## 0.1.13 clickable Skills

Click a card in **Config → Skills** to inspect its `SKILL.md` inside the app. Switch between **Preview / Raw source**, inspect the source path, go back or retry an error. Viewing is read-only: it does not execute, enable or send a skill. Full bodies load on selection, and preview images do not make automatic requests. See [Skills viewer](docs/config-skills.md).

## 0.1.12 web preview links

Desktop HTTP(S) links explicitly use the system browser, not WebView new-window behavior. Localhost previews retain their port/path/trailing slash and are never converted to file URLs. Finder mapping is available only after bounded verification against a file inside the selected local session project; uncertain mappings report an error instead of guessing. Remote-session web links can open, but cannot map to local files. See [web links and localhost limits](docs/web-links.md).

## 0.1.11 file actions and full-body styling

Markdown follows its macOS file association (such as VS Code/Insiders), not the forced plain-text editor. Local file links have an explicit session-aware Reveal in Finder context-menu action, not WebKit navigation. Full-body load/cancel/release/download controls use compact themed message actions without changing chunk validation or lossless downloads. See [file-link actions](docs/file-link-actions.md).

## 0.1.10 HTML report fix

Local HTML/HTM reports use the macOS system HTTPS default browser—Safari when Safari is the default—instead of a text editor. The original file location is retained for relative assets and browser-rendered SVG/Canvas charts. Other source scripts stay in text-editor mode; no temporary file server or browser-security changes. See [HTML and image troubleshooting](docs/html-reports.md).

Correct browser routing does not guarantee that every report has valid assets or JavaScript; missing charts need the exact link/resource error to diagnose.

## 0.1.9 update

- Data access is a small folder-lock icon beside Config, not a main-pane toolbar.
- Local Markdown file links open through the system with the session CWD; source files use a text editor on macOS, failures are visible, and remote/preview paths never resolve to same-named local files.
- History navigation shares the search row: loaded/matched count, Latest and `⋯`; complete statistics/notices and branch navigation stay in the disclosure. Search/filter/paging behavior is unchanged.

Build, isolated regressions and local code-signature integrity checks pass. Cross-restart protected-directory authorization and all native default-app handlers remain unverified; this is not a notarized official binary release. See [Changelog](CHANGELOG.md).

## Remembered data directories

Use the small folder-lock icon beside Config in the sidebar (**Data access / 数据目录**) to choose a specific folder through the macOS file picker, remember its authorization, explicitly copy individual files and insert a copy's path into a local conversation draft. The source broker is read-only; no content is automatically sent and Full Disk Access is not requested.

This is a viewer-owned data-sharing broker, **not a filesystem allowlist or sandbox for arbitrary Pi/Python tasks**. Direct task access to original app data can still prompt, and invalid bookmarks may require reselection. Revoking a source and deleting its copies are separate actions. See [usage and privacy boundaries](docs/data-access.md).

## Compact history and local file links

The history count and Latest action sit beside search; `⋯` reveals role/file statistics, full notices and branch navigation. Search/filter/paging behavior is unchanged. Local Markdown file links use a click-only native opener with the selected session CWD; macOS source files use text-editor routing, errors are visible, and remote/preview contexts do not open local paths. See [formats and limitations](docs/local-file-links.md).

## 0.1.6 large-session details

Ordinary view/refresh downloads the latest 100 active-branch entries within a 256 KiB serialized response. Earlier-page cursors, whole-selected-branch search/filter counts and entry/branch navigation remain available. Giant records are explicit previews with cancellable original-JSONL chunk view/download, never silently truncated code/evidence. Export still reads the full session. Changed files invalidate old cursors/body references with a refresh notice; source history is never rewritten.

This bounds normal transport and retained memory, not cold indexing time or system-wide pressure from other applications.

## 0.1.5 folder switching and remote cache

Session sections initially show 100 rows with explicit show-more. Search covers all loaded sessions and off-page selection remains visible. Source/project caches reuse results while stale replies and canceled polls cannot overwrite a new selection.

A usable remote cache displays before background refresh; the UI reports cache age, phase and errors. First-time hosts still need initial sync. Cached snapshots are not live telemetry or an atomic whole-history/process snapshot. LAN latency does not eliminate cold indexing and GUI rendering cost.

## 0.1.4 list scaling and remote sources

Headers use bounded streaming reads; full-transcript legacy parent matching runs only for unmarked workers. Sidebar parent lookup is indexed. Process identity validation is batched; remote readers use only that host's captured snapshots, never desktop processes with the same PID. Caches are scoped to source, directory and snapshots.

No history is pruned and no Pi/worker is stopped. Remote cache state is not live telemetry. Multi-GB directories may still take seconds on their first cold load; cache-hit timing is not a universal cold-load guarantee.

## 0.1.2 running-indicator fix

- Yellow (busy) is a **compatibility inference from verified Pi identity and the last relevant pending transcript message** (user, assistant `toolUse` / toolCall, or toolResult), **not live SDK `isStreaming`**. Long thinking or tool execution with a verified Pi no longer loses yellow solely because JSONL has not changed for 60 seconds. A final assistant stop / error / abort does not light up an idle TUI.
- UNKNOWN identity permits only a short fresh-transcript weak fallback. An explicitly ended Pi / retained dead shell remains false; terminal presence is not busy activity.
- Match anchored `pi-subagent-task-*` process titles, not shell / tee mentions. Normal `pi_subagent_exit(exitCode=0)` metadata no longer hides preceding `agent_settled`.
- Remote PID age guards use captured source-host time, or fixed snapshot mtime for legacy captures; sync filtering includes `pi-subagent` titles. Remote state remains **the latest manually synced snapshot, not live status**.

This inference does not fully guarantee auto-retry, compaction, oversized / truncated JSON, or SSH-degradation behavior. Pure regressions and one local read-only inventory are not GUI / remote end-to-end acceptance.

## 0.1.1 compatibility update

- Inventory native `.pi/mcp.json` and legacy adapter `.mcp.json`, including source and exposure; this is not live connection status or project trust.
- Preserve native MCP / codemode / tool_search names, match nested and parallel results by `toolCallId`, and show full arguments when expanded.
- Distinguish `ended rmux` (finished worker, retained shell), `? rmux` (unknown identity), and exited panes. Browsing no longer automatically cleans up windows or runtime files.
- Continue through Pi CLI JSON mode with the session cwd and concurrent stderr diagnostics, without overriding model, extension, or tool settings.

Regression coverage uses mocks / a fake CLI, not live MCP, RMUX, SSH, or model integration.

## Desktop setup

Source builds are available; there is no verified official binary release yet. macOS is the primary development platform. Linux and Windows have partial code paths but are not claimed as fully tested desktop targets.

Install Node.js 22+, Rust 1.88+, [Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) and Pi, then run:

```bash
npm ci
npm run tauri dev
```

Install RMUX separately to use persistent terminal features. `npm run build:unsigned -- --bundles app --ci` builds only a local `.app` (no DMG) without requiring the maintainer's named signing certificate; it is not a notarized distribution. For daily maintainer updates, `npm run update:mac` uses the existing pinned certificate, verifies signatures, backs up the old app, then installs and relaunches. Use `npm run build:mac` to build and verify without installing. **Do not replace the daily signed app with unsigned output**, which can break permission continuity. See [development notes](docs/development.md) for stable signing and accessibility permissions.

## Isolated verification

```bash
npm run test:adaptation
npm run test:agy
npm run test:data-access
npm run test:local-links
npm run test:history-controls
npm run test:detail
node scripts/test-sidebar-paging.mjs
npm run build
cargo test --offline --manifest-path src-tauri/Cargo.toml running_diagnostics -- --skip live_running_inventory
cargo test --offline --manifest-path src-tauri/Cargo.toml runtime_tests -- --test-threads=1
cargo test --offline --manifest-path src-tauri/Cargo.toml runtime_inventory_fake_cli_isolated -- --test-threads=1
cargo test --offline --manifest-path src-tauri/Cargo.toml adaptation_tests -- --test-threads=1
cargo test --offline --manifest-path src-tauri/Cargo.toml data_access_tests -- --test-threads=1
cargo test --offline --manifest-path src-tauri/Cargo.toml local_links_tests -- --test-threads=1
```

The Unix fake CLI test requires Python 3. On macOS, prefix the Rust command with `PATH="$HOME/.cargo/bin:$PATH"` to select an already-installed rustup toolchain if needed; Rust ≥1.88 is required, not dependency upgrades. Full `cargo test` includes local-data / RMUX tests and is not an isolated acceptance check.

Features include project grouping, message/tool rendering, nested subagents, terminal status, local Pi continuation, configuration browsing and HTML export.

Explicit parent UUIDs resolve worker → grandchild links using canonical paths (preferring real files over mirrors). Missing, self/cyclic or ambiguous explicit lineage stays unresolved without guessing. Sidebar main groups still show direct children; nested worker parent labels appear in the subagent section.

[Changelog](CHANGELOG.md) · [Issues](https://github.com/roshameow/pi-session-viewer/issues) · [MIT](LICENSE)

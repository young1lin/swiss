# Running it

Part 05 of [§host](README.md), chapter 0004 of the [swiss specification](../../SPEC.md).

## §host.gui — The panel in its own window

`swiss gui` — the sign-in link `open` mints, spent by a window instead of a tab. On Windows
and macOS (ADR-038), tao's message loop, wry's system WebView2/WKWebView surface and tray-icon
provide the shell; no browser engine, web bundler or updater rides along. Linux keeps the
headless shape — the gateway serves, whatever browser is at hand looks.

On Windows or macOS, launching the executable without arguments takes the same GUI path.
The macOS `swiss.app` bundle names `Contents/MacOS/swiss` as its executable, so Finder opens
the window directly; `swiss start` retains its explicit daemon/browser behavior.
An explicit `swiss gui` instead re-enters the binary as `gui --foreground`, with its streams in
the home's `gui-<port>.log` and a detached process session, reports the child's pid and returns
like `swiss start`; it never holds the terminal or a wrapper's output pipe until the window exits. `gui -f` keeps the native
event loop in the calling process for debugging. A double-clicked app stays in its own process,
so Finder/Explorer continues to own the application lifetime. Early window/WebView2 failures
use a native error dialog on Windows. Explicit commands and `--help`/`--version` keep their CLI
dispatch; `gui --help` and `gui --version` finish without opening a window.

- **Startup.** The command resolves its gateway exactly like every other (`--port`, then
  `SWISS_PORT`, then the home's config, then 19999) and runs the same idempotent
  `start_daemon` sequence on a side thread, so the window pumps from the first frame, loads
  the one-time link the moment it is minted, and shows the reason and the log tail in-page
  when the gateway never comes up (`gui::tests::a_gateway_that_never_comes_up_reports_the_log_tail`).
- **One window per gateway.** The single-instance mutex is named by port and home, not by
  desktop: a second `swiss gui` under another `SWISS_HOME` or another port is another gateway
  and gets its own window — a config switch can never end up looking at the standing one —
  while a second launcher for the SAME gateway signals a named event, brings the standing
  window (hidden in the tray, since closing hides) to the front, and exits
  (`gui::tests::one_window_per_gateway_not_per_desktop`).
- **macOS instance and Dock.** A file lock and private Unix socket under the selected home
  enforce the same per-gateway identity; a second launch raises the owner, and a stale socket
  is removed only after claiming the lock (`gui::unix_instance::tests`). Reopening from the
  Dock restores the hidden window. The application menu supplies About, Hide and Quit.
- **Tray.** Open — and a double-click on the icon — re-shows the window; Exit is the way out,
  because closing hides to the tray: the gateway outlives windows. The tray's and the title
  bar's icon is the brand mark itself (`assets/logo.svg`), drawn in code from the SVG's own
  geometry — tile, fanned tools, rivet (`gui::tests::the_brand_icon_draws_the_mark_not_a_plain_tile`).
- **Webview profile.** The webview keeps its supported profile data under `<home>/gui-webview`, following
  `SWISS_HOME` like every file the tool writes — never beside the exe.
  On macOS, WKWebView instead uses a persistent website-data-store identifier derived from
  the selected home and port, isolating cookies and localStorage between gateway windows
  (`gui::tests::the_mac_webview_store_is_stable_and_isolates_homes_and_ports`).
- **Window integration.** The native caption follows the panel's resolved light/dark theme
  and plugin name, while Windows keeps ownership of dragging, resizing, snapping and the
  window buttons. The narrow WebView bridge accepts only theme, caption, zoom and move messages
  from `http://127.0.0.1:<this port>/`; other origins, paths, ports and commands are refused.
  The startup HTML cannot be revisited after panel navigation: Back and Forward still traverse
  the panel's own history. The desktop replaces browser context menus with the panel's localized
  menu for editing, selected text and links, leaving page-owned menus and terminal copy/paste in
  control; browser tabs retain their own context menus (`desktop.test.ts`).
- **Window preferences.** `<home>/gui-window-<port>.json` holds the normal client size in
  logical pixels, physical position, maximized state, last caption theme and text zoom.
  A corrupt file falls back to defaults. A disconnected monitor's position is discarded;
  startup fits the saved position's connected screen (falling back to the primary screen)
  and keeps a 960×640 logical-pixel minimum. Ctrl+plus,
  Ctrl+minus and Ctrl+0 change/reset text zoom (80–150%), persisted across window launches.
  Closing, losing focus and the tray's Exit save preferences without changing gateway state.
  Normal placement is sampled after the native message batch settles, so maximize's
  intermediate border coordinates never replace the normal window's restore position.
  `gui::desktop::tests` covers preference recovery, monitor removal and bridge validation;
  native caption theme, minimize/restore and persistence are walked on 19998 (§testing.live).
- **A moved gateway.** The panel posts `move:<port>` once its gateway answers on the port it
  moved to (§host.port). A window belongs to one port, so a window for the new port takes over:
  this one saves its preferences, gives them to `gui-window-<port>.json` when that file does not
  exist, launches the new port's window with `SWISS_PORT` set to it (an inherited value would
  sign it into the port that was left), and exits once that launch succeeded; a failed launch
  keeps this window. Only this window's own origin may send it, and only for a port from 1024
  that is not its own (`gui::desktop::tests::the_panel_hands_the_window_to_the_port_its_gateway_moved_to`).

## §host.daemon — Daemon, pid file, logs, build stamp

- **Detach.** `swiss start`, and any `swiss setup` or `swiss connect` that has to start a
  gateway, spawns `serve` with no job object: `CREATE_NEW_PROCESS_GROUP | CREATE_NO_WINDOW` on
  Windows, a new session (`detach_command`, `setsid`) on Unix. So the daemon survives the CLI and
  the terminal or Agent shell that ran it. Only "my own child is still alive" counts as started —
  the loser of a racy double start cannot report success.
- **Attribution.** `start` hands its own pid and argv to the daemon in `SWISS_SPAWNER` (removed
  from the environment at boot); the first log line, `gateway booted`, records it with the
  parent process, so "who started this instance" is answerable after the fact.
- **The daemon signal.** `SWISS_SPAWNER`'s presence at boot, read before it is removed, is
  also what makes this process a daemon. It becomes `BootInfo {port, is_daemon}` in
  `RuntimeServices`, set once by `server.rs`; a test composition sets it explicitly.
  `is_daemon` is true only for a `serve` that `swiss start` spawned, the start at sign-in
  included. A foreground `start -f` and a bare `serve`, the test instance among them, are not
  daemons. Starting apps with swiss is the one thing it gates (§process.apps).
- **Std handles.** Both the detaching `start` and the `serve` path call
  `keep_std_handles_from_children()` before any spawn. A daemon's stdout and stderr are its
  log file, and a child that outlives the gateway (§process.detached) must not hold
  `gateway-<port>.log` open.
- **Launcher noise.** The daemon's environment is the user's, not the launching shell's. One
  list (`swiss_core::env`, case-insensitive) is removed on both paths (`start` via
  `env_remove`, `serve` in-process before any thread): `NO_COLOR`, `CI`, `TF_BUILD`,
  `GITHUB_ACTIONS`, `CLAUDECODE` and `CLAUDE_CODE_*`, `DSH_*`, `WT_SESSION`/`WT_PROFILE_ID`,
  `TERM_PROGRAM*`. It is a blocklist: `PATH`, `HOME`, proxies and `SWISS_*` stay.
- **PATH repair** at boot adds `~/.local/bin`, `%APPDATA%\npm` and `~/.cargo/bin`. Command
  resolution follows `PATHEXT` and never tries extensionless spellings on Windows (os error
  193).
- **Pid file** `gateway-<port>.pid`: five fields, parsed strictly (a partial record is
  rejected, a torn file means not running).
- **Stop.** `POST /api/shutdown` → wait up to 10 s for the port to close → tree-kill. A live pid
  that is not serving is refused a blind kill without `--force`.
- **Status** reports the running build (`/health`) against the binary on disk (`--version` of
  the pid file's entry) and says "restart to pick it up" when they differ; `--json` carries
  `build` and `diskBuild`.
- **Build stamp.** `build.rs` sets `SWISS_GIT_HASH` (`<short>` or `<short>-dirty`),
  `SWISS_BUILD_TIME` (RFC 3339 UTC), `SWISS_TARGET` (the rustc target triple) and
  `SWISS_CHANNEL` (`release` when the dist job sets it, otherwise `dev`). The hash and
  the time are `unknown` without git, and the target is `unknown` when cargo did not set it —
  the build never fails for a missing stamp. `build_info()` serves `{hash, time, version, target, channel}`.
  `swiss --version` prints `swiss <version> (<hash>, <time>)` and does not include the target.
  At boot a background task deletes `<exe>.old` and `<exe>.old.*` beside the binary. It
  skips that delete while `<data dir>/update/update.lock` names a live pid, because that
  updater still owns the parked exe. A lock whose pid cannot be read is stale for this check;
  updaters exclude each other through `update.guard` (§host.cli), not through this file.
- **Logs.** JSON lines `{ts, level, msg, extra?}` on stderr, redirected by the daemon into
  `gateway-<port>.log`, rotated at 10 MB keeping one generation. Stdout belongs to the command, so
  a state migration that logs during `swiss export` or `swiss api` cannot reach a redirected
  document. `swiss logs -f` follows by polling (Windows change notifications are unreliable for
  appends).
- **First run** creates the private home, seeds the echo config and ensures a token exists.
- **Orphan reaping.** The kill-on-close job holds only while the gateway lives; after a hard
  kill the next boot tree-kills the pids in `.proc-pids-<port>.json` — after probing the port
  (a live instance's ledger is left alone) and skipping any live pid that is not a descendant.

## §host.port — Moving the gateway to another port

A move is a restart elsewhere. The gateway hands its port to a detached process of its own,
exits, and that process starts it on the new port and saves the port for every later start
(`gateway.config.json`'s `port`; `SWISS_PORT` still wins, §host.daemon). Three callers ask for
one: the System page's sheet (§panel.settings), the assistant's `swiss_port_set` (configure,
so Ask first asks, §host.tools) and `swiss port <port>` in a terminal.

- **Routes.** `GET /api/gateway/port` is `{port, url, moving, last}`: `moving` the port a move
  in this process is going to, else null; `last` the record of the last move, with a masked
  `logTail` when the new gateway failed to start. `POST
  /api/gateway/port {port, clients?, carry?}` asks for one and answers 202 `{from, port, url,
  clients, restarting: true}`. `clients` (default true) rewrites the Claude Code, Codex and
  Cursor entries that point at the old port, as `swiss connect` writes them, from the user's own
  config homes. `carry` is the page's storage (below).
- **Refusals** carry `params.port`, so the panel says them in its own words: 400 `port.invalid`
  (no integer port, a non-boolean `clients`, a `carry` that is not a map of strings), 400
  `port.range` (outside 1024 to 65535), 409 `port.same`, 409 `port.busy` (something answers
  there, or a bind on loopback or on the listen host fails, as a Windows excluded range does),
  409 `port.moving` (one move at a time; its port is the one under way), 409
  `port.cannotDetach` (the gateway runs in a job that kills its children; `swiss port` from an
  independent terminal can supply the worker), 500 `port.spawn`, 503
  `port.unmounted` (a composition with no hand-off, as the test harness).
- **The hand-off.** The route spawns `swiss port <to> --from <from> --pid <self>
  [--no-clients]` detached (§host.daemon Detach), its output in `<data>/port-move.log`, and
  then shuts the gateway down: 300 ms after answering a person; for an assistant caller
  (`assistant:<run>`), once no assistant send is under way (at most two minutes) and 500 ms
  more, so the answer that says so reaches the window. The hand-off waits for the old pid to
  exit (at most five minutes; past that nothing starts), drops that pid's pid file, and starts
  the gateway on the new port (60 s). When that start fails it starts it on the old port again,
  so a failed move never leaves the machine without a gateway. Then it rewrites the clients.
  `<data>/port-move.json` is the record: `{from, to, at, state: moving|done, ok, done?, back?,
  error?, clients?, clientsError?}`.
- **Signing in there.** The session cookie is per port (`swiss_session_<port>`, §host.session)
  and signed with the home's key, so the old gateway mints the new port's cookie and the 202
  sets it; a browser sends a cookie to every port of its host. `POST
  /api/gateway/port/follow {carry?}` does the same for a page that did not post the move (the
  assistant window): 200 `{port, url}` with the cookie while a move is under way, else 409
  `port.none`.
- **Storage.** localStorage is per origin, and the new port is another origin. The page posts
  its whole storage as `carry` with the move or the follow; the gateway writes
  `<data>/port-move-carry.json` `{from, to, atMs, storage}`. `GET /api/gateway/port/carry` on
  the new port answers `{storage}` once, deleting the file, when `to` is this port and it is
  under 15 minutes old; any other file is deleted and the answer is `{storage: null}`. At boot
  the panel takes it: it clears this origin's storage, writes every key, and reloads. The
  storage rides the signed-in session, never the URL or `window.name`, which any page linking
  to the panel could write: a planted key could switch the assistant to Full access.
- **Following.** The page polls `<new origin>/health` (no-cors) and its own `/health` every
  500 ms. When the new port answers, a desktop window posts `move:<port>` (§host.gui) and a
  browser tab opens the same path on the new origin. Its own origin going down and answering
  again means the move came back: the page says so, from `last.back`, and repaints. Past five
  minutes it says the new port has not answered and names `swiss port`.
- **The command.** `swiss port` prints the port, the address and the last move (`--json` the
  same as one document). `swiss port <port>` with no gateway running saves the port and says
  when `SWISS_PORT` overrides it; with one running, it posts the move with `clients: false`,
  waits for the record to say done (at most 330 s), and rewrites the clients from the
  terminal's own environment, so a `CLAUDE_CONFIG_DIR` or `CODEX_HOME` set there counts.
  `--no-clients` leaves them.
- **An independent terminal.** On `409 port.cannotDetach`, the terminal starts a detached
  worker from its own job. The worker announces its source, destination and process identity
  under a fresh ticket in this home. The terminal resubmits the move with `terminalHandoff`
  holding that ticket. The same admin gate, port checks and single-move reservation apply.
  The gateway records its own PID and executable for the worker, then claims the ready file
  with a rename before shutting down. A worker that receives no hand-off cancels its ticket
  after 30 seconds. Once claimed, the worker completes the restart, rollback and requested
  client rewrites even if the terminal closes. A terminal that cannot detach a worker leaves
  the gateway running.

Tests: `port_move::tests` (the command line, the refusals, one move at a time),
`tests/adminapi/port.rs` (the routes, the hand-off planned once, the follow, the carry once and
stale, a gateway that cannot detach), `gui::desktop::tests::the_panel_hands_the_window_to_the_port_its_gateway_moved_to`,
`system-port.test.ts` (the row, the sheet, a refusal, following in a tab and a window, a move
that came back, the assistant's follow, the carry taken once). Walked on 19998 (§testing.live).

## §host.ops — Production, the test instance, deploys

- **19999 is production.** It runs from `bin\swiss.exe`, a copy of the build output that git
  ignores — never from `target\`. The linker and the daemon never share a file, so a build
  happens while the old daemon serves. `bin\` is the main checkout's, also for a deploy run
  from a linked worktree: that worktree's tree is built, and the exe lands where PATH and
  `swiss autostart on` look.
- **Deploy** only with `scripts/deploy.ps1`: gates (unit tests, the integration suite,
  clippy; `-SkipGates` skips all) → release build → stop → copy into `bin\` (retried while the
  old process releases its handle) → start → status → prove `/health`'s `build.hash` equals
  `bin\swiss.exe --version`, or fail with both values. After that proof it runs
  `swiss skill install --installed` once and prints the output; a non-zero exit is a warning,
  not a failed deploy. The outage is stop + copy + start, and
  the script prints it. `-Quick` is the operator's quick deploy, to see a change live: no
  gates, and the `quick` profile (the release profile without LTO, 16 codegen units,
  incremental, into `target\quick`) in place of the release build — minutes sooner, a larger
  exe, the same proof; the release profile stays the shipping build.
- **The stamp names the tree.** `build.rs` re-runs only when HEAD or a branch ref moves, so a
  build's `-dirty` mark can outlive the change that caused it, or miss an edit made after it.
  Before the build the script asks git what the stamp should be (`git rev-parse --short HEAD`,
  `-dirty` while `git status --porcelain` lists anything) and touches `build.rs` when the last
  build's stamp differs; after it, a binary stamped otherwise fails the deploy before the stop,
  production untouched. A dirty tree still deploys, and the script says so.
- **19998 is the test instance** (`scripts/test-instance.ps1`): `-Start` copies the state files
  (not pid, log or terminal files) into `%LOCALAPPDATA%\swiss-test-home`, sets `SWISS_HOME` and
  `SWISS_PORT=19998` and serves; `-Stop` kills **only the process owning port 19998**, never by
  image name; `-Fresh` starts from an empty home. The copy works because DPAPI binds
  `master.key` to machine + user, not directory. Saves on 19998 touch only its own home.
- **The test instance never manages the operator's apps.** Once `/health` answers, `-Start`
  replaces `plugins.process.config.apps` through the API with the demo apps of
  §process.verify. The copied list would otherwise show the real cc-otel, whose Stop would
  reach the real process. A `serve` never starts apps on its own (§host.daemon), so nothing
  real starts in the meantime.

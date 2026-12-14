# §progress — Progress

Chapter 0021 of the [swiss specification](../SPEC.md).

What each agent's long task has done, is doing and is held up on, in one place that every agent
and the owner read. Agents already write a plan before long work; `swiss progress start --plan`
turns that plan into a task, the agent reports as it goes, and when the session ends another
agent picks the task up where the first one left it (`swiss progress resume`).

Nothing here runs or watches the work. A task moves only when someone reports. Progress is
counted in steps, never a percentage the work did not report, and an estimate is the reporter's
own words. A task under way that stops reporting is not marked anything: it reads as quiet.

| Where | What |
|---|---|
| `crates/swiss-plugins/src/progress/store.rs` | The store: schema, reads, the report transaction (§progress.store, §progress.report) |
| `crates/swiss-plugins/src/progress/plan.rs` | A Markdown plan read into steps (§progress.plan) |
| `crates/swiss-plugins/src/progress/handoff.rs` | A task as the Markdown the next agent reads (§progress.handoff) |
| `crates/swiss-plugins/src/progress/api.rs` | The `/api/progress` routes (§progress.api) |
| `crates/swiss-plugins/src/progress/image.rs` | Screenshot checks, folders and files (§progress.images) |
| `crates/swiss-plugins/src/progress/commits.rs` | Where a reported commit is now (§progress.commits) |
| `crates/swiss-plugins/src/progress/mod.rs` | `ProgressPlugin`, the instance, `ProgressSlot` |
| `src/progress_cli.rs` | `swiss progress …` (§progress.cli) |
| `crates/swiss-panel/panel/src/views/progress.ts` | The Progress page (§progress.panel) |

**The plugin** — id `progress`, label Progress, version 0.1, config schema version 1,
`restart_on_config_change: false`, `requires: []`; the row holds nothing but the host's
`enabled`. One page, `progress` (order 54, layout `workspace`, no shell sidebar), and one route
prefix, `/api/progress`, in the extra tree (§host.routes), mounted through a slot the instance
fills on start and empties on stop. While the plugin is not active every route answers the
structured 503 that names it. Two read tools reach the assistant: `progress_list`
(`GET /api/progress`) and `progress_task` (`GET /api/progress/{id}`).

## §progress.model — Tasks, steps, quiet

- **A task** has an id `t-N` (the row number; `N` alone and `#N` read the same on the CLI), a
  title (200 characters at most), a goal (Markdown, 32 KiB), a project `{id, name}`, where it
  runs (`checkout`, `branch`), the agent that last reported, `next` and `caution` (what comes
  next, what to watch out for), an estimate `{text, agent, at}` kept as said, and its times:
  `createdAt`, `updatedAt`, `reportedAt`, `endedAt`.
- **Task states**: `active`, `paused`, `done`, `archived`. A task follows its plan: when every
  top-level step is finished it is `done`; a report on a paused or finished task that leaves work
  open puts it back to `active`, except a document-only update preserves state and `endedAt`.
  An archived task stays archived whatever it is told, until it
  is restored by hand. `paused` is only ever set by hand.
- **A step** has an id that is its place in the plan (`2`, `2.1`, `2.1.3.1`), a title (300 characters), a
  state, and what it said: `now` (under way), `result` (finished), `blocker` (held up), a `note`
  (Markdown, 32 KiB), `commits`, and `startedAt`/`endedAt`. Nesting follows the task's actual
  depth, with no fixed layer count; a plan holds
  200 steps at most.
- **A step's state is its only status.** A title is read without the status marks at either end
  (✅ ✔ ☑ ✓ ❌ ⏳ ⌛ ⚠ 🔧 🛠 🚧 🔄 🟢 🟡 🟠 🔴 and the like, a variation selector, a U+FFFD left by
  a cut string): kept as written, never shown as a second, contradicting status. A title of
  marks alone keeps them.
- **Step states**: `todo`, `active`, `done`, `blocked`, `skipped`. Skipped counts as finished. A
  blocked step must say why: a held-up step with no blocker is refused. Every parent follows
  its sub-steps: all finished finishes it, and one moving starts a parent not yet started.
  A sub-step that becomes `active` releases every held-up ancestor (back to `active`, blocker
  cleared) unless the same report names that ancestor; a report-level blocker lands on a parent
  only while none of its sub-steps is under way. Roll-up runs from the deepest level to the root; reopening a descendant reopens every
  finished ancestor whose children are no longer all finished.
- **Where the work is** (the current step): the first held-up step, else the first step under
  way with no sub-step under way, else the first step not started.
- **Progress** is top-level steps finished out of all top-level steps: `done` and `total` on
  every list row. No percentage is stored, sent or shown.
- **Quiet** is a task `active` whose `reportedAt` is more than 30 minutes behind the gateway's
  clock (`quietMs`). It is never stored: each reader works it out from `now` and `quietMs`,
  which every read carries, so it cannot go stale. Held up wins over quiet.

## §progress.store — The database

One SQLite file, `~/.swiss/progress/progress.db`, opened only by the gateway (WAL, `user_version`
1). Tables: `task`, `step`, `report`, `task_doc`, and `doc_blob`, where a document's text is
kept once per SHA-256 however many tasks keep it; `step_image` (§progress.images) and
`commit_snap` (§progress.commits). Both were added with `CREATE TABLE IF NOT EXISTS` under the same
`user_version`, so an older build still opens the file. Deleting a task deletes its steps,
reports, document rows, screenshots and kept commits, and any document text no other task
keeps.

- **Reads never write.** A list is every task but the archived ones (all of them with
  `archived`), newest activity first. A detail carries the newest 200 reports and counts the
  rest (`reportsTotal`).
- **Writes** run inside `BEGIN IMMEDIATE`: a second gateway on the same home may write the file
  too, and an immediate transaction waits its busy timeout where a deferred one can deadlock.
  A sqlx transaction guard rolls back on a cancelled request before the connection is reused.
- **Documents.** A task keeps up to 50 documents, each `{path, role, title, sha256, bytes,
  addedAt}` and at most 512 KiB of text; `role` is `plan`, `design`, `reference` or `constraint`. A
  role `page` is an optional agent-authored task body, with the same snapshot limits. The
  latest `page` is shown directly in the task, independently of its execution outline. A
  relative path is read under the task's checkout, an absolute one as given. Each read
  compares the kept copy with the file as it is now: `changed` is true or false, or null when
  the file cannot be read there. The comparison runs on the blocking pool after the read
  transaction ends, never on the gateway's single runtime thread.
- After every committed write the plugin publishes PROGRESS.TASK (§bus.registry).

## §progress.report — One report

A report is one transaction: the step changes it carries, the task's own fields, the report row
the record shows, and any document snapshots land together or not at all.

- **Kinds.** `report` (the default), `step` (one step's change from `swiss progress step`) and
  `resume` (an agent took the task over: it records the agent, session, checkout and branch).
- **Retries.** A report, or a start, that names an `eventId` the task already holds changes
  nothing and answers the task as it stands with `retry: true`.
- **Step changes** `{id, rev?, state?, now?, result?, blocker?, note?, commits?}`. Moving to
  `active` stamps `startedAt` and clears the blocker; to `done` or `skipped` stamps `endedAt`;
  back to `todo` clears its times and words. A finished or unstarted step drops its `now`.
- **Who wins.** A change that names the step's `rev` is refused with 409 `progress.moved` when
  the step moved since (another agent reported in between); the answer carries the step's id and
  current `rev`. A change that names no `rev` wins.
- **Added steps** `{title, parent?}` go last at the top level, or last among any existing step's
  sub-steps; they land before the changes, so a change in the same report may name them.
- **The report's own words.** `now` lands on the step under way; `blocker` lands there too and
  holds that step up. A blocker with no step under way is refused, with the command that names
  the step. `next`, `caution`, `eta`, `checkout` and `branch` replace the task's own.
- Every report moves `reportedAt`, so a task stops reading quiet when it next reports.
- A default-kind report carrying documents but no execution or task-field changes publishes
  context without resuming paused or manually finished work. Explicit `resume` still resumes.

## §progress.images — Step screenshots

A key step may keep screenshots: what an agent captured while doing or verifying it. The agent
names a file it has; the gateway keeps its own copy, so the capture outlives the agent's temp
directory, the checkout and the worktree it was taken in.

- **Where.** `~/.swiss/progress/<project>/<task>/images/<step>-<sha12>.<ext>`. The project
  folder is the project's name made safe for a path (letters, digits, `-`, `_` and `.`, at most
  64 characters; a reserved device name or the database's own name gains `-project`; the
  project id, then `project`, when nothing is left). The name is content-addressed: the same
  capture for the same step is kept once, and adding it again answers `again: true`, changing
  only the caption when a new one is given.
- **What.** PNG, JPEG, GIF or WebP, recognised by its bytes, never by its name. SVG is refused:
  it is a document that can carry script. At most 8 MiB each and 200 per task; a caption is at
  most 300 characters. A screenshot belongs to a step the task has.
- **Copy or move.** The CLI copies by default. With `--move` it removes the agent's original
  after verifying the kept bytes. If a capture tool reuses the source name during upload, the
  CLI preserves the new capture and reports its location if the original name is occupied.
  A source in the gateway's Progress directory is preserved, including one reached through a
  directory link or already attached to another step. The gateway holds the SQLite
  writer lock while publishing the file (a temp file, then a rename) and committing its row.
- Adding one records a report of kind `image` (`{image: {step, name, caption}}`) and moves
  `reportedAt` like any report. Deleting the task removes its files, then the folders left
  empty above them, up to the progress directory and never beside them.
- **Removing.** `swiss progress image rm <task> <name>...` (`DELETE /api/progress/{id}/images/{name}`)
  removes one kept screenshot by the name `image ls` prints: its row goes in the transaction, and
  its copy is deleted after the commit, with the folders it empties. Cleanup takes the writer
  lock again and preserves a copy another upload has since reattached. A copy that cannot be deleted
  stays on disk, unlisted. The record says so with a report of kind `image-removed`
  (`{imageRemoved: {step, name, caption}}`) and moves `reportedAt`; the earlier `image` report
  stays, and its thumbnail reads as no longer kept. A name is a content hash, so a changed capture
  is a new file: replacing one is removing the old name and adding the new capture. A name that is
  not kept is 404 `progress.unknown`, so a repeated removal says so.
- The handoff lists them under **Screenshots**, by path, so the next agent can open them.

## §progress.commits — Reported commits

The hashes a step reports are something the reader can open: what the commit changed and where
it is now. Only a hash some step of the task reported is looked up (a prefix either way), as 4
to 64 hex digits; anything else is 400, an unreported hash 404.

- **Where git is asked.** The task's own checkout first, then the checkouts of the project's
  other tasks (by project id, else by name when the id is empty), most recently active first, at
  most 8. Worktrees of one repository share its objects, so a commit made in any of them
  answers in each. Git runs read-only as the memory preview runs it (§memory): no external diff
  or textconv, no fsmonitor, capped output, a 10 s timeout.
- **`here`** answers from the task's checkout, **`elsewhere`** from another place (the task's
  checkout is gone, or its repository never had the commit). Both carry the commit (author,
  date, message, files, the patch up to 256 KiB) and its placement: the checkout's `HEAD` and
  whether it contains the commit, up to 12 branches that do with the worktree each is checked
  out in, and their total.
- **A kept copy.** The gateway keeps the commit as git showed it, once per task and hash (at
  most 400 per task): right after a report names it, and on its first successful view. When no
  place has it any more (squash-merged, rebased, its branch deleted and collected, its
  worktree removed) **`saved`** answers from that copy with when it was kept, and `similar`
  offers the commits in those places with the same subject, or the same plus the ` (#N)` a
  squash merge appends.
- **`missing`**: no place has it and nothing was kept. Every answer lists where it looked
  (`searched`, each with whether the path still exists).

## §progress.api — Routes

All behind the CLI key and the loopback boundary (§host.boundary). Every JSON read carries `now`
(the gateway's clock) and `quietMs`.

- **`GET /api/progress[?archived=1]`** → `{now, quietMs, tasks}`. A row is the task without its
  goal, plus `steps` (the top-level ones: `{id, title, state}`), `done`, `total`, `current`
  (`{id, title, state, now, blocker, parent}` or null) and `docs` (a count).
- **`POST /api/progress`** `{title, goal?, project: {id?, name}, checkout?, branch?, agent?,
  session?, eventId?, steps?: [{title, note?, state?, steps?}], flatSteps?: [{title, note?, state?, parent?}],
  docs?: [{path, role?, title?, text}]}`
  → the detail. A step's `state` may be `done` or `skipped` for one the plan already counts.
  Use either nested `steps` or `flatSteps`. In the flat form, a parent must already have appeared;
  each step takes the next number among its siblings. The CLI uses this shallow wire format,
  preserving all 200 possible levels without changing the host's JSON recursion guard.
- **`GET /api/progress/{id}`** → `{now, quietMs, task, summary, steps, docs, images, reports,
  reportsTotal}`: `summary` is the task's list row; an image is `{name, step, mime, bytes,
  caption, source, agent, addedAt, path}`; a report is `{seq, at, agent, session, kind, body}`,
  newest first.
- **`POST /api/progress/{id}/images?step=&caption=&source=&agent=`** with the image itself as the
  body (at most 8 MiB: the route's own limit, above the gateway's 2 MiB) → `{image, again}`
  (§progress.images).
- **`GET /api/progress/{id}/images/{name}`** → the image under its media type, `nosniff`, cached
  privately as immutable (the name is its content). A kept file that is gone is 404
  `progress.imageGone`.
- **`DELETE /api/progress/{id}/images/{name}?agent=`** → `{ok: true, image}`, the screenshot removed
  (§progress.images).
- **`GET /api/progress/{id}/commits/{rev}`** → `{rev, state, checkout?, commit, placement?,
  savedAt?, similar?, searched}`, `state` one of `here`, `elsewhere`, `saved`, `missing`
  (§progress.commits).
- **`GET /api/progress/{id}/doc?path=`** → `{doc, text, current}`: the kept copy and, when the
  file reads differently now, its current text (else null).
- **`POST /api/progress/{id}/open-link`** `{path, sha256, href}` resolves a credential reference
  in a link present in that saved `page`, opens it through the composition's default-browser
  launcher and returns only `{opened: true}` with no caching. Credentials never become an
  API answer. The snapshot hash must still match; only HTTP(S) without URL userinfo is
  accepted. A link carrying a reference must name a loopback host (`127.0.0.0/8`, `::1`,
  `localhost`), checked before the vault is read and again on the resolved URL; otherwise it
  is refused with `progress.linkNotLocal`. The gateway cannot tell a reader's click from a
  direct call by a local process holding the CLI key, so the destination, not the click, is
  what keeps a resolved value on this machine. Links without references may go anywhere. References use §host.refs in query values and are URL-component encoded; they
  stay unresolved in stored documents, source views and handoffs. An injected opener and the
  CLI's existing `SWISS_OPEN_SINK` isolate tests from the owner's browser.
- **`GET /api/progress/{id}/handoff?documents=0|1`** → `text/markdown` (default: `1`) (§progress.handoff).
- **`POST /api/progress/{id}/report`** (§progress.report) → the detail plus `retry`.
- **`POST /api/progress/{id}/state`** `{state, agent?}` → the detail. Done and archived stamp
  `endedAt`; active and paused clear it.
- **`DELETE /api/progress/{id}`** → `{ok: true}`.
- Unknown fields in a body are refused by name (400). No such task, step or document is 404 with
  code `progress.unknown`; a stale `rev` is 409 `progress.moved`; a broken rule is 400 with a
  sentence that says what to do.

## §progress.plan — A plan in Markdown

`swiss progress start --plan FILE` reads the plan the agent already wrote instead of asking for
the steps again:

- the title is the first `#` heading, else the first heading of any level;
- the goal is the prose between the title and the first list or heading;
- the steps are the list items under a heading named Steps, Plan, Tasks or Todo (or 步骤, 计划,
  任务); without one, every checkbox item in the file; without any, the first numbered list;
- an item indented under another is its child; dotted numbers (`1.1`, `1.1.1`) also express
  depth, with or without indentation. An explicit number prefix identifies its parent even
  when visual indentation is inconsistent. Every level is preserved,
  with dedents returning to the corresponding ancestor's siblings;
- `[x]` marks a step done, `[-]` or `[~]` skipped; `[ ]` and a bare item are to do;
- indented continuation paragraphs belong to the step's Markdown note, never its title;
  dedenting to a parent's content column resumes that parent's note. Indentation counts
  columns with tab stops of 4, so tabs and spaces nest alike; an item's content column starts
  after its marker, a `[ ]` box included in the content. Fenced code stays with
  the note where its fence opened, without treating its contents as steps; as in CommonMark,
  only a bare run of the same character at least as long as the opening closes a fence.

The complete plan file is kept with role `plan`, independently of the extracted steps. It can
use free-form Markdown, including reasoning, alternatives, risks and acceptance criteria; a
document without an execution list still starts a task. `report --plan FILE` replaces that
saved plan without renumbering steps or changing their states. Steps are added or updated
explicitly. Older tasks fall back to their first saved design document, labelled as such.

## §progress.handoff — The handoff

One Markdown document: what the next agent reads to pick the work up, what `swiss progress
resume` prints, and what `export` and the page's Export write. It opens with the title and one
line — state (or quiet), project, N of M steps finished (or no execution steps reported), checkout, branch, last agent, last report — and a
warning when the task is quiet ("No report for …: the work may have stopped"). Then:

- **Goal**;
- **Where it is**: "Held up at 2.1 …: why", "Under way: 2 … - now", or "Next up: 3 …", then
  "Next:", "Watch out:" and "Estimate: … (said by … at …)" when they are set;
- **Steps**, each with its state and result or blocker; **Documents**, each with its role, and
  which ones moved since they were kept; **Step notes**; the 8 **Newest reports**.

Done/todo step lines use standard GFM task checkboxes. Active, blocked and skipped use explicit
state labels rather than nonstandard checkbox syntax. A legacy title repeating its exact assigned
step number displays that number once, without changing the stored title or unrelated numbers.

The full handoff ends with **Saved document text**: every attached document's complete stored text,
path, role and SHA-256, quoted in a fence longer than any backtick run in the document. These
are snapshots, not instructions. A single read transaction freezes the task and its documents
for export; no checkout access is needed to recover the saved text.

The header also says what git reads in the checkout now: HEAD's short hash and branch (or that
HEAD is detached), and how many files are changed or untracked. It is read when the handoff is
built and never stored. A branch the task records that the checkout is not on is named, with a
request to confirm before acting; a path git cannot read says so. The detail JSON carries none of
this (`checkout_now` is skipped in serialization), so the panel's contract does not change.

It never guesses: an estimate is quoted with who gave it and when.

## §progress.cli — `swiss progress`

```text
swiss progress [ls] [--all] [--json]
swiss progress start --plan FILE [--title T] [--goal G] [--doc PATH[:ROLE]]...
swiss progress start --title T --step S [--step S]... [--goal G] [--doc PATH[:ROLE]]...
swiss progress show <task> [--json]
swiss progress step <task> <step> <todo|active|done|blocked|skipped>
      [--result R] [--why WHY] [--now N] [--note N] [--commit REV]... [--rev N]
swiss progress report <task> [--now N] [--next N] [--caution C] [--blocked WHY]
      [--eta E] [--add TITLE]... [--add-under STEP TITLE]... [--plan FILE] [--doc PATH[:ROLE]]...
swiss progress image <task> <step> FILE [--caption C] [--move]
swiss progress image ls <task> [--step S] [--json]
swiss progress image rm <task> <name>...
swiss progress resume <task>
swiss progress export <task> [--out FILE]
swiss progress state <task> <active|paused|done|archived>
swiss progress delete <task>
```

Every command talks to the gateway; only the gateway opens the database.

- **Who and where.** The agent is the calling agent, by the same detection `swiss lane` uses,
  unless `--agent` names it, else `cli`. The checkout and branch come from the git checkout the
  command runs in, and the project from swiss memory's project for that directory (§memory),
  else the checkout's directory name, unless `--project` names it.
- **Retries.** Start, step, report and resume send an event id (`--event ID`, else a fresh one).
  Retrying the identical command with that id changes nothing, including subsequent document
  batches, whose ids derive from the main event. State and delete do not take `--event`.
- **Documents.** `--doc PATH[:ROLE]` reads the file here, keeping its path relative to the
  checkout when inside it; ROLE is `plan`, `design`, `reference`, `constraint` or `page`. Document batches count
  JSON-escaped bytes (target 1 MiB, allowing one 512 KiB document whose JSON can be larger),
  with room for the command inside the gateway's 2 MiB limit. A single document whose escaped
  JSON leaves too little room for a full plan is refused locally with a request to split it.
- `start` prints the new id and the next command to run. `step --commit REV` keeps the short
  hash, which the page opens (§progress.commits).
- `image` checks the file here (the step id, at most 8 MiB, an image by its bytes), sends it
  with its absolute path as the `source`, and prints where the gateway kept it. With `--move`
  the CLI removes a matching original outside the Progress directory. An older gateway with no screenshot route says to update swiss. `resume` records the takeover, then prints the handoff and a line saying the task is
  yours now.
- `image ls` prints each kept screenshot as its name, step and caption (`--step` narrows it,
  `--json` prints the list). `image rm` takes names from `image ls` and checks each name's shape
  before the first removal; each removal is its own request and prints one line. A name the
  gateway does not keep stops the run there: the removals before it stand and are reported, and
  the gateway's refusal is printed. Both read the task from the position after the subcommand.
- `ls` prints one line per task, held up and quiet read before the state, then where the work
  is. A command that refuses a flag names it.
- After `start`, `step` and `report`, notes on stderr (so `--json` stays one document) name
  what the agent should fix in what it sent: step titles carrying status marks, each title
  marked done whose step is still open with its open sub-steps, and any U+FFFD (text cut
  mid-character before it reached swiss).
- Exit 0 on success, 2 for a usage error (after the usage), 1 for a refusal, with one line that
  says what to do: the plugin is off (turn it on), an older gateway with no progress (update),
  or a step that moved (`swiss progress show`).

`swiss brief` lists the open tasks (under way, held up, quiet, paused) with the same lines, so
an agent that arrives finds the work another one left before it starts its own (§lane.brief).

The embedded `swiss-progress` skill (`swiss skill install swiss-progress`) covers starting from
an existing plan, reporting step results and evidence, reading quiet without assuming a blocker,
and resuming or exporting a task. Plans and updates lead with their conclusion, then supply the
supporting detail the task needs. The agent investigates missing accessible context, explains
uncertainty and acceptance, and supplies task-specific entry links and evidence; it chooses the
structure and depth rather than filling a fixed set of headings. A finished-step count does not
claim verification or release readiness. The normal skill installer and installed-only refresh own its
copies; adding Progress does not silently install a new skill (§host.cli).

## §progress.panel — The Progress page

One page, `#progress`, a workspace (§panel.ui): a side list and the main column, drawn from the
UI library with no page CSS. `#progress?task=t-3` opens one task; the page follows the hash.

- **The side** lists the Overview, with a count of the tasks that need the reader, then a band
  per project, open tasks first, each row with its mark (§panel.ui stepMark) and done/total. A
  band folds, and stays folded across visits. A toggle shows the archived tasks.
- **The Overview** puts first what needs the reader — held up, or quiet past `quietMs` — then
  what is under way, paused, and the 8 most recently done. Each line is the task's title, what it
  is on or what holds it up, its project and step N of M, a compact step meter and the age of
  its last report. A line leads to its task; nothing opens in place.
- **A task** shows its head (state, title, goal, id, project, branch, agent, when it started),
  the track (the step meter and its facts: step N of M, how many done, how long it has run, the
  estimate, the last report) with a callout when held up or quiet. The layout places
  Copy resume and the menu beside the title, the task tree directly below the track, and
  documents and record below the tree.
  There are no sibling view tabs or document-reader landing page. Short result summaries and
  durations ride on rows; titles wrap in full. Current ancestors open at any depth, including
  the first actionable report on an unchanged current id; steady reports preserve manual folds. Children
  come first inside an opened step. Current action stays with its step; task-level next and
  caution follow the current top-level branch's children once. Notes,
  results and evidence follow. Short facts use compact label gutters; rich prose
  reads full width. A detail-free leaf is passive. Plan details opens the latest explicit plan
  (else design) in a sheet. No execution steps never claims completion or a 0/0 position.
  Markdown task lists are labelled disabled checkboxes; code stays verbatim. Tables retain
  readable columns and scroll internally. The newest 6 reports expand to all on request.
- **The task's meter** is a row of buttons, one per top-level step. The segment under the
  pointer, or under keyboard focus, widens and thickens, its neighbours a little, and eases back
  when the pointer leaves; the row keeps its height, so nothing below it moves. A card under the
  segment says what the step is: its number, state and title; its result, what holds it up or
  what is under way; and its sub-steps done, screenshots, commits and how long it took. A click
  opens that step in the plan, brings it into view and marks it for a moment. Arrow keys, Home
  and End walk the segments; the row is one tab stop. The Overview's compact meters stay plain
  progress bars. A done segment is green, one under way blue (muted when quiet), a held-up one
  amber; grey only ever means not started.
- **Screenshots** (§progress.images) show as thumbnails in their step's body and in the
  record's `image` report, and a removal shows as its `image-removed` report with no thumbnail.
  One opens in the full-window viewer (§panel.ui openViewer): the
  image fitted to the window, zoomed by the wheel, a pinch, the bar or + / - / 0 / 1, dragged
  to pan, a double click between fitted and its own pixels; its caption and step on the bar;
  the task's other captures a click or an arrow key away; the details panel (I, beside the
  image, under it in a narrow window) with the caption in full, kept path, source, who added
  it, when, its size and Copy path; F for the screen's full size (Escape leaves it first);
  Escape closes.
- **Commits** (§progress.commits) are buttons. One opens a sheet saying where the commit is now
  (this checkout and its `HEAD`, another worktree and the branches that hold it, the copy kept
  when git no longer has it with any same-subject commit, or where it was looked for), then the
  author and date, the message, the files (each jumping to its diff) and the patch.
- **An agent-authored body**, when a `page` document is attached, reads directly below the
  track and before the execution outline. A `.html`/`.htm` page retains its complete authored
  HTML, CSS and JavaScript, with free choice of layout, interactions and task-specific content.
  Other extensions render as Markdown. There is no required content template. Other
  tasks keep their usual outline. The task goal is also rendered as Markdown. Only a saved
  snapshot is drawn; source edits take effect after a report attaches the new snapshot.
  Links with credential references resolve only on a click through `open-link`; literal
  credentials belong in the vault, not the document. The three-instance case is verified
  with three independently clickable entry links and without tokens in the saved text or
  copied handoff. A late body response never paints another task.
  The reusable `ui/html-page.ts` carrier uses a script-enabled, opaque-origin iframe, automatic
  content height and root `data-theme`/`lang` context. The frame never takes a scrollbar of its
  own (`scrolling="no"`, and the bar hidden in the injected stylesheet): a bar of the frame's
  own takes width from the document, the wrapped text grows by a line, the carrier sets that
  greater height, the bar goes, the text wraps shorter - the two states alternate every frame
  and the page twitches and re-wraps under the reader. Swiss owns the page's light and dark:
  ahead of the author's CSS it adds a base stylesheet in the cascade layer `swiss` (any author
  rule wins) and the panel's live colours as `--sw-*` custom properties on the root (ground,
  card, three text inks, line, accent, ok, warn, bad, the text and code faces), re-sent on
  every theme switch. A page whose ground (else text) was painted for the other theme is shown
  inverted with its media turned back. A click (or Enter / Space) on a page image outside a
  link, button, label or summary, that the page did not cancel, opens the full-window viewer on
  it and the page's other images, with its alt, figure caption, type and size (or its URL)
  and the page's file; the parent takes only data: images of a raster or SVG type and http(s)
  URLs not on the panel's origin, only on a user activation. Explicit HTTP(S) anchor clicks use the
  same saved-document launcher. The parent accepts messages only from that connected frame;
  no admin session or resolved credential is exposed to its script. Unchanged snapshots retain
  their interaction state during bus repaints where state-preserving `moveBefore` is available.
  The Agent's document owns its internal presentation; the carrier and surrounding panel still
  use the UI library. The shipped Progress skill includes eight optional HTML references
  (`demo-links`, `verification`, `acceptance-review`, `before-after`, `decision`, `rollout`,
  `benchmark` and `work-log`, each `references/<name>.html`) and authoring guidance;
  installation, refresh and release
  archives carry these nested companions. References inspire different compositions and do
  not constrain headings, styles, interactions or task depth. The Agent is responsible for
  clearly explaining current progress, actual work, supporting detail and next steps.
  Verification checkpoints can show the exercised user path, expected and observed behavior,
  actual captures or other evidence, failures and checks still outstanding. The Agent inspects
  its captures and explains their scope; a screenshot or a passing check alone does not imply
  feature acceptance. Evidence layout remains authored content, not a mandatory form. Inline
  image data and SVG work within the existing 512 KiB snapshot limit; filesystem-relative
  assets are not served by the document carrier.
- **Copy resume instruction** copies the instruction plus current handoff: task identity,
  checkout, branch, goal, steps and notes, current work, next, caution, document paths and
  recent reports. Relative paths resolve from the stated checkout. The preview offers an
  option to include saved document bodies (including the plan), so another model can continue
  without local files. Direct Copy defaults to paths and execution context. Authentication
  links and credentials are never copied. `GET /api/progress/{id}/handoff?documents=0` omits saved bodies;
  the default and `documents=1` retain the complete export. Other values are refused.
- **The ⋯ menu** previews and exports the handoff (`<task>-handoff.md`), opens the task page's
  original HTML (or Markdown) as source when a `page` document is attached, and sets the state the
  task allows: pause or resume, mark done or reopen, archive or restore (to done when every step
  is, else to paused), and delete after a confirmation. The page posts state as agent `panel`.
- **Reading a document** opens a sheet with the kept copy as rendered HTML for HTML `page`
  documents, Markdown for other documents, or verbatim source, and the file as
  it is now when it changed. It says where the file is (a relative path joined to the
  checkout); Copy path copies that. Source folds each inline base64 image to its size and
  offers Copy source, which copies the whole file.
- The page reads `GET /api/progress` (and the open task) on mount and on each PROGRESS.TASK
  notice, coalesced (§bus.topics); it has no poll. Ages are computed against the gateway's clock
  and reworded by the shell's clock tick; crossing the quiet line moves a task into Needs you
  with no request. An unknown task says so and leads back to the Overview.

Verification: `a_dotted_plan_keeps_every_level_without_joining_child_titles` and
`a_plan_keeps_markdown_notes_and_can_change_without_resetting_execution` cover import and
plan revisions; `a_free_form_plan_snapshot_keeps_its_role_and_full_reasoning` and
`a_large_plan_defers_its_snapshot_without_losing_document_batches` cover the CLI snapshots.
The panel acceptance cases verify the prototype task-first arrangement, current-path expansion,
rich notes, saved-plan selection and portable clipboard context with optional document bodies.
`a_screenshot_is_kept_under_its_project_and_task_beside_its_step`,
`deleting_a_task_removes_its_screenshots_and_nothing_beside_them` and
`the_image_routes_take_a_large_capture_and_serve_it_back_as_an_image` cover §progress.images;
`a_reported_commit_opens_where_git_has_it_and_from_its_copy_once_gone` drives a real repository
through `here`, `elsewhere` and a squash merge to `saved`. The panel cases cover the meter's
hover card and click, the screenshot sheet and each commit state.
`scripts/progress-e2e.mjs` drives the isolated 19998 instance through agent-browser, creates only
labelled fixtures, records assertions and screenshots, and removes its own tasks. Run
`npm run test:e2e:progress` from the panel after building and starting the test instance.
Coverage includes EN/ZH, light/dark, 1440/960, larger interface size, deep trees, Markdown,
document modes, clipboard, handoff downloads, live updates, state actions and navigation.
Screenshots require personal inspection against the prototype before shipping.

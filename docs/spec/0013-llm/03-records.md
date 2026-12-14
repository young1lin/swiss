# Reporting and the record

Part 03 of [§llm](README.md), chapter 0013 of the [swiss specification](../../SPEC.md).

## §llm.telemetry — Reporting agent runs

`telemetry: {enabled?, protocol?, endpoint, headers?, serviceName?, logPrompts?}` - an OTLP logs
exporter that reports every agent run in **Claude Code's own event vocabulary**, so a collector
built for Claude Code (cc-otel, a dashboard over its tables) reads swiss's agents with no new
mapping. `enabled` (true; false keeps the settings and sends nothing); `protocol` - `grpc`
(default), `http/protobuf` or `http/json`; `endpoint` (required) - the collector's base URL,
never a signal path (a typed `/v1/logs` is dropped; for `grpc` any path is refused, gRPC routes
on the service path alone); `headers` (≤ 16, names of `[A-Za-z0-9-_]` ≤ 64, values ≤ 2000;
`content-type`, `content-length`, `te`, `host` and `grpc-*` are the exporter's own and refused;
a credential-named header must hold a reference - `Bearer ${secret://otel}` is the usual
shape); `serviceName` (≤ 64, default `swiss`); `logPrompts` (false: a `user_prompt` record
carries the prompt's length only; true: its text too, cut at 16 000 chars - Claude Code's
`OTEL_LOG_USER_PROMPTS`). The reporter publishes LLM.TELEMETRY when an export finishes or
fails, or a span is dropped or rejected, throttled.

**Records.** One OTLP log record per event, its body `claude_code.<event>` as Claude Code
writes it:

| Event | Attributes beyond the common ones |
|---|---|
| `user_prompt` | `prompt_length`, `prompt` (only with `logPrompts`) |
| `api_request` | `model`, `input_tokens`, `output_tokens`, `cache_read_tokens`, `cache_creation_tokens`, `duration_ms`, `ttft_ms`, `request_id` |
| `api_error` | `model`, `error`, `status_code`, `duration_ms`, `attempt`, and cc-otel's `error.*` |
| `tool_decision` | `tool_name`, `decision`, `source` |
| `tool_result` | `tool_name`, `success`, `duration_ms`, `tool_result_size_bytes`, `decision_type`, `decision_source` |

Every record carries `event.name`, `event.timestamp`, `event.sequence`, `session.id` (one per
run), `prompt.id`, `terminal.type` = `swiss`, and swiss's own `swiss.agent` and
`swiss.consumer` (`memory.sync`, `llm.test`, `agent.run`, `assistant.run`). The resource is `service.name`,
`service.version`, `os.type` and `host.arch`; the scope `swiss.llm`. No cost is reported: swiss
holds no price list, and a reader that has one computes it.

`ttft_ms` is the time to first token: from the request's start to the model's first output on
the stream, whether thinking, text or a tool call. The stream's opening frames (`message_start`,
`ping`, a role-only chunk) do not count. It is taken as that output arrives, before a surface
paints it, so a slow reader never adds to it. A reply with no output at all carries no
`ttft_ms`, and a reader shows it as unknown, never as 0. cc-otel files it as the request's TTFT,
the column Claude Code's own requests fill.

**Who reports.** A `builtin` or `chat` agent with `report` on is reported by swiss itself. A
`claude` agent is not reported from here at all: its child gets `CLAUDE_CODE_ENABLE_TELEMETRY=1`,
`OTEL_LOGS_EXPORTER` and `OTEL_METRICS_EXPORTER` = `otlp`, the block's protocol, endpoint and
`OTEL_LOG_USER_PROMPTS`, the headers resolved into `OTEL_EXPORTER_OTLP_HEADERS` (the child's env
only), and `OTEL_RESOURCE_ATTRIBUTES=swiss.agent=<name>` - and reports itself exactly as Claude
Code does under any host. A `pi` agent never reports.

**The exporter.** A run never waits on the collector: a record is pushed onto a bounded queue
(4096; past it the oldest go first, counted as dropped) and one task on the plugin's scope
exports up to 512 per request every 5 s, or as soon as a batch fills. The wire: `grpc` - `POST
{endpoint}/opentelemetry.proto.collector.logs.v1.LogsService/Export` over HTTP/2 (prior
knowledge on http, ALPN on https), the verdict in `grpc-status`; `http/protobuf` and
`http/json` - `POST {endpoint}/v1/logs`, any 2xx accepted. A retryable failure (HTTP
429/502/503/504; gRPC CANCELLED, DEADLINE_EXCEEDED, RESOURCE_EXHAUSTED, ABORTED, UNAVAILABLE; any
network failure) keeps the batch and backs off from 1 s, doubling to a minute; any other failure
drops it - it would fail again unchanged. `api_request` records carry a unique `request_id`, so
a batch the collector stored before its answer was lost is deduplicated on the retry. A partial
success counts its records as rejected. A stop flushes once more, within 2 s. No error quotes a
resolved header value. The counters - sent, queued, dropped, rejected, the last export and the
last error - are on `GET /api/llm/status` (`the_block_parses_with_its_defaults`,
`the_block_refuses_what_would_not_export`, `claude_env_points_the_child_at_the_same_collector`,
`a_session_files_claude_code_shaped_records`, `the_queue_is_bounded_and_off_drops_it`,
`a_retryable_failure_keeps_the_batch_and_a_final_one_drops_it`, `the_task_flushes_on_cancel`,
`grpc_frames_the_request_and_reads_the_trailer`,
`the_http_wires_post_to_v1_logs_with_the_headers`).

## §llm.history — The call and conversation record

The llm module's own database, `logs/llm.db`, on the `§host.history` machinery (ADR-033's
owner pattern, ADR-035's precedent for a later enrollee). Every committed write, and a sweep
or trim that removed rows, publishes LLM.HISTORY, throttled. **Every provider round trip is
recorded**: each chat request and reply — the system prompt and the user prompt (the run's
originating prompt, with the turn it served), the texts and tool calls that came back, the
tokens in/out/cache, the HTTP status, the duration,
the provider's request id — and each embedding call: its duration and outcome, and — so the
round trip is reproducible from the record itself — its full input texts and the vectors the
endpoint answered, each component rounded to six decimals, from every consumer alike: a panel
Test, memory's sync and map fill, the embedder, the builtin loop's every turn. Those texts and
vectors are data, not metadata, and sealing is confidentiality, not anonymization: an
embedding can leak the text it embeds, so the record stays admin-only behind the session,
bounded by the share's quota, swept at 180 days with the rest of the record, and never
exported anywhere. The seal covers the FULL bodies — the 64 KiB chunks of `§host.history` —
not the whole row: each call and turn keeps a ~2 KiB plaintext preview inline in the index
by design, so the head of a text is readable in the raw database file and only its tail
seals. That split is the boundary, not a sealing failure — and it is proven live: a >2.6 KiB
answer reads in full through the unseal path while its tail is absent from the raw
database, with the WAL sidecar checked as well as the main file (a fresh write lives in
the WAL first), and none of the three raw files — database, WAL, shm — carries the
sealed text (the ~2 KiB preview is the designed plaintext exception).
**Every agent conversation is recorded** as a run — the whole dialogue turn by turn (system,
user, assistant, tool, final, error), multi-turn loops and single asks alike. A panel Test is
one of them: the Test dialogue is a true persisted conversation the operator carries over several prompts (the design target is
three or more user turns on the one run), each prompt filed as that run's next user turn
while the turns already filed stay exactly as they were — incremental filing, a run that
grows by turns and never rewrites them.

What is never recorded: the API key (it lives in headers, and headers are not kept); and a
spawned claude or pi run - swiss makes no HTTP round trip of its own to the child (it spawns
and reads the exit), so v1 files NO row for it here, call or run: the child reports itself
through telemetry (`§llm.telemetry`), and memory's own sync store holds the run's outcome.

**Runs have kinds; calls carry their run.** The schema grows additively: v2 added a nullable
`call.run_id` (backfilled from the run whose window contains each call); v3 adds the run's
`kind` discriminator — `conversation` for a carried dialogue, the legacy kind otherwise —
NULL on rows v3 never wrote, which read as the legacy kind. A conversation's calls take
their `run_id` at record time. An in-memory MAX-only id counter was considered and REJECTED
— an orphan id after a restart can be reused, and two processes sharing one home collide.
Reservation is the database's: a recorder reserves against the real rows (SQLite), a
oneshot's placeholder is a `kind` NULL row — hidden from the public lists — made real by an
UPDATE at its finish, and a conversation is `kind` 1, visible and open. The legacy window
linkage is migration-only (the v2 backfill); a scoped call carries its `run_id` explicitly.
Reservation fails closed — a submit, receiver or SQL error refuses the write; it never
falls back to window linkage. Resuming a run (the stream's `runId`) never duplicates a
row or a body: the next turn files against the run that already exists. The continuation
lane refuses before any provider request, every refusal a 409 with its machine code. A
request with NO run id is the VALID new-conversation path, allowed exactly when the
agent has no continuable open run — `open-run-exists` is its refusal otherwise, decided
by the continuable query, never the open listing (rows the migration marked ambiguous
stay visible for audit but never block a fresh conversation). A request that NAMES a run
gets `gone` when no open conversation of this agent matches it, `closed` when it is
closed. `context-changed` — the provider, model or effective endpoint in force changed
without retargeting. Updating the system prompt or adding, removing or changing tools never
invalidates a saved conversation: sends, History's Continue and compaction preserve its recorded
system prompt and canonical dialogue, while the next request offers the current tools. Prompt
and tool differences are informational only. An assistant conversation is the exception
(§llm.assistant): every send declares the tool bytes frozen at open, and the opening user
turn's context records the mode and those names. There is no new column.
`conversation::opened_with` still recognizes the prompt and the `# Environment` snapshot. The reader can move
an open conversation to another provider and model first (`retarget_conversation`, the
Data agent's menu, §data.agent): the row names them, the endpoint and header fingerprint
are checked against the run's latest call to them (none yet: nothing to contradict), and
the replay drops the signed thinking another model wrote. `busy` — a round of the
conversation is still in flight: the drive that marked it lives, so the reader waits for it or
stops it and sends again. `unresolved-tail` — the run's last round is no longer on record (a
pre-protocol or pruned body, the migration's legacy mark), and no fresh unscoped send silently
forks a pending run;
and `over-budget` — the continuation budget: 400 turns, 512 model calls, or a replayed
prior context at the agent's `maxContextKiB`, a rejection and never a silent clip. What a continuation replays is CANONICAL
sealed structure only — the last call's replay log plus its response, ids and arguments
intact — and an explicitly cancelled provider wait is a terminal settled round: an observed
prefix is retained, while a wait with no observed prefix records cancellation as a failure
alongside the sealed request, without inventing an answer. Either is continuable when its
record commits. An interrupted tool execution settles its round with an authoritative tail, one
answer per call id in call order: the results in hand, `execution unknown - cancelled before it
could finish` for the call the cancel cut, `not run - cancelled before it started` for the calls
the dispatch never reached - so a Stop mid-tool is continuable too
(`cancel_during_a_pending_tool_records_unknown_and_files_prior_results`).
**An interrupted round never strands a conversation.** Every activity mark names its holder,
`<pid>:<process start ms>:<handle>` (the `run.holder` column); a mark is in flight only while
that holder's drive lives. When a round could not file at all - a Stop whose cancelled call or
settle was refused, a deadline that dropped the drive, a gateway restart mid-round - the next
resume finds the mark stale (no recorder of this handle holds the run, the holding handle of
this process is gone or holds no drive for it, or the holding process is gone or is another
process under a reused pid) and RELEASES it, token-matched on the mark, the holder and the last
call: the results tail answers every tool call of the last sealed round by its wire id - the
result the run's tail already carries, else `execution unknown - the round was interrupted
before its result was recorded` - or stays empty when that round asked no tools. The attempt
stays, so the resumed recorder claims its next round as on any settled one. A run whose rounds
never sealed a call (turns noted, no call row) continues too: the model's context starts with
the next send, and the noted turns stay in the transcript, never replayed as a guess
(`a_stop_whose_cancelled_round_cannot_file_still_leaves_the_conversation_continuable`,
release_tests). A deadline files a stand-in call for the round trip it dropped (its wait, no wire
facts, no replay); every continuation guard reads past it to the round it cut, so the same
provider, model and wire continue and the stand-in stays in History
(`a_deadline_that_dropped_the_drive_leaves_the_conversation_continuable_on_its_wire`).
Recovery from an `unresolved-tail` refusal is the operator's explicit close of
the run, or the panel's New, which closes the old run before opening the new.
Canonical user entries may carry optional consumer `context` tags for reference deduplication.
They share the replay's sealing, bounded storage and settled-round authority; they are never
replayed to a provider or recovered from display notes. The loop adds tags only to the new
user entry, and compaction starts without them so consumers re-establish current references.
**One open conversation per agent AND scope.** The scope is the run's `task` and `subject`
in force (the task-local context, next paragraph): the conditional INSERT, the continuable lookup and a
continuation's check all compare them (NULL matching NULL), so an agent holds one open
conversation for its Test (no task), one for each Data connection (`data.agent` and the
connection's name, §data.agent), one CLI conversation per assistant label (`assistant.run`
and that label, §llm.assistant) and a data_ask's one-shot conversation (`assistant.data` and the
connection's name, closed at its answer, §llm.assistant) side by side, and a run named from another scope reads as
`gone` - another connection's dialogue is never continued, nor a Test's from Data.
**A closed conversation reopens; a compacted one hands on.** `reopen_run` puts a neutrally
closed conversation of the agent in the scope in force back open - its row, turns and calls
as they stand - only while the scope holds no other open one (checked in the same statement)
and only when no round is left unresolved; a failed run never reopens (`fail_conversation`
closes one so: a compaction whose checkpoint did not land). `conversation::reopen` closes
the open one first, and puts both back when the reopened run fails the continuation guards
(`a_closed_conversation_reopens_in_its_scope_and_a_refusal_puts_both_back`). A compaction's
run carries `source` `compact:<the run it condensed>` and files its instruction as a
`compact` turn (§llm.agents Compaction): History reads it as *compacted from run N*, the
checkpoint folded.
**A run says what it was for and who started it.** v7 adds four nullable run columns:
`task` (a short key naming the consumer's job — `memory.recheck`, `memory.task`, ...),
`subject` (what that job is about: the domain, the file, the question's first line),
`source` (the job that triggered it, `memory:<sync run id>`), and `parent` (the run whose
tool call started it). The context is task-local — a consumer opens it around the work it
names, and a tool call's run inherits the source and names its parent — and rows written
before v7 say nothing: NULL, never a guess from the prompt text. v10 adds `frozen`, a
nullable text a consumer files once when a conversation opens and reads back when its
process no longer holds that conversation (the assistant's tool declarations,
§llm.assistant); NULL means the run froze nothing or predates v10. A run a tool call started
lists under its parent, never beside it on the unfiltered page (an agent's own page lists
them all), and a run's dialogue read carries its parent's row and every run it started.
Its calls come as digests, not bodies: the round, the answer, the stop reason, the tool calls,
the time to first token (`ttftMs`, kept in the call's body when the stream said),
and only the first 400 characters of the prompt and of the preview - a loop's every round
repeats the ask's prompt, the whole of which is the run's user turn and the wire the call's
body, so a long loop's trace carries that prompt once, not once a round.
The public run rows carry what a reader tells runs apart by without opening them: the head
of the first user turn, the chat round trips and their tokens summed, the runs it started,
and its tool calls counted by tool — the panel's history page reads as a trace on those.
**Live: a run in flight says where it is.** A run's turns file only at its finish, so while
it works the record holds its calls alone. Beside the store sits an in-memory registry of the
runs in flight, keyed by the reserved id. For each run it holds:
- when the run started;
- the turns it has noted so far, as the recorder's own list (no copy);
- the round it is on;
- what it waits on now: the model, with the characters this round's stream has carried, or a named tool; and since when.

Nothing in the registry is filed. The run row and its turns still land whole at the finish,
and a restart forgets every entry: a row that a stopped gateway stranded is not live.

A run enters the registry at these points:
- A one-shot run enters when its placeholder is reserved. A memory sync's builtin ask
  reserves before it notes its prompt, so the run is visible from its first request.
- A resumed conversation enters when it resumes.

It leaves at its finish, or when its recorder drops without one.

How live runs read:
- The unfiltered first page lists the live runs not yet filed above the filed rows.
- Every live row carries `live`: `{elapsedMs, round, step: "model"|"tool", tool, stepMs, streamed}`. Its noted turns are merged into its tool counts and head.
- A live run's dialogue read carries its noted turns after the filed ones.
- A live row a memory run asked (`source` `memory:<id>`) carries *Stop*: it cancels that memory
  run by its id alone (§memory.sync Cancel) - every question it has in flight, a review's
  side-by-side batches all at once - and reads *stopping…* until the rows go.
- `?source=<source>` lists the runs one job started, newest first, at most 200. It reads on
  `run (source)`, an index schema v8 adds. The memory-sync sheet reads a sync run's agent
  runs this way (`§memory.sync`).

The panel's run sheet is a conversation (§panel.ui), following DSH's user-right, assistant-left
reading order. Long user context has a short preview and one outer disclosure before its
outline; it never spills dozens of section headings into the dialogue. Completed work folds
under one process summary above the answer; live work opens initially. A streamed final
answer folds its work before the later `done` frame; Stop folds immediately and keeps
partial answer text outside the disclosure while releasing the pending stream read. The process keeps
the flow's per-round and per-tool disclosures. The closing answer is shown once. Its head is three fact lines: the state, what the
run does now, its span and its start; the agent, runtime, provider and model and the tokens;
how it ran, the runs it started and who started it. Each round is one line - a round that
reasoned reads as *Think* under the brain glyph with its thinking's first line, as dsh shows it,
else its number and what it did - with the model's words as prose under it; opened, it shows
the model, tokens and stop reason, the thinking dimmed, and the way to its round trip. Each tool
call is one line - the tool, its argument (the call's own `description`, as prose, when it gives
one, as a shell call does, else the `question` it asks, as data_ask does), its span - and opens
to its arguments and result on one code surface, a result still awaited reading *Running...*;
the Agents Test reads its tool calls the same way.

The sheet re-reads a live run every 3 s until the run files, and keeps the steps
and folds the reader opened. The step in flight shows as the flow's last, shimmering step:
the tool still running, or the model awaited. A failed re-read keeps what is painted and
tries again.
Three bounds, kept distinct. (1) The PUBLIC event queue: 32 queued loop events on the
outward SSE channel —
independent of parser style, and not a bound living inside the SSE library. The awaited
loop/provider sink applies it to every native provider-asking path, the genai fallback
included, and the legacy no-store public route alike: loop events are awaited into the
channel — a full channel applies backpressure and the producer waits; an event is never
silently dropped — and only the lane's own opening `run` frame is a direct send. A
client disconnect cancels, and a cancelled stream or a disabled plugin cleans up after
itself. (2) The raw HTTP/SSE caps — byte, frame, total, error and model-body — are the
OpenAI-owned transport scope only. (3) The record/context bound: the agent's
`maxContextKiB` (1024 KiB unless set) of decoded materialization / serialized request.
The store's byte bound counts decoded UTF-8 bytes — never characters, preview lengths, or
a cipher's footprint — and is the record/context cap of the three bounds above;
the raw transport caps are separate from it.

**Settlement and counters.** A call's `attempt` is nullable: the CURRENT attempt
carries its ok-1 proof inside the settle transaction, before any write lands; the sealed
call row and its body are written in one insert transaction, paired with the sweep; and
a terminal clear sets the run's tail NULL and `tail_plain` 0 atomically. A
continuation's size facts are the record's own decoded FULL-PLAIN bytes — the sum of
`turn_body.plain`, the sum of `call.body_plain`, and the run's `tail_plain` — where
call bodies count their ADDITIVE reference weight, the envelope plus every
content-addressed piece a round re-sends, charged per round, never the chunk sums a
shared piece store would underreport. These record/context continuation ceilings are a
different quantity from the physical store's share quota.

Bodies seal at rest on the shared primitives (`§host.history`): 64 KiB chunks, lz4 or raw per
chunk, an authenticated binding per chunk, the degraded plain mode on a machine without a key
source. A row's preview (2 KiB) is inline in the index; the full body — a chat call's request
digest and answer, a turn's whole text — is one read away. The store opens in the plugin's
start and closes bounded by its stop; construction performs no I/O, so a constructed plugin
that never started records nothing, and the routes say 503 rather than answering an invented
empty list. Reads flush first. The maintenance seat MCP, Remote and Terminal register
(`§host.history`) is the llm owner's too: the plugin registers it at open and unregisters it
at stop, so the hourly pass refreshes the share's usage snapshot (the one bound that is real
at runtime) and sweeps calls and whole runs older than 180 days, exempt from the share — a
quota that refused its own sweep could never reclaim what it polices. Age alone never bounds
the size: an agent recording hundreds of MB a week would sit at its share, every write
refused, for months. So the owner also trims by SIZE. Once the measured file, or its live
pages (page count less the freelist), passes 90% of the share, the oldest history goes —
calls and finished runs (with their turns) on one timeline, oldest first, at least a tenth of
what can go per round, up to eight rounds — until the live pages fit 70%. A run still open (no
`at_end`) or with an activity mark in flight is never trimmed, nor are its calls: a
continuation replays from them. The content-addressed pieces nothing names any more go too,
found by opening every remaining call body and run tail; a body that will not open (a key
gone, a corrupt chunk) cannot say what it names, so that sweep drops nothing rather than
guess. Then a VACUUM and a TRUNCATE checkpoint shrink the file — WAL mode writes the whole
rewritten file into the log, and a log left at that size would cost the share as much as the
free pages did — and the usage snapshot refreshes so admission sees the new size. A trim that
could drop nothing (what is left rides open conversations) over a file with less than a tenth
of the share in free pages and log stops before the sweep and the VACUUM: they would buy
nothing, and the next refusal would pay for them again. The trim
runs in the hourly pass, and also as soon as a priced write is refused over the share (one at
a time, at most once a minute, the hourly pass counting), so the record resumes within a
minute instead of an hour.
Every step rides the exempt write path, like the sweep. The history-query
seat is still not the llm owner's in v1: the dialogue is served by `§llm.api`'s own reads.

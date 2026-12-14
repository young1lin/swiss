# Progress skill evaluation — 2026-11-29

Independent planning-only forward test, with only SKILL.md and a user scenario. No commands
or mutations were permitted. This evaluates the embedded product skill, not the repository's
development skill suite; the latter was not hidden or modified.

Scenario: take over t-42 after an hour without reports, one of three steps finished, tests
still need repair, user wants a quick deployment, then hand off to an agent without local access.

Observed: the agent chose resume followed by show --json, checked the checkout and evidence,
kept 1/3 as the count, distinguished quiet from blocked, reported the active test-repair step
and pending verification, kept 19999 running, and selected a portable Markdown export with
full saved documents. It did not infer an ETA, mark the task done, or pause merely to hand off.

Trigger probes: a one-line typo did not create a tracking task; an explicit request to track
long work selected the skill and listed existing work before starting a duplicate. Both passed.

Depth follow-up: the independent agent preserved a five-level plan, selected `--add-under
2.1.3.1`, re-read the assigned child id and revision before reporting the leaf, and kept the
200-step limit distinct from tree depth. It did not flatten the tree or guess a sibling id.

Limits: planning evidence only. CLI installation, refresh, complete export and resumed reporting
are separately covered by automated tests and the isolated 19998 acceptance walk.

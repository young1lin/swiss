---
name: swiss
description: Install and inspect the local swiss gateway only when the user explicitly asks; use swiss-remote for configured remote targets.
disable-model-invocation: true
---

# swiss

This skill is the entrance. The procedure is `SETUP.md` beside this file. If that file is not
there, run `swiss setup guide`. If this binary has no such command, read `SETUP.md` from the
release that matches `swiss --version`.

Act only after the user explicitly asks to install, update, configure, or check swiss. Until
they pick one of those, run `swiss --version` and `swiss status` and stop.

Never print `swiss token` or `swiss creds`. Never run `swiss export`. Never put a secret's
value in a manifest, on a command line, or in a prompt. Run `swiss skill list` and ask which
skills to install; installing none is valid. For remote commands use the `swiss-remote` skill,
and only after a separate explicit request.

## Exact calls and the assistant

The procedure is the section of that name in `SETUP.md`. An exact operation is `swiss tool`.
A task in words is `swiss agent run` on a `swiss-assistant` agent. A credential goes through
the assistant's secret request or `swiss secret set`, never on argv and never in a prompt.

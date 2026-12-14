# Author a task page

The page is your explanation to a human. State what is established, what you are doing now,
why it matters and what comes next. Supply enough task-specific detail to make those claims
understandable. Investigate missing context yourself. Keep observations, hypotheses, planned
checks and limitations distinguishable.

Choose the form that helps this particular reader. Each reference beside this file is a
different composition; their facts, ports and credentials are fictional.

- `demo-links.html`: a demo checkpoint. Entry links, a two-minute path to try, and what is
  established next to what is not yet.
- `verification.html`: an investigation notebook. The finding, hypotheses ruled out or
  confirmed, a reproduction with expected and observed output, and a boundary grid.
- `acceptance-review.html`: a bounded verdict first, then expandable engineering artifacts:
  architecture, runtime evidence, performance, review, risk and source changes.
- `before-after.html`: a visual change. A slider and side-by-side comparison, numbered
  changes, and the themes and widths that were looked at.
- `decision.html`: a recommendation memo. The question, options with trade-offs, a
  comparison that separates judgment from measurement, and what the choice rests on.
- `rollout.html`: a staged release. Stages, gates with their status, an environment matrix,
  the way back and what is being watched.
- `benchmark.html`: a measurement. Headline deltas, the method, a before/after chart with
  hover detail, every number in a table, and what was not measured.
- `work-log.html`: a multi-day task as a journal. What is happening now, what needs the
  owner, and decisions, findings, blockers and completions that can be filtered.

Read whichever is useful, change it freely, combine ideas or start from a blank document.
None of them defines mandatory sections, colours, cards or a maximum task depth. If the
references do not fit, design your own page. Adapt it to the owner's feedback.

## Publish and update

Write a self-contained HTML document, then publish its saved snapshot:

```text
swiss progress report t-12 --doc docs/status.html:page --now "Checking the last-page boundary"
```

Use `.html` or `.htm` for HTML; Markdown such as `STATUS.md:page` is also supported. The latest
page appears below the progress track. Reattach the file after meaningful changes. Plans,
step states, records and files remain available beneath it; keep their facts current too.

HTML retains its own CSS, JavaScript, SVG, disclosures and interactions. Use inline assets
or full URLs: a saved snapshot has no filesystem-relative asset server. The carrier sizes
to the content. Design for narrow widths, readable text and keyboard access. Do not reproduce
the Swiss sidebar or toolbar.

Swiss owns light and dark. Before your CSS it adds a base stylesheet in the cascade layer
`swiss` (any rule you write wins over it) and the panel's live colours as custom properties
on the root element, following the owner's theme switch while the page is open:

| Property | For |
| --- | --- |
| `--sw-bg`, `--sw-card` | the page's ground; a raised panel or card |
| `--sw-text`, `--sw-text-2`, `--sw-text-3` | text; secondary; quiet labels |
| `--sw-line` | rules and borders |
| `--sw-accent`, `--sw-ok`, `--sw-warn`, `--sw-bad` | links and focus; passed; needs attention; failed |
| `--sw-font`, `--sw-mono` | the panel's text and code faces |

Paint grounds, text and rules with them (`background: var(--sw-card); color: var(--sw-text)`)
and keep your own colours for the content itself: charts, highlights, diagrams. The root also
carries `data-theme="light|dark"` and `lang` for anything else that must change with the
theme. A page that paints a fixed light ground in the dark theme (or a fixed dark ground in
the light theme) is shown inverted, its images turned back; using the tokens avoids that.
Because the frame grows to the page's height, avoid viewport-height units and fixed or sticky
positioning. Put wide tables and diagrams in their own horizontally scrolling wrapper so the
page itself never scrolls sideways.

A capture attached to its step with `swiss progress image` is shown beneath that step and
kept with the task; use that for a step's evidence. Inside the page itself, embed an actual
captured image with an inline `data:image/png;base64,` or `data:image/webp;base64,` source,
or use a reachable artifact URL. A bare filesystem image
path cannot be loaded by the saved document. Resize/compress captures so the complete page
fits the 512 KiB snapshot limit. Keep the original file path available for the handoff.
Include a useful caption: what operation led here, what the image demonstrates and what still
requires another check. A schematic explains a concept; it is not runtime evidence. A click on
an image opens it in Swiss's full-window viewer with the page's other images, where the owner
zooms, pans and reads its details: write its `alt` and put the caption in the `<figcaption>`
of its `<figure>`; the viewer shows both. An image inside a link, button, label or summary
belongs to that control, and a page that handles the click itself (and cancels it) keeps it.

Normal HTTP(S) anchors are opened by Swiss when clicked. Use absolute URLs. For a private
entry, obtain its current token from the actual instance, save it with `swiss secret set`
without printing it, and put only the reference in HTML:

```html
<a href="http://127.0.0.1:4101/?token=${secret://sample-writer-token}">Open writer</a>
```

Refresh the secret when the instance rotates it. Reference substitution is supported in
query values of links to this machine (`127.0.0.1`, `::1` or `localhost`); a reference in a
link to any other host is refused. Never put literal credentials in a saved page, plan or report. A page runs
in its own document; it does not inherit the Swiss admin session or access to its parent DOM.
Local interactions work normally. Use anchors for authenticated entry points.

## Verify the reader's experience

Open the published task in a real browser. Read it as the owner would: is the current work
clear, is there enough detail to understand it, are the useful results and entry points
present? Click every important control, open every claimed working link, inspect screenshots
at wide and narrow widths and fix what you discover. An available page does not prove the
feature behind it is accepted. Report the observed limitation accurately.

Make these checkpoints visible during development too. A useful entry can walk through the
real operation, expected outcome, observed result and supporting capture, with the next
unverified or failing check kept in view. Use the presentation that helps this task rather
than imposing a checklist layout. Re-run the original failing path after a fix; do not replace
it with an easier check. Do not claim to have inspected a screenshot you have only saved.

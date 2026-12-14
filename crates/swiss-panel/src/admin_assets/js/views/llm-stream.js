/*
 * Copyright 2026 young1lin
 *
 * Licensed under the Apache License, Version 2.0 (the "License");
 * you may not use this file except in compliance with the License.
 * You may obtain a copy of the License at
 *
 *     https://www.apache.org/licenses/LICENSE-2.0
 *
 * Unless required by applicable law or agreed to in writing, software
 * distributed under the License is distributed on an "AS IS" BASIS,
 * WITHOUT WARRANTIES OR CONDITIONS OF ANY KIND, either express or implied.
 * See the License for the specific language governing permissions and
 * limitations under the License.
 */

/* ================================================================================================
   The streamed ask (SPEC §llm.api): one reader for every surface that talks to a builtin agent
   over server-sent events - the Agents Test and the Data page's agent. It paints the frames it
   knows (run, delta, tool, toolResult, steer, final, done) on the caller's column and hands any
   other frame to the caller's onFrame, so a surface can act on its own (the Data agent's db
   frame puts a statement and its rows on the page).
   ================================================================================================ */
import { targetEl } from "../util.js";
import { fill, h } from "../h.js";
                                      
import { tr } from "../i18n.js";
import { factLine, flow, flowIO, flowToggle, fmtMs, formFold, markdownNode, note, scrollBox, speaker, splitJsonBlock, transcriptText, transcriptTurn } from "../ui/index.js";
                                                     
import { firstLine, jsonBlock, stepLine, thinkLine, toolIcon, workSummary } from "./llm-history.js";

/** One streamed ask (SPEC §llm.api): POST the body to a stream route, read the answer as
 *  server-sent events, paint every happening on the dialog's column as it arrives.
 *  Delta events append to the line they belong to (reasoning to its Think line in the
 *  work, answer text to a plain turn) so the column grows exactly as the wire speaks:
 *  once work began, a round's words stand inside it between its thinking and its tool
 *  asks, in the order said; tool asks land as flow lines, results in them; the final swaps the
 *  streamed text for its markdown, below the work, and done closes with the run's
 *  numbers.
 *
 *  The conversation's shape: the early `run` frame names the run (the caller keeps the
 *  id; a continued ask says so on the column). A refusal the server sends BEFORE any
 *  frame carries a code - `busy` is recoverable, any other code locks the asks until
 *  New (the caller decides from `locked`). A body that ends without `done` is the
 *  caller's "ended without an answer" - never a quiet success. */
/** The model's silence shows once it outlasts a normal first token (4-5 s on GLM), so a
 *  quick round never flashes the line; past WAIT_HINT_MS the line says Stop is the way out. */
const WAIT_SHOW_MS = 3000;
const WAIT_HINT_MS = 20000;
/** The streaming words' markdown render, at most once in this span (addWords). */
const WORDS_PAINT_MS = 80;

                              
                                                                                      
                   
                                                                                  
                      
                                                
                                                                                                
                                                 
                                                                                        
                                           
                                                                                            
                                                                 
                                                                                                 
                                                        
                                                                                            
                   
 

/** How a stream ended. `code` is the refusal's code when the server refused before streaming
 *  (`busy`, `mode-frozen`, `assistant.freeze`...), for a caller that says it in its own words. */
                                
                                                                                        
                                                                                                
                                        
 

export async function streamAsk(
  url        ,
  body                         ,
  hooks             ,
  addTurn                                    ,
  signal             ,
)                         {
  let answerEl                     = null;
  let answerText = "";
  let doneSeen = false;
  /** The work under the open fold, for its summary (workSummary, the line a restored ask
   *  reads): rounds and tokens from each round's usage frame, tool calls from the tool frames,
   *  time from the fold's start. A steer folds it and starts the next, where a restored
   *  conversation splits the ask. */
  let work = { rounds: 0, tools: 0, tokensIn: 0, tokensOut: 0, since: Date.now() };
  let steered = false;
  const num = (v         , or = 0)         => (typeof v === "number" && Number.isFinite(v) ? v : or);
  /** A fold's summary says `text`; its chevron stays (it sits inside the summary). */
  const relabel = (fold                    , text        )       => {
    const summary = fold?.querySelector(":scope > summary");
    if (!summary) return;
    const chev = summary.querySelector(".fold-chev");
    summary.textContent = text;
    if (chev) summary.prepend(chev);
  };
  let cancelled = false;
  let reader                                                 = null;
  const pending                                                                       = [];
  let process                            = null;
  let processBody                     = null;
  /** The model's mark heads its reply once, as a restored ask's one turn does (askNodes):
   *  words between steps stand inside the reply unmarked, and a fold opening under words
   *  that already lead the reply carries none. A steer starts the next reply. */
  let headed = false;
  const addProcess = (t                )              => {
    if (!processBody) {
      processBody = h("div", null);
      process = formFold({ summary: tr("llm.test.working") }, processBody)                      ;
      process.open = true;
      addTurn({ role: headed ? null : speaker("assistant"), code: [process] });
      headed = true;
    }
    const node = transcriptTurn(t);
    processBody.appendChild(node);
    return node;
  };
  /* The words in flight render as the markdown they are while they stream (2026-11-21: plain
     text that turned into markdown only at the final read as a jump). One render per
     WORDS_PAINT_MS at most: between two, a piece shows as it came at the end of the last block,
     and the next render takes it in. */
  let wordsTimer                                       = null;
  let wordsAt = 0;
  /** How much of the words the last render took (less what it trimmed off the end), and the
   *  text node carrying the rest until the next render. */
  let rendered = 0;
  let unrendered              = null;
  const paintWords = ()       => {
    if (wordsTimer) clearTimeout(wordsTimer);
    wordsTimer = null;
    unrendered = null;
    if (!answerEl) return;
    wordsAt = Date.now();
    rendered = answerText.trimEnd().length;
    const next = markdownNode(answerText, { class: "tc-md", draw: false });
    // A turn opened on an empty piece has no body yet: the first words give it one.
    const body = answerEl.querySelector(":scope > .tc-md");
    if (body) body.replaceWith(next);
    else answerEl.append(next);
    // A render the timer made lands after its frame's paint: the column follows it too.
    hooks.onPaint?.();
  };
  const addWords = (text        )       => {
    answerText += text;
    if (Date.now() - wordsAt >= WORDS_PAINT_MS) { paintWords(); return; }
    // The last block the words run on: a paragraph, a heading, a list item, a code block's code.
    let tail                 = answerEl?.querySelector(":scope > .tc-md") ?? null;
    while (tail?.lastElementChild) {
      const last          = tail.lastElementChild;
      const inCode = last.tagName === "CODE" && tail.tagName === "PRE";
      if (!inCode && !/^(UL|OL|LI|BLOCKQUOTE|P|H[1-6]|PRE)$/.test(last.tagName)) break;
      tail = last;
    }
    if (!tail) { paintWords(); return; }
    if (!unrendered) {
      unrendered = document.createTextNode("");
      tail.append(unrendered);
    }
    unrendered.data = answerText.slice(rendered);
    wordsTimer ??= setTimeout(paintWords, WORDS_PAINT_MS);
  };
  const dropWordsTimer = ()       => {
    if (wordsTimer) clearTimeout(wordsTimer);
    wordsTimer = null;
    unrendered = null;
  };
  /** A round moving on to its tool asks: what it said stays where it was said, now
   *  the markdown it is (as History renders a round's prose in place). */
  const closeWords = ()       => {
    dropWordsTimer();
    if (answerEl && answerText.trim()) {
      const inWork = !!processBody?.contains(answerEl);
      answerEl.replaceWith(transcriptTurn({ role: inWork ? null : speaker("assistant"), text: answerText, markdown: true }));
      // (words between steps: their code blocks copy, the turn has no Copy of its own)
    }
    answerEl = null;
    answerText = "";
  };
  /** The thinking in flight as its Think line in the work (thinkLine, as History shows a
   *  round that reasoned): live while the model thinks, its span once anything else
   *  arrives; thinking after that opens a new line, in the order it was said. */
  let thought                                                                          = null;
  const paintThought = (t                                                      , ms         )       => {
    const open = !!t.holder.querySelector(".fl-step.open");
    t.shown = firstLine(t.text.trim());
    fill(t.holder, flow([{ id: "think", ...thinkLine(t.text), live: ms == null, meta: ms == null ? undefined : fmtMs(ms) }], {
      eager: true, open: open ? new Set(["think"]) : undefined, body: () => scrollBox(transcriptText(t.text, { dim: true })),
    }));
  };
  const think = (text        )       => {
    const t = thought;
    if (t) {
      t.text += text;
      const holder = t.holder.querySelector(".fl-body .tc-text");
      // Only the first line rides the row: past it, the opened body takes the words.
      if (holder && firstLine(t.text.trim()) === t.shown) holder.textContent = t.text;
      else paintThought(t);
      return;
    }
    const holder = h("div", { data: { lathink: "" } });
    holder.onclick = (e)       => {
      if (targetEl(e)?.closest(".fl-sum")) { flowToggle(holder, "think"); e.stopPropagation(); }
    };
    const opened = { holder, text, shown: "", at: Date.now() };
    paintThought(opened);
    addProcess({ role: null, code: [holder] });
    thought = opened;
  };
  const closeThought = ()       => {
    if (thought) paintThought(thought, Date.now() - thought.at);
    thought = null;
  };
  const foldProcess = (label = tr("llm.test.worked"))       => {
    if (!process) return;
    process.open = false;
    relabel(process, label);
  };
  /* The model's silence, counted (2026-11-04: one GLM round sat 127 s before its first token
     and the column showed nothing, so the pane read as frozen). From the moment the model is
     asked - the stream opened, a round's last tool answered, a steer taken - until its next
     frame, a quiet line at the column's end counts the wait; any frame of the model's own,
     Stop or the stream's end takes it away. */
  let wait                                                                                                                = null;
  const stopWait = ()       => {
    const w = wait;
    if (!w) return;
    clearInterval(w.timer);
    w.turn?.remove();
    wait = null;
  };
  const tickWait = ()       => {
    const w = wait;
    if (!w) return;
    if (!hooks.alive()) { stopWait(); return; }
    const ms = Date.now() - w.since;
    if (ms < WAIT_SHOW_MS) return;
    const elapsed = tr("ui.sec", { n: String(Math.floor(ms / 1000)) });
    w.words.textContent = tr(ms >= WAIT_HINT_MS ? "llm.test.waitingStop" : "llm.test.waiting", { elapsed });
    if (!w.turn) {
      w.turn = addTurn({ role: null, code: [note(w.words, { busy: true, data: { lawait: "" } })] });
      hooks.onPaint?.();
    }
  };
  const startWait = ()       => {
    stopWait();
    wait = { since: Date.now(), timer: setInterval(tickWait, 1000), turn: null, words: h("span") };
  };
  const settleInterrupted = ()       => {
    closeThought();
    paintWords();
    // Keep partial words readable after Stop even when the caller has retired this send.
    // Reparent its own turn rather than asking that caller to append to a newer generation.
    if (answerEl && process?.contains(answerEl)) {
      process.closest(".tc-turn")?.after(answerEl);
      answerEl = null;
      answerText = "";
    }
    foldProcess(tr(signal.aborted ? "llm.test.cancelled" : "llm.history.failed"));
    process?.querySelectorAll(".fl-step.live").forEach((step) => step.classList.remove("live"));
    process?.querySelectorAll(".dot.starting").forEach((pulse) => pulse.remove());
    hooks.onPaint?.();
  };
  const abort = ()       => {
    stopWait();
    if (!doneSeen) settleInterrupted();
    // A custom transport may not reject its pending read on fetch's AbortSignal.
    void reader?.cancel().catch(() => { /* the fetch may already have aborted */ });
  };
  signal.addEventListener("abort", abort, { once: true });
  try {
    const response = await fetch(url, {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(body),
      signal,
    });
    if (!response.ok || !response.body) {
      // The curated JSON first ({error, code}); a body that is not JSON falls back to
      // its text, then the bare status - a real API error is never papered over.
      let why = "";
      let code                    ;
      let span                       ;
      try {
        const parsed = await response.json()                                                                                         ;
        if (typeof parsed.error === "string") why = parsed.error;
        if (typeof parsed.code === "string") code = parsed.code;
        const s = parsed.span;
        if (s && typeof s.start === "number" && typeof s.end === "number") span = { start: s.start, end: s.end };
      } catch { /* not JSON: try the plain text */ }
      if (!why) {
        try { why = await response.text(); } catch { /* a body that is neither */ }
      }
      return {
        error: why || (response.status + " " + response.statusText),
        code,
        locked: code !== undefined && code !== "busy",
        span,
      };
    }
    reader = response.body.getReader();
    startWait();
    const decoder = new TextDecoder();
    let buffer = "";
    let error                    ;
    const onFrame = (name        , data        )       => {
      if (!hooks.alive()) return; // a stopped loop's frame is not this dialog's
      let payload                          = {};
      try { payload = JSON.parse(data)                           ; } catch { payload = {}; }
      // The model spoke (or the run closed): its silence is over.
      if (name === "delta" || name === "tool" || name === "final" || name === "done") stopWait();
      if (name === "run") {
        const id = payload.runId;
        if (typeof id === "number") hooks.onRunId(id, payload.continued === true);
        hooks.onRun?.(payload);
      } else if (name === "delta") {
        const text = typeof payload.text === "string" ? payload.text : "";
        // The first delta builds its turn carrying that piece (an empty turn
        // would have nowhere to land); the rest append to the same block.
        if (payload.kind === "thinking") {
          think(text);
          return;
        }
        closeThought();
        if (!answerEl) {
          // Words said once the work began stand in it, in order: after the step
          // before them, before the tool asks they lead to. Words before any work
          // open the column; the final lifts the closing round's words out below.
          const turn                 = { role: processBody ? null : speaker("assistant"), text, markdown: true, live: true };
          answerEl = processBody ? addProcess(turn) : addTurn(turn);
          answerText = text;
          wordsAt = Date.now();
          rendered = text.trimEnd().length;
          unrendered = null;
          headed = true;
        } else {
          addWords(text);
        }
      } else if (name === "tool") {
        work.tools++;
        closeThought();
        closeWords();
        const tool = String(payload.name || "");
        const args = String(payload.arguments || "");
        const holder = h("div", { data: { latool: tool } });
        // A call and its answer are JSON most of the time (a SQL result, a file's rows), and
        // the reader must see it highlighted here exactly as the history page shows it: the
        // plain-text block this used to paint was the regression. Anything that is not JSON
        // still reads as text, verbatim.
        const shown = (raw        )         => {
          const parsed = splitJsonBlock(raw);
          return parsed && !parsed.tail ? jsonBlock(parsed.value) : transcriptText(raw, { mono: true });
        };
        const paint = (text               , ok = true)       => {
          const open = !!holder.querySelector(".fl-step.open");
          fill(holder, flow([{ id: "tool", title: tool, lead: toolIcon(tool), mono: true, ...stepLine(args),
            live: text == null, status: !ok ? { text: tr("llm.history.toolError"), tone: "bad" } : undefined,
          }], { eager: true, open: open ? new Set(["tool"]) : undefined, body: () => flowIO([
            { label: tr("llm.history.arguments"), body: shown(args), copy: args, copyLabel: tr("logs.copyArguments") },
            {
              label: tr("llm.history.result"),
              body: text == null ? note(tr("llm.stream.running"), { busy: true }) : shown(text),
              copy: text == null ? undefined : text,
              copyLabel: tr("logs.copyResult"),
            },
          ]) }));
        };
        holder.onclick = (e)       => {
          if (targetEl(e)?.closest(".fl-sum")) { flowToggle(holder, "tool"); e.stopPropagation(); }
        };
        paint(null);
        pending.push({ name: tool, result: paint });
        addProcess({ role: null, code: [holder] });
      } else if (name === "toolResult") {
        const index = pending.findIndex((t) => t.name === payload.name);
        if (index >= 0) pending.splice(index, 1)[0].result(String(payload.text || ""), payload.ok !== false);
        else addTurn({ role: tr("llm.history.role.tool"), code: [formFold({ summary: String(payload.name || tr("llm.history.result")) }, transcriptText(String(payload.text || ""), { mono: true }))] });
        hooks.onToolResult?.(payload);
        // The round's last tool answered: the model is asked again.
        if (!pending.length) startWait();
      } else if (name === "steer") {
        // The reader's words went in between two steps: the work so far folds, the
        // words land as the reader's turn, and the next step opens a fold beneath them.
        foldProcess(work.rounds ? workSummary({ ...work, ms: Date.now() - work.since }) : undefined);
        work = { rounds: 0, tools: 0, tokensIn: 0, tokensOut: 0, since: Date.now() };
        steered = true;
        process = null;
        processBody = null;
        headed = false;
        closeThought();
        closeWords();
        hooks.onSteer?.(String(payload.id || ""), String(payload.text || ""));
        startWait(); // the model reads the words next; the count restarts under them
      } else if (name === "final") {
        // The closing answer renders as the markdown it is, whole, its Copy closing it.
        closeThought();
        dropWordsTimer();
        if (answerEl) answerEl.remove();
        foldProcess();
        const text = String(payload.text || "");
        addTurn({ role: process ? null : speaker("assistant"), text, markdown: true, copy: text.trim() ? text : undefined });
      } else if (name === "done") {
        doneSeen = true;
        foldProcess();
        const id = payload.runId;
        if (typeof id === "number") hooks.onRunId(id, false);
        if (payload.ok === false) {
          if (payload.cancelled === true) cancelled = true;
          else error = typeof payload.error === "string" ? payload.error : "the run failed";
        } else {
          // The rounds' own usage when they said it (per fold, as restored); the run's totals
          // from a runtime that sends no usage frames. A steered ask's last fold timed itself.
          const meta = workSummary(work.rounds
            ? { ...work, ms: steered ? Date.now() - work.since : num(payload.ms, Date.now() - work.since) }
            : { rounds: num(payload.turns, 1), tools: work.tools, tokensIn: num(payload.tokensIn), tokensOut: num(payload.tokensOut), ms: typeof payload.ms === "number" ? payload.ms : null });
          if (process) relabel(process, meta);
          else addTurn({ role: null, code: [factLine([meta])] });
        }
        closeThought();
        dropWordsTimer();
        answerEl = null;
      } else {
        if (name === "usage") {
          work.rounds++;
          work.tokensIn += num(payload.tokensIn);
          work.tokensOut += num(payload.tokensOut);
        }
        hooks.onFrame?.(name, payload);
      }
    };
    for (;;) {
      const chunk = await reader.read();
      if (chunk.done) break;
      buffer += decoder.decode(chunk.value, { stream: true });
      for (;;) {
        const cut = buffer.indexOf("\n\n");
        if (cut < 0) break;
        const frame = buffer.slice(0, cut);
        buffer = buffer.slice(cut + 2);
        let eventName = "message";
        let data = "";
        for (const line of frame.split("\n")) {
          if (line.startsWith("event:")) eventName = line.slice(6).trim();
          else if (line.startsWith("data:")) data += line.slice(5).trim();
        }
        if (data) { onFrame(eventName, data); hooks.onPaint?.(); }
      }
    }
    if (signal.aborted || cancelled) return { cancelled: true };
    if (error !== undefined) return { error };
    return doneSeen ? {} : { ended: true };
  } catch (err) {
    if (signal.aborted) return { cancelled: true };
    return { error: err instanceof Error ? err.message : String(err) };
  } finally {
    stopWait();
    signal.removeEventListener("abort", abort);
    // Event callbacks assigned the disclosure while the stream was being read.
    const work = process                             ;
    if (work && !doneSeen) {
      settleInterrupted();
    }
  }
}

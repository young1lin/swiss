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

/* How far a piece of work has come (SPEC §panel.ui), counted in the steps its plan names - never
 * a percentage the work did not report. Two shapes:
 *
 *   stepMark   one step's state, or one task's, as a glyph the size of a menu row's: a hollow
 *              ring waits; a ring half filled in the accent is under way; a green disc with a
 *              check is done; an amber disc with a bar is held up; a dashed ring was skipped.
 *              `quiet` is work under way that has not reported for a while: the half fill goes
 *              grey, and the mark never claims the work stopped - only that it went silent.
 *   stepCallout what a task says under its head when it needs the reader: held up (amber, the
 *              reason, what to do) or quiet (grey: under way and silent - never "stopped").
 *   stepTrack  the block under a task's head: its meter, the facts line, and the callout when
 *              there is one - on one gap, so the page lays none of it out.
 *   stepMeter  the plan as a row of segments, one per top-level step, in plan order: a done step
 *              green, a step under way the accent blue (a muted blue when it went quiet), a
 *              held-up one amber, the rest the bare grey track - grey only ever means not started. `compact` is the size a list row
 *              carries. Each segment's title names its step; the meter speaks as a progressbar
 *              whose value is the count of steps done, never a fraction of one. `interactive`
 *              makes each segment a button: the one under the pointer (or keyboard focus) grows,
 *              a card under it says what the step is for and where it stands, and a click is the
 *              caller's to handle through the segment's data-meter-step. Arrow keys walk the
 *              segments; the row is one tab stop.
 *   shotStrip  a step's screenshots as thumbnails under a caption, each a button the caller's
 *              delegation opens - in openViewer (ui/viewer.ts), over the whole window.
 *   commitChips the hashes a step reported, each a button that opens what the commit changed;
 *              commitWhere stacks where a commit lives now (a callout and its facts) on one gap.
 *
 * All are pure markup: the state comes from the caller, which owns what "done" means. */
import type { AttrMap, HChild } from "../h.js";
import { fill, h } from "../h.js";
import { tk, tr } from "../i18n.js";
import { factLine } from "./flow.js";
import { iconNode } from "./icon.js";

export type StepState = "todo" | "active" | "done" | "blocked" | "skipped" | "quiet";

const STATE_KEY: Record<StepState, string> = {
  todo: tk("ui.step.todo"),
  active: tk("ui.step.active"),
  done: tk("ui.step.done"),
  blocked: tk("ui.step.blocked"),
  skipped: tk("ui.step.skipped"),
  quiet: tk("ui.step.quiet"),
};

/** The state in words: a mark's default title, a segment's second half. */
export function stepWord(state: StepState): string {
  return tr(STATE_KEY[state]);
}

/** `title` names the state aloud; the default is its word. `null` is for a mark inside a row
 *  whose own words already say it (as dot() takes it): no title, hidden from assistive tech. */
export function stepMark(state: StepState, title?: string | null): HTMLElement {
  const glyph = state === "done" ? iconNode("check") : null;
  // The state rides in data-state, not a class: a bare "active" or "done" class would be one
  // the library owns on every page (test/ui-class-ratchet.test.ts).
  if (title === null) return h("span", { class: "sm", data: { state }, aria: { hidden: "true" } }, glyph);
  const words = title ?? stepWord(state);
  return h("span", { class: "sm", data: { state }, title: words, role: "img", aria: { label: words } }, glyph);
}

export interface MeterStep {
  state: StepState;
  /** The step's name: the segment's tooltip, with its state. */
  title?: string;
  /** The step's id, carried as data-meter-step by an interactive meter's segment. */
  id?: string;
  /** The hover card's line under the title: the result, what holds it up, what is under way. */
  detail?: string;
  /** The hover card's small facts: sub-steps done, screenshots, commits, how long it took. */
  facts?: string[];
}

let tipSeq = 0;

/** Markdown's emphasis and code marks, which a one-line preview shows as noise. */
function plain(text: string): string {
  return text.replace(/\*\*|`+/g, "").replace(/\s+/g, " ").trim();
}

function tipBody(s: MeterStep, i: number): HChild[] {
  return [
    h("div", { class: "meter-tip-head" },
      stepMark(s.state, null),
      h("span", { class: "meter-tip-num" }, tr("ui.step.tipNum", { i: s.id ?? String(i + 1) })),
      h("span", { class: "meter-tip-state", data: { state: s.state } }, stepWord(s.state))),
    s.title ? h("div", { class: "meter-tip-title" }, plain(s.title)) : null,
    s.detail ? h("div", { class: "meter-tip-detail" }, plain(s.detail)) : null,
    s.facts && s.facts.length ? h("div", { class: "meter-tip-facts" }, s.facts.join(" · ")) : null,
    h("div", { class: "meter-tip-hint" }, tr("ui.step.tipOpen")),
  ];
}

/** The meter as a row of buttons with a hover card (see the header). */
function interactiveMeter(steps: MeterStep[], cls: string, label: string): HTMLElement {
  const tipId = "meter-tip-" + String(++tipSeq);
  const tip = h("div", { class: "meter-tip", role: "tooltip", id: tipId, aria: { hidden: "true" } });
  const first = Math.max(0, steps.findIndex((s) => s.state === "active" || s.state === "blocked" || s.state === "quiet"));
  const segs = steps.map((s, i) => h("button", {
    type: "button", class: "meter-seg", tabIndex: i === first ? 0 : -1,
    data: { state: s.state, "meter-step": s.id ?? String(i + 1), "meter-i": String(i) },
    aria: { label: tr("ui.step.segment", { i: s.id ?? String(i + 1), name: s.title ?? "", state: stepWord(s.state) }), describedby: tipId },
  }));
  const bar = h("div", { class: cls + " interactive", role: "group", aria: { label } }, segs);
  const wrap = h("div", { class: "meter-wrap" }, bar, tip);
  let shown = -1;
  let follow = 0;

  // The card sits under the segment, kept inside the row; it follows the segment while the
  // segment grows, so the arrow stays on it.
  const place = (seg: HTMLElement): void => {
    const wr = wrap.getBoundingClientRect(), sr = seg.getBoundingClientRect();
    const half = tip.offsetWidth / 2;
    const center = sr.left - wr.left + sr.width / 2;
    const x = wr.width > 2 * half ? Math.max(half, Math.min(wr.width - half, center)) : wr.width / 2;
    tip.style.left = String(x) + "px";
    tip.style.setProperty("--tip-arrow", String(center - x) + "px");
  };
  const track = (seg: HTMLElement): void => {
    cancelAnimationFrame(follow);
    const until = performance.now() + 280;
    const step = (): void => {
      if (!seg.isConnected) return;
      place(seg);
      if (performance.now() < until) follow = requestAnimationFrame(step);
    };
    step();
  };
  const show = (seg: HTMLElement): void => {
    const i = Number(seg.dataset.meterI);
    const s = steps.at(i);
    if (!s) return;
    if (i !== shown) {
      shown = i;
      fill(tip, ...tipBody(s, i));
    }
    segs.forEach((b, k) => { if (k === i) b.dataset.hot = ""; else delete b.dataset.hot; });
    tip.dataset.open = "";
    tip.removeAttribute("aria-hidden");
    track(seg);
  };
  const hide = (): void => {
    shown = -1;
    cancelAnimationFrame(follow);
    segs.forEach((b) => { delete b.dataset.hot; });
    delete tip.dataset.open;
    tip.setAttribute("aria-hidden", "true");
  };
  const segOf = (t: EventTarget | null): HTMLElement | null =>
    t instanceof Element ? t.closest<HTMLElement>(".meter-seg") : null;

  bar.onpointerover = (e: PointerEvent): void => { const seg = segOf(e.target); if (seg) show(seg); };
  bar.onpointerleave = (): void => { if (!bar.contains(document.activeElement)) hide(); };
  bar.addEventListener("focusin", (e: FocusEvent): void => { const seg = segOf(e.target); if (seg) show(seg); });
  bar.addEventListener("focusout", (e: FocusEvent): void => { if (!bar.contains(e.relatedTarget as Node | null)) hide(); });
  bar.onkeydown = (e: KeyboardEvent): void => {
    const seg = segOf(e.target);
    if (!seg) return;
    const i = Number(seg.dataset.meterI);
    if (e.key === "Escape") { hide(); return; }
    const to = e.key === "ArrowRight" || e.key === "ArrowDown" ? i + 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? i - 1
      : e.key === "Home" ? 0 : e.key === "End" ? segs.length - 1 : null;
    if (to === null) return;
    e.preventDefault();
    const next = segs.at(Math.max(0, Math.min(segs.length - 1, to)));
    if (!next) return;
    segs.forEach((b) => { b.tabIndex = b === next ? 0 : -1; });
    next.focus();
  };
  return wrap;
}

/** `label` is the meter's accessible name (what it measures); the value is said in steps. */
export function stepMeter(steps: MeterStep[], o: { compact?: boolean; label?: string; interactive?: boolean } = {}): HTMLElement {
  const n = steps.length;
  const done = steps.filter((s) => s.state === "done" || s.state === "skipped").length;
  const finished = n > 0 && steps.every((s) => s.state === "done" || s.state === "skipped");
  const text = n ? tr("ui.step.meter", { done: String(done), n: String(n) }) : tr("ui.step.noPlan");
  const cls = "meter" + (o.compact ? " compact" : "") + (finished ? " finished" : "") + (n ? "" : " empty");
  // A group of buttons, not a progressbar: a progressbar's children are presentational.
  if (o.interactive && n) return interactiveMeter(steps, cls, (o.label ? o.label + " · " : "") + text);
  return h("div", {
    class: cls, role: "progressbar", title: text,
    aria: { label: o.label ?? text, valuemin: "0", valuemax: String(n), valuenow: String(done), valuetext: text },
  }, steps.map((s, i) => h("span", {
    class: "meter-seg", data: { state: s.state },
    title: tr("ui.step.segment", { i: String(i + 1), name: s.title ?? "", state: stepWord(s.state) }),
  })));
}

/** `title` is the one line (the reason a task is held up, how long it has been quiet); `sub` says
 *  who reported it and what the reader can do. A status region: it is news on a page that repaints. */
export function stepCallout(state: "blocked" | "quiet", title: HChild, sub?: HChild): HTMLElement {
  return h("div", { class: "step-call", data: { state }, role: "status" },
    stepMark(state, null),
    h("div", { class: "step-call-text" },
      h("div", { class: "step-call-title" }, title),
      sub != null && sub !== false && sub !== "" ? h("div", { class: "step-call-sub" }, sub) : null));
}

/** Where a task stands, under its head: the plan's meter (`label` names it), the facts on one line
 *  (step i of n, how many done, how long, when it last reported), and `call` - a stepCallout -
 *  when the task needs the reader. */
export function stepTrack(steps: MeterStep[], facts: HChild[], o: { label?: string; call?: HTMLElement | null; interactive?: boolean } = {}): HTMLElement {
  return h("div", { class: "step-track" }, stepMeter(steps, { label: o.label, interactive: o.interactive }), factLine(facts), o.call ?? null);
}

/** One screenshot as a thumbnail: `data` carries what the caller's click delegation reads. */
export interface ShotThumb {
  src: string;
  alt: string;
  caption?: string;
  title?: string;
  data?: AttrMap;
}

export function shotThumb(t: ShotThumb): HTMLElement {
  return h("button", { type: "button", class: "shot", title: t.title, data: t.data },
    h("span", { class: "shot-frame" }, h("img", { src: t.src, alt: t.alt, loading: "lazy", decoding: "async" })),
    t.caption ? h("span", { class: "shot-text" }, t.caption) : null);
}

/** A row of thumbnails, under `cap` when the strip needs its own caption. */
export function shotStrip(cap: string | null, thumbs: ShotThumb[]): HTMLElement {
  const row = h("div", { class: "shot-row" }, thumbs.map(shotThumb));
  return cap == null ? row : h("div", { class: "shot-strip" }, h("div", { class: "shot-cap" }, cap), row);
}

/** The commits a step reported: `data(rev)` is what the caller's delegation reads off each. */
export function commitChips(revs: string[], o: { title: string; data: (rev: string) => AttrMap }): HTMLElement {
  return h("span", { class: "commit-chips" }, revs.map((rev) =>
    h("button", { type: "button", class: "commit-chip", title: o.title, data: o.data(rev) }, rev)));
}

/** Where a commit lives now: a callout when it is not where the task works, then its facts. */
export function commitWhere(...parts: HChild[]): HTMLElement {
  return h("div", { class: "commit-where" }, ...parts);
}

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

/* A scrolling region with the panel's own overlay bar (SPEC §panel.ui). The browser's bar is
 * hidden; a thin rounded thumb floats over the region's right edge instead, so it takes no
 * width from the content and draws no track, arrows or gutter.
 *
 *   at rest       nothing drawn
 *   pointer in    the thumb shows, thin and quiet
 *   scrolling     the thumb shows, and fades out a moment after the scrolling stops
 *   on the bar    the thumb widens and darkens over a faint rail
 *   drag          the thumb follows the pointer; the page does not select text meanwhile
 *   rail press    the region glides there (a jump under reduced motion)
 *   fits          no thumb: nothing to scroll
 *
 * The region still scrolls natively - the wheel, the keyboard, touch and find-in-page all work
 * as before; the bar only mirrors and drives `scrollTop`. Its states ride on data attributes,
 * not classes (test/ui-class-ratchet.test.ts). scrollView() hands a page the element that
 * scrolls, to read or restore its position. */
import { h } from "../h.js";
import type { HChild } from "../h.js";
import { scaled } from "./ui-scale.js";

/** How long the thumb stays after the last scroll event. */
const LINGER_MS = 900;
/** The shortest thumb, in px at scale 1: still a target on a very long page. */
const THUMB_MIN = 32;

export interface ScrollAreaOpts {
  id?: string;
  /** The region's accessible name, when it is a landmark worth naming. */
  label?: string;
  /** Scroll past a fixed cap instead of filling the parent: a long block inside a flow or a card. */
  capped?: boolean;
}

/** `body` scrolls inside the returned host. The host fills its parent's free height (flex: 1),
 *  so a column layout hands it the rest of the space - or, `capped`, stops at a fixed height
 *  wherever it sits. scrollView(host) is the scrolling node. */
export function scrollArea(o: ScrollAreaOpts, ...body: HChild[]): HTMLElement {
  const view = h("div", { class: "os-view", role: o.label ? "region" : undefined, aria: { label: o.label } }, ...body);
  const thumb = h("div", { class: "os-thumb" });
  const rail = h("div", { class: "os-rail", aria: { hidden: "true" } }, thumb);
  const host = h("div", { class: "os", id: o.id, data: { cap: o.capped ? "" : undefined } }, view, rail);
  wire(host, view, rail, thumb);
  return host;
}

/** The node that scrolls inside a scrollArea() host (the host itself for any other element). */
export function scrollView(host: HTMLElement): HTMLElement {
  return host.classList.contains("os") ? (host.querySelector<HTMLElement>(":scope > .os-view") ?? host) : host;
}

function flag(el: HTMLElement, name: string, on: boolean): void {
  if (on) el.setAttribute("data-" + name, "");
  else el.removeAttribute("data-" + name);
}

function wire(host: HTMLElement, view: HTMLElement, rail: HTMLElement, thumb: HTMLElement): void {
  let linger: ReturnType<typeof setTimeout> | undefined;

  const update = (): void => {
    const vh = view.clientHeight, sh = view.scrollHeight, rh = rail.clientHeight;
    const fits = sh <= vh + 1 || rh <= 0;
    flag(host, "fits", fits);
    if (fits) return;
    const th = Math.min(rh, Math.max(scaled(THUMB_MIN), Math.round((rh * vh) / sh)));
    const top = Math.round(((rh - th) * view.scrollTop) / (sh - vh));
    thumb.style.height = th + "px";
    thumb.style.transform = "translateY(" + top + "px)";
  };

  view.addEventListener("scroll", () => {
    update();
    flag(host, "scrolling", true);
    clearTimeout(linger);
    linger = setTimeout(() => flag(host, "scrolling", false), LINGER_MS);
  }, { passive: true });

  // Content that grows or a window that resizes moves the thumb without a scroll event. The
  // first observation fires when the host is attached, which is also the first measurement.
  if (typeof ResizeObserver !== "undefined") {
    const ro = new ResizeObserver(update);
    ro.observe(view);
    for (const child of Array.from(view.children)) ro.observe(child);
  }
  host.addEventListener("pointerenter", update);

  thumb.addEventListener("pointerdown", (e) => {
    if (e.button !== 0) return;
    e.preventDefault();
    e.stopPropagation();
    try { thumb.setPointerCapture(e.pointerId); } catch (err) { /* a synthetic pointer */ }
    flag(host, "dragging", true);
    const y0 = e.clientY, s0 = view.scrollTop;
    const ratio = (view.scrollHeight - view.clientHeight) / Math.max(1, rail.clientHeight - thumb.offsetHeight);
    const move = (ev: PointerEvent): void => { view.scrollTop = s0 + (ev.clientY - y0) * ratio; };
    const up = (): void => {
      flag(host, "dragging", false);
      thumb.removeEventListener("pointermove", move);
      thumb.removeEventListener("pointerup", up);
      thumb.removeEventListener("pointercancel", up);
    };
    thumb.addEventListener("pointermove", move);
    thumb.addEventListener("pointerup", up);
    thumb.addEventListener("pointercancel", up);
  });

  rail.addEventListener("pointerdown", (e) => {
    if (e.button !== 0 || e.target === thumb) return;
    e.preventDefault();
    const r = rail.getBoundingClientRect(), th = thumb.offsetHeight;
    const frac = Math.min(1, Math.max(0, (e.clientY - r.top - th / 2) / Math.max(1, r.height - th)));
    const top = frac * (view.scrollHeight - view.clientHeight);
    const still = typeof matchMedia === "function" && matchMedia("(prefers-reduced-motion: reduce)").matches;
    if (typeof view.scrollTo === "function") view.scrollTo({ top, behavior: still ? "auto" : "smooth" });
    else view.scrollTop = top;
  });
}

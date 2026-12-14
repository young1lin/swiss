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

/* openViewer: images over the whole window, not inside a dialog (SPEC §panel.ui). The image
 * fills everything under one bar - its name, where it is from, i of n and the tools - fitted
 * at first, zoomed by the wheel, a pinch, the bar or + / - / 0 / 1, dragged to pan, a double
 * click between fitted and its own pixels. Previous / Next sit on the image's edges and on the
 * arrow keys. The details (the author's caption in full, the file's facts, the caller's
 * actions) are a side panel that I opens and closes; F takes the viewer to the screen's full
 * size (the browser's fullscreen, the user's own action) and back; Escape closes. Keys pressed
 * in it stay in it, and the focus goes back where it was. */
import type { HChild } from "../h.js";
import { fill, h } from "../h.js";
import { tr } from "../i18n.js";
import { btn, iconBtn, setIconBtn } from "./button.js";

export interface ViewerImage {
  src: string;
  alt: string;
  /** The line over the image: what it shows. */
  title: string;
  /** Where it is from - a step, a page - beside i of n, in mono. */
  sub?: string;
  /** What the image's author wrote about it, in full, at the top of the details. */
  caption?: string;
  /** An image from another host: fetched without telling that host where the panel lives. */
  remote?: boolean;
  /** The file's facts (kvRow()s) under the caption. */
  facts?: HChild;
  /** Buttons for this image, under its facts; their clicks go to `onAction`. */
  actions?: HChild;
}

export interface ViewerOpts {
  images: ViewerImage[];
  at: number;
  /** The dialog's accessible name. */
  label: string;
  /** A click inside the details (on an action): the element clicked and the image shown. */
  onAction?: (el: Element, image: ViewerImage, at: number) => void;
  /** After it closes, by any way. */
  onClose?: () => void;
}

/** The deepest zoom, as a multiple of the image's own pixels. */
const ZOOM_MAX = 8;
/** One press of zoom in or out. */
const ZOOM_STEP = 1.25;

/** Whether the details panel is open: one choice for every viewer this session. */
let infoOpen = false;
/** The viewer on screen; opening another replaces it. */
let current: { close: () => void } | null = null;

/** One image on a stage: the scale and offset that map its pixels to the stage, and the input
 *  that moves them. `paint` reports the zoom so the bar can say it. */
function zoomable(img: HTMLImageElement, stage: HTMLElement, paint: (s: number, fitScale: number, fitted: boolean) => void): (what: string) => void {
  let s = 1, x = 0, y = 0, fitted = true;
  const fitScale = (): number => {
    const nw = img.naturalWidth, nh = img.naturalHeight;
    const bw = stage.clientWidth, bh = stage.clientHeight;
    return nw && nh && bw && bh ? Math.min(1, bw / nw, bh / nh) : 1;
  };
  const draw = (): void => {
    const nw = img.naturalWidth, nh = img.naturalHeight;
    if (!nw || !nh) return;
    const bw = stage.clientWidth, bh = stage.clientHeight;
    const w = nw * s, hh = nh * s;
    // Smaller than the stage on an axis: centred on it. Larger: its edges stay outside the stage.
    x = w <= bw ? (bw - w) / 2 : Math.min(0, Math.max(bw - w, x));
    y = hh <= bh ? (bh - hh) / 2 : Math.min(0, Math.max(bh - hh, y));
    img.style.transform = "translate(" + Math.round(x) + "px, " + Math.round(y) + "px) scale(" + s + ")";
    stage.toggleAttribute("data-pan", w > bw + 0.5 || hh > bh + 0.5);
    paint(s, fitScale(), fitted);
  };
  const zoomAt = (to: number, px: number, py: number): void => {
    const next = Math.min(ZOOM_MAX, Math.max(fitScale(), to));
    // Keep the image point under (px, py) where it is.
    x = px - (px - x) * next / s;
    y = py - (py - y) * next / s;
    s = next;
    fitted = Math.abs(s - fitScale()) < 1e-6;
    draw();
  };
  const mid = (): [number, number] => [stage.clientWidth / 2, stage.clientHeight / 2];
  const fit = (): void => { s = fitScale(); fitted = true; draw(); };
  const act = (what: string): void => {
    if (what === "in") zoomAt(s * ZOOM_STEP, ...mid());
    else if (what === "out") zoomAt(s / ZOOM_STEP, ...mid());
    else if (what === "actual") zoomAt(1, ...mid());
    else if (what === "fit") fit();
  };

  const loaded = (): void => {
    img.style.width = img.naturalWidth + "px";
    img.style.height = img.naturalHeight + "px";
    stage.dataset.ready = "";
    fit();
  };
  if (img.complete && img.naturalWidth) loaded();
  else img.addEventListener("load", loaded);
  if (typeof ResizeObserver === "function") {
    new ResizeObserver(() => { if (fitted) fit(); else draw(); }).observe(stage);
  }
  stage.addEventListener("wheel", (e) => {
    e.preventDefault();
    if (!img.naturalWidth) return;
    const r = stage.getBoundingClientRect();
    const unit = e.deltaMode === 1 ? 16 : e.deltaMode === 2 ? r.height : 1;
    // A trackpad pinch arrives as a ctrl wheel with small deltas.
    const k = Math.exp(-e.deltaY * unit * (e.ctrlKey ? 0.01 : 0.002));
    zoomAt(s * Math.min(2, Math.max(0.5, k)), e.clientX - r.left, e.clientY - r.top);
  }, { passive: false });
  stage.addEventListener("dblclick", (e) => {
    const r = stage.getBoundingClientRect();
    if (fitted) zoomAt(s < 1 ? 1 : s * 2, e.clientX - r.left, e.clientY - r.top);
    else fit();
  });

  // One pointer drags the image; two pinch it.
  const pts = new Map<number, { x: number; y: number }>();
  let spread = 0;
  const gap = (): number => {
    const [a, b] = [...pts.values()];
    return a && b ? Math.hypot(a.x - b.x, a.y - b.y) : 0;
  };
  stage.addEventListener("pointerdown", (e) => {
    if (e.pointerType === "mouse" && e.button !== 0) return;
    pts.set(e.pointerId, { x: e.clientX, y: e.clientY });
    stage.setPointerCapture?.(e.pointerId);
    spread = pts.size === 2 ? gap() : 0;
    stage.dataset.drag = "";
  });
  stage.addEventListener("pointermove", (e) => {
    const was = pts.get(e.pointerId);
    if (!was) return;
    pts.set(e.pointerId, { x: e.clientX, y: e.clientY });
    if (pts.size === 1) {
      x += e.clientX - was.x;
      y += e.clientY - was.y;
      draw();
    } else if (pts.size === 2 && spread) {
      const now = gap();
      const [a, b] = [...pts.values()];
      const r = stage.getBoundingClientRect();
      if (a && b && now) zoomAt(s * now / spread, (a.x + b.x) / 2 - r.left, (a.y + b.y) / 2 - r.top);
      spread = now;
    }
  });
  const end = (e: PointerEvent): void => {
    pts.delete(e.pointerId);
    spread = 0;
    if (!pts.size) delete stage.dataset.drag;
  };
  stage.addEventListener("pointerup", end);
  stage.addEventListener("pointercancel", end);
  return act;
}

/** Open the viewer on `o.images[o.at]`; `close` ends it as Escape does. */
export function openViewer(o: ViewerOpts): { close: () => void } {
  current?.close();
  const n = o.images.length;
  let at = Math.min(Math.max(0, o.at), Math.max(0, n - 1));
  let act: (what: string) => void = () => {};
  const opener = document.activeElement instanceof HTMLElement ? document.activeElement : null;

  const name = h("b", { class: "viewer-title" });
  // Where the image belongs, cut short when long; its place in the set, never cut.
  const where = h("span", { class: "viewer-where" });
  const count = h("span", { class: "viewer-count" });
  const sub = h("span", { class: "viewer-sub" }, where, count);
  const dims = h("span", { class: "viewer-dims" });
  const pct = h("span", { class: "viewer-pct" });
  const out = iconBtn("minus", tr("ui.zoom.out"), { ghost: true, data: { vzoom: "out" } });
  const into = iconBtn("plus", tr("ui.zoom.in"), { ghost: true, data: { vzoom: "in" } });
  const fitB = btn(tr("ui.zoom.fit"), { kind: "ghost", data: { vzoom: "fit" } });
  const one = btn(tr("ui.zoom.actual"), { kind: "ghost", data: { vzoom: "actual" } });
  const infoB = iconBtn("list", tr("ui.viewer.info"), { ghost: true, data: { vdo: "info" }, pressed: infoOpen });
  const fullB = iconBtn("expand", tr("ui.viewer.full"), { ghost: true, data: { vdo: "full" } });
  const closeB = iconBtn("x", tr("ui.viewer.close"), { ghost: true, data: { vdo: "close" } });
  const stage = h("div", { class: "viewer-stage", tabIndex: 0, role: "group", title: tr("ui.zoom.hint"), aria: { label: tr("ui.zoom.stage") } });
  const prev = iconBtn("chevron-left", tr("ui.viewer.prev"), { ghost: true, data: { vgo: "-1" } });
  const next = iconBtn("chevron-right", tr("ui.viewer.next"), { ghost: true, data: { vgo: "1" } });
  prev.classList.add("viewer-go");
  next.classList.add("viewer-go");
  prev.hidden = next.hidden = n < 2;
  const info = h("aside", { class: "viewer-info", aria: { label: tr("ui.viewer.info") } });
  info.hidden = !infoOpen;

  const root = h("div", { class: "viewer", role: "dialog", aria: { modal: "true", label: o.label } },
    h("div", { class: "viewer-top" },
      h("div", { class: "viewer-name" }, name, sub),
      h("div", { class: "viewer-tools" }, dims, out, pct, into, fitB, one, h("span", { class: "viewer-rule" }), infoB, fullB, closeB)),
    h("div", { class: "viewer-main" },
      h("div", { class: "viewer-pane" }, stage, prev, next),
      info));
  root.tabIndex = -1;
  let stageRef: HTMLElement = stage;

  const show = (i: number): void => {
    const k = n ? (i % n + n) % n : 0;
    const im = o.images[k];
    if (!im) return;
    at = k;
    name.textContent = im.title;
    name.title = im.title;
    where.textContent = im.sub ?? "";
    where.title = im.sub ?? "";
    count.textContent = n > 1 ? tr("ui.viewer.nOfM", { i: String(at + 1), n: String(n) }) : "";
    dims.textContent = "";
    const img = h("img", { src: im.src, alt: im.alt, draggable: false, referrerPolicy: im.remote ? "no-referrer" : "" });
    // A fresh stage per image: the old one's observers and handlers go with it.
    const fresh = stageRef.cloneNode(false) as HTMLElement;
    for (const k of ["ready", "pan", "drag"]) delete fresh.dataset[k];
    fresh.appendChild(img);
    stageRef.replaceWith(fresh);
    stageRef = fresh;
    act = zoomable(img, fresh, (s, floor, fitted) => {
      pct.textContent = Math.round(s * 100) + "%";
      out.disabled = s <= floor + 1e-6;
      into.disabled = s >= ZOOM_MAX - 1e-6;
      fitB.setAttribute("aria-pressed", String(fitted));
      one.setAttribute("aria-pressed", String(Math.abs(s - 1) < 1e-6));
      if (img.naturalWidth) dims.textContent = tr("ui.zoom.dims", { w: String(img.naturalWidth), h: String(img.naturalHeight) });
    });
    fill(info,
      im.caption ? h("p", { class: "viewer-caption" }, im.caption) : null,
      im.facts ?? null,
      im.actions ? h("div", { class: "viewer-actions" }, im.actions) : null);
    fresh.focus({ preventScroll: true });
  };

  const toggleInfo = (): void => {
    infoOpen = !infoOpen;
    info.hidden = !infoOpen;
    infoB.setAttribute("aria-pressed", String(infoOpen));
  };
  const toggleFull = (): void => {
    if (document.fullscreenElement === root) void document.exitFullscreen?.();
    else void root.requestFullscreen?.().catch(() => {});
  };
  const onFull = (): void => {
    const on = document.fullscreenElement === root;
    setIconBtn(fullB, on ? "collapse" : "expand", on ? tr("ui.viewer.unfull") : tr("ui.viewer.full"));
  };
  const close = (): void => {
    if (!root.isConnected) return;
    if (document.fullscreenElement === root) void document.exitFullscreen?.();
    document.removeEventListener("fullscreenchange", onFull);
    window.removeEventListener("hashchange", close);
    root.remove();
    if (current?.close === close) current = null;
    if (opener?.isConnected) opener.focus({ preventScroll: true });
    o.onClose?.();
  };

  root.addEventListener("click", (e) => {
    const el = e.target instanceof Element ? e.target : null;
    if (!el) return;
    const z = el.closest<HTMLElement>("[data-vzoom]");
    if (z?.dataset.vzoom) { act(z.dataset.vzoom); return; }
    const go = el.closest<HTMLElement>("[data-vgo]");
    if (go) { show(at + Number(go.dataset.vgo)); return; }
    const d = el.closest<HTMLElement>("[data-vdo]")?.dataset.vdo;
    if (d === "info") toggleInfo();
    else if (d === "full") toggleFull();
    else if (d === "close") close();
    else if (info.contains(el)) {
      const im = o.images[at];
      if (im) o.onAction?.(el, im, at);
    }
  });
  root.addEventListener("keydown", (e) => {
    // A modal layer: its keys go nowhere else - not the sidebar's arrows, not the shell's Escape.
    e.stopPropagation();
    if (e.ctrlKey || e.metaKey || e.altKey) return;
    // Letters stay the field's own where one is typed into; a button has no use for them.
    const field = e.target instanceof Element && e.target.closest("input, textarea, select, [contenteditable]");
    const k = e.key;
    let done = true;
    if (k === "Escape") close();
    else if (k === "ArrowLeft" && n > 1) show(at - 1);
    else if (k === "ArrowRight" && n > 1) show(at + 1);
    else if (k === "+" || k === "=") act("in");
    else if (k === "-" || k === "_") act("out");
    else if (k === "0") act("fit");
    else if (k === "1") act("actual");
    else if ((k === "f" || k === "F") && !field) toggleFull();
    else if ((k === "i" || k === "I") && !field) toggleInfo();
    else if (k === "Tab") {
      // The focus walks the viewer's own controls and the stage, round and round.
      const stops = Array.from(root.querySelectorAll<HTMLElement>("button:not([disabled]):not([hidden]), [tabindex='0']"))
        .filter((b) => b.offsetParent !== null || b === stageRef);
      const i = stops.indexOf(document.activeElement as HTMLElement);
      const to = stops[(i + (e.shiftKey ? -1 : 1) + stops.length) % stops.length];
      to?.focus();
    } else done = false;
    if (done) e.preventDefault();
  });
  // The page beneath stays put: a wheel anywhere but the details panel belongs to the viewer.
  root.addEventListener("wheel", (e) => {
    if (!(e.target instanceof Node && info.contains(e.target))) e.preventDefault();
  }, { passive: false });
  document.addEventListener("fullscreenchange", onFull);
  window.addEventListener("hashchange", close);

  document.body.appendChild(root);
  current = { close };
  show(at);
  return { close };
}

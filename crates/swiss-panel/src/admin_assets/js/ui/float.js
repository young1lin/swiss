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

/* The floating dock (SPEC §panel.ui, §panel.assistant): one round button that stays over every
 * page, and the window it opens. Two parts, both fixed on <body>:
 *
 *   button  a real <button> with the caller's glyph and name. A press that moves past SLOP
 *           drags it; let go, it snaps to the nearer side edge. Its place is that side and a
 *           fraction of the viewport's height, so a resize keeps it on its edge at the same
 *           height share, clamped inside the viewport. A press that did not move is a click:
 *           it opens the window, or folds it.
 *   window  the caller's content in a dialog beside the button, on the button's side, its
 *           foot level with the button's. Three grips resize it, between the caller's least
 *           size and 90% of the viewport: its inner side (the one toward the page) the width,
 *           its top the height, and the corner between them both. Under NARROW px of viewport
 *           it is a bottom sheet instead, the full width.
 *
 * The side, the height share, the window's size and whether it is open are remembered per
 * browser under the caller's key, every access in try/catch: a blocked store only forgets.
 * Sizes are px at 100%, painted through the interface size (ui/ui-scale.ts).
 *
 * A DOM-only mechanism: no API, no app state. The caller owns what is inside the window and
 * when the button shows. */
import { h } from "../h.js";
import { tr } from "../i18n.js";
import { iconBtn } from "./button.js";
import { closeMenu, menuOpen } from "./menu.js";
import { scaled, uiScale } from "./ui-scale.js";

                                
                                                                                    
              
                                                                     
             
                                                          
               
                
                                                   
                    
                                                                                 
                                 
                                
                                                        
                                 
 

                            
                            
                   
               
                
                 
                    
                                                                                 
                
                                                                 
                  
 

                             
                                                                              

const SLOP = 4; // a press that moved less is a click
const NARROW = 600; // a viewport narrower than this shows the window as a bottom sheet
const EDGE = 16; // the button's and the window's gap to the viewport edge, px at 100%
const GAP = 8; // between the button and the window, px at 100%
const MAX_SHARE = 0.9; // the most of the viewport the window may take

function load(o               )        {
  // The default height share keeps the button clear of the back-to-top button at the corner.
  const p        = { side: "right", y: 0.8, w: o.size.w, h: o.size.h, open: false };
  try {
    const raw = localStorage.getItem(o.key);
    const j          = raw ? JSON.parse(raw) : null;
    if (j && typeof j === "object") {
      const r = j                           ;
      if (r.side === "left" || r.side === "right") p.side = r.side;
      if (typeof r.y === "number" && isFinite(r.y)) p.y = Math.min(1, Math.max(0, r.y));
      if (typeof r.w === "number" && isFinite(r.w)) p.w = Math.max(o.min.w, Math.round(r.w));
      if (typeof r.h === "number" && isFinite(r.h)) p.h = Math.max(o.min.h, Math.round(r.h));
      p.open = r.open === true;
    }
  } catch (e) { /* blocked or garbled: the default stands */ }
  return p;
}

function save(o               , p       )       {
  try { localStorage.setItem(o.key, JSON.stringify(p)); } catch (e) { /* blocked: only forgotten */ }
}

function viewport()                           {
  return { w: window.innerWidth || 0, h: window.innerHeight || 0 };
}

function clamp(v        , lo        , hi        )         {
  return Math.max(lo, Math.min(hi, v));
}

export function floatDock(o               )            {
  const p = load(o);
  const button = iconBtn(o.icon, o.label);
  button.classList.add("float-btn");
  button.setAttribute("aria-expanded", "false");
  const grip = (cls        )              =>
    h("span", { class: "float-grip " + cls, aria: { hidden: "true" }, title: tr("ui.float.resize") });
  const side = grip("float-side");
  const top = grip("float-top");
  const corner = grip("float-corner");
  const win = h("section", { class: "float-win", id: o.id, role: "dialog", aria: { label: o.label }, hidden: true }, o.body, side, top, corner);
  button.setAttribute("aria-controls", o.id);

  const btnSize = ()         => button.getBoundingClientRect().height || scaled(44);

  const place = ()       => {
    const vp = viewport();
    const b = btnSize();
    const edge = scaled(EDGE);
    const top = clamp(p.y * (vp.h - b - 2 * edge) + edge, edge, Math.max(edge, vp.h - b - edge));
    button.style.top = top + "px";
    button.style.left = p.side === "left" ? edge + "px" : "";
    button.style.right = p.side === "right" ? edge + "px" : "";
    button.dataset.side = p.side;
    const narrow = vp.w > 0 && vp.w < NARROW;
    win.classList.toggle("sheet", narrow);
    if (narrow) {
      for (const k of ["left", "right", "bottom", "width", "height"]         ) win.style[k] = "";
      return;
    }
    const w = clamp(scaled(p.w), Math.min(scaled(o.min.w), vp.w * MAX_SHARE), vp.w * MAX_SHARE);
    const ht = clamp(scaled(p.h), Math.min(scaled(o.min.h), vp.h * MAX_SHARE), vp.h * MAX_SHARE);
    const beside = edge + b + scaled(GAP);
    // The window keeps clear of the button when the viewport has room for both; else it
    // takes the edge and covers the button, whose fold is then the window's own.
    const off = vp.w - w - beside >= edge ? beside : edge;
    win.style.width = w + "px";
    win.style.height = ht + "px";
    win.style.left = p.side === "left" ? off + "px" : "";
    win.style.right = p.side === "right" ? off + "px" : "";
    win.style.bottom = clamp(vp.h - top - b, edge, Math.max(edge, vp.h - ht - edge)) + "px";
    win.dataset.side = p.side;
  };

  const isOpen = ()          => !win.hidden;
  const show = (open         , focus         )       => {
    if (p.open === open && isOpen() === open) return;
    p.open = open;
    win.hidden = !open;
    button.setAttribute("aria-expanded", String(open));
    button.classList.toggle("on", open);
    save(o, p);
    if (open) place();
    if (!open && focus) button.focus();
    o.onToggle?.(open);
  };

  // The drag: pointer capture, a move past SLOP is a drag, the release snaps to an edge. The
  // click that follows a drag is the drag's, not a toggle.
  let press                                                                                         = null;
  let dragged = false;
  button.addEventListener("pointerdown", (e              )       => {
    if (e.button !== 0) return;
    const r = button.getBoundingClientRect();
    press = { x: e.clientX, y: e.clientY, top: r.top, left: r.left, moved: false, id: e.pointerId };
    try { button.setPointerCapture(e.pointerId); } catch (err) { /* a synthetic pointer */ }
  });
  button.addEventListener("pointermove", (e              )       => {
    if (!press || e.pointerId !== press.id) return;
    const dx = e.clientX - press.x, dy = e.clientY - press.y;
    if (!press.moved && Math.hypot(dx, dy) < scaled(SLOP)) return;
    press.moved = true;
    button.classList.add("dragging");
    button.style.right = "";
    button.style.left = press.left + dx + "px";
    button.style.top = press.top + dy + "px";
  });
  const release = (e              )       => {
    if (!press || e.pointerId !== press.id) return;
    const moved = press.moved;
    const from = press;
    press = null;
    button.classList.remove("dragging");
    if (!moved) return;
    dragged = true;
    const vp = viewport();
    const b = btnSize();
    const edge = scaled(EDGE);
    const cx = from.left + (e.clientX - from.x) + b / 2;
    const top = from.top + (e.clientY - from.y);
    p.side = cx < vp.w / 2 ? "left" : "right";
    const room = vp.h - b - 2 * edge;
    p.y = room > 0 ? clamp((top - edge) / room, 0, 1) : 1;
    save(o, p);
    place();
  };
  button.addEventListener("pointerup", release);
  button.addEventListener("pointercancel", release);
  button.addEventListener("click", (e            )       => {
    if (dragged) { dragged = false; e.preventDefault(); return; }
    show(!isOpen(), false);
  });

  // The grips: the inner side (toward the page's middle) sizes the width, the top the height,
  // the corner between them both. A drag grows the window away from its anchored edges (the
  // side it docks to, and its foot).
  let size                                                                                                                   = null;
  const sized = (e              )       => {
    if (!size || e.pointerId !== size.id) return;
    size.el.classList.remove("on");
    size = null;
    win.classList.remove("resizing");
    // What was painted is what is kept: a drag past 90% stored the clamp, not the overshoot.
    const r = win.getBoundingClientRect();
    const k = uiScale();
    if (r.width > 0) p.w = Math.max(o.min.w, Math.round(r.width / k));
    if (r.height > 0) p.h = Math.max(o.min.h, Math.round(r.height / k));
    save(o, p);
  };
  const wire = (el             , wide         , tall         )       => {
    el.addEventListener("pointerdown", (e              )       => {
      if (e.button !== 0 || win.classList.contains("sheet")) return;
      e.preventDefault();
      const r = win.getBoundingClientRect();
      size = { x: e.clientX, y: e.clientY, w: r.width, h: r.height, id: e.pointerId, wide, tall, el };
      win.classList.add("resizing");
      el.classList.add("on");
      try { el.setPointerCapture(e.pointerId); } catch (err) { /* a synthetic pointer */ }
    });
    el.addEventListener("pointermove", (e              )       => {
      if (!size || e.pointerId !== size.id) return;
      const k = uiScale();
      if (size.wide) {
        const dx = p.side === "right" ? size.x - e.clientX : e.clientX - size.x;
        p.w = Math.max(o.min.w, Math.round((size.w + dx) / k));
      }
      if (size.tall) p.h = Math.max(o.min.h, Math.round((size.h + size.y - e.clientY) / k));
      place();
    });
    el.addEventListener("pointerup", sized);
    el.addEventListener("pointercancel", sized);
  };
  wire(side, true, false);
  wire(top, false, true);
  wire(corner, true, true);

  win.addEventListener("keydown", (e               )       => {
    if (e.key !== "Escape" || e.defaultPrevented || e.isComposing) return;
    e.preventDefault();
    e.stopPropagation();
    // A menu the window opened goes first: the outermost layer closes first.
    if (menuOpen()) { closeMenu(); return; }
    show(false, true);
  });
  if (typeof window !== "undefined" && typeof window.addEventListener === "function") window.addEventListener("resize", place);

  const dock            = {
    button, win, place,
    open: ()       => { show(true, false); },
    close: ()       => { show(false, false); },
    toggle: ()       => { show(!isOpen(), isOpen()); },
    dispose: ()       => {
      window.removeEventListener("resize", place);
      button.remove();
      win.remove();
    },
    isOpen,
  };
  place();
  if (p.open) { win.hidden = false; button.setAttribute("aria-expanded", "true"); button.classList.add("on"); }
  return dock;
}

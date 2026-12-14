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
/* SPEC §panel.assistant Page hooks: what a page builds its agentActions from.

   Every action here shows, selects, highlights or prefills; none submits, stores, starts or
   deletes. A page lists its items in agentContext by the names the human reads and offers
   `open {name}`, which page_navigate's target runs once the page has landed. What a context
   carries is the names and states the page draws, never free text from the far side (an MCP
   server's failure reason, a job's command, a log line): page_context does not mark it as
   untrusted, so nothing it carries may be words someone else wrote. */
import type { PageAction } from "../types/dom.js";

/** The schema of an input naming one item the page lists, plus any optional fields. */
export function nameInput(what: string, extra: Record<string, unknown> = {}): Record<string, unknown> {
  return {
    type: "object",
    properties: { name: { type: "string", description: "the " + what + "'s name, as page_context lists it" }, ...extra },
    required: ["name"],
    additionalProperties: false,
  };
}

/** An action that changes only what this browser shows. */
export function showAction(
  name: string,
  description: string,
  inputSchema: Record<string, unknown>,
  execute: (input: Record<string, unknown>, signal: AbortSignal) => unknown,
): PageAction {
  return {
    name,
    description,
    inputSchema,
    annotations: { readOnlyHint: true, untrustedContentHint: false },
    execute: async (input, { signal }) => {
      const args = input && typeof input === "object" && !Array.isArray(input) ? input as Record<string, unknown> : {};
      return await execute(args, signal);
    },
  };
}

/** The failure an action answers when the page lists no such item: the model reads it. */
export function notListed(what: string, name: string): Error {
  return new Error("this page lists no " + what + " named " + JSON.stringify(name) + "; page_context lists what it has");
}

/** `open {name}` over a list of names: an item the page lists is brought into view and marked;
 *  `show` does the page's own showing and answers what the model should know of it. */
export function openAction(
  what: string,
  names: () => string[],
  show: (name: string, signal: AbortSignal) => unknown,
): PageAction {
  return showAction("open", "Show one " + what + " on this page and mark it for the human.", nameInput(what), async (input, signal) => {
    const name = typeof input.name === "string" ? input.name : "";
    if (!names().includes(name)) throw notListed(what, name);
    return await show(name, signal);
  });
}

const FOLDED = ".grp.collapsed";
const FOLD_TOGGLE = ".grp-toggle";
const FLASH = "color-mix(in srgb, var(--accent) 22%, transparent)";

function rowWith(key: string, value: string, root: ParentNode): HTMLElement | null {
  const attr = "data-" + key;
  for (const el of Array.from(root.querySelectorAll<HTMLElement>("[" + attr + "]"))) {
    if (el.getAttribute(attr) === value) return el;
  }
  return null;
}

/** Bring a node into view and flash it, so the human sees what the assistant pointed at. */
export function mark(el: HTMLElement): void {
  if (typeof el.scrollIntoView === "function") el.scrollIntoView({ block: "nearest" });
  if (typeof el.animate === "function") {
    el.animate([{ backgroundColor: FLASH }, { backgroundColor: "transparent" }], { duration: 1600, easing: "ease-out" });
  }
}

/** The row whose data-<key> is `value`, marked. A row inside a folded group unfolds it first,
 *  through the group's own toggle, as the human would; the toggle repaints, so the row is
 *  looked up again. Answers whether a row was drawn to mark. */
export function markRow(key: string, value: string, root: ParentNode = document.getElementById("pane") ?? document): { highlighted: boolean } {
  let hit = rowWith(key, value, root);
  const fold = hit?.closest<HTMLElement>(FOLDED);
  const toggle = fold?.querySelector<HTMLElement>(FOLD_TOGGLE);
  if (toggle) {
    toggle.click();
    hit = rowWith(key, value, root);
  }
  if (hit) mark(hit);
  return { highlighted: !!hit };
}

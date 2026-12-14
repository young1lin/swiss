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

/* The secret dialog (SPEC §panel.assistant Secrets): the one place a value is typed for the
 * assistant. It is a modal over the whole panel, not inside the window, because it is a
 * security moment: focus stays inside it, Esc or Decline declines it, and a click outside
 * does nothing. Its lines are swiss's own strings; the assistant's words appear only in the
 * labelled Why box, as plain text (no markdown, no HTML, no link).
 *
 * Two uses:
 *   a request  the assistant's swiss_secret_request, from the window's secret card or the
 *              Secrets page opened as #secrets?req=<id>. The name is the request's. Store puts
 *              the value with PUT /api/secrets/{name} and only then posts {decision: "stored"};
 *              Decline posts {decision: "declined"}.
 *   a paste    the paste guard (a message refused as prompt.secret): the value is what the
 *              reader pasted, the name is theirs to type, and nothing is posted to the
 *              assistant. The caller writes the reference where the value stood.
 *
 * The value lives in the password box and nowhere else: never in a frame, a decision, a log
 * line, storage or the transcript. The box is emptied when the dialog closes. */
import { fill, h } from "../h.js";
import type { HChild } from "../h.js";
import { tr } from "../i18n.js";
import { toast } from "../util.js";
import { btn, card, field, formCap, hint, kvRow, stackSheet, transcriptText } from "../ui/index.js";
import { call } from "../views/llm-core.js";
import { postDecision } from "./approval.js";
import type { Outcome, SecretFrame } from "./approval.js";

const NAME_RE = /^[a-z][a-z0-9-]{0,63}$/;

interface Vault { names: string[]; rev: number; groups: string[] }

async function readVault(): Promise<Vault | string> {
  const r = await call<{ secrets?: string[]; rev?: number; groups?: string[] }>("GET", "/api/secrets");
  if (!r.data) return r.err;
  return {
    names: r.data.secrets || [],
    rev: typeof r.data.rev === "number" ? r.data.rev : 0,
    groups: r.data.groups && r.data.groups.length ? r.data.groups : ["default"],
  };
}

/** The value as stored: one trailing newline (a paste's) is trimmed. */
function trimmed(value: string): string {
  return value.replace(/\r?\n$/, "");
}

function reference(name: string): string {
  return "${secret://" + name + "}";
}

/** Where the reference will be written: `MCP "github" - headers.Authorization`. */
function usedByLines(v: unknown): string[] {
  if (!Array.isArray(v)) return [];
  return v.map((item) => {
    const o = item && typeof item === "object" ? item as Record<string, unknown> : {};
    const s = (k: string): string => (typeof o[k] === "string" ? o[k] : "");
    return s("kind") + " \"" + s("ref") + "\" - " + s("field");
  });
}

/** The host a "Get it at" link opens, whole, so a look-alike shows as what it is. */
function hostOf(url: string): string {
  try { return new URL(url).host; } catch { return url; }
}

/** Tab and Shift+Tab stay inside the dialog. */
function trapFocus(node: HTMLElement): void {
  node.addEventListener("keydown", (e: KeyboardEvent): void => {
    if (e.key !== "Tab") return;
    const stops = Array.from(node.querySelectorAll<HTMLElement>("button, input, select, textarea, a[href]"))
      .filter((el) => !(el as HTMLButtonElement).disabled && !el.hidden && !el.closest("[hidden]"));
    if (!stops.length) return;
    const first = stops[0];
    const last = stops[stops.length - 1];
    const at = document.activeElement;
    if (e.shiftKey && (at === first || !node.contains(at))) { e.preventDefault(); last.focus(); }
    else if (!e.shiftKey && (at === last || !node.contains(at))) { e.preventDefault(); first.focus(); }
  });
}

type Spec = { request: SecretFrame; paste?: undefined } | { paste: string; request?: undefined };

/** What closed the dialog: a request's outcome, a paste's stored name, or nothing settled. */
type Closed = { outcome: Outcome | null; name: string | null };

let openNow: (() => void) | null = null;
/** The dialog on screen, or true while one reads the vault before it paints. */
let showing: HTMLElement | true | null = null;

async function openDialog(spec: Spec): Promise<Closed> {
  // One dialog at a time: a second ask brings the open one back to the reader (its value box
  // focused) and settles nothing, so its card waits on.
  if (showing) {
    if (showing !== true) showing.querySelector<HTMLElement>("[data-secretname], [data-secretvalue]")?.focus();
    return { outcome: null, name: null };
  }
  showing = true;
  const f = spec.request;
  const read = await readVault();
  const vault: Vault = typeof read === "string" ? { names: [], rev: 0, groups: ["default"] } : read;
  return new Promise<Closed>((resolve) => {
    let done = false;
    let busy = false;
    const pendingGroups = new Set<string>();
    const value = h("input", { type: "password", data: { secretvalue: "" }, aria: { label: tr("assistant.secret.value") } });
    value.setAttribute("autocomplete", "new-password");
    value.setAttribute("spellcheck", "false");
    value.spellcheck = false;
    if (spec.paste != null) value.value = spec.paste;
    const show = btn(tr("assistant.secret.show"), { kind: "ghost", data: { secretshow: "" } });
    show.onclick = (): void => {
      const hidden = value.type === "password";
      value.type = hidden ? "text" : "password";
      show.textContent = tr(hidden ? "assistant.secret.hide" : "assistant.secret.show");
    };
    const nameBox = f ? null : h("input", { placeholder: tr("assistant.secret.namePh"), data: { secretname: "" }, aria: { label: tr("assistant.secret.name") } });
    if (nameBox) nameBox.setAttribute("spellcheck", "false");
    const group = h("select", { data: { secretgroup: "" }, aria: { label: tr("assistant.secret.group") } },
      ...vault.groups.map((g) => h("option", { value: g }, g)));
    group.value = f && f.group && vault.groups.includes(f.group) ? f.group : vault.groups[0];
    const store = btn(tr("assistant.secret.store"), { kind: "primary", data: { secretstore: "" } });
    const decline = btn(tr(f ? "assistant.secret.decline" : "assistant.secret.cancel"), { kind: "ghost", data: { secretdecline: "" } });
    const error = hint("", { bad: true, hidden: true, live: true });
    const lead = h("p", { data: { secretlead: "" } });
    const ref = h("span", null);
    const name = (): string => (f ? f.name : (nameBox?.value || "").trim());
    const paintName = (): void => {
      const n = name();
      const exists = (f ? f.exists : false) || vault.names.includes(n);
      fill(lead, exists && NAME_RE.test(n) ? tr("assistant.secret.replace", { name: n }) : tr(f ? "assistant.secret.lead" : "assistant.secret.pasteLead"));
      ref.textContent = NAME_RE.test(n) ? reference(n) : "";
      store.disabled = busy || !trimmed(value.value) || !NAME_RE.test(n);
    };
    value.addEventListener("input", paintName);
    nameBox?.addEventListener("input", paintName);

    const fail = (why: string): void => {
      busy = false;
      error.hidden = false;
      fill(error, tr("assistant.secret.failed", { why }));
      decline.disabled = false;
      paintName();
    };
    const finish = (closed: Closed): void => {
      if (done) return;
      done = true;
      openNow = null;
      showing = null;
      value.value = "";
      layer.close();
      resolve(closed);
    };
    const declined = async (): Promise<Closed> => {
      if (!f) return { outcome: null, name: null };
      const r = await postDecision(f.id, { decision: "declined" });
      return { outcome: r.ok ? "declined" : r.idle ? "idle" : null, name: null };
    };
    // Esc closes the layer first: a request is declined after it.
    const layer = stackSheet((): void => {
      if (done) return;
      done = true;
      openNow = null;
      showing = null;
      value.value = "";
      void declined().then(resolve);
    }, { keep: true });

    decline.onclick = async (): Promise<void> => {
      if (!f) { finish({ outcome: null, name: null }); return; }
      busy = true;
      decline.disabled = true;
      store.disabled = true;
      const r = await declined();
      if (r.outcome) finish(r);
      else fail(tr("util.requestFailedGatewayRunning"));
    };
    store.onclick = async (): Promise<void> => {
      const v = trimmed(value.value);
      const n = name();
      if (busy || !v || !NAME_RE.test(n)) return;
      busy = true;
      store.disabled = true;
      decline.disabled = true;
      error.hidden = true;
      // The rev the write names is read now: the vault may have moved since the dialog opened.
      const fresh = await readVault();
      if (typeof fresh === "string") { fail(fresh); return; }
      const put = await call("PUT", "/api/secrets/" + encodeURIComponent(n), { value: v, rev: fresh.rev });
      if (!put.data) { fail(put.err); return; }
      if (!fresh.names.includes(n)) pendingGroups.add(n);
      if (pendingGroups.has(n)) {
        const moved = await call("PUT", "/api/groups/secrets/members/" + encodeURIComponent(n), { group: group.value });
        if (!moved.data) { fail(moved.err); return; }
        pendingGroups.delete(n);
      }
      if (!f) { finish({ outcome: null, name: n }); return; }
      const r = await postDecision(f.id, { decision: "stored" });
      if (r.ok) { finish({ outcome: "stored", name: n }); return; }
      if (r.idle) { toast(tr("assistant.secret.gone")); finish({ outcome: "idle", name: n }); return; }
      fail(r.why);
    };

    const rows: HChild[] = [
      lead,
      h("p", null, tr(f ? "assistant.secret.never" : "assistant.secret.pasteNever")),
      f ? kvRow(tr("assistant.secret.name"), f.name, { mono: true }) : field({ label: tr("assistant.secret.name"), control: nameBox as HTMLInputElement }),
      kvRow(tr("assistant.secret.reference"), ref, { mono: true }),
    ];
    if (f) {
      for (const line of usedByLines(f.usedBy)) rows.push(kvRow(tr("assistant.secret.usedBy"), line));
      // The assistant's own words, only here, as plain text.
      rows.push(formCap(tr("assistant.secret.why")), card(transcriptText(f.purpose)));
      if (f.where) {
        const where = f.where;
        const go = btn(tr("assistant.secret.open"), { kind: "ghost", data: { secretwhere: "" } });
        go.onclick = (): void => { window.open(where, "_blank", "noopener,noreferrer"); };
        rows.push(kvRow(tr("assistant.secret.where"), [hostOf(where), " ", go], { title: where }));
      }
      if (f.format) rows.push(kvRow(tr("assistant.secret.format"), f.format + " " + tr("assistant.secret.formatNote")));
    }
    rows.push(
      field({ label: tr("assistant.secret.value"), control: value, action: show }),
      field({ label: tr("assistant.secret.group"), control: group }));
    if (f && typeof f.runId === "number") {
      rows.push(hint(f.agent && f.model
        ? tr("assistant.secret.askedBy", { id: f.runId, agent: f.agent, model: f.model })
        : tr("assistant.secret.askedByRun", { id: f.runId })));
    }
    rows.push(error);
    const node = layer.paint({
      title: tr("assistant.secret.title"),
      body: h("div", { data: { secretdialog: f ? "request" : "paste" } }, ...rows),
      foot: [decline, store],
    });
    trapFocus(node);
    paintName();
    openNow = (): void => { decline.click(); };
    showing = node;
    (nameBox || value).focus();
  });
}

/** Ask the reader for the secret a request names. Answers what became of the request, or null
 *  when nothing was settled (the decision did not go through). */
export async function askSecret(f: SecretFrame): Promise<Outcome | null> {
  return (await openDialog({ request: f })).outcome;
}

/** Store what the reader pasted under a name they type. Answers the name, or null. */
export async function storePasted(value: string): Promise<string | null> {
  return (await openDialog({ paste: value })).name;
}

/** Whether the dialog is on screen. */
export function secretDialogOpen(): boolean {
  return openNow !== null;
}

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
   Secrets — the Settings group's second page (SPEC §host.vault).

   The vault is host-owned: every plugin may depend on it, so it is not a plugin itself and
   lives beside Plugins, not inside it. Names only, ever (D5: write-only — a forgotten value
   is re-stored, never revealed); the value a row shows is the REFERENCE to copy into a
   credential field, not the credential. Writes carry the rev the list was drawn from, the
   same discipline Tokens and Plugins have.

   Groups (SPEC §host.groups, SPEC §host.vault): the list renders through the groups component under the
   full family contract — rows drag within and across groups in one gesture, the grip
   reorders groups. The stored order is the vault's third list; empty means name order.
   The store form carries a Group select; the header + preselects it. Group labels are
   folder names, not credentials — they are the one thing about a secret a listing may say
   beyond its name.

   Replacing a value (SPEC §host.vault, 2026-09-27 addendum): the vault never shows a value, so a
   replace is a store under the same name. The row's ⋯ → Replace value… points the one form
   at the row, the primary reads Replace whenever the typed name is already stored, and the
   gateway rebuilds every MCP that references the name - the toast names them.

   An assistant's request (SPEC §panel.settings, §panel.assistant): `#secrets?req=<id>` opens the
   secret dialog on the request the server holds. The page reads its fields from the server, so
   no reason ever sits in a URL; a request no longer waiting says so.
   ================================================================================================ */
import type { ApiSecretWriteResponse } from "../types/api.js";
import type { GroupCfg, GroupSlice } from "../types/dom.js";
import { $, apiJson, targetEl, toast } from "../util.js";
import { busOn } from "../bus/bus.js";
import { coalescedRead } from "../bus/live.js";
import { Module, NoticeSchema } from "../bus/pb/swiss/bus/v1/bus_pb.js";
import { HostSub, VaultId } from "../bus/pb/swiss/bus/v1/host_pb.js";
import { fill, h } from "../h.js";
import { copyText } from "../connect.js";
import { assignMember, lastGroup, loadCollapsed, mountGroup, newGroupFlow, rememberGroup, resolveDefaultGroup, saveOrder, slice } from "../groups.js";
import { tr, trn } from "../i18n.js";
import { btn, iconBtn, inlineForm, moreBtn, paneBody, paneHead, popupMenu, row, section } from "../ui/index.js";
import { actionBtn } from "../ui/action.js";
import { call } from "./llm-core.js";
import { secretFrame } from "../assistant/approval.js";
import { askSecret } from "../assistant/secret-dialog.js";
import type { PageAction } from "../types/dom.js";
import { mark, markRow, notListed, openAction, showAction } from "../assistant/page-actions.js";

let painted = ""; // structural signature of the drawn list; a change means the rows move
let collapsed: Record<string, boolean> = {}; // the secrets fold map, loaded once before the first paint
let draggingRow: string | null = null; // the row name a gesture carries (the component reads it via cfg.drag)
let draggingGroup: string | null = null; // the group name a header grip carries

/** The rendering group of one name: the stored label while its group lives, else the first
 *  group — the sink rule. An older gateway answers no groups at all: everything reads as
 *  the single default group, which the component draws as no divider at all. */
function groupOfName(name: string): string {
  const g = secrets.memberGroups && secrets.memberGroups[name];
  return (secrets.groups || []).includes(g) ? g : (secrets.groups || ["default"])[0];
}

function signature(): string {
  return (secrets.groups || []).join("\n") + "\u0000" +
    secrets.list.map((n: string): string => { return n + "\u0001" + groupOfName(n); }).join("\n");
}

/** The in-page copy of GET /api/secrets. On an older gateway the route 404s: apiJson toasts
 *  once and we draw the empty page — the same degradation every host page already has. */
const secrets: { list: string[]; rev: number; loaded: boolean; groups: string[]; memberGroups: Record<string, string>; order?: string[] } = { list: [], rev: 0, loaded: false, groups: ["default"], memberGroups: {} };

async function loadSecrets(): Promise<void> {
  const j = await apiJson<{ secrets?: string[]; rev?: number; groups?: string[]; secretGroups?: Record<string, string>; order?: string[] }>("/api/secrets");
  if (!j) return;
  secrets.list = j.secrets || [];
  secrets.rev = j.rev || 0;
  secrets.groups = j.groups && j.groups.length ? j.groups : ["default"];
  secrets.memberGroups = j.secretGroups || {};
  secrets.order = j.order || []; // an older gateway answers without one: name order
  secrets.loaded = true;
  applyOrder();
}

/** Rank by the stored order (SPEC §host.vault): names the list mentions keep their slot, everything
 *  else lands after them in name order — the same rule the tunnels store ranks by. */
function applyOrder(): void {
  const rank: Record<string, number> = {};
  (secrets.order || []).forEach((n: string, i: number): void => {
    if (!(n in rank)) rank[n] = i;
  });
  const unranked = secrets.order ? secrets.order.length : 0;
  secrets.list.sort((a: string, b: string): number => {
    const ra = a in rank ? rank[a] : unranked;
    const rb = b in rank ? rank[b] : unranked;
    return ra === rb ? a.localeCompare(b) : ra - rb;
  });
}

/** One secret's row (SPEC §panel.settings): the name, and under it the reference in mono - the value
 *  a user copies into a credential field, so it is the one thing the sub-line says. The
 *  sentence every row used to repeat after it ("substituted at run time wherever a credential
 *  is used") said the same thing N times; the page description says it once. Copy ref is a
 *  ghost button with the copy glyph - a quiet act beside each row, not N standing hairline
 *  buttons - and Delete waits behind the ⋯ (rule 4: red never sits on a row). The buttons stay
 *  delegated on #pane (wire), so the groups component rebuilding a card never rewires them.
 *  A name is a text node and an attribute value (SPEC §panel.toolchain): neither can close a tag. */
function rowNode(name: string): HTMLElement {
  return row({
    name,
    sub: h("code", null, "${secret://" + name + "}"),
    // The copy ref is the copy action's glyph, and its name says what it copies (SPEC §panel.design
    // rule 7, ui/action.ts): one quieter mark per row instead of N standing hairline buttons.
    primary: actionBtn("copy", tr("secrets.copyRef"), { ghost: true, data: { skcopy: name } }),
    more: moreBtn(tr("secrets.actionsName", { name }), { data: { skmore: name } }),
    data: { secret: name },
    draggable: true,
  });
}

/** The secrets scope's cfg for mountGroup (SPEC §host.vault): the full family contract — rows drag
 *  within and across groups in one gesture (a drop carries order + membership), the grip
 *  reorders groups. Rows are plain names, so rowId is the identity. */
function skCfg(): GroupCfg<string> {
  return {
    scope: "secrets",
    density: "page",
    names: secrets.groups || ["default"],
    collapsed: collapsed,
    noun: tr("secrets.secret"),
    addTitle: (g: string): string => { return tr("secrets.storeSecretIntoGroup", { group: g }); },
    onAdd: (g: string): void => {
      // The + points at the inline form: pick the group it names and put the cursor in the
      // name box — the sheet scopes open a modal; this page's flow was always inline.
      const sel = $<HTMLSelectElement>("skGroup");
      if (sel) sel.value = g;
      $<HTMLInputElement>("skName").focus();
    },
    reload: (): Promise<void> => { return loadSecrets().then(paintGroups); },
    render: paintGroups,
    afterDrag: () => { paintGroups(); }, // the catch-up rebuild a deferred poll owes
    drag: {
      get: (): string | null => { return draggingRow; },
      set: (v: string | null): void => { draggingRow = v; },
    },
    dragGroup: {
      get: (): string | null => { return draggingGroup; },
      set: (v: string | null): void => { draggingGroup = v; },
    },
    rowsById: (): string[] => { return secrets.list; },
    rowId: (r: string): string => { return r; },
    groupOfRow: groupOfName,
    /* rowNode, not rowsHtml + rowSel (SPEC §panel.toolchain): the component wires the node this builder
     * hands back, so the round trip through a parsed string and a [data-secret] lookup - and
     * the CSS.escape that lookup needed because a secret name is arbitrary bytes from the
     * vault's side - is gone. */
    rowNode: rowNode,
    onMoveRow: moveSecretRow,
    onAssign: (id: string, g: string | null): void => { void moveSecretGroup(id, g); },
  };
}

/** Move one row to just before/after another (SPEC §host.vault): re-render from the moved list, then
 *  persist the flat order. The PUT bumps the rev the next value write must name, so the
 *  reload that follows it is not optional polish. */
function moveSecretRow(id: string, target: string, before: boolean): void {
  if (!id || !target || id === target) return;
  const from = secrets.list.indexOf(id);
  if (from < 0) return;
  secrets.list.splice(from, 1);
  const to = secrets.list.indexOf(target);
  if (to < 0) return; // target vanished mid-drag — leave everything where it is
  secrets.list.splice(before ? to : to + 1, 0, id);
  paintGroups();
  void saveOrder("secrets", secrets.list.slice()).then((j: unknown): void => {
    if (j) void loadSecrets().then(paintGroups); // the order PUT bumped the rev — resync it
  });
}

/** Put one secret in a group (the cross-group half of a row drag, SPEC §host.vault): the family's
 *  member PUT bumps the rev too, so the reload resyncs both the list and the rev the next
 *  value write needs. */
async function moveSecretGroup(id: string, group: string | null): Promise<void> {
  await assignMember("secrets", id, group);
  await loadSecrets();
  paintGroups();
}

/** (Re)build the groups region only — the store form lives outside it, so a repaint never
 *  wipes a half-typed value, the one place a value is ever typed. */
function paintGroups(): void {
  const host = $("skGroups");
  if (!host) return;
  painted = signature();
  // The groups ALWAYS paint, secrets or none (the Remote Targets rule, 2026-09-20): an empty
  // group is a drop target with a +, not an empty state. The page used to swap in "No secrets
  // yet" whenever the vault was bare, so a group made then was listed in the form's Group
  // select and nowhere else - no header to rename or delete it by.
  fill(host, slice(secrets.list, secrets.groups || ["default"], groupOfName).map((g: GroupSlice<string>): HTMLElement => {
    return mountGroup(skCfg(), g);
  }));
  refreshGroupSelect();
  syncStoreLabel();
  const chip = $("countChip");
  if (chip) chip.textContent = countText();
}

/** The primary names what the form will do: a name already in the vault reads Replace. It
 *  is the one sign the form overwrites - a value is never shown, so there is nothing else
 *  on the page to say a stored one can be changed. */
function syncStoreLabel(): void {
  const store = $("skStore");
  const nameBox = $<HTMLInputElement>("skName");
  if (!store || !nameBox) return;
  const stored = secrets.list.includes((nameBox.value || "").trim());
  store.textContent = stored ? tr("secrets.replace") : tr("secrets.store");
}

/** Row ⋯ → Replace value…: point the store form at this secret - its name, the group it
 *  already lists under, so storing never moves it - and put the cursor in the value box. */
function beginReplace(name: string): void {
  $<HTMLInputElement>("skName").value = name;
  const sel = $<HTMLSelectElement>("skGroup");
  if (sel) sel.value = groupOfName(name);
  syncStoreLabel();
  $<HTMLInputElement>("skValue").focus();
}

/** Poll-safe update: the groups region only, and only when the structure changed. */
function patch(): void {
  if (signature() === painted) return;
  paintGroups(); // repaints the rows AND the chip
}

/** Keep the form's Group select honest after a group mutation (SPEC §host.groups): a rename or
 *  delete that the poll reports must not leave a chosen-but-dead option in the box - the
 * next store would assign into a 400. The selection survives while its group lives; a dead
 * one falls back to the scope's last-used, else the first group. */
function refreshGroupSelect(): void {
  const sel = $<HTMLSelectElement>("skGroup");
  if (!sel) return;
  const names = secrets.groups && secrets.groups.length ? secrets.groups : ["default"];
  const wanted = sel.value && names.includes(sel.value)
    ? sel.value
    : resolveDefaultGroup(names, lastGroup("secrets"));
  // Only when the option LIST actually moved. The string version compared rendered markup to
  // decide that; the node version compares the values, which is the thing it meant. Rebuilding
  // options resets the box, and a poll must not do that under a hand that just picked a group.
  const shown = Array.from(sel.options).map((o: HTMLOptionElement): string => { return o.value; });
  const moved = shown.length !== names.length || shown.some((v: string, i: number): boolean => { return v !== names[i]; });
  if (moved) fill(sel, names.map((n: string): HTMLOptionElement => { return h("option", { value: n }, n); }));
  sel.value = wanted;
}

/** The Group select of the store form: the scope's groups, the last-used one selected.
 *  select.value = picked rather than a selected attribute on one option - the property is
 *  the selection, the attribute was only ever its initial default. */
function groupSelectNode(): HTMLSelectElement {
  const names = secrets.groups && secrets.groups.length ? secrets.groups : ["default"];
  const sel = h("select", { id: "skGroup", title: tr("secrets.groupSecretListsUnder") },
    names.map((n: string): HTMLOptionElement => { return h("option", { value: n }, n); }));
  sel.value = resolveDefaultGroup(names, lastGroup("secrets"));
  return sel;
}

/** Names a `#secrets?ask=` link still wants. A stored name is left out, and so is one the vault
 *  would refuse. The page does not store them: each row waits for Store. */
function askedNames(): string[] {
  const raw = location.hash.replace(/^#\/?/, "");
  const query = raw.slice(raw.indexOf("?") + 1);
  const ask = raw.includes("?") ? new URLSearchParams(query).get("ask") || "" : "";
  const seen: string[] = [];
  for (const part of ask.split(",")) {
    const name = part.trim();
    if (!/^[a-z][a-z0-9-]{0,63}$/.test(name)) continue;
    if (secrets.list.includes(name) || seen.includes(name)) continue;
    seen.push(name);
  }
  return seen;
}

function askSection(): HTMLElement | null {
  const names = askedNames();
  if (!names.length) return null;
  return section({ note: tr("secrets.askLead") }, ...names.map((name, index): HTMLElement => {
    return inlineForm(
      h("input", { value: name, readOnly: true, data: { skaskname: name } }),
      h("input", {
        type: "password",
        data: { skaskvalue: name },
        placeholder: tr("secrets.valueWriteOnlyNever"),
        autofocus: index === 0,
      }),
      btn(tr("secrets.store"), { kind: "primary", data: { skaskstore: name } }),
    );
  }));
}

function render(): void {
  painted = signature();
  // No location title: the context bar already says "Settings / Secrets". One sentence (U11):
  // write-only, and the reference to use - the two facts every row used to repeat. New group
  // is the folder-plus glyph, the sidebar's own for the same act (rule 7).
  fill($("pane"), paneBody({ wide: true },
    paneHead({
      desc: [tr("secrets.descLead"), h("code", null, "${secret://name}"), tr("secrets.descTail")],
      actions: [iconBtn("folder-plus", tr("secrets.newGroup"), { id: "skNewGroup" })],
    }),
    askSection(),
    // The inline create form (SPEC §panel.groups): one row, the Group select beside the primary.
    inlineForm(
      h("input", { id: "skName", placeholder: tr("secrets.nameLowercaseKebabZ") }),
      h("input", { id: "skValue", type: "password", placeholder: tr("secrets.valueWriteOnlyNever") }),
      groupSelectNode(),
      btn(tr("secrets.store"), { kind: "primary", id: "skStore" })),
    section({}, h("div", { id: "skGroups" }))));
  paintGroups();
  const chip = $("countChip");
  if (chip) chip.textContent = countText();
  wire();
  document.querySelector<HTMLInputElement>("[data-skaskvalue]")?.focus();
}

function wire(): void {
  // On the box itself, not #pane: the pane outlives this page, and an input handler left on
  // it would fire under whichever view mounts next.
  $<HTMLInputElement>("skName").oninput = syncStoreLabel;
  $("pane").onclick = async (event: MouseEvent): Promise<void> => {
    const hit = targetEl(event)?.closest<HTMLElement>("[data-skcopy],[data-skmore],#skStore,#skNewGroup,[data-skaskstore]");
    if (!hit) return;
    if (hit.dataset.skaskstore) { await storeAsked(hit.dataset.skaskstore); return; }
    if (hit.id === "skStore") { await storeSecret(); return; }
    if (hit.id === "skNewGroup") {
      newGroupFlow("secrets", secrets.groups || ["default"], (): Promise<void> => {
        return loadSecrets().then((): void => { render(); });
      });
      return;
    }
    if (hit.dataset.skcopy) { void copyText("${secret://" + hit.dataset.skcopy + "}", tr("secrets.reference")); return; }
    const name = hit.dataset.skmore;
    if (name) {
      // The opening click must not reach document (menu.js closes on outside clicks).
      event.stopPropagation();
      popupMenu(hit.getBoundingClientRect(), [
        { label: tr("secrets.replaceValue"), fn: (): void => { beginReplace(name); } },
        { label: tr("secrets.delete"), danger: true, fn: (): void => { void removeSecret(name); } },
      ]);
    }
  };
}

/** One asked name. The row's name is fixed; this stores only the value the person typed. */
async function storeAsked(name: string): Promise<void> {
  const box = document.querySelector<HTMLInputElement>('[data-skaskvalue="' + name + '"]');
  const value = box?.value || "";
  if (!value) { toast(tr("secrets.secretNeedsBothName"), true); return; }
  if (secrets.list.includes(name) && !confirm(tr("secrets.replaceSecretNameConfirm", { name }))) return;
  const j = await apiJson<ApiSecretWriteResponse>("/api/secrets/" + encodeURIComponent(name), {
    method: "PUT",
    body: JSON.stringify({ value: value, rev: secrets.rev }),
  });
  if (!j) return;
  await loadSecrets();
  render();
  storedToast(name, false, j);
}

/** Store one secret, then redraw from the vault's own answer. The rev goes with the write;
 *  a second panel that changed the vault in between loses the race with a visible 409.
 *  The selected group follows a NEW name in one family write — an older gateway without the
 *  family keeps the first-group default, which is where the select's only option lands.
 *  A name already stored is a replace: it asks first (the old value is gone for good and was
 *  never visible), and it keeps its group - moving a row is the drag's job, and the select
 *  may still hold wherever the last new secret went. */
async function storeSecret(): Promise<void> {
  const name = ($<HTMLInputElement>("skName").value || "").trim();
  const value = $<HTMLInputElement>("skValue").value || "";
  if (!name || !value) { toast(tr("secrets.secretNeedsBothName"), true); return; }
  if (!/^[a-z][a-z0-9-]{0,63}$/.test(name)) { toast(tr("secrets.namesLowercaseKebabZ"), true); return; }
  const replacing = secrets.list.includes(name);
  if (replacing && !confirm(tr("secrets.replaceSecretNameConfirm", { name }))) return;
  const picked = $("skGroup") ? $<HTMLSelectElement>("skGroup").value : null;
  const j = await apiJson<ApiSecretWriteResponse>("/api/secrets/" + encodeURIComponent(name), {
    method: "PUT",
    body: JSON.stringify({ value: value, rev: secrets.rev }),
  });
  if (!j) return; // the toast said why; keep the form exactly as typed
  if (picked && !replacing) {
    rememberGroup("secrets", picked);
    await assignMember("secrets", name, picked);
  }
  $<HTMLInputElement>("skValue").value = "";
  await loadSecrets();
  paintGroups();
  storedToast(name, replacing, j);
}

/** What the store changed, in one toast. The gateway rebuilds every MCP that references the
 *  name (the adapters held the old value resolved), and says which - so a replace reports
 *  what now runs on it, and a rebuild that failed is an error the user has to go and read. */
function storedToast(name: string, replacing: boolean, j: ApiSecretWriteResponse): void {
  const failed = (j.failed || []).map((f: { name: string }): string => { return f.name; });
  if (failed.length) {
    toast(tr("secrets.reloadFailedNameList", { name, list: failed.join(", ") }), true);
    return;
  }
  const refreshed = j.refreshed || [];
  if (refreshed.length) {
    toast(tr("secrets.reloadedNameList", { name, list: refreshed.join(", ") }));
    return;
  }
  toast(replacing ? tr("secrets.replacedName", { name }) : tr("secrets.storedReferenceSecretName", { name }));
}

/** Delete one secret after an explicit confirm: everything referencing it starts failing
 *  honestly until it is re-stored. */
async function removeSecret(name: string): Promise<void> {
  if (!confirm(tr("secrets.deleteSecretNameEverything", { name }))) return;
  const j = await apiJson<unknown>("/api/secrets/" + encodeURIComponent(name) + "?rev=" + secrets.rev, { method: "DELETE" });
  if (!j) return;
  await loadSecrets();
  paintGroups();
  toast(tr("secrets.deletedName", { name }));
}

let stopVault: (() => void) | null = null;

/** The notice's read: the groups region only, so a half-typed value survives it. */
export async function reloadVault(): Promise<void> {
  await loadSecrets();
  patch();
}

/** HOST.VAULT while the page is mounted: a burst is one read, held while hidden, and a
 *  WELCOME re-reads too (SPEC §bus.topics). */
function followVault(): void {
  if (stopVault) stopVault();
  const burst = coalescedRead(() => reloadVault());
  const off = busOn(
    { module: Module.HOST, sub: HostSub.VAULT, key: "" },
    VaultId.VAULT_CHANGED,
    NoticeSchema,
    () => { burst.push(); },
  );
  stopVault = () => {
    off();
    burst.stop();
  };
}

/** The request a link names (`#secrets?req=<id>`), or null. */
function askedRequest(): string | null {
  const raw = location.hash.replace(/^#\/?/, "");
  if (!raw.includes("?")) return null;
  const id = new URLSearchParams(raw.slice(raw.indexOf("?") + 1)).get("req") || "";
  return /^\d{1,20}$/.test(id) ? id : null;
}

let reqOpen: string | null = null;

/** Open the secret dialog on the request the link names. Once it closes, the address drops the
 *  request so a reload does not ask again. */
async function openAsked(): Promise<void> {
  const id = askedRequest();
  if (!id || reqOpen === id) return;
  reqOpen = id;
  const r = await call<Record<string, unknown>>("GET", "/api/llm/assistant/requests/" + encodeURIComponent(id));
  const f = r.data ? secretFrame(r.data) : null;
  if (!f) toast(tr("assistant.secret.gone"), true);
  else if (await askSecret(f) === "stored") { await loadSecrets(); render(); }
  reqOpen = null;
  if (askedRequest() === id) history.replaceState(null, "", "#secrets");
}

/** The page is open when a new link arrives: the router keeps the page and only the query moves. */
function onHash(): void { void openAsked(); }

export async function mount() {
  collapsed = loadCollapsed("secrets"); // before the first paint, so folded groups never flash open
  followVault();
  window.addEventListener("hashchange", onHash);
  await loadSecrets();
  render();
  void openAsked();
}
export async function refresh() { await loadSecrets(); render(); }
export function countText() {
  const n = secrets.list.length;
  return trn(n, "secrets.nSecrets.one", "secrets.nSecrets.other");
}
/** SPEC §panel.assistant Page hooks: names and groups, the only things this page knows. open
 *  marks one; prefill_store puts a name in the store form and the cursor in the value box, so
 *  the human types the value and stores it. Nothing here stores, replaces or removes. */
export function agentContext(): Record<string, unknown> {
  return { secrets: secrets.list.map((name) => ({ name, group: groupOfName(name) })), groups: secrets.groups };
}
export function agentActions(): PageAction[] {
  const input = {
    type: "object",
    properties: {
      name: { type: "string", description: "the secret's name; a stored one is replaced only when the human stores" },
      group: { type: "string", description: "a group page_context lists" },
    },
    required: ["name"],
    additionalProperties: false,
  };
  return [
    openAction("secret", () => secrets.list, (name) => markRow("secret", name)),
    showAction("prefill_store", "Put a secret's name in this page's store form and the cursor in its value box, for the human to type the value and store it. Never stores.", input, (args) => {
      const name = typeof args.name === "string" ? args.name.trim() : "";
      const nameBox = document.getElementById("skName") as HTMLInputElement | null;
      const valueBox = document.getElementById("skValue") as HTMLInputElement | null;
      if (!name) throw new Error("name is empty");
      if (!nameBox || !valueBox) throw new Error("the store form is not drawn");
      const group = typeof args.group === "string" ? args.group : "";
      if (group && !secrets.groups.includes(group)) throw notListed("group", group);
      nameBox.value = name;
      const sel = document.getElementById("skGroup") as HTMLSelectElement | null;
      if (sel && group) sel.value = group;
      syncStoreLabel();
      mark(nameBox);
      valueBox.focus();
      return { prefilled: name, replaces: secrets.list.includes(name) };
    }),
  ];
}

export function unmount() {
  painted = "";
  window.removeEventListener("hashchange", onHash);
  if (stopVault) { stopVault(); stopVault = null; }
}

/* Exported for the suite (the requiresBadge precedent): the two mutations and the order move,
 * driven under a fetch stub against the real DOM the view builds. */
export { storeSecret, removeSecret, moveSecretRow, beginReplace };
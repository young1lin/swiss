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

/* What the assistant asks the reader in its window (SPEC §panel.assistant): a call that waits
 * for a decision (the stream's `approve` frame) and a secret it asks the reader to store (the
 * `secret` frame). Each is a card under the tool line that made it, in the work fold:
 *
 *   approve  the call's label, its module and its effect, then what it changes (a plan's
 *            items, or what a removal takes with it and what refers to it), its arguments
 *            folded, then Approve and Deny. Deny opens a line for why, which the model reads.
 *            An operate call offers to approve every operate call for the rest of the
 *            conversation (remember: "operate").
 *   secret   the name it asks for and the assistant's reason, as plain text, then Decline.
 *            Storing the value is the secret dialog's (it never passes through here).
 *
 * The decision goes to POST /api/llm/assistant/calls/{id}. A card settles to one quiet line:
 * a dot and what became of it. A call that is no longer waiting (409 idle: the run ended or
 * moved on) settles so, and a run that ends with a card still open settles it cancelled. */
import { fill, h } from "../h.js";
                                      
import { servedError, tk, toolLabel, tr } from "../i18n.js";
import { api } from "../util.js";
import { btn, card, catChip, checkField, dot, factLine, formActions, formFold, hint, transcriptText } from "../ui/index.js";
                                               
import { jsonBlock } from "../views/llm-history.js";

/** A call's effect, as the tool declares it (SPEC §host.tools). */
                                                                                   

/** The `approve` frame: a call parked until the reader decides. */
                               
             
               
                 
                 
                
                
                 
 

/** The `secret` frame: what the assistant asks the reader to store, never the value. */
                              
             
               
                  
                  
                       
                  
                 
                  
                                                                                      
                 
                 
                 
 

/** A secret frame (the stream's, or the request route's) as the card and the dialog read it. */
export function secretFrame(p                         )                     {
  const s = (k        )                     => (typeof p[k] === "string" ? p[k] : undefined);
  const id = s("id");
  const name = s("name");
  if (!id || !name) return null;
  return {
    id, name, purpose: s("purpose") ?? "", usedBy: p.usedBy, group: s("group") ?? null, exists: p.exists === true,
    where: s("where"), format: s("format"), runId: typeof p.runId === "number" ? p.runId : undefined,
    agent: s("agent"), model: s("model"),
  };
}

/** What became of an ask. */
;                                                                                          

;                         
             
                    
                                      
                     
                                                                                          
                                                                                    
                           
                                                                                              
                                       
                
 

const TONES                                             = { operate: 1, configure: 2, exec: 3, page: 4, secret: 5 };

const EFFECT_WORDS                                  = {
  read: tk("assistant.effect.read"),
  operate: tk("assistant.effect.operate"),
  configure: tk("assistant.effect.configure"),
  exec: tk("assistant.effect.exec"),
  page: tk("assistant.effect.page"),
  secret: tk("assistant.effect.secret"),
};

const OUTCOMES                                                  = {
  approved: { key: tk("assistant.card.approved"), dot: "up" },
  denied: { key: tk("assistant.card.denied"), dot: "down" },
  cancelled: { key: tk("assistant.card.cancelled"), dot: "off" },
  idle: { key: tk("assistant.card.idle"), dot: "off" },
  stored: { key: tk("assistant.secret.stored"), dot: "up" },
  declined: { key: tk("assistant.secret.declined"), dot: "down" },
};

function effectChip(effect        )                     {
  const tone = TONES[effect];
  const key = EFFECT_WORDS[effect];
  return tone && key ? catChip(tone, tr(key)) : null;
}

/** The call's name in the reader's language: the panel's label for a declared tool, else the
 *  label the frame carries, else the name. */
function callLabel(tool        , served        )         {
  const mine = toolLabel(tool);
  return mine !== tool ? mine : served || tool;
}

function str(v         )         {
  return typeof v === "string" ? v : v == null ? "" : String(v);
}

/** What a configuration change does, one quiet line each: a plan's items (kind, name, what
 *  becomes of it), or a removal and whatever refers to what it removes. Anything else the
 *  diff carries reads as JSON under the lines. */
export function diffLines(diff         )           {
  if (diff == null) return [];
  if (Array.isArray(diff)) {
    return diff.map((item) => {
      const o = item && typeof item === "object" ? item                            : {};
      return factLine([str(o.status), str(o.kind), h("b", null, str(o.name))], { data: { asdiff: "item" } });
    });
  }
  if (typeof diff === "object") {
    const o = diff                           ;
    if (typeof o.kind === "string" && typeof o.name === "string") {
      const refs = Array.isArray(o.references) ? o.references : [];
      const lines           = [factLine([tr("assistant.diff.removes", { kind: o.kind, name: o.name })], { data: { asdiff: "remove" } })];
      if (typeof o.error === "string" && o.error) lines.push(hint(o.error, { bad: true }));
      if (refs.length) {
        for (const r of refs) {
          const ref = r && typeof r === "object" ? r                            : {};
          lines.push(factLine([tr("assistant.diff.ref", { kind: str(ref.kind), name: str(ref.name) })], { data: { asdiff: "ref" } }));
        }
      } else {
        lines.push(hint(tr("assistant.diff.noRefs")));
      }
      if (o.goes != null) lines.push(formFold({ summary: o.name }, jsonBlock(o.goes)));
      return lines;
    }
  }
  return [jsonBlock(diff)];
}

/** POST a decision. `idle`: the call is no longer waiting (the run ended or moved on). */
export async function postDecision(id        , body                         )                                                       {
  try {
    const r = await api("/api/llm/assistant/calls/" + encodeURIComponent(id), { method: "POST", body: JSON.stringify(body) });
    if (r.ok) return { ok: true, idle: false, why: "" };
    const j          = await r.json().catch(()          => ({}));
    const code = j && typeof j === "object" ? (j                      ).code : undefined;
    if (r.status === 409 && code === "idle") return { ok: false, idle: true, why: "" };
    return { ok: false, idle: false, why: servedError(j, tr("util.httpN", { n: r.status })) };
  } catch {
    return { ok: false, idle: false, why: tr("util.requestFailedGatewayRunning") };
  }
}

/** The shell both kinds share: the open body while waiting, one line once settled. */
function askShell(id        , kind                      , head          )   
                                                                                                                 
  {
  const body = h("div");
  const error = hint("", { bad: true, hidden: true });
  const node = card(h("div", { data: { ask: kind, askid: id } }, factLine(head), body, error));
  const state = { open: true };
  const settleTo = (o         )       => {
    if (!state.open) return;
    state.open = false;
    const w = OUTCOMES[o];
    const mark = node.querySelector             ("[data-ask]");
    if (mark) {
      mark.dataset.outcome = o;
      fill(mark, factLine([dot(w.dot, null), ...head, tr(w.key)]));
    }
  };
  return { node, body, error, state, settleTo };
}

/** A call waiting for the reader: Approve, or Deny with an optional why. */
export function approvalCard(f              )          {
  const shell = askShell(f.id, "approve", [effectChip(f.effect), h("b", null, callLabel(f.tool, f.label)), f.module || null]);
  const approve = btn(tr("assistant.card.approve"), { kind: "primary", data: { askapprove: "" } });
  const deny = btn(tr("assistant.card.deny"), { kind: "ghost", data: { askdeny: "" } });
  const why = h("input", { type: "text", maxLength: 2000, placeholder: tr("assistant.card.note"), aria: { label: tr("assistant.card.note") }, hidden: true, data: { asknote: "" } });
  const remember = h("input", { type: "checkbox", data: { askremember: "" } });
  const decide = async (decision                    )                => {
    approve.disabled = true;
    deny.disabled = true;
    const body                          = { decision };
    if (decision === "deny" && why.value.trim()) body.note = why.value.trim();
    if (decision === "approve" && f.effect === "operate" && remember.checked) body.remember = "operate";
    const r = await postDecision(f.id, body);
    if (r.ok) { shell.settleTo(decision === "approve" ? "approved" : "denied"); return; }
    if (r.idle) { shell.settleTo("idle"); return; }
    approve.disabled = false;
    deny.disabled = false;
    shell.error.hidden = false;
    fill(shell.error, tr("assistant.card.failed", { why: r.why }));
  };
  approve.onclick = ()       => { void decide("approve"); };
  // The first Deny opens the line for why; the second (or Enter in it) sends.
  deny.onclick = ()       => {
    if (why.hidden) { why.hidden = false; why.focus(); return; }
    void decide("deny");
  };
  why.addEventListener("keydown", (e               )       => {
    if (e.key !== "Enter" || e.isComposing) return;
    e.preventDefault();
    void decide("deny");
  });
  fill(shell.body,
    ...diffLines(f.diff),
    f.args != null ? formFold({ summary: tr("assistant.card.args") }, jsonBlock(f.args)) : null,
    f.effect === "operate" ? checkField({ label: tr("assistant.card.remember"), control: remember }) : null,
    why,
    formActions(approve, deny));
  return { id: f.id, node: shell.node, waiting: () => shell.state.open, settle: shell.settleTo };
}

/** A secret the assistant asks the reader to store. `store`, when given, opens the dialog that
 *  takes the value (SPEC §panel.assistant Secrets) and answers what became of the request (null:
 *  nothing settled, the card waits on). The value is never typed into the card: its button
 *  says where it is typed, and a line under the reason says what the assistant sees. */
export function secretCard(f             , store                                              )          {
  const shell = askShell(f.id, "secret", [effectChip("secret"), h("b", null, tr("assistant.secret.asks", { name: f.name }))]);
  const decline = btn(tr("assistant.secret.decline"), { kind: "ghost", data: { askdecline: "" } });
  const storeBtn = store ? btn(tr("assistant.secret.enter"), { kind: "primary", icon: "key", data: { askstore: "" } }) : null;
  decline.onclick = async ()                => {
    decline.disabled = true;
    if (storeBtn) storeBtn.disabled = true;
    const r = await postDecision(f.id, { decision: "declined" });
    if (r.ok) { shell.settleTo("declined"); return; }
    if (r.idle) { shell.settleTo("idle"); return; }
    decline.disabled = false;
    if (storeBtn) storeBtn.disabled = false;
    shell.error.hidden = false;
    fill(shell.error, tr("assistant.card.failed", { why: r.why }));
  };
  if (storeBtn && store) {
    storeBtn.onclick = async ()                => {
      storeBtn.disabled = true;
      decline.disabled = true;
      const outcome = await store(f);
      if (outcome) { shell.settleTo(outcome); return; }
      storeBtn.disabled = false;
      decline.disabled = false;
    };
  }
  fill(shell.body,
    // The assistant's own words, as plain text: never markdown, never a link.
    f.purpose ? transcriptText(f.purpose, { dim: true }) : null,
    storeBtn ? askHint(tr("assistant.secret.cardHint", { ref: "${secret://" + f.name + "}" })) : null,
    formActions(storeBtn, decline));
  const open = ()       => { if (shell.state.open && storeBtn && !storeBtn.disabled) storeBtn.click(); };
  return { id: f.id, node: shell.node, waiting: () => shell.state.open, settle: shell.settleTo, open };
}

/** The secret card's line on where the value is typed: the library's hint, marked for the page. */
function askHint(text        )              {
  const node = hint(text);
  node.setAttribute("data-askhint", "");
  return node;
}

/** Put a card under the last line of its tool in the column (the stream draws the tool line
 *  before the call parks); without one, at the column's end through `add`. */
export function placeCard(column             , tool        , node             , add                             )       {
  const lines = Array.from(column.querySelectorAll             ("[data-latool]")).filter((el) => el.dataset.latool === tool);
  const last = lines.pop();
  if (last) last.after(node);
  else add(node);
}

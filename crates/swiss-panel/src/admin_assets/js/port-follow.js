/* Copyright 2026 young1lin. Licensed under the Apache License, Version 2.0. */

/** Following the gateway to its new port (SPEC §host.port).
 *
 *  A move restarts the gateway on another port, and another port is another origin: the page has
 *  to go there, and the panel's preferences (localStorage is per origin) have to go with it. The
 *  page that asked hands its storage to the gateway with the move; the first panel that boots
 *  on the new port takes it back, once, and reloads so every module reads it from the start. */
import { toast } from "./util.js";
import { tr } from "./i18n.js";
import { desktopMove } from "./desktop.js";

const STEP_MS = 500;
/** How long the panel follows the move while the new gateway starts. */
const GIVE_UP_MS = 300_000;
let following = 0;

/** Every key this origin's panel keeps, for the next origin. */
export function storageCarry()                         {
  const out                         = {};
  try {
    for (let i = 0; i < localStorage.length; i++) {
      const key = localStorage.key(i);
      const value = key === null ? null : localStorage.getItem(key);
      if (key !== null && value !== null) out[key] = value;
    }
  } catch { /* Storage blocked: nothing to carry. */ }
  return out;
}

/** At boot: the storage a move handed to this gateway, if any. */
export async function adoptCarry()                   {
  let storage          = null;
  try {
    const r = await fetch("/api/gateway/port/carry", { cache: "no-store" });
    if (!r.ok) return false;
    const j          = await r.json();
    storage = j && typeof j === "object" && "storage" in j ? j.storage : null;
  } catch { return false; }
  if (!storage || typeof storage !== "object") return false;
  try {
    localStorage.clear();
    for (const [key, value] of Object.entries(storage                           )) {
      if (typeof value === "string") localStorage.setItem(key, value);
    }
  } catch { return false; }
  location.reload();
  return true;
}

async function answers(url        )                   {
  try {
    await fetch(url, { mode: "no-cors", cache: "no-store" });
    return true;
  } catch { return false; }
}

/** Why the gateway came back here instead, from the record the hand-off filed. */
async function failedWords(port        )                  {
  try {
    const r = await fetch("/api/gateway/port", { cache: "no-store" });
    const j          = r.ok ? await r.json() : null;
    const last = j && typeof j === "object" && "last" in j ? j.last                                   : null;
    if (last && last.to === port && last.back === true) return tr("system.portBack", { port });
  } catch { /* The plain sentence stands. */ }
  return tr("system.portFailed", { port });
}

/** Wait for the gateway on `port`, then show this page there: the desktop window hands itself to
 *  that port's window, a browser tab opens the same page on the new origin. The gateway coming
 *  back here after it went means the move failed and the hand-off brought it back. */
export function followGateway(port        , hooks                            = {})       {
  const mine = ++following;
  const there = location.protocol + "//" + location.hostname + ":" + String(port);
  const since = Date.now();
  let left = false;
  const step = async ()                => {
    if (mine !== following) return;
    if (await answers(there + "/health")) {
      if (!desktopMove(port)) location.assign(there + location.pathname + location.search + location.hash);
      return;
    }
    const here = await answers("/health");
    if (!here) left = true;
    else if (left) {
      toast(await failedWords(port), true);
      hooks.onFailed?.();
      return;
    }
    if (Date.now() - since > GIVE_UP_MS) { toast(tr("system.portNoAnswer", { port }), true); return; }
    window.setTimeout(() => { void step(); }, STEP_MS);
  };
  void step();
}

/** The assistant moved the gateway: this page signs in on the new port and hands over its
 *  storage now, while the old one still answers, then follows once the new one does. `text` is
 *  the tool's answer as the model read it, the route's body in the tools' `{ok, result}`. */
export function followAssistantMove(text        )       {
  let port          = null;
  try {
    const answer          = JSON.parse(text);
    const body          = answer && typeof answer === "object" && "result" in answer ? answer.result : null;
    port = body && typeof body === "object" && "port" in body ? body.port : null;
  } catch { return; }
  if (typeof port !== "number" || !Number.isInteger(port)) return;
  const to = port;
  void fetch("/api/gateway/port/follow", {
    method: "POST",
    headers: { "Content-Type": "application/json" },
    body: JSON.stringify({ carry: storageCarry() }),
  }).catch(() => null).then(() => {
    toast(tr("system.portMovingTo", { port: to }));
    followGateway(to);
  });
}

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

/* A conversation's account under its box (chatStats): the turns, the model calls with their
 * tokens and time, the tools' time, and how full the next request starts. Shared by the Data
 * agent's pane and the assistant's window (SPEC §data.agent, §panel.assistant): each keeps an
 * account per conversation and paints it with its own chatStats. */
                                                
                                                                            

/** What a conversation's account carries between paints: the usage, the tokens a byte its
 *  provider counted last, and where the next request starts (null while nothing counted it). */
                           
                   
                         
                      
 

export function noUsage()            {
  return {
    turns: 0, steps: 0, tokensIn: 0, cacheRead: 0, cacheWrite: 0, tokensOut: 0,
    llmMs: 0, toolMs: 0, ttftMs: 0, ttftSteps: 0, decodeMs: 0, decodeTokens: 0, context: null,
  };
}

/** One round on the account: its tokens and time, and - when it said how long its first output
 *  took - that wait, and the output it wrote after it over the time that took. */
export function addRound(u           , r                                                                                                             )       {
  u.steps++;
  u.tokensIn += r.tokensIn;
  u.cacheRead += r.cacheRead;
  u.cacheWrite += r.cacheWrite;
  u.tokensOut += r.tokensOut;
  u.llmMs += r.ms;
  if (r.ttftMs === undefined) return;
  u.ttftMs += r.ttftMs;
  u.ttftSteps++;
  u.decodeMs += Math.max(0, r.ms - r.ttftMs);
  u.decodeTokens += r.tokensOut;
}

/** The account a stored conversation gives: the reader's turns (a steer's among them), a step
 *  and its tokens and time per model call, and each tool's time - its answer is filed when it
 *  ends, the turn before it (the round's answer, or the tool before) when it began. */
export function usageOfDialogue(d             )            {
  const u = noUsage();
  u.turns = d.turns.filter((t) => t.role === "user").length;
  for (const c of d.calls) {
    if (c.kind !== "chat") continue;
    addRound(u, {
      tokensIn: c.tokensIn || 0, cacheRead: c.tokensCacheRead || 0, cacheWrite: c.tokensCacheWrite || 0,
      tokensOut: c.tokensOut || 0, ms: c.ms || 0, ttftMs: typeof c.ttftMs === "number" ? c.ttftMs : undefined,
    });
  }
  d.turns.forEach((t, i) => {
    if (t.role !== "tool" || i === 0) return;
    const took = Date.parse(t.at) - Date.parse(d.turns[i - 1].at);
    if (took > 0) u.toolMs += took;
  });
  return u;
}

/** What a call's request counted, all of it: uncached, read from the cache, written to it. */
export function promptTokens(c                                                                            )         {
  return (c.tokensIn || 0) + (c.tokensCacheRead || 0) + (c.tokensCacheWrite || 0);
}

/** An agent's budget (maxContextKiB) read as tokens: 250 a KiB, so the default 1024 KiB reads
 *  256K. The ring reads against it, or against the model's own context window where its
 *  provider entry states a smaller one - the window is where the provider refuses. */
export const TOKENS_A_KIB = 250;

/** The tokens the ring reads against: the budget's, or the model's window when smaller. */
export function contextLimitOf(cap        , window                           )         {
  const budget = Math.round(cap / 1024 * TOKENS_A_KIB);
  return window ? Math.min(window, budget) : budget;
}

/** One round's usage frame: a step and its tokens on the account, and the request it sent as
 *  the context - the provider's count over its bytes the tokens a byte from now on, its count
 *  with the answer where the next request starts. A compaction's round read the old dialogue,
 *  not the checkpoint the conversation carries on from (`carries` false): no count then. */
export function tallyFrame(acc          , p                         , carries = true)       {
  const n = (key        )         => (typeof p[key] === "number" ? p[key]           : 0);
  const u = acc.usage;
  addRound(u, {
    tokensIn: n("tokensIn"), cacheRead: n("tokensCacheRead"), cacheWrite: n("tokensCacheWrite"),
    tokensOut: n("tokensOut"), ms: n("ms"), ttftMs: typeof p.ttftMs === "number" ? p.ttftMs : undefined,
  });
  const bytes = n("bytes");
  const prompt = n("tokensIn") + n("tokensCacheRead") + n("tokensCacheWrite");
  if (prompt > 0 && bytes > 0) acc.perByte = prompt / bytes;
  acc.used = carries && prompt > 0 ? prompt + n("tokensOut") : null;
  if (bytes > 0 && n("cap") > 0) u.context = { bytes, cap: n("cap"), system: n("system"), tools: n("tools") };
}

/** A stored conversation became the column: its account from its dialogue. Returns the last
 *  round's prompt count, which gives the tokens a byte until a round of this visit does (0 when
 *  there is none to go by). */
export function accountFrom(acc          , d             )         {
  acc.usage = usageOfDialogue(d);
  const last = d.calls.filter((c) => c.kind === "chat").pop();
  // The last round's count is where the next request starts - unless the conversation was just
  // compacted: that round read the old dialogue, and nothing has counted the checkpoint yet.
  const asked = d.turns.filter((t) => t.role === "user" || t.role === "compact").pop();
  acc.used = last && asked?.role !== "compact" ? promptTokens(last) + (last.tokensOut || 0) : null;
  return last && acc.used != null ? promptTokens(last) : 0;
}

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

/* The model and effort a chat answers with (SPEC §panel.assistant): the reader's pick per agent,
 * remembered per browser under the caller's key, while a provider still offers its model; else
 * the agent's own. A button under the box names it, and its menu picks another. The same pick
 * the Data agent's pane makes (SPEC §data.agent), for a pane that keeps its own state; both draw
 * the button with paintPickButton and open openPickMenu, the shape DSH's composer gives it. */
import { fill } from "../h.js";
import { tr } from "../i18n.js";
import { pickFace, popupMenu } from "../ui/index.js";
                                               
                                                              

/** A model and how hard it thinks: what an agent answers with. */
                            
                   
                
                    
 

/** An agent's own provider, model and effort, as the status resolves them. */
                           
                          
                       
                           
 

/** A provider's chat models in the status's order: what the Model menu offers. */
                             
                   
                        
 

                              
                                                                                
                                                                
                                                                              
                                      
                                  
                                               
                                                                               
                                                   
                                                                                         
                                                               
                                                                                    
                                                                            
 

export const EFFORTS              = ["low", "medium", "high", "max"];

export function effortWord(e           )         {
  return tr(e === "low" ? "dataAgent.effort.low" : e === "medium" ? "dataAgent.effort.medium" : e === "high" ? "dataAgent.effort.high" : "dataAgent.effort.max");
}

/** The pick button's face: the model's name, its effort muted after it when the model takes one
 *  (the effort gives way first when the row is narrow), then the chevron. The title carries the
 *  id when the name is not it, and the accessible name joins the two words. */
export function paintPickButton(b                   , name        , model        , effort                  )       {
  const word = effort ? effortWord(effort) : null;
  fill(b, ...pickFace(name, word));
  b.setAttribute("aria-label", word ? name + " · " + word : name);
  b.title = model === name ? tr("dataAgent.modelTip") : model + " - " + tr("dataAgent.modelTip");
}

/** How openPickMenu names the pick and hands back a new one. */
;                              
                                                  
               
                                                                                   
                  
                                    
 

/** The pick's menu: a Model row and, for a model that takes one, an Effort row, each its label,
 *  the value it holds muted at its end and a chevron. Each opens its own list over the button,
 *  the models under their providers with a find box or the four efforts, the current one
 *  ticked. Escape in a list goes back to the two rows, and Escape there to the button. */
export function openPickMenu(b                   , p           , offered              , o              )       {
  const at = ()          => b.getBoundingClientRect();
  const models = ()       => {
    const rows             = [];
    for (const list of offered) {
      if (!list.models.length) continue;
      rows.push({ label: list.provider, heading: true, fn: ()       => { /* a heading is never chosen */ } });
      // A row reads the model's name, its id one hover away (and matched by the find box).
      for (const m of list.models) {
        rows.push({
          label: m.name || m.id, title: m.id, pick: true, on: list.provider === p.provider && m.id === p.model,
          fn: ()       => { o.choose({ ...p, provider: list.provider, model: m.id }); },
        });
      }
    }
    popupMenu(at(), rows, { filter: tr("dataAgent.modelFind"), back: root, opener: b });
  };
  const efforts = ()       => {
    popupMenu(at(), EFFORTS.map((e)           => ({
      label: effortWord(e), pick: true, on: e === p.effort, fn: ()       => { o.choose({ ...p, effort: e }); },
    })), { back: root, opener: b });
  };
  function root()       {
    const items             = [{ label: tr("dataAgent.modelRow"), value: o.name, title: p.model, affordance: "chevron-right", fn: models }];
    // A model that takes no effort has none to pick: the row is left out, the pick kept for the
    // next model that does.
    if (o.thinks) items.push({ label: tr("dataAgent.effortRow"), value: effortWord(p.effort), affordance: "chevron-right", fn: efforts });
    popupMenu(at(), items, { opener: b });
  }
  root();
}

export function modelPicker(key        )              {
  let owns = new Map                  ();
  let offered               = [];

  const offeredModel = (provider                           , model                           )                          =>
    offered.find((p) => p.provider === provider)?.models.find((m) => m.id === model);
  // A model takes a thinking effort unless its entry says it takes none.
  const thinks = (p           )          => offeredModel(p.provider, p.model)?.thinking !== false;
  const nameOf = (p           )         => offeredModel(p.provider, p.model)?.name || p.model;

  const read = (agent        )                     => {
    try {
      const v          = JSON.parse(localStorage.getItem(key + agent) || "null");
      return v && typeof v === "object" ? v                       : {};
    } catch { return {}; }
  };
  const write = (agent        , p           )       => {
    try { localStorage.setItem(key + agent, JSON.stringify(p)); } catch { /* the pick holds for this page */ }
  };

  const of = (agent        )                   => {
    const own = owns.get(agent);
    const mine = read(agent);
    const effort = EFFORTS.find((e) => e === mine.effort) || own?.effort || "max";
    const served = offeredModel(mine.provider, mine.model);
    if (served && mine.provider && mine.model) return { provider: mine.provider, model: mine.model, effort };
    return own?.provider && own.model ? { provider: own.provider, model: own.model, effort } : null;
  };

  const paint = (b                   , agent               )       => {
    const p = agent ? of(agent) : null;
    b.hidden = !p;
    if (!p) return;
    // A model that takes no effort answers without one: the button names the model alone.
    paintPickButton(b, nameOf(p), p.model, thinks(p) ? p.effort : null);
  };

  return {
    set(o, list)       { owns = o; offered = list; },
    of,
    body(agent)                          {
      const p = of(agent);
      return p ? { provider: p.provider, model: p.model, effort: p.effort } : {};
    },
    window(agent)                            {
      const p = of(agent);
      return p ? offeredModel(p.provider, p.model)?.contextWindow : null;
    },
    paint,
    menu(b, agent, changed)       {
      const p = of(agent);
      if (!p) return;
      openPickMenu(b, p, offered, {
        name: nameOf(p), thinks: thinks(p),
        choose: (next           )       => { write(agent, next); paint(b, agent); changed(); },
      });
    },
  };
}

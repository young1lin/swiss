// Copyright 2026 young1lin, Apache-2.0.
// An authored document owns its content; the carrier owns sizing, explicit navigation, the
// image viewer and the page's theme: Swiss's tokens and base styles go in first, in a cascade
// layer the author's own CSS overrides, and a page painted for the other theme is shown inverted
// so it never sits light inside a dark panel (or the reverse).
import { h } from "../h.js";

/** An image the page shows, as the page described it. */
                            
              
              
                                                      
                  
 

                               
                
                                  
                                                                                            
                                                      
 

const handlers = new WeakMap                                 ();
let listening = false;

/** A page is at most 512 KiB, so neither bound is reached by an honest page. */
const IMAGES_MAX = 500;
const IMAGE_SRC_MAX = 16 * 1024 * 1024;
const TEXT_MAX = 2000;
const IMAGE_SRC = /^(?:data:image\/(?:png|jpeg|gif|webp|avif|bmp|svg\+xml)[;,]|https?:\/\/)/i;

function pageImage(raw         )                   {
  if (!raw || typeof raw !== "object") return null;
  const { src, alt, caption } = raw                           ;
  if (typeof src !== "string" || src.length > IMAGE_SRC_MAX || !IMAGE_SRC.test(src)) return null;
  if (/^https?:/i.test(src)) {
    // The panel holds the admin session: an image request to its own origin would carry it, so
    // a page cannot point the viewer at the panel's API.
    try { if (new URL(src).origin === location.origin) return null; } catch { return null; }
  }
  const text = (v         )         => typeof v === "string" ? v.replace(/\s+/g, " ").trim().slice(0, TEXT_MAX) : "";
  return { src, alt: text(alt), caption: text(caption) };
}

/** The images a page sent, without the ones the viewer refuses; null when the clicked one is refused. */
export function pageImages(raw         , index         )                                             {
  if (!Array.isArray(raw) || raw.length > IMAGES_MAX || typeof index !== "number" || !Number.isInteger(index)) return null;
  const images              = [];
  let at = -1;
  raw.forEach((item, i) => {
    const img = pageImage(item);
    if (!img) return;
    if (i === index) at = images.length;
    images.push(img);
  });
  return at < 0 ? null : { images, at };
}

function listen()       {
  if (listening) return;
  listening = true;
  window.addEventListener("message", (event                       ) => {
    const data = event.data                                                                                                  ;
    if (!data || typeof data !== "object") return;
    for (const frame of document.querySelectorAll                   ("iframe.html-page")) {
      if (!event.source || event.source !== frame.contentWindow) continue;
      if (data.type === "swiss.taskPage.resize" && typeof data.height === "number" && Number.isFinite(data.height)) {
        const height = Math.min(50_000, Math.max(80, Math.ceil(data.height)));
        if (frame.style.height !== height + "px") frame.style.height = height + "px";
      } else if (data.type === "swiss.taskPage.link" && typeof data.href === "string" && /^https?:\/\//i.test(data.href)
        && navigator.userActivation?.isActive) {
        handlers.get(frame)?.onLink?.(data.href);
      } else if (data.type === "swiss.taskPage.image" && navigator.userActivation?.isActive) {
        const got = pageImages(data.images, data.index);
        if (got) handlers.get(frame)?.onImage?.(got.images, got.at);
      }
      return;
    }
  });
  new MutationObserver(() => {
    for (const frame of document.querySelectorAll                   ("iframe.html-page")) htmlPageContext(frame);
  }).observe(document.documentElement, { attributes: true, attributeFilter: ["data-theme", "lang"] });
}

/* Swiss's page stylesheet. The tokens arrive from the panel on the page's root (they follow its
   light/dark switch); the values here only stand in until they do. Everything sits in the
   "swiss" layer, so any rule the author writes wins - except the inversion, which is Swiss's
   alone: !important inside a layer beats the author's !important. */
const pageCss = `@layer swiss {
:root{color-scheme:light;--sw-bg:#fafafa;--sw-card:#fff;--sw-text:#111114;--sw-text-2:#6b7280;--sw-text-3:#757b86;--sw-line:rgba(0,0,0,.08);--sw-accent:#2563eb;--sw-ok:#16a34a;--sw-warn:#d97706;--sw-bad:#dc2626;--sw-font:system-ui,-apple-system,"Segoe UI","Microsoft YaHei UI",sans-serif;--sw-mono:ui-monospace,"Cascadia Mono",Consolas,monospace}
:root[data-theme=dark]{color-scheme:dark;--sw-bg:#0f1012;--sw-card:#191a1e;--sw-text:#e4e4e7;--sw-text-2:#9a9ca3;--sw-text-3:#9499a4;--sw-line:rgba(255,255,255,.08);--sw-accent:#3b82f6;--sw-ok:#4ade80;--sw-warn:#fbbf24;--sw-bad:#f87171}
html{background:var(--sw-bg);color:var(--sw-text);font-family:var(--sw-font);line-height:1.6;-webkit-text-size-adjust:100%;scrollbar-width:none}
html::-webkit-scrollbar{display:none}
a{color:var(--sw-accent)}
hr{border:0;border-top:1px solid var(--sw-line)}
code,kbd,samp,pre{font-family:var(--sw-mono);font-size:.92em}
pre{padding:.8em 1em;border:1px solid var(--sw-line);border-radius:8px;background:var(--sw-card);overflow:auto}
table{border-collapse:collapse}
th,td{padding:.4em .7em;border-bottom:1px solid var(--sw-line);text-align:left;vertical-align:top}
th{color:var(--sw-text-2)}
blockquote{margin:1em 0;padding:0 1em;border-left:3px solid var(--sw-line);color:var(--sw-text-2)}
mark{background:color-mix(in srgb,var(--sw-warn) 28%,transparent);color:inherit}
summary{cursor:pointer}
img{max-width:100%;height:auto}
img:not(a img,button img,label img,summary img){cursor:zoom-in}
:focus-visible{outline:2px solid var(--sw-accent);outline-offset:2px}
input,select,textarea,button{font:inherit;color:inherit}
html[data-swiss-adapt]{filter:invert(.94) hue-rotate(180deg)!important}
html[data-swiss-adapt=light]{color-scheme:light!important}
html[data-swiss-adapt=dark]{color-scheme:dark!important}
html[data-swiss-adapt] :is(img,video,canvas,iframe,object,embed){filter:invert(1) hue-rotate(180deg)!important}
}`;

// This bootstrap lives inside the opaque-origin document, before the author's own scripts.
// It neither reads the parent DOM nor obtains the admin session or resolved credentials.
const bridge = `(() => {
  const send = value => parent.postMessage(value, '*');
  const root = document.documentElement;
  const resize = () => {
    const body = document.body;
    if (body) send({type:'swiss.taskPage.resize', height:Math.max(body.scrollHeight, body.getBoundingClientRect().bottom + scrollY) + (parseFloat(getComputedStyle(body).marginBottom) || 0)});
  };
  const follow = event => {
    if (!event.isTrusted) return;
    if (event.type === 'auxclick' && event.button !== 1) return;
    const anchor = event.target instanceof Element ? event.target.closest('a[href]') : null;
    const href = anchor?.getAttribute('href');
    if (!href || !/^https?:\\/\\//i.test(href) || anchor.hasAttribute('download')) return;
    event.preventDefault();
    send({type:'swiss.taskPage.link', href});
  };
  // An image opens in Swiss's viewer, the page's others beside it. One inside a link, a button,
  // a label or a summary belongs to that control; a page that handles a click itself cancels it.
  const viewable = img => img instanceof HTMLImageElement && !img.closest('a[href], button, label, summary')
    && /^(data:image\\/|https?:)/i.test(img.currentSrc || img.src);
  const caption = img => {
    const cap = img.closest('figure')?.querySelector('figcaption');
    return (cap ? cap.textContent : img.title) || '';
  };
  const view = event => {
    if (!event.isTrusted || event.defaultPrevented) return;
    if (event.type === 'keydown' && event.key !== 'Enter' && event.key !== ' ') return;
    const img = event.target instanceof Element ? event.target.closest('img') : null;
    if (!img || !viewable(img)) return;
    event.preventDefault();
    const all = Array.from(document.images).filter(viewable);
    send({type:'swiss.taskPage.image', index:all.indexOf(img), images:all.map(i => ({src:i.currentSrc || i.src, alt:i.alt || '', caption:caption(i)}))});
  };
  // Swiss owns light and dark: a page whose background (else its text) was painted for the other
  // theme is inverted, its images turned back, and its canvas given the page's own ground.
  const rgb = value => {
    const m = /^rgba?\\(([\\d.]+)[, ]+([\\d.]+)[, ]+([\\d.]+)(?:[,/ ]+([\\d.]+)(%?))?\\)$/.exec(value || '');
    if (!m) return null;
    const alpha = m[4] == null ? 1 : parseFloat(m[4]) / (m[5] ? 100 : 1);
    return alpha < 0.05 ? null : [+m[1], +m[2], +m[3]];
  };
  const light = c => (0.2126 * c[0] + 0.7152 * c[1] + 0.0722 * c[2]) / 255 > 0.5;
  const adapt = () => {
    const body = document.body;
    if (!body) return;
    delete root.dataset.swissAdapt;
    root.style.removeProperty('background-color');
    const dark = root.dataset.theme === 'dark';
    const grounds = [getComputedStyle(body).backgroundColor, getComputedStyle(root).backgroundColor];
    const ground = rgb(grounds[0]) || rgb(grounds[1]);
    const ink = rgb(getComputedStyle(body).color);
    let pageLight = ground ? light(ground) : !dark;
    // Text as light as its ground: the ground is Swiss's, and the text says what the page was painted for.
    if (ink && light(ink) === pageLight) pageLight = !light(ink);
    if (pageLight !== dark) return;
    root.dataset.swissAdapt = pageLight ? 'light' : 'dark';
    const own = grounds.find(c => { const v = rgb(c); return v && light(v) === pageLight; });
    root.style.setProperty('background-color', own || (pageLight ? '#ffffff' : '#111114'), 'important');
  };
  document.addEventListener('click', follow);
  document.addEventListener('auxclick', follow);
  document.addEventListener('click', view);
  document.addEventListener('keydown', view);
  addEventListener('message', event => {
    if (event.source !== parent || event.data?.type !== 'swiss.taskPage.context') return;
    root.dataset.theme = event.data.theme;
    root.lang = event.data.lang;
    for (const [name, value] of Object.entries(event.data.tokens || {})) {
      if (/^--sw-[a-z0-9-]+$/.test(name) && typeof value === 'string') root.style.setProperty(name, value);
    }
    adapt();
  });
  document.addEventListener('DOMContentLoaded', () => {
    new ResizeObserver(resize).observe(document.body);
    adapt();
    resize();
  });
  addEventListener('load', () => { adapt(); resize(); });
})();`;

/** The panel tokens a page receives, by the name the page reads them under. */
const TOKENS                                           = [
  ["--sw-bg", "--bg"], ["--sw-card", "--card"], ["--sw-text", "--text"], ["--sw-text-2", "--text-2"], ["--sw-text-3", "--text-3"],
  ["--sw-line", "--sep"], ["--sw-accent", "--accent"], ["--sw-ok", "--green"], ["--sw-warn", "--amber"], ["--sw-bad", "--red"], ["--sw-mono", "--mono"],
];

                                                                                                   

function context()              {
  const root = document.documentElement;
  const css = getComputedStyle(root);
  const tokens                         = {};
  for (const [to, from] of TOKENS) {
    const value = css.getPropertyValue(from).trim();
    if (value) tokens[to] = value;
  }
  const font = document.body ? getComputedStyle(document.body).fontFamily : "";
  if (font) tokens["--sw-font"] = font;
  return { type: "swiss.taskPage.context", theme: root.dataset.theme || "light", lang: root.lang || "en", tokens };
}

export function htmlPageContext(frame                   )       {
  frame.contentWindow?.postMessage(context(), "*");
}

/** Keep the complete author document, including CSS, scripts and native interactions. */
export function htmlPage(text        , opts              )                    {
  listen();
  const doc = new DOMParser().parseFromString(text, "text/html");
  const current = context();
  doc.documentElement.dataset.theme = current.theme;
  doc.documentElement.lang = current.lang;
  // The tokens ride on the root from the first paint, so a dark panel never flashes a light page.
  for (const [name, value] of Object.entries(current.tokens)) doc.documentElement.style.setProperty(name, value);
  const style = doc.createElement("style");
  style.dataset.swiss = "page";
  style.textContent = pageCss;
  const script = doc.createElement("script");
  script.textContent = bridge;
  doc.head.prepend(style, script);
  const frame = h("iframe", { class: "html-page", title: opts.title });
  frame.height = "640";
  // The frame never scrolls itself: the carrier sets its height to the document's own. A bar of
  // the frame's own takes width from the document, the text wraps taller, the bridge reports the
  // greater height - and setting that height drops the bar, giving the width back, so the text
  // wraps shorter again: the two states alternate every frame and the page twitches under the
  // reader. The stylesheet above hides a bar too, for a browser that keeps one.
  frame.setAttribute("scrolling", "no");
  frame.setAttribute("sandbox", "allow-scripts allow-forms allow-downloads allow-popups allow-popups-to-escape-sandbox");
  frame.srcdoc = "<!doctype html>\n" + doc.documentElement.outerHTML;
  handlers.set(frame, opts);
  return frame;
}

/** A bus repaint must not reset a document's expanded details or JavaScript state. */
export function retainHtmlPage(previous                          , next             )       {
  const fresh = next.querySelector                   ("iframe.html-page[data-page-key]");
  if (!previous || !fresh || previous.dataset.pageKey !== fresh.dataset.pageKey) return;
  const parent = fresh.parentElement;
  if (parent && typeof parent.moveBefore === "function") {
    parent.moveBefore(previous, fresh);
    fresh.remove();
    htmlPageContext(previous);
  }
}

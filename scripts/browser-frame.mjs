// Copyright 2026 young1lin, Apache-2.0.
// agent-browser's native frame selector does not find opaque srcdoc documents on Windows.
// Use its owned browser's CDP for read-only frame inspection and real pointer/wheel input.
export function withFrames(native) {
  let socket, sequence = 0, frame = null;
  const pending = new Map();
  async function protocol(method, params = {}, sessionId) {
    if (!socket) {
      const info = await native('get', 'cdp-url');
      socket = new WebSocket(info.url ?? info.cdpUrl);
      await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });
      socket.onmessage = event => {
        const message = JSON.parse(event.data);
        if (!message.id) return;
        const waiter = pending.get(message.id);
        if (!waiter) return;
        pending.delete(message.id);
        message.error ? waiter.reject(new Error(message.error.message)) : waiter.resolve(message.result);
      };
    }
    const id = ++sequence;
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => { pending.delete(id); reject(new Error('Frame protocol timed out: ' + method)); }, 15_000);
      pending.set(id, { resolve: value => { clearTimeout(timer); resolve(value); }, reject: error => { clearTimeout(timer); reject(error); } });
      socket.send(JSON.stringify({ id, method, params, ...(sessionId ? { sessionId } : {}) }));
    });
  }
  const mainEval = async expression => (await native('eval', expression)).result;
  async function select(selector) {
    const { targetInfos } = await protocol('Target.getTargets');
    const url = await mainEval('location.href');
    const target = targetInfos.find(t => t.type === 'page' && t.url === url);
    if (!target) throw new Error('Owned browser tab was not found');
    const attached = await protocol('Target.attachToTarget', { targetId: target.targetId, flatten: true });
    const { root } = await protocol('DOM.getDocument', { depth: 1 }, attached.sessionId);
    const { nodeId } = await protocol('DOM.querySelector', { nodeId: root.nodeId, selector }, attached.sessionId);
    const { node } = await protocol('DOM.describeNode', { nodeId }, attached.sessionId);
    if (!node.frameId) throw new Error('The selected frame is not loaded');
    const child = targetInfos.find(t => t.type === 'iframe' && t.targetId === node.frameId);
    const sessionId = child ? (await protocol('Target.attachToTarget', { targetId: child.targetId, flatten: true })).sessionId : attached.sessionId;
    const { executionContextId } = await protocol('Page.createIsolatedWorld', { frameId: node.frameId, worldName: 'swiss-verification-read' }, sessionId);
    frame = { selector, sessionId, mainSessionId: attached.sessionId, contextId: executionContextId };
  }
  async function evaluate(expression) {
    const result = await protocol('Runtime.evaluate', { expression, contextId: frame.contextId, returnByValue: true, awaitPromise: true }, frame.sessionId);
    if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
    return result.result.value;
  }
  async function point(selector, name) {
    const lookup = name == null ? `document.querySelector(${JSON.stringify(selector)})` : `Array.from(document.querySelectorAll('a[href]')).find(a=>a.textContent.trim()===${JSON.stringify(name)})`;
    for (let attempt = 0; attempt < 8; attempt++) {
      const local = await evaluate(`(()=>{const n=${lookup};if(!n)throw Error('Frame control not found');const r=n.getBoundingClientRect();return {x:r.x+r.width/2,y:r.y+r.height/2}})()`);
      const outer = await mainEval(`(()=>{const r=document.querySelector(${JSON.stringify(frame.selector)}).getBoundingClientRect();return {x:r.x,y:r.y,w:r.width,h:innerHeight}})()`);
      const x = outer.x + local.x, y = outer.y + local.y;
      if (y >= 65 && y <= outer.h - 35) return { x: Math.round(x), y: Math.round(y) };
      // Scroll the host reading area through its gutter. A pointer inside an opaque
      // document can leave wheel input in that document instead of its parent scroller.
      const wheelX = Math.round(Math.max(1, outer.x - 8)), wheelY = Math.round(outer.h / 2);
      await native('mouse', 'move', String(wheelX), String(wheelY));
      // This CLI version's wheel command omits the pointer coordinates. Dispatch the same
      // trusted wheel with explicit coordinates so Chrome targets the intended scroller.
      await protocol('Input.dispatchMouseEvent', { type: 'mouseWheel', x: wheelX, y: wheelY,
        deltaX: 0, deltaY: Math.round(Math.max(-2000, Math.min(2000, y - outer.h / 2))) }, frame.mainSessionId);
      await new Promise(resolve => setTimeout(resolve, 100));
    }
    throw new Error('Could not bring the authored control into view: ' + (name ?? selector));
  }
  async function click(selector, name) {
    const { x, y } = await point(selector, name);
    await native('mouse', 'move', String(x), String(y));
    await native('mouse', 'down');
    return native('mouse', 'up');
  }
  return {
    async command(...args) {
      if (args[0] === 'frame') {
        if (args[1] === 'main') frame = null;
        else await select(args[1]);
        return {};
      }
      if (!frame) return native(...args);
      if (args[0] === 'screenshot' || args[0] === 'errors') return native(...args);
      if (args[0] === 'eval') return { result: await evaluate(args[1]) };
      if (args[0] === 'click') return click(args[1]);
      if (args[0] === 'scrollintoview') return point(args[1]);
      if (args[0] === 'find' && args[1] === 'role' && args[2] === 'link' && args[3] === 'click') return click(null, args[args.indexOf('--name') + 1]);
      throw new Error('Unsupported authored-frame command: ' + args[0]);
    },
    close() { frame = null; socket?.close(); },
  };
}

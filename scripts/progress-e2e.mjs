// Copyright 2026 young1lin, Apache-2.0.
// Real-browser acceptance for SPEC §progress.panel. No production mutations, mocks or browser
// DOM writes: agent-browser supplies real pointer/keyboard input and read-only inspection.
// Requires the independently built test instance on 19998 and agent-browser installed globally.
import assert from 'node:assert/strict';
import { execFile, spawn } from 'node:child_process';
import { promisify } from 'node:util';
import { once } from 'node:events';
import { readFile, writeFile, mkdir, readdir, rm } from 'node:fs/promises';
import { createHash } from 'node:crypto';
import { createServer } from 'node:http';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { withFrames } from './browser-frame.mjs';

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const run = new Date().toISOString().replace(/[:.]/g, '-');
const args = process.argv.slice(2);
const option = (name, fallback) => args.includes(name) ? args[args.indexOf(name) + 1] : fallback;
const baseline = args.includes('--baseline');
const cases = option('--cases', '') ? new RegExp(option('--cases', '')) : null;
const session = option('--session', 'progress-e2e-' + run);
const output = path.resolve(option('--output', path.join(root, 'target', 'progress-e2e', run)));
const base = 'http://127.0.0.1:19998';
const home = path.join(process.env.LOCALAPPDATA, 'swiss-test-home');
const exe = path.join(root, 'target-test', 'release', 'swiss.exe');
const browser = option('--browser', path.join(process.env.APPDATA, 'npm', 'node_modules', 'agent-browser', 'bin', 'agent-browser-win32-x64.exe'));
const env = { ...process.env, SWISS_HOME: home, SWISS_PORT: '19998' };
const exec = promisify(execFile);
const report = { run, base, session, output, baseline, cases: [], screenshots: [], cleanup: [] };
const created = new Set();
const pageServers = [];
const pageSecrets = new Set();
const navigationSink = path.join(output, 'private-entry-url.txt');
let navigationIsolated = false;
const project = 'Progress E2E ' + run;
let socket;
await mkdir(path.join(output, 'screenshots'), { recursive: true });
await mkdir(path.join(output, 'downloads'), { recursive: true });
const save = () => writeFile(path.join(output, 'report.json'), JSON.stringify(report, null, 2) + '\n');
const errorText = e => e.message.replace(/([?&]token=)[^\s"'&]+/g, '$1[redacted]');
async function cli(...argv) {
  return (await exec(exe, argv, { cwd: root, env, windowsHide: true, timeout: 30_000, maxBuffer: 8 << 20 })).stdout;
}
async function api(method, route, body) {
  assert.ok(route.startsWith('/api/progress') || route === '/api/session/ticket' || route === '/api/secrets' || [...pageSecrets].some(name => route.split('?')[0] === '/api/secrets/' + name));
  // Screenshots can make a snapshot exceed Windows' command-line limit. Use the CLI's
  // existing stdin transport, which also keeps the body out of process arguments.
  const text = body === undefined ? await cli('api', method, route) : await new Promise((resolve, reject) => {
    const child = execFile(exe, ['api', method, route, '--body-file', '-'], {
      cwd: root, env, windowsHide: true, timeout: 30_000, maxBuffer: 8 << 20,
    }, (error, stdout) => error ? reject(error) : resolve(stdout));
    child.stdin.end(JSON.stringify(body));
  });
  try { return JSON.parse(text); } catch { return text; }
}
async function nativeBrowser(...argv) {
  const { stdout } = await exec(browser, ['--session', session, '--json', ...argv.map(String)], {
    cwd: root, windowsHide: true, timeout: 30_000, maxBuffer: 8 << 20,
  }).catch(e => { if (e.stdout) return { stdout: e.stdout }; throw e; });
  const result = JSON.parse(stdout);
  if (!result.success) throw new Error(result.error || 'browser command failed');
  return result.data;
}
const frameBrowser = withFrames(nativeBrowser);
const ab = frameBrowser.command;
async function inspect(expression) { return (await ab('eval', expression)).result; }
async function until(expression, label = expression) {
  const end = Date.now() + 12_000;
  do { if (await inspect(expression)) return; } while (Date.now() < end);
  throw new Error('Timed out: ' + label);
}
const click = async selector => { await ab('scrollintoview', selector); return ab('click', selector); };
const role = (kind, name) => ab('find', 'role', kind, 'click', '--name', name, '--exact');
const sheetShown = () => until(`(()=>{const n=document.querySelector('#sheet'),d=n?.querySelector('[role="dialog"]');return n?.hidden===false && !!d && getComputedStyle(d).display!=='none' && d.getBoundingClientRect().height>100})()`, 'sheet visibly open');
async function screenshot(name) {
  const file = path.join(output, 'screenshots', name + '.png');
  await ab('screenshot', file);
  report.screenshots.push(file);
  await save();
}
async function test(name, fn) {
  if (cases && !cases.test(name)) return;
  if (baseline && !["prototype:", "Markdown:", "zero-step"].some(prefix => name.startsWith(prefix))) return;
  const at = Date.now();
  try { await fn(); report.cases.push({ name, pass: true, ms: Date.now() - at }); console.log('PASS ' + name); }
  catch (e) {
    report.cases.push({ name, pass: false, ms: Date.now() - at, error: errorText(e) });
    console.log('FAIL ' + name + ': ' + errorText(e));
    await screenshot('failure-' + report.cases.length).catch(() => {});
    // Keep a failed interaction from leaving a modal over the next independent case.
    await ab('frame', 'main').catch(() => {});
    await ab('dialog', 'dismiss').catch(() => {});
    await ab('press', 'Escape').catch(() => {});
    if (id) await task(id).catch(() => {});
  }
  await save();
}
async function task(id) {
  await ab('open', base + '/#progress?task=' + id);
  await until(`document.querySelector('.doc-meta')?.textContent.includes(${JSON.stringify(id)})`, 'task loaded');
}
async function create(body) {
  const d = await api('POST', '/api/progress', { project: { name: project }, checkout: output,
    branch: 'progress-e2e', agent: 'e2e', ...body });
  assert.ok(d.task?.id, 'create returns a task'); created.add(d.task.id); return d.task.id;
}
const update = (id, body) => api('POST', '/api/progress/' + id + '/report', { agent: 'e2e', ...body });
async function restartNavigation(isolate) {
  const script = path.join(root, 'scripts', 'test-instance.ps1');
  const runtimeEnv = { ...env };
  if (isolate) runtimeEnv.SWISS_OPEN_SINK = navigationSink;
  else delete runtimeEnv.SWISS_OPEN_SINK;
  for (const extra of [['-Stop'], []]) {
    // A long-lived Windows console child can retain captured PowerShell pipes after the
    // script exits. Wait for the script itself; no daemon output belongs to this harness.
    const child = spawn('powershell.exe', ['-NoProfile', '-File', script, ...extra], {
      cwd: root, env: runtimeEnv, windowsHide: true, stdio: 'ignore',
    });
    const [code] = await once(child, 'exit', { signal: AbortSignal.timeout(60_000) });
    assert.equal(code, 0, 'isolated instance restart succeeded');
  }
}
async function pageSecret(name, value) {
  // The private value goes through stdin, never argv, reports or a plaintext file.
  await new Promise((resolve, reject) => {
    const child = execFile(exe, ['secret', 'set', name], { cwd: root, env, windowsHide: true, timeout: 30_000 },
      err => err ? reject(new Error('Could not store the isolated page fixture credential')) : resolve());
    child.stdin.end(value);
  });
  pageSecrets.add(name);
}
const planTable = '\n| Area | What exists | Evidence |\n| --- | --- | --- |\n| Hub (Rust, WSL) | ' + 'Authorization, retained snapshots and resumable sessions remain readable across nested work. '.repeat(8) + ' | ' + 'Browser and protocol checks recorded with precise scope. '.repeat(8) + ' |\n';
const planText = '# Progress plan\n\nPORTABLE_PLAN_REASONING: use task rows for orientation; expand for acceptance.\n\n- [x] Approved\n- [ ] Verify\n\n```text\n- [x] literal code\n```\n\n````markdown\n# Quoted heading\n- [x] Quoted checkbox\n````\nTail\n' + planTable;
const noteText = '## Acceptance\n\nExplain the approach before implementation.\n\n- [x] Confirm prototype\n- [ ] Verify browser\n  - [X] Nested accepted\n\n| Area | Evidence |\n| --- | --- |\n| UI | Check full titles and four levels |\n\n`[x] inline literal`\n\n```text\n- [x] code literal\n```\n\n<script>window.untrustedPlan = true</script>';
const nextText = '补 gallery 区块、SIG 映射与组件测试';
const cautionText = 'ui/ 只能 import ../h.js、../i18n.js 与 ./*；改完 .ts 要 npm run build';
const sum = id => `[data-pstep="${id}"] > .fl-row .fl-sum`;
const body = id => `[data-pstep="${id}"] > .fl-body`;
let id, free, long;
try {
  if (!cases || cases.test('task pages: three credential entry links, live updates and portable references')) {
    navigationIsolated = true;
    await restartNavigation(true);
  }
  report.health = await (await fetch(base + '/health')).json();
  report.version = (await cli('--version')).trim();
  await save();
  // This CLI supports only the isolated test port. Never read or print the session credential.
  assert.match(report.version, new RegExp(report.health.build.hash.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')));
  // Native first-launch daemons can inherit stdout on Windows. Prewarm detached, then attach.
  if (!args.includes('--session')) {
    const child = spawn(browser, ['--session', session, 'open', 'about:blank'], { cwd: root, windowsHide: true, detached: true, stdio: 'ignore' });
    const [code] = await once(child, 'exit', { signal: AbortSignal.timeout(30_000) });
    assert.equal(code, 0, 'browser prewarm succeeded');
  }
  await ab('set', 'viewport', 1440, 1000);
  const ticket = await api('POST', '/api/session/ticket');
  await ab('open', ticket.url);
  await test('rail entry mounts Progress and its sidebar', async () => {
    await until(`!!document.querySelector('.rail-btn[data-group="mcp"]')`);
    await click('.rail-btn[data-group="mcp"]');
    await click('.rail-btn[data-view="progress"]');
    await until(`location.hash==='#progress' && !!document.querySelector('[data-pgo=""]')`);
  });
  if (!baseline) {
    await test('served assets match this checkout', async () => {
      for (const rel of ['js/views/progress.js', 'js/ui/markdown.js', 'js/ui/html-page.js', 'js/ui/workspace.js', 'styles/ui.css']) {
        const local = createHash('sha256').update(await readFile(path.join(root, 'crates/swiss-panel/src/admin_assets', rel))).digest('hex');
        const served = await inspect(`fetch('/admin/${rel}').then(r=>r.arrayBuffer()).then(b=>crypto.subtle.digest('SHA-256',b)).then(b=>Array.from(new Uint8Array(b),n=>n.toString(16).padStart(2,'0')).join(''))`);
        assert.equal(served, local, rel);
      }
    });
  }
  id = await create({ title: 'Progress 模块', goal: '给 atlas 加一个任务进度模块：agent 上报计划与进度，面板一眼看到谁在做什么、卡在哪；换 agent 时一条命令接上。',
    flatSteps: [
      { title: '1 评估 Codex 的方案' }, { title: '定信息架构与数据模型' }, { title: '新组件 stepMark / stepMeter' },
      { title: '组件函数 ui/progress.ts', parent: '3' }, { title: '样式与 token', parent: '3' },
      { title: '实现主题 token', parent: '3.2' }, { title: '验证实际对比度', parent: '3.2.1', note: noteText },
      { title: '3.3 gallery 区块与测试', parent: '3' }, { title: 'Gallery 场景：总览、任务、文档' },
      { title: '后端：progress 模块与 CLI' }, { title: '交接走查：换模型接着做一步' },
    ], docs: [{ path: 'PLAN.md', role: 'plan', text: planText }, { path: 'docs/evidence.md', role: 'reference', text: '# Evidence\n\nSaved evidence body' }] });
  await writeFile(path.join(output, 'PLAN.md'), planText + '\nWORKSPACE_NEW_DECISION\n');
  await update(id, { steps: [{ id: '1', state: 'done', result: '过度建模；保留幂等、版本冲突与文档快照', commits: ['a1b2c3d'] }, { id: '2', state: 'done', result: '两栏工作区；按步计数；上报只追加' }, { id: '3.1', state: 'done', result: '组件已覆盖' }, { id: '3.3', state: 'skipped', result: 'Covered by the gallery scenario' }, { id: '3.2.1.1', state: 'active', now: '检查 stepMeter 的浅色与深色对比度' }], next: nextText, caution: cautionText, eta: '40 分钟' });
  for (let i = 0; i < 7; i++) await update(id, { eta: 'estimate ' + i });
  free = await create({ title: 'Free-form investigation', goal: 'Investigate first; no manufactured execution outline.', docs: [{ path: 'PLAN.md', role: 'plan', text: planText }] });
  const longTitle = 'Inspect authorization, document snapshots and readable evidence across every nested context '.repeat(3).trim();
  long = await create({ title: 'Long title regression', flatSteps: [{ title: longTitle }] });
  await task(id);
  await test('prototype: task tree first, toolbar beside title, shared reading measure', async () => {
    const result = await inspect(`(()=>{const q=s=>document.querySelector(s),r=s=>q(s)?.getBoundingClientRect();return {tabs:!!q('[data-pview]'),reader:!!q('[data-pplan]'),context:!!q('[data-pcontext]'),title:r('.doc-title')?.toJSON(),copy:r('.doc-top [data-pcopy]')?.toJSON(),track:r('.step-track')?.toJSON(),tree:r('#pgMain .fl.multiline')?.toJSON()}})()`);
    assert.equal(result.tabs, false); assert.equal(result.reader, false); assert.equal(result.context, false);
    assert.ok(result.copy.x > result.title.right && result.copy.y < result.title.bottom);
    assert.ok(result.tree.y > result.track.bottom && result.tree.y < 500);
    assert.ok(Math.abs(result.track.x - result.title.x) < 2);
    await screenshot('prototype-task-first');
  });
  await test('arbitrary depth: current path opens through four levels with indentation and status', async () => {
    const rows = await inspect(`['3','3.2','3.2.1','3.2.1.1'].map(id=>{const n=document.querySelector('[data-pstep="'+id+'"]');return {open:n?.classList.contains('open'),x:n?.getBoundingClientRect().x,glyph:getComputedStyle(n.querySelector(':scope > .fl-row .fl-glyph')).opacity}})`);
    assert.ok(rows.every(r => r.open && r.glyph === '1'));
    assert.ok(rows.every((r, i) => i === 0 || r.x > rows[i - 1].x));
    assert.equal(await inspect(`document.querySelector('#pgMain').innerText.split(${JSON.stringify(nextText)}).length`), 2);
    assert.ok(await inspect(`document.querySelector('[data-pstep="3"] > .fl-body > .kv')?.innerText.includes(${JSON.stringify(nextText)})`));
    await click(sum('3')); await until(`document.querySelector(${JSON.stringify(sum('3'))}).getAttribute('aria-expanded')==='false'`);
    await click(sum('3')); await until(`document.querySelector(${JSON.stringify(body('3.2.1.1'))})?.getBoundingClientRect().height>0`);
  });
  await test('Markdown: checked, unchecked, nested, literal code, table and inert HTML', async () => {
    const result = await inspect(`(()=>{const n=document.querySelector(${JSON.stringify(body('3.2.1.1'))});return {checks:Array.from(n.querySelectorAll('input[type=checkbox]'),c=>({checked:c.checked,disabled:c.disabled,label:!!c.closest('label')})),code:Array.from(n.querySelectorAll('code'),c=>c.textContent),table:!!n.querySelector('.md-table table'),script:!!n.querySelector('script'),executed:!!window.untrustedPlan}})()`);
    assert.deepEqual(result.checks.map(c => c.checked), [true, false, true]);
    assert.ok(result.checks.every(c => c.disabled && c.label));
    const positions = await inspect(`Array.from(document.querySelectorAll(${JSON.stringify(body('3.2.1.1') + ' input[type=checkbox]')}),c=>{const t=Array.from(c.parentNode.childNodes).find(n=>n.nodeType===Node.TEXT_NODE&&n.textContent.trim()),r=document.createRange();r.selectNode(t);return {width:c.getBoundingClientRect().width,dy:Math.abs(c.getBoundingClientRect().y-r.getBoundingClientRect().y)}})`);
    assert.ok(positions.every(p=>p.width<=24&&p.dy<=8), 'checkboxes align beside their text');
    assert.ok(result.code.includes('[x] inline literal') && result.code.includes('- [x] code literal'));
    assert.equal(result.table, true); assert.equal(result.script, false); assert.equal(result.executed, false);
    await ab('scrollintoview', body('3.2.1.1')); await screenshot('deep-details-markdown');
  });
  await test('completed step expands to full result and commit then collapses', async () => {
    await click(sum('1'));
    await until(`document.querySelector(${JSON.stringify(body('1'))})?.innerText.includes('a1b2c3d')`);
    await click(sum('1'));
    assert.equal(await inspect(`document.querySelector(${JSON.stringify(body('1'))}).hidden`), true);
  });
  await test('documents: latest plan, read/source/current modes and bounded table layout', async () => {
    await click('.sec-tools [data-pdoc]'); await until(`document.querySelector('#sheet .md')?.innerText.includes('PORTABLE_PLAN_REASONING')`);
    await sheetShown();
    const table = await inspect(`(()=>{const n=document.querySelector('#sheet .md-table'),c=n.querySelector('th');return {first:c.getBoundingClientRect().width,overflow:document.documentElement.scrollWidth>innerWidth,within:n.clientWidth<=document.querySelector('#sheet .sheet-body').clientWidth}})()`);
    assert.ok(table.first >= 100 && !table.overflow && table.within);
    await screenshot('document-readable-table');
    await click('[data-pdocmode="source"]'); await until(`document.querySelector('#sheet pre')?.textContent.includes('- [x] Approved')`);
    assert.equal(await inspect(`document.querySelector('#sheet pre code').textContent`), planText);
    await screenshot('document-complete-source');
    await click('[data-pdocmode="now"]'); await until(`document.querySelector('#sheet .md')?.innerText.includes('WORKSPACE_NEW_DECISION')`);
    await screenshot('document-current'); await click('#sheet [data-pclose]');
  });
  // Browser-level permissions/download observation only; all application actions use pointer input.
  const cdp = await ab('get', 'cdp-url');
  socket = new WebSocket(cdp.cdpUrl);
  const pending = new Map(); let serial = 0, downloadDone = false;
  socket.onmessage = ({ data }) => {
    const m = JSON.parse(data);
    if (m.id && pending.has(m.id)) { const p = pending.get(m.id); pending.delete(m.id); m.error ? p.reject(m.error) : p.resolve(m.result); }
    if (m.method === 'Browser.downloadProgress' && m.params.state === 'completed') downloadDone = true;
  };
  await new Promise((resolve, reject) => { socket.onopen = resolve; socket.onerror = reject; });
  const call = (method, params = {}) => new Promise((resolve, reject) => { const n = ++serial; pending.set(n, { resolve, reject }); socket.send(JSON.stringify({ id: n, method, params })); });
  const { targetInfos } = await call('Target.getTargets');
  const page = targetInfos.find(t => t.type === 'page' && t.url.startsWith(base));
  const context = page.browserContextId ? { browserContextId: page.browserContextId } : {};
  await call('Browser.grantPermissions', { ...context, origin: base, permissions: ['clipboardReadWrite', 'clipboardSanitizedWrite'] });
  await call('Browser.setDownloadBehavior', { ...context, behavior: 'allow', downloadPath: path.join(output, 'downloads'), eventsEnabled: true });
  await test('Copy resume: actual clipboard includes checkout, relative paths, status and next', async () => {
    await click('.doc-head [data-pcopy]');
    await until(`navigator.clipboard.readText().then(t=>t.includes('swiss progress resume ${id}'))`);
    const text = await inspect('navigator.clipboard.readText()');
    for (const expected of [output, 'PLAN.md', 'docs/evidence.md', '3.2.1.1', nextText, cautionText]) assert.ok(text.includes(expected), expected);
    assert.ok(text.includes('2 of 6 steps finished'), 'completed count is distinct from the current third step');
    assert.ok(!text.includes('PORTABLE_PLAN_REASONING')); assert.ok(!text.includes('?token='));
  });
  await test('handoff refuses an unsupported document option', async () => {
    await assert.rejects(() => api('GET', '/api/progress/' + id + '/handoff?documents=invalid'), /400/);
  });
  await test('document path copies the registered path to the actual clipboard', async () => {
    await click('.sec-tools [data-pdoc]'); await until(`!!document.querySelector('#sheet [data-pcopypath]')`);
    await click('#sheet [data-pcopypath]');
    await until(`navigator.clipboard.readText().then(t=>t==='PLAN.md')`);
    await click('#sheet [data-pclose]');
  });
  await test('handoff preview optionally includes saved plan, copied text and completed download', async () => {
    await click('[data-pmore]'); await role('menuitem', 'Preview handoff');
    await until(`!!document.querySelector('[data-pinclude]')`);
    await sheetShown();
    const preview = await inspect(`(()=>{const n=document.querySelector('#sheet .md');return {text:n.innerText,checks:Array.from(n.querySelectorAll('input[type=checkbox]'),c=>({checked:c.checked,disabled:c.disabled}))}})()`);
    assert.ok(preview.checks.some(c => c.checked) && preview.checks.every(c => c.disabled));
    assert.ok(preview.text.includes('2 of 6 steps finished'));
    assert.ok(preview.text.includes('⊘ skipped 3.3 gallery'));
    assert.ok(!preview.text.includes('[-]') && !preview.text.includes('1 1 评估') && !preview.text.includes('3.3 3.3 gallery'));
    await ab('scroll', 'down', 350);
    await screenshot('handoff-legacy-markers');
    await click('[data-pinclude]'); await until(`document.querySelector('#sheet').innerText.includes('PORTABLE_PLAN_REASONING')`);
    await click('#sheet [data-pcopy]');
    await until(`navigator.clipboard.readText().then(t=>t.includes('PORTABLE_PLAN_REASONING'))`);
    const text = await inspect('navigator.clipboard.readText()');
    assert.ok(text.includes('Saved evidence body')); assert.ok(!text.includes('WORKSPACE_NEW_DECISION'), 'copies saved snapshot');
    await screenshot('portable-handoff'); await click('#sheet [data-pexport]');
    const end = Date.now() + 10_000;
    while (!downloadDone && Date.now() < end) await new Promise(r => setTimeout(r, 100));
    assert.ok(downloadDone, 'browser reports download completed');
    const files = await readdir(path.join(output, 'downloads'));
    assert.ok(files.includes(id + '-handoff.md'));
    assert.ok((await readFile(path.join(output, 'downloads', id + '-handoff.md'), 'utf8')).includes('PORTABLE_PLAN_REASONING'));
    await click('#sheet [data-pclose]');
  });
  await test('live bus updates the plan snapshot without resetting execution', async () => {
    const before = await api('GET', '/api/progress/' + id);
    const revised = await update(id, { docs: [{ path: 'PLAN.md', role: 'plan', text: planText + '\nBUS_UPDATED_PLAN\n' }] });
    const sha = revised.docs.find(d => d.path === 'PLAN.md').sha256.slice(0, 7);
    await until(`document.querySelector('[data-pdocrow="PLAN.md"]')?.innerText.includes('${sha}')`, 'bus renders revised document hash');
    await click('.sec-tools [data-pdoc]'); await until(`document.querySelector('#sheet').innerText.includes('BUS_UPDATED_PLAN')`);
    const after = await api('GET', '/api/progress/' + id);
    assert.deepEqual(after.steps.map(s => [s.id, s.state]), before.steps.map(s => [s.id, s.state]));
    await click('#sheet [data-pclose]');
  });
  await test('record expands all kept reports and opens a report in place', async () => {
    await click('[data-plogall]');
    assert.ok((await inspect(`document.querySelectorAll('[data-preport]').length`)) >= 9);
    await click('[data-preport] .tl-sum');
    assert.ok(await inspect(`document.querySelector('[data-preport]').classList.contains('open')`));
  });
  for (const lang of ['en', 'zh']) for (const theme of ['light', 'dark']) for (const width of [1440, 960]) {
    await test(`visual matrix ${lang} ${theme} ${width}`, async () => {
      await ab('set', 'viewport', width, 1000); await task(id);
      const currentLang = await inspect('document.documentElement.lang');
      if (!currentLang.startsWith(lang)) await click('#langBtn');
      const currentTheme = await inspect('document.documentElement.getAttribute("data-theme")');
      if (currentTheme !== theme) await click('#themeBtn');
      await until(`document.documentElement.lang.startsWith('${lang}') && document.documentElement.getAttribute('data-theme')==='${theme}'`);
      await until(`!!document.querySelector('.doc-title') && !!document.querySelector('#pgMain .fl.multiline')`);
      await ab('scrollintoview', '.doc-head');
      const layout = await inspect(`(()=>{const q=s=>document.querySelector(s),a=q('.doc-acts').getBoundingClientRect(),m=q('#pgMain').getBoundingClientRect(),t=q('.fl.multiline').getBoundingClientRect(),h=q('.doc-title').getBoundingClientRect();return {overflow:document.documentElement.scrollWidth>innerWidth,copyFits:a.right<=m.right,treeVisible:t.top>=m.top&&t.top<500,headVisible:h.top>=m.top&&h.bottom<=m.bottom}})()`);
      assert.equal(layout.overflow, false); assert.equal(layout.copyFits, true); assert.equal(layout.treeVisible, true);
      assert.equal(layout.headVisible, true);
      assert.ok(await inspect(`Array.from(document.querySelectorAll('.kv.compact .kv-k')).every(n=>n.getBoundingClientRect().height<=parseFloat(getComputedStyle(n).fontSize)*1.8)`), 'short fact labels stay on one line');
      await screenshot(`matrix-${lang}-${theme}-${width}`);
    });
  }
  await test('long titles wrap completely at 960 and larger interface size', async () => {
    await task(long); await click('#scaleBtn'); await role('menuitem', '125%');
    const layout = await inspect(`(()=>{const n=document.querySelector('.fl-title'),s=getComputedStyle(n);return {text:n.textContent,whiteSpace:s.whiteSpace,overflow:n.scrollWidth>n.clientWidth+1,page:document.documentElement.scrollWidth>innerWidth}})()`);
    assert.equal(layout.text, longTitle); assert.equal(layout.whiteSpace, 'normal'); assert.equal(layout.overflow, false); assert.equal(layout.page, false);
    await screenshot('long-title-960-125'); await click('#scaleBtn'); await ab('find', 'role', 'menuitem', 'click', '--name', '100%');
  });
  await test('live bus opens the first actual report on the same current step', async () => {
    await task(long);
    assert.equal(await inspect(`document.querySelector('[data-pstep="1"]').classList.contains('leaf')`), true);
    await update(long, { steps: [{ id: '1', state: 'active', now: 'FIRST_REPORT: visible actual work' }] });
    await until(`document.querySelector('[data-pstep="1"] > .fl-body')?.innerText.includes('FIRST_REPORT')`);
    await screenshot('first-report-visible');
  });
  await test('live bus opens newly current work and preserves an intentional fold', async () => {
    await task(id);
    await update(id, { steps: [{ id: '3.2.1.1', state: 'done', result: 'Contrast verified' }, { id: '4', state: 'active', now: 'BUS_CURRENT_DETAIL: validate gallery coverage' }] });
    await until(`document.querySelector('[data-pstep="4"] > .fl-body')?.innerText.includes('BUS_CURRENT_DETAIL')`);
    await click(sum('4'));
    const revised = await update(id, { eta: 'Fold remains intentional' });
    await until(`document.querySelector('.step-track')?.innerText.includes('Fold remains intentional')`);
    assert.equal(await inspect(`document.querySelector('[data-pstep="4"] > .fl-row .fl-sum').getAttribute('aria-expanded')`), 'false');
    assert.equal(revised.summary.current.id, '4');
  });
  await test('zero-step task is honest in detail, sidebar, overview and copied handoff', async () => {
    await task(free);
    assert.equal(await inspect(`document.querySelector('#pane').innerText.includes('0/0') || document.querySelector('#pane').innerText.includes('step 0 of 0')`), false);
    assert.equal(await inspect(`document.querySelectorAll('#pgMain [data-pstep]').length`), 0);
    assert.ok(await inspect(`document.querySelector('.step-track .meter').getBoundingClientRect().height<=12`), 'empty meter stays a thin track');
    await screenshot('freeform-no-steps');
    const handoff = await inspect(`fetch('/api/progress/${free}/handoff').then(r=>{if(!r.ok)throw new Error(String(r.status));return r.text()})`);
    assert.ok(!handoff.includes('Every step is finished.') && !handoff.includes('step 0 of 0'));
    await click('[data-pgo=""]'); await until(`!document.querySelector('.doc-head')`);
    assert.equal(await inspect(`document.querySelector('[data-ptask="${free}"]').innerText.includes('step 0 of 0')`), false);
  });
  await test('navigation: project folding, deep link, missing task and overview return', async () => {
    await task(id);
    const band = await inspect(`document.querySelector('[data-pgo="${id}"]').closest('[data-group]').querySelector('[data-pband]').getAttribute('data-pband')`);
    await click(`[data-pband="${band}"]`); await click(`[data-pband="${band}"]`);
    await task(id);
    await ab('open', base + '/#progress?task=t-999999999');
    await until(`!!document.querySelector('[data-empty-action]')`); await click('[data-empty-action]');
    await until(`location.hash==='#progress'`);
  });
  await test('task pages: three credential entry links, live updates and portable references', async () => {
    const rows = [];
    const hits = new Set();
    for (let i = 0; i < 3; i++) {
      const name = 'progress-page-' + run.toLowerCase() + '-' + i;
      const value = 'fixture-only+' + createHash('sha256').update(name).digest('hex') + '&/=#';
      await pageSecret(name, value);
      const server = createServer((req, res) => {
        const accepted = new URL(req.url, 'http://127.0.0.1').searchParams.get('token') === value;
        if (accepted) hits.add(i);
        res.writeHead(accepted ? 200 : 403, { 'content-type': 'text/html; charset=utf-8', 'cache-control': 'no-store' });
        res.end('<!doctype html><title>Demo ' + i + '</title><h1>' + (accepted ? 'Entry accepted ' : 'Entry refused ') + i + '</h1>');
      });
      await new Promise(resolve => server.listen(0, '127.0.0.1', resolve));
      pageServers.push(server);
      rows.push(`| Instance ${i + 1} | [Open demo ${i + 1}](http://127.0.0.1:${server.address().port}/?token=\${secret://${name}}) |`);
    }
    const page = '## Three demos are available; rollout remains unverified\n\nChoose an instance to inspect the current build.\n\n| Instance | Entry |\n|---|---|\n' + rows.join('\n') + '\n\n## Verification\n\n- [x] Entry transport\n- [ ] Production rollout\n';
    const pageId = await create({ title: 'Three-instance walkthrough', goal: '**Review the running demos** before deciding readiness.',
      steps: [{ title: 'Review the demos' }], docs: [{ path: 'STATUS.md', role: 'page', text: page }] });
    await update(pageId, { steps: [{ id: '1', state: 'active', now: 'Check each demo entry transport.' }] });
    await task(pageId);
    await until(`document.querySelectorAll('[data-ppage] a').length===3`);
    assert.equal(await inspect(`document.querySelector('.doc-lede strong')?.textContent`), 'Review the running demos');
    assert.ok(await inspect(`document.querySelector('[data-ppage]').getBoundingClientRect().bottom < document.querySelector('[data-pstep="1"]').getBoundingClientRect().top`));
    await screenshot('task-page-three-entries');
    // The click invokes the real opener into its private sink; navigate that exact URL in our
    // owned browser so a test never changes the human's default browser. No API returns it.
    for (let i = 0; i < 3; i++) {
      await task(pageId);
      await until(`document.querySelectorAll('[data-ppage] a').length===3`);
      await rm(navigationSink, { force: true });
      await ab('find', 'role', 'link', 'click', '--name', 'Open demo ' + (i + 1), '--exact');
      const end = Date.now() + 12_000;
      let opened;
      while (!opened && Date.now() < end) {
        opened = await readFile(navigationSink, 'utf8').catch(() => '');
        if (!opened) await new Promise(resolve => setTimeout(resolve, 50));
      }
      assert.ok(opened, 'the real opener received the clicked entry');
      await ab('open', opened);
      while (!hits.has(i) && Date.now() < end) await new Promise(resolve => setTimeout(resolve, 50));
      assert.ok(hits.has(i), 'the intended instance received its own credential');
      await until(`document.querySelector('h1')?.textContent==='Entry accepted ${i}'`);
      await screenshot('task-page-entry-' + (i + 1));
      await rm(navigationSink, { force: true });
    }
    await task(pageId);
    await until(`document.querySelectorAll('[data-ppage] a').length===3`);
    const kept = await api('GET', '/api/progress/' + pageId + '/doc?path=STATUS.md');
    // The general CLI API command prints JSON; handoff deliberately serves Markdown.
    const exported = await inspect(`fetch('/api/progress/${pageId}/handoff').then(r=>{if(!r.ok)throw new Error(String(r.status));return r.text()})`);
    assert.equal(kept.text, page);
    assert.ok(exported.includes('${secret://') && !exported.includes('fixture-only'));
    await update(pageId, { docs: [{ path: 'STATUS.md', role: 'page', text: '## The walkthrough is complete\n\nAll three entry transports were checked. Deployment is still unverified.' }] });
    await until(`document.querySelector('[data-ppage] h2')?.textContent==='The walkthrough is complete'`);
    await screenshot('task-page-updated');
    const another = await create({ title: 'Migration readiness', docs: [{ path: 'READINESS.md', role: 'page', text: '## Hold the rollout\n\n| Gate | Evidence |\n|---|---|\n| Parity | Missing |\n| Rollback | Not rehearsed |\n\n## Next decision\n\nRestore the comparison environment.' }] });
    await task(another);
    await until(`document.querySelector('[data-ppage] h2')?.textContent==='Hold the rollout'`);
    assert.equal(await inspect(`document.querySelectorAll('[data-ppage] a').length`), 0);
    await screenshot('task-page-different-structure');
    await update(pageId, { docs: [{ path: 'STATUS.md', role: 'page', text: page }] });
    for (const lang of ['en', 'zh']) for (const theme of ['light', 'dark']) for (const width of [1440, 960]) {
      await task(pageId);
      if (!(await inspect('document.documentElement.lang')).startsWith(lang)) await click('#langBtn');
      if ((await inspect('document.documentElement.getAttribute("data-theme")')) !== theme) await click('#themeBtn');
      await ab('set', 'viewport', width, 1000);
      await until(`document.querySelectorAll('[data-ppage] a').length===3`);
      assert.ok(await inspect(`document.documentElement.scrollWidth <= innerWidth + 1`));
      await screenshot(`task-page-${lang}-${theme}-${width}`);
    }
    const html = `<!doctype html><html><meta charset="utf-8"><style>
      :root{color-scheme:light dark}body{margin:0;padding:24px;font:16px/1.6 system-ui;background:#f6f4ee;color:#34362e}html[data-theme=dark] body{background:#262a23;color:#e4e8dd}h1{font-size:28px}nav{display:flex;flex-wrap:wrap;gap:20px}a{color:inherit}button{font:inherit;padding:8px 14px}details{margin-top:20px}summary{cursor:pointer}
      </style><h1>Three entries, one useful checkpoint</h1><p>Current work: check each entry transport. Shared editing is still unverified.</p>
      <nav>${rows.map((r,i)=>'<a href="'+r.match(/\((http.*)\)/)[1]+'">Open HTML demo '+(i+1)+'</a>').join('')}</nav>
      <p><button id="local-action">Inspect this checkpoint</button> <output id="local-count">0</output></p>
      <details><summary>Evidence and next check</summary><p>Entry navigation alone does not establish feature readiness.</p></details>
      <script>document.querySelector('#local-action').onclick=()=>{document.querySelector('#local-count').value=String(Number(document.querySelector('#local-count').value)+1)}</script></html>`;
    await update(pageId, { docs: [{ path: 'STATUS.html', role: 'page', text: html }] });
    await until(`!!document.querySelector('iframe[data-ppage="STATUS.html"]')`);
    await ab('frame', 'iframe[data-ppage]');
    await until(`document.querySelector('h1')?.textContent==='Three entries, one useful checkpoint'`);
    await click('#local-action');
    await click('summary');
    assert.equal(await inspect(`document.querySelector('#local-count').value`), '1');
    assert.equal(await inspect(`document.querySelector('details').open`), true);
    await ab('frame', 'main');
    const beforeReport = (await api('GET', '/api/progress/' + pageId)).task.rev;
    await update(pageId, { now: 'The authored interaction stays open while work is reported.' });
    await until(`document.querySelector('iframe[data-ppage]')?.style.height && document.querySelector('.doc-meta')?.textContent.includes(${JSON.stringify(pageId)})`);
    // Wait for the actual report notice, not merely the already-present document.
    await until(`document.querySelector('#pgMain')?.textContent.includes('The authored interaction stays open while work is reported.')`);
    assert.ok((await api('GET', '/api/progress/' + pageId)).task.rev > beforeReport);
    await ab('frame', 'iframe[data-ppage]');
    assert.equal(await inspect(`document.querySelector('#local-count').value`), '1');
    assert.equal(await inspect(`document.querySelector('details').open`), true);
    await ab('frame', 'main');
    for (const theme of ['light', 'dark']) for (const width of [1440, 960]) {
      if ((await inspect('document.documentElement.dataset.theme')) !== theme) await click('#themeBtn');
      await ab('set', 'viewport', width, 1000);
      await ab('frame', 'iframe[data-ppage]');
      await until(`document.documentElement.dataset.theme===${JSON.stringify(theme)}`);
      assert.ok(await inspect(`document.documentElement.scrollWidth<=innerWidth+1`));
      await ab('frame', 'main');
      await until(`document.querySelector('iframe[data-ppage]').getBoundingClientRect().height < 630`);
      await screenshot(`task-page-html-${theme}-${width}`);
    }
    const captured = await readFile(path.join(output, 'screenshots/task-page-html-dark-1440.png'));
    const htmlWithEvidence = html.replace('</html>', '<figure><img id="runtime-evidence" style="max-width:100%;height:auto" alt="Actual task page captured in this browser run" src="data:image/png;base64,' + captured.toString('base64') + '"><figcaption>Actual capture from this run: the authored checkpoint was rendered and its controls exercised. This does not establish shared editing readiness.</figcaption></figure></html>');
    assert.ok(Buffer.byteLength(htmlWithEvidence) < 512 * 1024, 'the self-contained evidence fits the snapshot limit');
    await update(pageId, { docs: [{ path: 'STATUS.html', role: 'page', text: htmlWithEvidence }] });
    await until(`document.querySelector('iframe[data-ppage]')?.srcdoc.includes('runtime-evidence')`);
    await ab('frame', 'iframe[data-ppage]');
    await until(`document.querySelector('#runtime-evidence')?.complete && document.querySelector('#runtime-evidence').naturalWidth > 0`);
    await until(`document.documentElement.scrollHeight<=innerHeight+2`);
    await ab('scrollintoview', '#runtime-evidence');
    await ab('frame', 'main');
    await screenshot('task-page-html-with-real-capture');
    for (let i = 0; i < 3; i++) {
      await rm(navigationSink, { force: true });
      await ab('frame', 'iframe[data-ppage]');
      await ab('find', 'role', 'link', 'click', '--name', 'Open HTML demo ' + (i + 1), '--exact');
      await ab('frame', 'main');
      const end = Date.now() + 12_000;
      let opened;
      while (!opened && Date.now() < end) opened = await readFile(navigationSink, 'utf8').catch(() => '');
      assert.ok(opened, 'the authored HTML link reaches the real launcher');
      await ab('open', opened);
      await until(`document.querySelector('h1')?.textContent==='Entry accepted ${i}'`);
      await task(pageId);
      await until(`!!document.querySelector('iframe[data-ppage]')`);
    }
    const savedHtml = await api('GET', '/api/progress/' + pageId + '/doc?path=STATUS.html');
    assert.equal(savedHtml.text, htmlWithEvidence);
    const htmlHandoff = await inspect(`fetch('/api/progress/${pageId}/handoff').then(r=>{if(!r.ok)throw new Error(String(r.status));return r.text()})`);
    assert.ok(!htmlHandoff.includes('fixture-only'));
    for (const file of ['demo-links.html', 'verification.html', 'acceptance-review.html', 'before-after.html', 'decision.html', 'rollout.html', 'benchmark.html', 'work-log.html']) {
      const text = await readFile(path.join(root, 'src/skill_assets/progress/references', file), 'utf8');
      const refId = await create({ title: 'Shipped HTML reference: ' + file, docs: [{ path: file, role: 'page', text }] });
      await task(refId);
      await until(`!!document.querySelector('iframe[data-ppage]')`);
      for (const theme of ['light', 'dark']) for (const width of [1440, 960]) {
        if ((await inspect('document.documentElement.dataset.theme')) !== theme) await click('#themeBtn');
        await ab('set', 'viewport', width, 1000);
        await ab('frame', 'iframe[data-ppage]');
        await until(`document.documentElement.dataset.theme===${JSON.stringify(theme)} && !!document.querySelector('h1')`);
        assert.ok(await inspect(`document.documentElement.scrollWidth<=innerWidth+1`));
        await click('summary');
        assert.equal(await inspect(`document.querySelector('details').open`), true);
        await click('summary');
        await ab('frame', 'main');
        await ab('scrollintoview', '.doc-head');
        await screenshot(`reference-${file}-${theme}-${width}`);
        if (file === 'acceptance-review.html') {
          for (let index = 2; index <= 5; index++) {
            await ab('frame', 'iframe[data-ppage]');
            await click(`details:nth-of-type(${index}) summary`);
            assert.equal(await inspect(`document.querySelectorAll('details')[${index - 1}].open`), true);
            if (index === 2) {
              await ab('frame', 'main');
              await screenshot(`reference-artifacts-expanded-${theme}-${width}`);
              await ab('frame', 'iframe[data-ppage]');
            }
            await click(`details:nth-of-type(${index}) summary`);
            await ab('frame', 'main');
          }
        }
      }
    }
  });
  await test('publishing an HTML page through the CLI preserves paused, completed and archived execution', async () => {
    const docTask = await create({ title: 'Evidence update keeps the owner state', flatSteps: [{ title: 'Unfinished work' }] });
    const file = path.join(output, 'state-evidence.html');
    for (const state of ['paused', 'done', 'archived']) {
      const before = await api('POST', '/api/progress/' + docTask + '/state', { state, agent: 'e2e' });
      await writeFile(file, `<h1>Evidence published while ${state}</h1>`);
      await cli('progress', 'report', docTask, '--doc', file + ':page', '--agent', 'e2e');
      const after = await api('GET', '/api/progress/' + docTask);
      assert.equal(after.task.state, state);
      assert.equal(after.task.endedAt, before.task.endedAt);
      assert.deepEqual(after.steps, before.steps);
      await task(docTask);
      await until(`!!document.querySelector('iframe[data-ppage]')`);
      await ab('frame', 'iframe[data-ppage]');
      await until(`document.body.innerText.includes('Evidence published while ${state}')`);
      await ab('frame', 'main');
    }
    await screenshot('document-only-archived');
  });
  await test('task state menu: pause/resume, done/reopen, archive/restore and delete', async () => {
    await task(free);
    // Return to English through the real language control before addressing menu labels.
    if (!(await inspect('document.documentElement.lang')).startsWith('en')) await click('#langBtn');
    await until(`!!document.querySelector('[data-pmore]') && document.querySelector('[data-pcopy]')?.textContent.includes('Copy resume instruction')`, 'translated task toolbar ready');
    for (const [label, state] of [['Pause', 'paused'], ['Resume', 'active'], ['Mark done', 'done'], ['Reopen', 'active'], ['Archive', 'archived'], ['Restore', 'paused']]) {
      await click('[data-pmore]'); await role('menuitem', label);
      await until(`document.querySelector('.doc-tags')?.innerText.includes(${JSON.stringify({ paused: 'Paused', active: 'Under way', done: 'Done', archived: 'Archived' }[state])})`);
      assert.equal((await api('GET', '/api/progress/' + free)).task.state, state);
    }
    await click('[data-pmore]'); await role('menuitem', 'Delete…');
    await ab('dialog', 'accept');
    await until(`location.hash==='#progress'`); created.delete(free);
  });
  await test('no uncaught browser errors', async () => {
    const errors = await ab('errors');
    assert.deepEqual(errors.errors ?? [], []);
  });
  for (const theme of ['light', 'dark']) await test('gallery task scene ' + theme, async () => {
    await ab('set', 'viewport', 1440, 1000);
    await ab('open', base + '/admin/ui.html?theme=' + theme + '&lang=zh&w=960#scene-progress-task');
    await until(`!!document.querySelector('.shell .doc-top') && !!document.querySelector('.shell .fl.multiline')`);
    assert.equal(await inspect(`document.querySelectorAll('.shell .reading > .doc-head').length`), 1);
    await screenshot('gallery-task-' + theme);
  });
} catch (e) {
  report.cases.push({ name: 'setup or harness', pass: false, error: errorText(e) }); console.error(errorText(e));
} finally {
  frameBrowser.close();
  socket?.close();
  for (const taskId of created) {
    try {
      const d = await api('GET', '/api/progress/' + taskId);
      assert.equal(d.task.project.name, project, 'cleanup only owns this run');
      await api('DELETE', '/api/progress/' + taskId); report.cleanup.push(taskId);
    } catch (e) { report.cases.push({ name: 'cleanup ' + taskId, pass: false, error: errorText(e) }); }
  }
  for (const server of pageServers) await new Promise(resolve => {
    server.close(resolve);
    // Chromium can retain an entry connection in its back/forward cache.
    server.closeAllConnections();
  });
  for (const name of pageSecrets) {
    try {
      const listing = await api('GET', '/api/secrets');
      await api('DELETE', '/api/secrets/' + name + '?rev=' + listing.rev);
    } catch { report.cases.push({ name: 'cleanup isolated credential', pass: false }); }
  }
  await rm(navigationSink, { force: true });
  if (navigationIsolated) {
    try { await restartNavigation(false); }
    catch { report.cases.push({ name: 'restore test browser opener', pass: false }); }
  }
  await save();
  if (!args.includes('--keep-browser')) await ab('close').catch(() => {});
}
const failures = report.cases.filter(c => !c.pass);
console.log(`${report.cases.length - failures.length}/${report.cases.length} passed. Evidence: ${output}`);
process.exitCode = failures.length ? 1 : 0;

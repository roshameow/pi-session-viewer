// Offline fixture: actual Sidebar + real React SSR, with deterministic hook
// state/event updates. No browser, desktop, IPC, timers or new dependencies.
import assert from 'node:assert/strict';
import { build } from 'esbuild';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { createRequire } from 'node:module';
import { fileURLToPath, pathToFileURL } from 'node:url';
import path from 'node:path';
import React from 'react';
import { renderToStaticMarkup } from 'react-dom/server';

const root = fileURLToPath(new URL('..', import.meta.url));
const require = createRequire(import.meta.url);
const scratch = await mkdtemp(path.join(root, 'node_modules/.sidebar-paging-'));
const hooks = `
  import React from ${JSON.stringify(require.resolve('react'))};
  let cells = [], cursor = 0;
  export function begin(reset = false) { if (reset) cells = []; cursor = 0; }
  export function useState(initial) {
    const index = cursor++;
    if (!(index in cells)) cells[index] = typeof initial === 'function' ? initial() : initial;
    return [cells[index], next => { cells[index] = typeof next === 'function' ? next(cells[index]) : next; }];
  }
  export function useMemo(factory) { return factory(); }
  export function useRef(initial) { return useState(() => ({ current: initial }))[0]; }
  export function useEffect() {} // Deliberately no effects: reset must precede first render.
  export default { ...React, memo: component => component };
`;
try {
  const outfile = path.join(scratch, 'fixture.mjs');
  await build({ stdin: {
    contents: `export { Sidebar } from './src/components/Sidebar'; export { sessionPage } from './src/components/sidebarPaging'; export { begin } from 'react';`,
    resolveDir: root, loader: 'tsx',
  }, bundle: true, platform: 'node', format: 'esm', outfile,
    external: [require.resolve('react'), 'react/jsx-runtime'], logLevel: 'silent',
    plugins: [{ name: 'deterministic-hooks', setup(build) {
      build.onResolve({ filter: /^react$/ }, () => ({ path: 'react', namespace: 'fixture' }));
      build.onLoad({ filter: /.*/, namespace: 'fixture' }, () => ({ contents: hooks, loader: 'js' }));
    } }],
  });
  const { Sidebar, sessionPage, begin } = await import(pathToFileURL(outfile));
  globalThis.localStorage = { getItem: () => null, setItem: () => {} };
  const noop = () => {};
  const defaults = {
    projects: [], selectedProject: 'project-a', selectedSessionPath: null, loadingSessions: false,
    finishedAt: {}, remoteHosts: ['remote'], remoteHost: null, syncing: false, showConfig: false,
    onSelectProject: noop, onSelectSession: noop, onRefresh: noop, onOpenTerminal: noop,
    onDeleteSession: noop, onDetachFromRmux: noop, onKillRmuxSession: noop,
    onTransferToRemote: noop, onOpenConfig: noop, onSwitchSource: noop,
  };
  function session(i, sub = false, parent = null) {
    return { id: `uuid-${i}`, path: `/fixture/${i}.jsonl`, cwd: '/fixture', name: `Session ${i}`,
      firstMessage: '', lastMessage: '', createdIso: '', createdAt: 0, updatedAt: 0, model: null,
      isSubagent: sub, taskId: null, parentSessionId: null, parentSessionPath: parent,
      messageCount: 0, size: 0, running: false, sleeping: false, interrupted: false,
      inRmux: false, rmuxTarget: null, rmuxAttached: false, rmuxDead: false, termAlive: false };
  }
  function text(node) {
    if (Array.isArray(node)) return node.map(text).join('');
    if (!React.isValidElement(node)) return node == null || typeof node === 'boolean' ? '' : String(node);
    return text(node.props.children);
  }
  function natives(node, output = []) {
    if (Array.isArray(node)) { node.forEach(n => natives(n, output)); return output; }
    if (!React.isValidElement(node)) return output;
    if (typeof node.type === 'function') return natives(node.type(node.props), output);
    if (typeof node.type === 'string') output.push(node);
    natives(node.props.children, output);
    return output;
  }
  function fixture(sessions, overrides = {}) {
    begin(true);
    let props = { ...defaults, sessions, ...overrides }, tree, nodes, html;
    const api = {
      render(next = {}) {
        props = { ...props, ...next }; begin(); tree = Sidebar(props);
        html = renderToStaticMarkup(tree); nodes = natives(tree); return api;
      },
      get html() { return html; },
      nodeCount() { return nodes.length; },
      elements() { return nodes; },
      titledButtons(title) { return nodes.filter(n => n.type === 'button' && n.props.title === title); },
      rows() { return nodes.filter(n => n.type === 'button' && n.props.className?.startsWith('session-item ')); },
      click(label, index = 0) {
        const matches = nodes.filter(n => typeof n.props.onClick === 'function' && text(n) === label);
        assert.ok(matches[index], `Missing clickable ${label}`); matches[index].props.onClick(); return api.render();
      },
      more(index = 0) {
        const buttons = nodes.filter(n => n.type === 'button' && /^Show up to \d+ more/.test(text(n)));
        assert.ok(buttons[index], 'Missing show-more button'); buttons[index].props.onClick(); return api.render();
      },
      search(query) {
        nodes.find(n => n.type === 'input' && n.props.className === 'session-search')
          .props.onChange({ target: { value: query } }); return api.render();
      },
    };
    return api.render();
  }
  globalThis.window = { innerWidth: 1280, innerHeight: 820 };
  let transfer = [];
  const local = fixture([session(0)], { remoteHosts: ['mini-fixture', 'wsl-fixture'],
    onTransferToRemote: (...args) => transfer.push(args) });
  local.rows()[0].props.onContextMenu({ preventDefault() {}, clientX: 180, clientY: 300 });
  local.render().click('▸ Transfer to Remote…');
  assert.match(local.html, /aria-label="Transfer destination"/);
  assert.match(local.html, /wsl-fixture/);
  assert.deepEqual(transfer, [], 'opening host list must not dispatch');
  local.click('wsl-fixture');
  assert.deepEqual(transfer, [['/fixture/0.jsonl', 'wsl-fixture']]);
  assert.doesNotMatch(local.html, /aria-label="Transfer destination"/);
  local.rows()[0].props.onContextMenu({ preventDefault() {}, clientX: 180, clientY: 300 });
  local.render().click('▸ Transfer to Remote…');
  local.render({ remoteHost: 'mini-fixture' });
  assert.doesNotMatch(local.html, /aria-label="Transfer destination"/);
  console.log('PASS transfer host choices dispatch only the explicit destination and clear on source switch');

  // Project/session right-click menus: Finder callbacks get the listed key or
  // path, Copy path writes the displayed path, and only one menu is open.
  const copied = [];
  Object.defineProperty(globalThis, 'navigator', { configurable: true,
    value: { clipboard: { writeText: async value => { copied.push(value); } } } });
  const settle = () => new Promise(resolve => setImmediate(resolve));
  const listedProject = { key: '-fixture-', cwd: '/fixture', sessionCount: 1, subagentCount: 0,
    updatedAt: 0, runningCount: 0, rmuxCount: 0, termCount: 0 };
  const projectRow = f => f.elements().find(n => n.type === 'button'
    && n.props.className?.startsWith('project-item') && n.props.onContextMenu);
  const menuButton = (f, label) => f.elements().find(n => n.type === 'button' && text(n) === label);
  const openMenus = f => (f.html.match(/class="ctx-menu"/g) ?? []).length;
  const openProjectMenu = f => {
    projectRow(f).props.onContextMenu({ preventDefault() {}, clientX: 40, clientY: 60 }); return f.render();
  };
  const openSessionMenu = f => {
    f.rows()[0].props.onContextMenu({ preventDefault() {}, clientX: 180, clientY: 300 }); return f.render();
  };
  const revealed = [];
  const menus = fixture([session(7)], { projects: [listedProject],
    onRevealProject: key => revealed.push(['project', key]),
    onRevealSession: target => revealed.push(['session', target]) });
  assert.match(projectRow(menus).props.title, /^\/fixture\n\(right-click for options\)$/);
  openProjectMenu(menus);
  assert.equal(openMenus(menus), 1);
  assert.equal(menuButton(menus, '⧉ Copy path').props.title, '/fixture');
  menus.click('⧉ Copy path');
  assert.deepEqual(copied, ['/fixture']);
  await settle(); menus.render();
  assert.equal(openMenus(menus), 0, 'Copy path closes the project menu');
  openProjectMenu(menus).click('⌕ Open in Finder');
  assert.deepEqual(revealed, [['project', '-fixture-']]);
  assert.equal(openMenus(menus), 0, 'Open in Finder closes the project menu');
  openSessionMenu(menus);
  assert.equal(menuButton(menus, '⧉ Copy path').props.title, '/fixture/7.jsonl');
  menus.click('⧉ Copy path');
  await settle(); menus.render();
  assert.equal(openMenus(menus), 0, 'Copy path closes the session menu');
  openSessionMenu(menus).click('⧉ Copy session id');
  await settle(); menus.render();
  assert.deepEqual(copied, ['/fixture', '/fixture/7.jsonl', 'uuid-7']);
  openSessionMenu(menus).click('⌕ Open in Finder');
  assert.deepEqual(revealed, [['project', '-fixture-'], ['session', '/fixture/7.jsonl']]);
  openProjectMenu(menus); openSessionMenu(menus);
  assert.equal(openMenus(menus), 1);
  assert.ok(menuButton(menus, '⧉ Copy session id'), 'session menu replaces the project menu');
  openProjectMenu(menus);
  assert.equal(openMenus(menus), 1);
  assert.equal(menuButton(menus, '⧉ Copy session id'), undefined, 'project menu replaces the session menu');
  menus.render({ remoteHost: 'remote-fixture' });
  assert.equal(openMenus(menus), 0, 'source switch closes the project menu');

  // Without Finder callbacks (the demo) both menus still offer Copy path.
  const keyboard = fixture([session(8)], { projects: [listedProject] });
  projectRow(keyboard).props.onKeyDown({ key: 'ContextMenu', shiftKey: false, preventDefault() {},
    currentTarget: { getBoundingClientRect: () => ({ left: 12, bottom: 34 }) } });
  keyboard.render();
  assert.match(keyboard.html, /class="ctx-menu" style="left:12px;top:34px"/);
  assert.ok(menuButton(keyboard, '⧉ Copy path'));
  assert.equal(menuButton(keyboard, '⌕ Open in Finder'), undefined);
  openSessionMenu(keyboard);
  assert.ok(menuButton(keyboard, '⧉ Copy path'));
  assert.equal(menuButton(keyboard, '⌕ Open in Finder'), undefined);

  // Remote: Finder is disabled, copying the displayed path still works.
  const remote = fixture([session(9)], { projects: [listedProject], remoteHost: 'remote-fixture',
    onRevealProject: () => assert.fail('remote project Finder'),
    onRevealSession: () => assert.fail('remote session Finder') });
  openProjectMenu(remote);
  assert.equal(menuButton(remote, '⌕ Open in Finder').props.disabled, true);
  assert.notEqual(menuButton(remote, '⧉ Copy path').props.disabled, true);
  remote.click('⧉ Copy path');
  await settle(); remote.render();
  openSessionMenu(remote);
  assert.equal(menuButton(remote, '⌕ Open in Finder').props.disabled, true);
  remote.click('⧉ Copy path');
  assert.deepEqual(copied.slice(-2), ['/fixture', '/fixture/9.jsonl']);
  console.log('PASS project/session menus: Open in Finder, Copy path, keyboard opening, remote and one menu at a time');
  const warming = fixture([session(1)], { loadingSessions: true });
  assert.equal(warming.rows().length, 1, 'refresh must not hide listed sessions');
  assert.match(warming.html, /Showing recent list · refreshing/);
  warming.render({ sessions: [] });
  assert.equal(warming.rows().length, 0);
  assert.match(warming.html, /Loading sessions/);
  console.log('PASS Sidebar shows rows during revalidation instead of a loading-only screen');
  // Optional launcher props stay out of defaults so legacy paging fixtures
  // retain their original DOM bound. Icon-only actions must be found by title,
  // not empty child text (Config and other SVG buttons also have empty text).
  const dataAccessTitle = 'Data access / 数据目录';
  const configTitle = 'MCP / Agents / Skills config';
  const legacy = fixture([]);
  assert.equal(legacy.titledButtons(dataAccessTitle).length, 0, 'optional callback omitted: no launcher');
  legacy.render({ showDataAccess: true });
  assert.equal(legacy.titledButtons(dataAccessTitle).length, 0, 'open flag alone does not render launcher');
  let opens = 0;
  const launcher = fixture([], { onOpenDataAccess: () => { opens++; } });
  function assertLauncher(open) {
    const matches = launcher.titledButtons(dataAccessTitle);
    assert.equal(matches.length, 1, 'exactly one data-access icon');
    const button = matches[0];
    const config = launcher.titledButtons(configTitle)[0];
    assert.ok(config);
    const top = launcher.elements().find(n => n.props.className === 'sidebar-top');
    assert.ok(top, 'launcher belongs to sidebar-top');
    const siblings = React.Children.toArray(top.props.children);
    const buttonIndex = siblings.findIndex(n => n.type === 'button' && n.props.title === dataAccessTitle);
    const configIndex = siblings.findIndex(n => n.type === 'button' && n.props.title === configTitle);
    assert.ok(buttonIndex >= 0, 'launcher is a direct sidebar-top child');
    assert.ok(configIndex >= 0, 'Config is a direct sidebar-top child');
    assert.equal(Math.abs(buttonIndex - configIndex), 1, 'launcher adjacent to Config');
    assert.deepEqual(button.props.className.trim().split(/\s+/), open ? ['icon-btn', 'active'] : ['icon-btn'], 'same icon-btn style, active only when open');
    assert.ok(config.props.className.trim().split(/\s+/).includes('icon-btn'), 'Config shares icon-btn style');
    assert.equal(button.props['aria-label'], dataAccessTitle);
    assert.equal(button.props['aria-haspopup'], 'dialog');
    assert.equal(button.props['aria-expanded'], open, 'boolean open state');
    assert.equal(text(button), '', 'icon-only: no visible text');
    const icons = natives(button).filter(n => n.type === 'svg');
    assert.equal(icons.length, 1);
    assert.equal(Number(icons[0].props.width), 16);
    assert.equal(Number(icons[0].props.height), 16);
    assert.doesNotMatch(launcher.html, /class="(?:main-toolbar|data-access-open)(?:\s|")/);
    return button;
  }
  assertLauncher(false).props.onClick();
  assert.equal(opens, 1, 'one click invokes callback exactly once');
  launcher.render({ showDataAccess: true }); assertLauncher(true);
  launcher.render({ showDataAccess: false }); assertLauncher(false);
  assert.equal(opens, 1, 'state changes do not invoke callback');
  launcher.render({ remoteHost: 'remote', showConfig: true }); assertLauncher(false);
  launcher.render({ onOpenDataAccess: undefined, showDataAccess: true });
  assert.equal(launcher.titledButtons(dataAccessTitle).length, 0, 'removing callback removes launcher');
  const appSource = await readFile(path.join(root, 'src/App.tsx'), 'utf8');
  assert.doesNotMatch(appSource, /main-toolbar|data-access-open/, 'App main toolbar launcher was removed');
  console.log('PASS optional Sidebar data-access icon next to Config: 16x16, icon-btn, accessible open state, one callback, no text/main toolbar');

  const main = Array.from({ length: 4000 }, (_, i) => session(i));
  const subs = Array.from({ length: 4000 }, (_, i) => session(i, true));
  const mixed = Array.from({ length: 4000 }, (_, i) => session(i, i >= 2000));
  for (const data of [main, subs, mixed]) {
    const f = fixture(data);
    assert.equal(f.rows().length, data === mixed ? 200 : 100);
    assert.match(f.html, /Lists initially show 100 sessions/);
    assert.match(f.html, /search checks all sessions/);
  }
  const initialMain = fixture(main);
  const initialNodeCount = initialMain.nodeCount();
  const twiceAsLarge = fixture(Array.from({ length: 8000 }, (_, i) => session(i)));
  assert.equal(twiceAsLarge.rows().length, 100);
  assert.equal(twiceAsLarge.nodeCount(), initialNodeCount, 'Total initial DOM elements, not only rows, are independent of N');
  const browsed = fixture(main);
  assert.match(browsed.html, /Showing 100 of 4000 sessions/);
  browsed.more(); assert.equal(browsed.rows().length, 200);
  for (let i = 0; i < 38; i++) browsed.more();
  assert.equal(browsed.rows().length, 4000);
  assert.doesNotMatch(browsed.html, /Show up to \d+ more/);
  assert.match(browsed.html, /Session 3999/);
  assert.equal(main.length, 4000, 'Pagination must not truncate the input/history');
  console.log('PASS 4000/8000 initial SSR row bound; explicit 100-row show-more reaches all 4000');

  for (const field of ['name', 'firstMessage', 'lastMessage', 'taskId', 'id']) {
    const data = main.map(s => ({ ...s })); data[3999][field] = 'outside-initial-slice';
    const f = fixture(data).search('OUTSIDE-initial-slice');
    assert.equal(f.rows().length, 1); assert.match(f.rows()[0].props.title, /3999\.jsonl/);
  }
  const selected = fixture(main, { selectedSessionPath: main[3999].path });
  assert.equal(selected.rows().length, 101);
  assert.ok(selected.rows().find(n => n.props.className.includes('selected') && n.props.title.includes('/3999.jsonl')));
  selected.more(); assert.equal(selected.rows().length, 201);
  selected.search('does-not-match');
  assert.equal(selected.rows().length, 1);
  assert.match(selected.html, /Selected session \(outside search results or in a collapsed section\)/);
  selected.search(''); assert.equal(selected.rows().length, 101, 'Search resets pages');
  selected.click('▾Main sessions4000'); assert.equal(selected.rows().length, 1);
  selected.click('▸Main sessions4000'); assert.equal(selected.rows().length, 101);
  console.log('PASS all search fields beyond initial slice; selected row stays visible under paging/search/collapse');

  const reset = fixture(main).more();
  assert.equal(reset.rows().length, 200);
  reset.render({ sessions: [...main] }); assert.equal(reset.rows().length, 200, 'Refresh retains page');
  reset.render({ selectedProject: 'project-b' }); assert.equal(reset.rows().length, 100);
  reset.more().render({ remoteHost: 'remote' }); assert.equal(reset.rows().length, 100);
  reset.more().search('Session'); assert.equal(reset.rows().length, 100);
  reset.render({ selectedProject: 'project-a', remoteHost: null });
  assert.equal(reset.rows().length, 100, 'Returning to an old source/project must not revive its large page');
  console.log('PASS project/source/query reset synchronously; same-project refresh preserves browsing');

  const parent = session(0); parent.name = 'Named parent';
  const worker = session(1, true, parent.path); worker.name = 'Named worker';
  const nested = session(2, true, worker.path); nested.name = 'Nested needle';
  const children = Array.from({ length: 3997 }, (_, i) => session(i + 3, true, parent.path));
  const lineage = [parent, worker, nested, ...children];
  lineage.some = () => { throw Error('Unfiltered parent index must not use some()'); };
  lineage.find = () => { throw Error('Unfiltered parent index must not use find()'); };
  const grouped = fixture(lineage);
  assert.equal(grouped.rows().length, 101);
  assert.match(grouped.html, /parent: Named worker · uuid-1/);
  grouped.click('▸subagents3998');
  assert.equal(grouped.rows().length, 201, 'Each expanded child group also starts at 100');
  grouped.more(0); assert.equal(grouped.rows().length, 301);
  grouped.click('▾subagents3998'); assert.equal(grouped.rows().length, 101);
  grouped.click('▾Subagent sessions3999'); assert.equal(grouped.rows().length, 1);
  grouped.click('▸Subagent sessions3999').search('Nested needle');
  assert.equal(grouped.rows().length, 1);
  assert.match(grouped.html, /parent: Named worker · uuid-1/, 'Search retains unfiltered nested parent label');
  grouped.search('Named worker');
  assert.match(grouped.html, /parent: Named parent · uuid-0/);
  grouped.search('').click('▸subagents3998');
  assert.equal(grouped.rows().length, 201, 'Search resets group pages');
  grouped.render({ remoteHost: 'remote' });
  assert.equal(grouped.rows().length, 101, 'Source reset collapses old groups immediately');
  const pinnedWorker = fixture(lineage, { selectedSessionPath: children.at(-1).path });
  assert.equal(pinnedWorker.rows().length, 102);
  pinnedWorker.click('▾Subagent sessions3999'); assert.equal(pinnedWorker.rows().length, 2);
  pinnedWorker.click('▸subagents3998');
  assert.equal(pinnedWorker.rows().length, 102, 'Selected direct child pinned in expanded group without a duplicate fallback');
  const nestedSelected = fixture(lineage, { selectedSessionPath: nested.path }).search('not-present');
  assert.match(nestedSelected.html, /parent: Named worker · uuid-1/);
  assert.equal(sessionPage(main, 100, main[3999].path).length, 101);
  const chain = Array.from({ length: 4000 }, (_, i) => session(i, i > 0, i > 0 ? `/fixture/${i - 1}.jsonl` : null));
  const tail = fixture(chain).search('Session 3999');
  assert.equal(tail.rows().length, 1);
  assert.match(tail.html, /parent: Session 3998 · uuid-399/);
  let selectedCallback = null;
  const selectable = fixture(main, { selectedSessionPath: main[3999].path, onSelectSession: s => { selectedCallback = s; } });
  selectable.rows().find(n => n.props.className.includes('selected')).props.onClick();
  assert.equal(selectedCallback, main[3999], 'Pinned row retains the original selection callback/metadata');
  console.log(`PASS initial DOM element bound: ${initialNodeCount} elements for both 4000 and 8000 main sessions`);
  const source = await readFile(path.join(root, 'src/components/Sidebar.tsx'), 'utf8');
  assert.match(source, /mainPaths\.has\(s\.parentSessionPath\)/);
  assert.match(source, /sessionsByPath\.get\(path\)/);
  assert.doesNotMatch(source, /sessions\.(some|find)\(/);
  console.log('PASS main/direct-child grouping, child paging, nested labels, collapsed sections, full counts, indexed parents');
} finally {
  await rm(scratch, { recursive: true, force: true });
}

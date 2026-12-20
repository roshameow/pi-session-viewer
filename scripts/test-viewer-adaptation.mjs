// Offline mock-only regression runner. No desktop, Pi, MCP or rmux is started.
import assert from 'node:assert/strict';
import { build } from 'esbuild';
import { mkdtemp, readFile, rm } from 'node:fs/promises';
import { pathToFileURL } from 'node:url';
import path from 'node:path';

const root = path.resolve(new URL('..', import.meta.url).pathname);
// Bundle real React components. External React uses the project's node_modules;
// the scratch module itself is removed even when assertions fail.
const scratch = await mkdtemp(path.join(root, 'node_modules/.viewer-adaptation-'));
try {
  const outfile = path.join(scratch, 'components.mjs');
  await build({ stdin: {
    contents: `export * from './src/components/Thread'; export * from './src/components/ConfigPanel'; export * from './src/components/Sidebar'; export * from './src/components/TaskTree'; export * from './src/components/TaskInspector'; export * from './src/taskLinks';`,
    resolveDir: root, loader: 'tsx',
  }, bundle: true, platform: 'node', format: 'esm', outfile,
    external: ['react', 'react-dom', 'react-dom/server'], logLevel: 'silent' });
  const { buildLiveBlocks, appendLiveEvents, McpCard, Thread, Sidebar, TaskTree, TaskInspector, resolveWorker, resolveForkSource } = await import(pathToFileURL(outfile));
  const React = await import('react');
  const { renderToStaticMarkup } = await import('react-dom/server');
  const render = (component, props) => renderToStaticMarkup(React.createElement(component, props));
  const events = [
    {type:'tool_execution_start', toolCallId:'parent', toolName:'codemode', args:{code:'return tools.mcp__demo__read({})'}},
    {type:'tool_execution_start', toolCallId:'parent/1', parentToolCallId:'parent', toolName:'mcp__demo__read', args:{}},
    {type:'tool_execution_start', toolCallId:'parent/2', parentToolCallId:'parent', toolName:'mcp__demo__write', args:{}},
    {type:'tool_execution_update', toolCallId:'parent/1', partialResult:'partial read'},
    {type:'tool_execution_end', toolCallId:'parent/2', result:'write error', isError:true},
    {type:'tool_execution_end', toolCallId:'parent/1', result:'read ok'},
    {type:'tool_execution_update', toolCallId:'parent', partialResult:'parent progress'},
    {type:'tool_execution_end', toolCallId:'parent', result:'script complete'},
  ];
  const blocks = buildLiveBlocks(events);
  assert.deepEqual(blocks.map(b=>[b.toolCallId,b.result,b.isError,b.done]), [
    ['parent','script complete',false,true], ['parent/1','read ok',false,true], ['parent/2','write error',true,true],
  ]);
  assert.deepEqual(appendLiveEvents(buildLiveBlocks(events.slice(0,4)),events.slice(4)),blocks);
  assert.equal(buildLiveBlocks([{type:'tool_execution_start',toolName:'mcp',args:{}},
    {type:'tool_execution_end',result:'legacy ok'}])[0].result,'legacy ok');
  console.log('PASS nested/parallel native MCP codemode events + adapter legacy stream');

  const shared = {name:'same',command:'mock',args:[],env:[],source:'global',socket:null,url:null,enabled:null};
  const native = render(McpCard,{s:{...shared, enabled:false, exposure:'deferred',toolExposure:{'get_*':'direct'},configPath:'/project/.pi/mcp.json'}});
  assert.match(native,/native disabled/); assert.match(native,/native exposure: deferred/);
  assert.match(native,/toolExposure: get_\* → direct/); assert.match(native,/\.pi\/mcp\.json/);
  const adapter = render(McpCard,{s:{...shared,dialect:'adapter',disabled:true,directTools:['read'],socket:'/mock.sock'}});
  assert.match(adapter,/adapter disabled/); assert.match(adapter,/adapter directTools:/); assert.match(adapter,/socket:/);
  assert.doesNotMatch(adapter,/native disabled/);
  assert.match(render(McpCard,{s:shared}),/codemode \(default\)/);
  console.log('PASS native exposure/enable vs adapter disabled/socket/directTools rendering');

  // Thread's generic rows intentionally preserve native and adapter names.
  const detail = {id:'mock',cwd:'/mock',path:'/mock/session.jsonl',taskId:null,entries:[],active:[],
    stats:{provider:'mock',model:'mock',messageCount:0,tokenCount:0,costTotal:0,thinkingLevel:null,contextTokens:null,contextLimit:null}};
  const html = render(Thread,{detail,liveBlocks:blocks,running:false,preview:true});
  assert.match(html,/codemode/); assert.match(html,/mcp__demo__read/); assert.match(html,/mcp__demo__write/);
  console.log('PASS native MCP full names and codemode rows');

  const session = {id:'mock',path:'/mock/session.jsonl',cwd:'/mock',name:'Mock',firstMessage:'Mock',updatedAt:0,
    isSubagent:true,taskId:'mock-task',parentSessionId:null,running:false,sleeping:false,interrupted:false,
    inRmux:true,rmuxTarget:'pi-agents:mock.0',rmuxAttached:false,rmuxDead:false,termAlive:false};
  globalThis.localStorage = {getItem:()=>null, setItem:()=>{}};
  const sidebar = (rmuxPiAlive) => render(Sidebar,{projects:[{key:'mock',cwd:'/mock',sessionCount:1,subagentCount:1,
    updatedAt:0,runningCount:0,rmuxCount:0,termCount:0}], sessions:[{...session,rmuxPiAlive}], selectedProject:'mock',
    selectedSessionPath:session.path, finishedAt:{}, remoteHosts:[], onSelectProject:()=>{}, onSelectSession:()=>{}});
  assert.match(sidebar(false),/ended rmux/); assert.doesNotMatch(sidebar(false),/running in background/);
  assert.match(sidebar(null),/\? rmux/); assert.match(sidebar(null),/identity unknown/);
  console.log('PASS ended vs unknown historical rmux location chips');

  const main = {...session,id:'main-uuid',path:'/mock/main.jsonl',name:'Main',isSubagent:false,inRmux:false};
  const worker = {...session,id:'worker-uuid',path:'/mock/worker.jsonl',name:'Worker',inRmux:false,
    parentSessionId:main.id,parentSessionPath:main.path};
  const grandchild = {...session,id:'grandchild-uuid',path:'/mock/grandchild.jsonl',name:'Grandchild',inRmux:false,
    parentSessionId:worker.id,parentSessionPath:worker.path};
  const lineage = render(Sidebar,{projects:[{key:'mock',cwd:'/mock',sessionCount:3,subagentCount:2,
    updatedAt:0,runningCount:0,rmuxCount:0,termCount:0}],sessions:[main,worker,grandchild],selectedProject:'mock',
    selectedSessionPath:grandchild.path,finishedAt:{},remoteHosts:[],onSelectProject:()=>{},onSelectSession:()=>{}});
  assert.match(lineage,/parent: Main · main-uui/);
  assert.match(lineage,/parent: Worker · worker-u/);
  assert.doesNotMatch(lineage,/no parent/);
  console.log('PASS nested worker parent label in dedicated subagent section');

  const review={...worker,taskId:'review-1',taskIds:['review-1','review-2']};
  const fork={sourceSessionId:review.id,sourceTaskId:'task-review-1',parentSessionId:main.id,sourceEntryId:'original',inheritedEntryCount:30};
  const docs={...worker,fork,id:'docs',taskId:'docs-3',path:'/mock/docs.jsonl',running:true};
  const mirror={...review,path:'/mock/2026_subagent-task-review-1.jsonl'};
  const sessions=[main,docs,review,mirror];
  assert.equal(resolveWorker(sessions,main.id,'task-review-2'),review);
  assert.equal(resolveForkSource(sessions,fork),review);
  assert.equal(resolveWorker(sessions,main.id,'review'),undefined,'no substring lookup');
  assert.equal(resolveWorker(sessions,docs.id,'task-review-1'),undefined,'no foreign parent');
  assert.equal(resolveWorker([main,mirror],main.id,'task-review-1'),undefined,'no mirror fallback');
  assert.equal(resolveWorker([main,{...review,parentSessionPath:null}],main.id,'task-review-1'),undefined,'invalid lineage');
  assert.equal(resolveForkSource([...sessions,{...review,id:'duplicate'}],fork),undefined,'ambiguous alias');
  assert.equal(resolveForkSource(sessions,{...fork,sourceSessionId:'unrelated'}),undefined,'no ID mismatch');
  const nested=Array.from({length:12},(_,i)=>({id:'s'+i,parentId:i?'s'+(i-1):null,
    kind:'scope',status:i===11?'active':'open',title:'Scope '+i,startEntryId:'s'+i}));
  const leaf={id:'worker:task-docs-3',parentId:'s11',kind:'worker',title:'<script>text</script>',status:'delegated',
    taskId:'task-docs-3',context:'fork',startEntryId:'delegate',attempts:['task-docs-2','task-docs-3']};
  const tasksHtml=render(TaskTree,{sessions,tree:{nodes:[...nested,leaf],sessionId:main.id,activeId:'s11',truncated:true},
    selectedId:leaf.id,onSelect(){}});
  assert.match(tasksHtml,/aria-level="13"/);assert.match(tasksHtml,/aria-selected="true"/);
  assert.match(tasksHtml,/Partial tree/);assert.match(tasksHtml,/Live/);assert.match(tasksHtml,/Fork/);
  assert.doesNotMatch(tasksHtml,/<script>/);
  const inspector=render(TaskInspector,{node:leaf,worker:docs,workerFor:id=>resolveWorker(sessions,main.id,id),
    load:()=>{throw Error('SSR performed IPC');},onJump(){},onOpenWorker(){},onClose(){}});
  assert.match(inspector,/Attempt 1/);assert.match(inspector,/Latest/);assert.match(inspector,/Open worker/);
  assert.match(inspector,/Loading summary/);
  console.log('PASS exact activation, source and attempt links, deep logical tree, safe text and read-only inspector controls');

  const sidebarProps = {projects:[{key:'mock',cwd:'/mock',sessionCount:3,subagentCount:2,
    updatedAt:0,runningCount:0,rmuxCount:0,termCount:0}],selectedProject:'mock',
    selectedSessionPath:null,finishedAt:{},remoteHosts:[],onSelectProject:()=>{},onSelectSession:()=>{}};
  // Preserve find's first-entry semantics, including an unfiltered parent.
  const duplicate = {...main,name:'Wrong duplicate'};
  const duplicateHtml = render(Sidebar,{...sidebarProps,sessions:[main,duplicate,worker,grandchild]});
  assert.match(duplicateHtml,/parent: Main · main-uui/);
  assert.doesNotMatch(duplicateHtml,/parent: Wrong duplicate/);
  const orphanHtml = render(Sidebar,{...sidebarProps,sessions:[main,
    {...worker,parentSessionPath:'/mock/missing.jsonl'}, {...grandchild,parentSessionPath:null}]});
  assert.equal((orphanHtml.match(/no parent/g)??[]).length,2);

  // Fail if a future implementation reintroduces per-worker array searches.
  const large = [main];
  for (let i=1;i<4000;i++) large.push({...session,id:`large-${i}`,path:`/mock/large-${i}.jsonl`,
    name:`Worker ${i}`,inRmux:false,parentSessionPath:large[i-1].path});
  large.some = () => { throw Error('Sidebar must use its main-path Set'); };
  large.find = () => { throw Error('Sidebar must use its parent-path Map'); };
  const largeHtml = render(Sidebar,{...sidebarProps,sessions:large});
  const renderedParents = (largeHtml.match(/parent: /g)??[]).length;
  assert.ok(renderedParents > 0 && renderedParents <= 100, 'large folders must render a bounded first page');
  assert.doesNotMatch(largeHtml,/no parent/);
  const selectedHtml = render(Sidebar,{...sidebarProps,sessions:large,
    selectedSessionPath:'/mock/large-3999.jsonl'});
  assert.match(selectedHtml,/parent: Worker 3998 · large-39/);
  const sidebarSource = await readFile(path.join(root,'src/components/Sidebar.tsx'),'utf8');
  assert.match(sidebarSource,/mainPaths\.has\(s\.parentSessionPath\)/);
  assert.match(sidebarSource,/sessionsByPath\.get\(path\)/);
  assert.doesNotMatch(sidebarSource,/sessions\.(some|find)\(/);
  const sessionSource = await readFile(path.join(root,'src-tauri/src/sessions.rs'),'utf8');
  assert.match(sessionSource,/let parent_calls = legacy_parent_calls\(&out, &parent_by_uuid, \|\|/);
  assert.match(sessionSource,/m\.is_subagent && m\.fork\.is_none\(\) && !parents\.contains_key\(&m\.id\)/);
  console.log('PASS indexed/paged 4000-row Sidebar, selected/duplicate/orphan labels + lazy collector wiring');
} finally { await rm(scratch,{recursive:true,force:true}); }

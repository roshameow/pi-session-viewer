import React, { useState } from 'react';
import ReactDOM from 'react-dom/client';
import { Sidebar } from '../components/Sidebar';
import { Thread } from '../components/Thread';
import { useTaskWorkbench } from '../useTaskWorkbench';
import { resolveForkSource, resolveSession } from '../taskLinks';
import type { SessionMeta } from '../types';
import { project, sessions, detailFor, demoClient } from './fixtures';
import '../styles.css';
import './preview.css';

const valid = (path: string) => sessions.some(s => s.path === path);

function Demo() {
  const [selected, setSelected] = useState(sessions[0]);
  const [epoch, setEpoch] = useState(0);
  const [anchor, jump] = useState<string>();
  const [notice, setNotice] = useState('Synthetic sessions · No local files or model connection');
  const unavailable = () => setNotice('Terminal, settings and write operations are available in the desktop app. This preview only displays synthetic sessions.');
  const open = (row: SessionMeta, entryId?: string) => {
    setSelected(row);
    setEpoch(v => v + 1);
    jump(entryId);
  };
  const detail = detailFor(selected);
  const tasks = useTaskWorkbench({ client: demoClient, epoch, sessions, valid, open, jump,
    detail: { ...detail, page: { generation: 'preview' } } });
  const source = selected.fork && resolveForkSource(sessions, selected.fork);
  const parent = selected.parentSessionId && resolveSession(sessions, selected.parentSessionId);
  return <><div className="demo-banner"><strong>Pi Desktop / Preview</strong><span role="status">{notice}</span><a href="https://github.com/roshameow/pi-session-viewer">Source & setup ↗</a></div><div className="app demo-app">
    <Sidebar projects={[project]} sessions={sessions} selectedProject={project.key} selectedSessionPath={selected.path}
      taskPanel={tasks.taskPanel} onTasksChange={tasks.onTasksChange} loadingSessions={false}
      onSelectProject={()=>open(sessions[0])} onSelectSession={open} onRefresh={()=>setNotice('Synthetic preview refreshed.')}
      onOpenTerminal={unavailable} onDeleteSession={unavailable} onDetachFromRmux={unavailable} onKillRmuxSession={unavailable}
      onTransferToRemote={unavailable} onOpenConfig={unavailable} showConfig={false} finishedAt={{}} remoteHosts={[]}
      remoteHost={null} syncing={false} onSwitchSource={unavailable}/>
    <div className="main">
      {tasks.inspector}
      <Thread key={selected.id} detail={detail} liveBlocks={[]} running={false} preview
        pageRequest={{entryId:anchor,filter:anchor ? 'all' : 'default'}}
        onOpenSource={source ? () => open(source, selected.fork?.sourceEntryId ?? undefined) : undefined}
        onOpenParent={parent ? () => open(parent) : undefined}
        parentId={selected.parentSessionId} sourceTitle={source?.name ?? undefined}/>
    </div>
  </div></>;
}
ReactDOM.createRoot(document.getElementById('root')!).render(<React.StrictMode><Demo /></React.StrictMode>);

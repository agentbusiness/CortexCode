/**
 * workbench.sidebar@1 — projects, and under each project its conversations, each with the agents
 * it started under it (agents started elsewhere in a list of their own), with their live
 * state. It reads as a contents page: a project is a numbered chapter with its name in blue and New
 * session at the end of its line; a conversation is an entry with a dotted leader to its time; its
 * agents are chips under it, and rows while it or one of them is the one shown.
 * Everything listed runs in parallel; selecting a row only changes what the
 * other regions show. The projects are this computer's, then the joined CortexCode instances'
 * (`mesh.projects`, identified by `mesh.peers`), each with its description; another computer's
 * name is set in blue
 * and its rows talk to that computer, where the project's sessions, files and memory live. Every
 * conversation and agent row says who does its work: Local, a frontier CLI (Claude Code, Codex), or,
 * in that blue, the computer its model calls run on. Its bar hosts `sidebar.actions@1` (open project, new chat, and any other
 * action dropped in). A notification CortexCode showed only here — because its window was in front,
 * or because macOS did not show it — marks its session's row until the session is opened.
 */

import { Fragment, useLayoutEffect, useMemo, useRef, useState } from 'react';
import {
  Caret,
  ComputerScope,
  ago,
  definePlugin,
  errorMessage,
  useEvent,
  useHost,
  useNow,
  runtimeFor,
  useProjects,
  useQuery,
  useSelection,
  useSessions,
  useShared,
  useSlotState,
  type AgentRecord,
  type Project,
  type Session,
} from '@cortex/sdk';
import { createPortal } from 'react-dom';
import { markCode } from './mark';
import './sidebar.css';

const STATUS_LABEL: Record<string, string> = {
  idle: 'Idle',
  running: 'Running',
  waiting: 'Needs you',
  done: 'Done',
  failed: 'Failed',
  cancelled: 'Stopped',
  working: 'Working',
  verifying: 'Verifying',
  queued: 'Queued',
  blocked: 'Blocked',
  stopped: 'Stopped',
};

/** What a notification mark says, by notification kind (notify@1 `kinds`). */
const NOTICE_LABEL: Record<string, string> = {
  done: 'Finished',
  failed: 'Failed',
  cancelled: 'Stopped',
  approval: 'Needs you',
  blocked: 'Needs you',
  verified: 'Verified',
  verify_failed: 'Checks failed',
  conflict: 'Conflict',
  spawned: 'Started',
  job: 'Job ended',
  swap_failed: 'Swap failed',
  report: 'Report ready',
};
const NOTICE_URGENT = new Set(['failed', 'approval', 'blocked', 'verify_failed', 'conflict', 'swap_failed']);
/** The notify plugin's method for "shown in the CortexCode window instead of macOS". */
const IN_WINDOW = 'window';
const NOTICE_LOOKBACK = 200;

/** A notification item as `notify.history` returns it (the fields the marks read). */
interface NoticeItem {
  id: string;
  notification: { kind: string; title: string; session_id?: string | null };
  ts_ms: number;
  delivery: string;
  method: string;
  activated_ms?: number | null;
}

/** The newest unseen notification shown only inside CortexCode, for one session. */
interface Notice {
  kind: string;
  title: string;
  label: string;
  urgent: boolean;
}

/**
 * The session marks: per session, the newest notification that reached the person only inside
 * CortexCode (`ui` by `window`: the window was in front; `failed`: macOS did not show it) and was
 * not seen yet. cc-notify clears one (`activated_ms`) when its session is opened in the focused
 * window, and says so on `notify.changed`. Without the notify plugin there are no marks.
 */
function noticesBySession(items: NoticeItem[]): Map<string, Notice> {
  const marks = new Map<string, Notice>();
  for (const item of [...items].sort((a, b) => b.ts_ms - a.ts_ms)) {
    const session = item.notification.session_id;
    if (!session || item.activated_ms || marks.has(session)) continue;
    if (!((item.delivery === 'ui' && item.method === IN_WINDOW) || item.delivery === 'failed')) continue;
    const kind = item.notification.kind;
    marks.set(session, { kind, title: item.notification.title, label: NOTICE_LABEL[kind] ?? 'New', urgent: NOTICE_URGENT.has(kind) });
  }
  return marks;
}

function useNotices(): Map<string, Notice> {
  const history = useQuery<NoticeItem[]>(
    'notify.history:marks',
    async (client) => (await client.call<{ items: NoticeItem[] }>('notify.history', { limit: NOTICE_LOOKBACK }))?.items ?? [],
    { topics: ['notify.changed'] },
  );
  return useMemo(() => noticesBySession(history.data ?? []), [history.data]);
}

/** Sessions that need the person's eye or are at work come first (`running`, `working`, `waiting`, `blocked`). */
function activeRank(status: string): number {
  return isActive(status) ? 0 : 1;
}

/** A project's conversations: the active ones first, then the most recently touched. */
export function orderSessions(sessions: readonly Session[]): Session[] {
  return [...sessions].sort((a, b) => activeRank(a.status) - activeRank(b.status) || b.updated_ms - a.updated_ms);
}

/**
 * The projects: one with an active session first, then by their latest activity (the newest
 * session's time, else when the project was opened), so new work is at the top, never the bottom.
 */
export function orderProjects(projects: readonly Project[], sessions: readonly Session[]): Project[] {
  const latest = new Map<string, number>();
  const active = new Set<string>();
  for (const session of sessions) {
    latest.set(session.project_id, Math.max(latest.get(session.project_id) ?? 0, session.updated_ms));
    if (isActive(session.status)) active.add(session.project_id);
  }
  const time = (project: Project) => Math.max(latest.get(project.id) ?? 0, project.created_ms);
  return [...projects].sort((a, b) => Number(active.has(b.id)) - Number(active.has(a.id)) || time(b) - time(a));
}

/** A project of the network as `mesh.projects` answers it (`node` empty: this computer). */
interface NetworkProject {
  id: string;
  name: string;
  description: string;
  created_ms: number;
  node: string;
  computer: string;
  reachable: boolean;
}

/** The peer identity used to keep other Cortex apps out of this sidebar. */
interface MeshPeer {
  member: { node: string };
  card?: { software: string } | null;
}

/** One project in the list: this computer's (`node` null) or a joined computer's. */
interface ProjectRow {
  key: string;
  project: Project;
  node: string | null;
  computer: string | null;
  description: string;
  reachable: boolean;
}

/** This computer's projects in their order, then the joined computers' (newest first). */
export function projectRows(own: readonly Project[], network: readonly NetworkProject[]): ProjectRow[] {
  const described = new Map(network.filter((entry) => !entry.node).map((entry) => [entry.id, entry.description]));
  const rows: ProjectRow[] = own.map((project) => ({ key: project.id, project, node: null, computer: null, description: described.get(project.id) ?? '', reachable: true }));
  const remote = network.filter((entry) => entry.node).sort((a, b) => b.created_ms - a.created_ms);
  for (const entry of remote) {
    rows.push({
      key: `${entry.node}:${entry.id}`,
      project: { id: entry.id, name: entry.name, root: '', created_ms: entry.created_ms } as Project,
      node: entry.node,
      computer: entry.computer,
      description: entry.description,
      reachable: entry.reachable,
    });
  }
  return rows;
}

/** The sidebar talks to this computer; each joined computer's project row to its own computer. */
function SidebarRoot() {
  return (
    <ComputerScope node={null}>
      <Sidebar />
    </ComputerScope>
  );
}

function Sidebar() {
  const host = useHost();
  const projects = useProjects();
  const network = useQuery<NetworkProject[]>(
    'mesh.projects',
    async (c) => (await c.call<{ projects: NetworkProject[] }>('mesh.projects', {}))?.projects ?? [],
    { topics: ['mesh.changed'] },
  );
  const peers = useQuery<{ peers: MeshPeer[] }>(
    'mesh.peers',
    (c) => c.call('mesh.peers', {}),
    { topics: ['mesh.changed'] },
  );
  // Every session once, for the order of the projects (a project with work going on is on top).
  const everything = useQuery<Session[]>(
    'frame.session.list',
    async (c) => {
      const result = await c.call<Session[] | { sessions: Session[] }>('frame.session.list', {});
      return Array.isArray(result) ? result : (result?.sessions ?? []);
    },
    { topics: ['session.changed'] },
  );
  const selection = useSelection();
  const notices = useNotices();
  const [collapsed, setCollapsed] = useSlotState<string[]>('collapsed', []);
  const [scrollTop, setScrollTop] = useSlotState<number>('scrollTop', 0);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const scroller = useRef<HTMLDivElement>(null);
  const restored = useRef(false);

  // Put the list back where it was (after a hot-swap or a restart), once there is a list.
  useLayoutEffect(() => {
    if (restored.current || !scroller.current || !projects.data) return;
    scroller.current.scrollTop = scrollTop;
    restored.current = true;
  }, [projects.data, scrollTop]);

  const newChat = async (row: ProjectRow) => {
    const projectId = row.project.id;
    setError(null);
    setBusy(`new:${row.key}`);
    try {
      const session = await runtimeFor(row.node).client.call<Session>('frame.session.create', { project_id: projectId, kind: 'chat', title: '' });
      setCollapsed((current) => current.filter((key) => key !== row.key));
      selection.select(projectId, session.id, row.node);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  // Deleting: the frame deletes the conversation (and the ones started from it) or the project with
  // all of its conversations; each plugin drops its own data about them. The folder stays on disk.
  const deleteSession = async (row: ProjectRow, sessionId: string) => {
    setError(null);
    try {
      await runtimeFor(row.node).client.call('frame.session.delete', { id: sessionId });
      if (selection.sessionId === sessionId) selection.select(row.project.id, null, row.node);
      await everything.refresh();
    } catch (cause) {
      setError(errorMessage(cause));
      throw cause;
    }
  };
  // Stopping an agent: its run ends and its task is cancelled (`agents.stop`); what it changed stays.
  const stopAgent = async (row: ProjectRow, agent: string) => {
    setError(null);
    try {
      await runtimeFor(row.node).client.call('agents.stop', { project_id: row.project.id, agent });
      await everything.refresh();
    } catch (cause) {
      setError(errorMessage(cause));
      throw cause;
    }
  };
  const deleteProject = async (row: ProjectRow) => {
    setError(null);
    try {
      await runtimeFor(row.node).client.call('frame.project.delete', { id: row.project.id });
      if (isSelected(row)) selection.select(null, null, null);
      await Promise.all([projects.refresh(), everything.refresh(), network.refresh()]);
    } catch (cause) {
      setError(errorMessage(cause));
      throw cause;
    }
  };
  // Deleted elsewhere (another window, a plugin): the lists follow.
  useEvent('project.deleted', () => void projects.refresh());
  useEvent('session.deleted', () => void everything.refresh());

  const [strip, setStrip] = useShared<boolean>('layout.sidebarCollapsed', false);
  const list = useMemo(
    () => {
      const codeNodes = new Set((peers.data?.peers ?? []).filter((peer) => peer.card?.software === 'cortexcode').map((peer) => peer.member.node));
      // A remote project waits for its owner's card to identify it as CortexCode.
      const visible = (network.data ?? []).filter((entry) => !entry.node || codeNodes.has(entry.node));
      return projectRows(orderProjects(projects.data ?? [], everything.data ?? []), visible);
    },
    [projects.data, everything.data, network.data, peers.data],
  );
  /** A row is selected when both the project and its computer are. */
  function isSelected(row: ProjectRow): boolean {
    return selection.projectId === row.project.id && (selection.node ?? null) === row.node;
  }
  if (strip) {
    return (
      <Strip
        rows={list.filter((row) => row.reachable)}
        notices={notices}
        isSelected={isSelected}
        selectedSession={selection.sessionId}
        onSelect={(row, sessionId) => selection.select(row.project.id, sessionId, row.node)}
        onExpand={(row) => {
          if (row) {
            setCollapsed((current) => current.filter((key) => key !== row.key));
            if (!isSelected(row)) selection.select(row.project.id, null, row.node);
          }
          restored.current = false;
          setStrip(false);
        }}
      />
    );
  }
  return (
    <div className="cx-sidebar" data-build={__CORTEX_BUILD__} data-mode="open">
      <div className="bar cx-sidebar-actions">
        <host.Slots name="sidebar.actions@1" className="cx-action" />
      </div>
      {error && <p className="inline-error" role="alert">{error}</p>}
      <ModelActivity />
      <div className="cx-sidebar-scroll" ref={scroller} onScroll={(event) => setScrollTop(event.currentTarget.scrollTop)}>
        {projects.error && !projects.data && <p className="hint cx-pad">The frame did not list the projects: {projects.error}</p>}
        {projects.data && list.length === 0 && (
          <div className="cx-pad">
            <p className="empty-line cx-flush">No project yet. Open a folder: CortexCode indexes it into the code graph, and conversations and agents work inside it.</p>
          </div>
        )}
        {list.map((row, index) => row.reachable ? (
          <ComputerScope key={row.key} node={row.node}>
            <ProjectBlock
              row={row}
              index={index}
              notices={row.node ? NO_NOTICES : notices}
              open={!collapsed.includes(row.key)}
              onToggle={() => setCollapsed((current) => (current.includes(row.key) ? current.filter((key) => key !== row.key) : [...current, row.key]))}
              selected={isSelected(row)}
              selectedSession={isSelected(row) ? selection.sessionId : null}
              onSelect={(sessionId) => selection.select(row.project.id, sessionId, row.node)}
              onNewChat={() => void newChat(row)}
              creating={busy === `new:${row.key}`}
              onDeleteSession={(sessionId) => deleteSession(row, sessionId)}
              onStopAgent={(agent) => stopAgent(row, agent)}
              onDelete={() => deleteProject(row)}
            />
          </ComputerScope>
        ) : <AwayProject key={row.key} row={row} index={index} />)}
      </div>
      <div className="cx-sidebar-foot">
        <button type="button" className="detent cx-sidebar-fold" data-action="collapse-sidebar" aria-label="Fold the sidebar"
          title="Fold the sidebar to a strip of marks; the conversation takes the width" onClick={() => setStrip(true)}>
          <Caret dir="left" />
        </button>
      </div>
    </div>
  );
}

const NO_NOTICES = new Map<string, Notice>();

/** A joined computer's project while that computer is away: greyed, nothing to open. */
function AwayProject({ row, index }: { row: ProjectRow; index: number }) {
  return (
    <section className="cx-proj cx-proj-remote cx-proj-away" data-project={row.project.id} data-node={row.node ?? undefined}
      title={`${row.computer} is not reachable now; its projects open again when it is back`}>
      <div className="cx-proj-h">
        <span className="cx-proj-toggle cx-proj-fold"><Caret dir="right" className="cx-caret" /></span>
        <span className="cx-proj-no" aria-hidden="true">{ordinal(index)}</span>
        <span className="cx-proj-toggle"><span className="cx-proj-name">{row.project.name}</span></span>
      </div>
      <ProjectAbout row={row} away />
    </section>
  );
}

/** A project's place in the list, set before its name like a chapter's number: 01, 02. */
function ordinal(index: number): string {
  return String(index + 1).padStart(2, '0');
}

/** Under the name: the computer it lives on (another one's), then its description. */
function ProjectAbout({ row, away = false }: { row: ProjectRow; away?: boolean }) {
  if (!row.computer && !row.description) return null;
  const host = row.computer ? (away ? `${row.computer}, not reachable` : row.computer) : null;
  return (
    <p className="cx-proj-about" title={[host, row.description].filter(Boolean).join(' — ')}>
      {host && <span className="cx-proj-host">{host}</span>}
      {host && row.description && <span className="cx-proj-sep"> · </span>}
      {row.description}
    </p>
  );
}

/**
 * The sidebar folded to a rail of marks: New chat at the top, then per project (a hairline apart)
 * one compact mark per conversation and agent: a short code from its own title (an agent's: @ and
 * its name) with its state as a dot in the corner; the tooltip gives the full name, the project and
 * the state. A mark opens its conversation. Show, at the foot where the open sidebar has Fold,
 * opens the sidebar again.
 */
function Strip({ rows, notices, isSelected, selectedSession, onSelect, onExpand }: {
  rows: ProjectRow[];
  notices: Map<string, Notice>;
  isSelected: (row: ProjectRow) => boolean;
  selectedSession: string | null;
  onSelect: (row: ProjectRow, sessionId: string | null) => void;
  onExpand: (row: ProjectRow | null) => void;
}) {
  const host = useHost();
  return (
    <div className="cx-sidebar cx-strip" data-build={__CORTEX_BUILD__} data-mode="strip">
      <host.Slots name="sidebar.actions@1" className="cx-strip-action" props={{ compact: true }} />
      <ModelActivity compact />
      <div className="cx-strip-scroll">
        {rows.map((row) => (
          <ComputerScope key={row.key} node={row.node}>
            <StripProject project={row.project} remote={Boolean(row.node)} notices={row.node ? NO_NOTICES : notices} selected={isSelected(row)}
              selectedSession={isSelected(row) ? selectedSession : null} onSelect={(sessionId) => onSelect(row, sessionId)} />
          </ComputerScope>
        ))}
      </div>
      <div className="cx-sidebar-foot cx-strip-foot">
        <button type="button" className="detent cx-sidebar-fold" data-action="expand-sidebar" aria-label="Show the sidebar"
          title="Show the sidebar" onClick={() => onExpand(null)}>
          <Caret dir="right" />
        </button>
      </div>
    </div>
  );
}

function StripProject({ project, remote, notices, selected, selectedSession, onSelect }: {
  project: Project;
  remote: boolean;
  notices: Map<string, Notice>;
  selected: boolean;
  selectedSession: string | null;
  onSelect: (sessionId: string) => void;
}) {
  const sessions = useSessions(project.id);
  const agents = useQuery<AgentRecord[]>(
    `agents.list:${project.id}`,
    async (client) => (await client.call<{ agents: AgentRecord[] }>('agents.list', { project_id: project.id }))?.agents ?? [],
    { topics: ['agents.changed'] },
  );
  const waiting = useWaiting(project.id);
  const all = sessions.data ?? [];
  const chats = orderSessions(all.filter((session) => session.kind !== 'agent'));
  const agentRows = mergeAgents(agents.data ?? [], all.filter((session) => session.kind === 'agent'), waiting);
  return (
    <section className={`cx-strip-project${selected ? ' on' : ''}${remote ? ' cx-strip-remote' : ''}`} data-strip-project-block={project.id} aria-label={project.name}>
      {chats.map((session) => {
        const title = session.title.trim() || 'New conversation';
        const notice = selectedSession === session.id ? undefined : notices.get(session.id);
        const state = notice ? `${STATUS_LABEL[session.status] ?? session.status}; ${notice.label}: ${notice.title}` : STATUS_LABEL[session.status] ?? session.status;
        return (
          <button key={session.id} type="button" className={`cx-strip-mark cx-strip-session${selectedSession === session.id ? ' sel' : ''}${needsYou(session.status) ? ' cx-attn' : ''}${notice ? ' cx-notice' : ''}`}
            data-strip-session={session.id} data-status={session.status} data-notice={notice?.kind} aria-label={`${title}, ${state}`}
            aria-current={selectedSession === session.id ? 'true' : undefined} title={`${title} · ${project.name} — ${state}`} onClick={() => onSelect(session.id)}>
            <span className="cx-strip-code">{markCode(title)}</span>
            <StatePip status={session.status} />
          </button>
        );
      })}
      {agentRows.map((row) => {
        const notice = row.sessionId && selectedSession !== row.sessionId ? notices.get(row.sessionId) : undefined;
        const state = `${notice ? `${agentLabel(row.status)}; ${notice.label}: ${notice.title}` : agentLabel(row.status)}; ${workerLabel(row.worker)}`;
        return (
          <button key={row.sessionId ?? row.name} type="button" className={`cx-strip-mark cx-strip-agent${row.sessionId && selectedSession === row.sessionId ? ' sel' : ''}${notice ? ' cx-notice' : ''}`}
            data-strip-agent={row.name} data-worker={row.worker} data-status={row.status} data-notice={notice?.kind} disabled={!row.sessionId} aria-label={`@${row.name}, ${state}`}
            title={`@${row.name}${row.title ? ` · ${row.title}` : ''} · ${project.name} — ${state}`} onClick={() => row.sessionId && onSelect(row.sessionId)}>
            <span className="cx-strip-code"><span className="cx-strip-at">@</span>{markCode(row.name).slice(0, 2)}</span>
            <StatePip status={row.status} />
          </button>
        );
      })}
    </section>
  );
}

function ProjectBlock({ row, index, notices, open, onToggle, selected, selectedSession, onSelect, onNewChat, creating, onDeleteSession, onStopAgent, onDelete }: {
  row: ProjectRow;
  /** Its place in the list of projects, from 0. */
  index: number;
  notices: Map<string, Notice>;
  open: boolean;
  onToggle: () => void;
  selected: boolean;
  selectedSession: string | null;
  onSelect: (sessionId: string | null) => void;
  onNewChat: () => void;
  creating: boolean;
  onDeleteSession: (sessionId: string) => Promise<void>;
  onStopAgent: (agent: string) => Promise<void>;
  onDelete: () => Promise<void>;
}) {
  const { project } = row;
  const sessions = useSessions(project.id);
  useEvent('session.deleted', (_topic, data) => {
    if ((data as { project_id?: string } | null)?.project_id === project.id) void sessions.refresh();
  });
  const agents = useQuery<AgentRecord[]>(
    `agents.list:${project.id}`,
    async (client) => {
      const result = await client.call<{ agents: AgentRecord[] }>('agents.list', { project_id: project.id });
      return result?.agents ?? [];
    },
    { topics: ['agents.changed'], when: (_topic, data) => !data || (data as { project_id?: string }).project_id === undefined || (data as { project_id?: string }).project_id === project.id },
  );
  const all = sessions.data ?? [];
  const chats = orderSessions(all.filter((session) => session.kind !== 'agent'));
  const agentSessions = all.filter((session) => session.kind === 'agent');
  const records = agents.data ?? [];
  const running = all.filter((session) => session.status === 'running').length;
  const now = useNow(30_000, true);
  const isSelected = selected;
  const where = row.computer ? `on ${row.computer}` : project.root;

  // An agent is one row: its record (status, task) joined with its session, by name.
  const waiting = useWaiting(project.id);
  const agentRows = mergeAgents(records, agentSessions, waiting);
  // The sessions the model answers at this moment: of the agents at work, these hold its slots.
  const served = useServed();
  // Agents whose model calls run on another computer (`mesh.status` placed): their role in blue.
  const mesh = useQuery<{ placed?: Array<{ session_id: string; name: string }> }>('mesh.status', (c) => c.call('mesh.status', {}), { topics: ['mesh.changed'] });
  const away = new Map((row.node ? [] : mesh.data?.placed ?? []).map((placed) => [placed.session_id, placed.name]));
  // Each agent sits under the conversation its work comes from: the one that started it, or, for
  // an agent another agent started, the conversation at the top of that chain. Only an agent with
  // no such conversation (none recorded, or deleted since) goes to the list below.
  const chatIds = new Set(chats.map((session) => session.id));
  const parentOf = new Map(all.map((session) => [session.id, session.parent ?? null]));
  const agentsOf = new Map<string, AgentRow[]>();
  const looseAgents: AgentRow[] = [];
  for (const agentRow of agentRows) {
    const lead = conversationOf(agentRow.parent, parentOf, chatIds);
    if (lead) agentsOf.set(lead, [...(agentsOf.get(lead) ?? []), agentRow]);
    else looseAgents.push(agentRow);
  }

  // Folding hides history. Keep every active conversation and agent directly accessible.
  const visibleAgents = (rows: AgentRow[]) => open ? rows : rows.filter((agent) => isActive(agent.status));
  const visibleLooseAgents = visibleAgents(looseAgents);
  const visibleChats = open ? chats : chats.filter((chat) => isActive(sessionState(chat, agentsOf.get(chat.id) ?? NO_AGENTS).status));

  const agentItem = (agentRow: AgentRow) => {
    const notice = agentRow.sessionId && selectedSession !== agentRow.sessionId ? notices.get(agentRow.sessionId) : undefined;
    return (
      <li key={agentRow.sessionId ?? agentRow.name} className={['cx-row', agentRow.sessionId && selectedSession === agentRow.sessionId ? 'sel' : '', notice ? 'cx-notice' : ''].filter(Boolean).join(' ') || undefined}
        data-agent={agentRow.name} data-status={agentRow.status} data-notice={notice?.kind}>
        <button type="button" disabled={!agentRow.sessionId} onClick={() => agentRow.sessionId && onSelect(agentRow.sessionId)}
          title={agentRow.sessionId ? `Show @${agentRow.name}'s session${notice ? ` — ${notice.title}` : ''}` : `@${agentRow.name} has no session yet`}>
          <StatePip status={agentRow.status} />
          <div className="cx-body">
            <div className="cx-line">
              <span className="t"><span className="cx-at">@{agentRow.name}</span>{agentRow.title ? <span className="cx-task"> {agentRow.title}</span> : null}</span>
              <span className="grow" />
              {agentRow.updated ? <span className="ap faint cx-when">{ago(agentRow.updated, now)}</span> : null}
            </div>
            <div className="r">
              {agentRow.status === 'working' && agentRow.sessionId && served.has(agentRow.sessionId)
                ? <span className="ap origin" data-served="true" title="The model is answering it now: it holds one of the model's slots">On model</span>
                : <span className={`ap${agentTone(agentRow.status)}`} title={agentRow.status === 'working' ? 'At work, between model calls: running a tool or waiting for a free slot' : undefined}>{agentLabel(agentRow.status)}</span>}
              <WorkerTag worker={agentRow.worker} away={agentRow.sessionId ? away.get(agentRow.sessionId) : undefined} />
              {agentRow.role && <span className="ap faint">{agentRow.role}</span>}
              {notice && <NoticeTag notice={notice} />}
            </div>
          </div>
        </button>
        {agentRow.canStop && <DeleteButton what="agent" verb="Stop" detail="its run ends and its task is cancelled; what it changed stays in the files"
          onDelete={async () => {
            await onStopAgent(agentRow.name);
            await Promise.all([agents.refresh(), sessions.refresh()]);
          }} />}
      </li>
    );
  };

  // Folded under its conversation, an agent is a chip: its state dot and its name; the task and
  // the state are in the tooltip. A click opens its session, which unfolds the conversation's agents.
  const agentChip = (agentRow: AgentRow) => {
    const notice = agentRow.sessionId ? notices.get(agentRow.sessionId) : undefined;
    const state = `${agentLabel(agentRow.status)}; ${workerLabel(agentRow.worker)}`;
    return (
      <button key={agentRow.sessionId ?? agentRow.name} type="button" className={`cx-chip${notice ? ' cx-notice' : ''}`} data-chip-agent={agentRow.name} data-status={agentRow.status} data-notice={notice?.kind}
        disabled={!agentRow.sessionId} onClick={() => agentRow.sessionId && onSelect(agentRow.sessionId)} aria-label={`@${agentRow.name}, ${state}`}
        title={`@${agentRow.name}${agentRow.title ? ` · ${agentRow.title}` : ''} — ${notice ? `${notice.label}: ${notice.title}` : state}`}>
        <StatePip status={agentRow.status} />
        <span className="cx-chip-name">@{agentRow.name}</span>
      </button>
    );
  };

  return (
    <section className={`cx-proj${isSelected ? ' on' : ''}${row.node ? ' cx-proj-remote' : ''}`} data-project={project.id} data-node={row.node ?? undefined}>
      <div className="cx-proj-h">
        <button type="button" className="cx-proj-toggle cx-proj-fold" aria-expanded={open} onClick={onToggle} aria-label={`${open ? 'Fold' : 'Unfold'} ${project.name}`} title={open ? 'Fold this project' : 'Unfold this project'}>
          <Caret dir={open ? 'down' : 'right'} className="cx-caret" />
        </button>
        <span className="cx-proj-no" aria-hidden="true">{ordinal(index)}</span>
        <button type="button" className="cx-proj-toggle cx-proj-open" onClick={() => onSelect(null)} aria-pressed={isSelected && !selectedSession}
          title={`${where} — show this project without a conversation`}>
          <span className="cx-proj-name">{project.name}</span>
        </button>
        <span className="grow" />
        {running > 0 && <span className="cx-run-badge" title={`${running} running`} aria-label={`${running} running`}>{running}</span>}
        <button type="button" className="cx-proj-new" data-action="new-session" onClick={onNewChat} disabled={creating} title={`Start a new session in ${project.name}`}>
          {creating ? 'Starting…' : '+ New'}
        </button>
        <DeleteButton what="project" detail="its conversations, agents, code graph and caches go; the folder stays on disk"
          confirm={{
            title: `Delete ${project.name}?`,
            body: row.computer
              ? `Its conversations, agents, code graph and caches are deleted from CortexCode on ${row.computer}. The folder stays on its disk.`
              : `Its conversations, agents, code graph and caches are deleted from CortexCode. The folder stays on disk: ${project.root}`,
            action: 'Delete project',
          }}
          onDelete={onDelete} />
      </div>
      <ProjectAbout row={row} />
      {(open || visibleChats.length > 0 || visibleLooseAgents.length > 0) && (
        <>
          <ul className="lst cx-sessions" aria-label={`Conversations in ${project.name}`}>
            {visibleChats.map((session) => {
              const own = visibleAgents(agentsOf.get(session.id) ?? NO_AGENTS);
              // Active agents show their task and state even when another conversation is selected.
              const unfolded = own.some((agent) => isActive(agent.status)) || (own.length > 0 && selectedSession !== null
                && (selectedSession === session.id || own.some((agentRow) => agentRow.sessionId === selectedSession)));
              const label = `Agents started by ${session.title.trim() || 'this conversation'}`;
              return (
                <Fragment key={session.id}>
                  <SessionRow session={session} now={now} away={away.get(session.id)} agents={own} unfolded={unfolded} notice={selectedSession === session.id ? undefined : notices.get(session.id)}
                    selected={selectedSession === session.id} onSelect={() => onSelect(session.id)}
                    onDelete={async () => {
                      await onDeleteSession(session.id);
                      await sessions.refresh();
                    }} />
                  {own.length > 0 && (
                    <li className={`cx-children${unfolded ? ' cx-unfolded' : ''}`} data-children-of={session.id}>
                      {unfolded ? (
                        <ul className="lst cx-agents cx-nested" aria-label={label}>
                          {own.map(agentItem)}
                        </ul>
                      ) : (
                        <div className="cx-chips" role="group" aria-label={label}>
                          <span className="ap faint cx-chips-label">Agents</span>
                          {own.map(agentChip)}
                        </div>
                      )}
                    </li>
                  )}
                </Fragment>
              );
            })}
          </ul>
          {visibleLooseAgents.length > 0 && (
            <>
              <div className="cx-sub">
                <span className="ap faint" title="Agents whose conversation is not in this list">Agents without a conversation</span>
              </div>
              <ul className="lst cx-agents" aria-label={`Agents without a conversation in ${project.name}`}>
                {visibleLooseAgents.map(agentItem)}
              </ul>
            </>
          )}
        </>
      )}
    </section>
  );
}

const NO_AGENTS: AgentRow[] = [];

/**
 * What a conversation's row says. Its own state while it works or waits for the person; once its
 * own turn is over, its agents' state while any of them still works or waits for a place, so a
 * conversation whose agents work never reads as finished.
 */
function sessionState(session: Session, agents: AgentRow[]): { status: string; label: string } {
  const own = { status: session.status, label: STATUS_LABEL[session.status] ?? session.status };
  if (isActive(session.status)) return own;
  const working = agents.filter((agentRow) => agentRow.status !== 'queued' && isActive(agentRow.status)).length;
  if (working > 0) return { status: 'working', label: working === 1 ? '1 agent working' : `${working} agents working` };
  const queued = agents.filter((agentRow) => agentRow.status === 'queued').length;
  if (queued > 0) return { status: 'queued', label: queued === 1 ? '1 agent queued' : `${queued} agents queued` };
  return own;
}

function SessionRow({ session, selected, onSelect, onDelete, now, notice, away, agents, unfolded }: {
  session: Session;
  /** The agents listed under it. */
  agents: AgentRow[];
  /** Its agents are shown as rows under it (it, or one of them, is the one shown). */
  unfolded: boolean;
  /** The computer its model calls run on, when not this one. */
  away?: string;
  selected: boolean;
  onSelect: () => void;
  onDelete: () => Promise<void>;
  now: number;
  notice?: Notice;
}) {
  const title = session.title.trim() || 'New conversation';
  const state = sessionState(session, agents);
  return (
    <li className={['cx-row', selected ? 'sel' : '', agents.length > 0 ? 'cx-has-agents' : '', unfolded ? 'cx-unfolded' : '', needsYou(session.status) ? 'cx-attn' : '', notice ? 'cx-notice' : ''].filter(Boolean).join(' ')}
      data-session={session.id} data-status={session.status} data-notice={notice?.kind}>
      <button type="button" onClick={onSelect} aria-current={selected ? 'true' : undefined} title={notice ? notice.title : undefined}>
        <StatePip status={state.status} />
        <div className="cx-body">
          <div className="cx-line">
            <span className="t">{title}</span>
            <span className="cx-dots" aria-hidden="true" />
            <span className="ap faint cx-when">{ago(session.updated_ms, now)}</span>
          </div>
          <div className="r">
            <span className={`ap${statusTone(state.status)}`}>{state.label}</span>
            <WorkerTag worker="local" away={away} />
            {agents.length > 0 && !state.label.includes('agent') && <span className="ap faint">{agents.length === 1 ? '1 agent' : `${agents.length} agents`}</span>}
            {notice && <NoticeTag notice={notice} />}
          </div>
        </div>
      </button>
      <DeleteButton what="chat" detail="the conversation and its history go; this cannot be undone"
        confirm={{ title: 'Delete this chat?', body: `“${title}” and its history are deleted. This cannot be undone.`, action: 'Delete chat' }}
        onDelete={onDelete} />
    </li>
  );
}

/** What a delete asks before it goes ahead (a project: it takes all of its conversations). */
interface Confirm {
  title: string;
  body: string;
  action: string;
  /** What the confirm button says while it runs (default "Deleting…"). */
  busy?: string;
}

/** An × shown on hover; destructive actions supply a confirmation, Stop runs on the click. */
function DeleteButton({ what, verb = 'Delete', detail, confirm, onDelete }: { what: string; verb?: string; detail: string; confirm?: Confirm; onDelete: () => Promise<void> }) {
  const [busy, setBusy] = useState(false);
  const [asking, setAsking] = useState(false);
  const run = async () => {
    setBusy(true);
    try {
      await onDelete();
    } catch {
      // The sidebar shows the error.
    } finally {
      setBusy(false);
      setAsking(false);
    }
  };
  return (
    <>
      <button type="button" className="cx-del" data-action={`${verb.toLowerCase()}-${what}`} aria-label={`${verb} ${what}`} title={`${verb} this ${what}: ${detail}`} disabled={busy}
        onClick={(event) => {
          event.stopPropagation();
          if (confirm) setAsking(true);
          else void run();
        }}>
        ×
      </button>
      {asking && confirm && <ConfirmDialog confirm={confirm} busy={busy} onConfirm={() => void run()} onCancel={() => setAsking(false)} />}
    </>
  );
}

/** The theme's modal: a question, what it does, and the two answers (Escape cancels). */
function ConfirmDialog({ confirm, busy, onConfirm, onCancel }: { confirm: Confirm; busy: boolean; onConfirm: () => void; onCancel: () => void }) {
  const confirmButton = useRef<HTMLButtonElement>(null);
  useLayoutEffect(() => confirmButton.current?.focus(), []);
  // Over the whole window, inside the theme's scope (a list row or a scrolled column would clip it).
  return createPortal(
    <div className="modal-backdrop" role="presentation" onClick={(event) => event.target === event.currentTarget && !busy && onCancel()}
      onKeyDown={(event) => event.key === 'Escape' && !busy && onCancel()}>
      <div className="modal-card cx-confirm" role="alertdialog" aria-modal="true" aria-labelledby="cx-confirm-title" aria-describedby="cx-confirm-body">
        <h2 id="cx-confirm-title" className="cx-confirm-title">{confirm.title}</h2>
        <p id="cx-confirm-body" className="cx-confirm-body">{confirm.body}</p>
        <div className="modal-actions cx-confirm-actions">
          <button type="button" className="detent" disabled={busy} onClick={onCancel}>Cancel</button>
          <button type="button" className="detent warn" ref={confirmButton} disabled={busy} onClick={onConfirm}>{busy ? confirm.busy ?? 'Deleting…' : confirm.action}</button>
        </div>
      </div>
    </div>,
    document.getElementById('cc') ?? document.body,
  );
}

/** The mark of a notification that is waiting for the person on this row. */
function NoticeTag({ notice }: { notice: Notice }) {
  return <span className={`ap cx-notice-tag ${notice.urgent ? 'live' : 'origin'}`} data-notice-tag={notice.kind}>{notice.label}</span>;
}

function StatePip({ status }: { status: string }) {
  return <span className={`cx-pip cx-pip-${status}`} aria-hidden />;
}

/** Stopped and finished agents leave the list; failed ones stay so the person sees them. */
function leavesList(status: string): boolean {
  return status === 'stopped' || status === 'cancelled' || status === 'done';
}

function isActive(status: string): boolean {
  return status === 'running' || status === 'working' || status === 'queued' || status === 'verifying' || needsYou(status);
}

/**
 * An agent's state as the person reads it. An agent never asks the person: its questions and its
 * blockers go to the conversation that leads it, which decides on them by itself. So no agent row
 * says "Needs you" or carries the attention mark; only a conversation of the person's does, when
 * it waits for them (an approval, a question to them).
 */
const AGENT_STATUS_LABEL: Record<string, string> = { waiting: 'Asked lead', blocked: 'Lead decides' };

function agentLabel(status: string): string {
  return AGENT_STATUS_LABEL[status] ?? STATUS_LABEL[status] ?? status;
}

function agentTone(status: string): string {
  if (status === 'failed') return ' live';
  if (['running', 'working', 'waiting', 'blocked', 'verifying'].includes(status)) return ' origin';
  return ' faint';
}

/** Waiting (an ask-mode call to allow) and blocked need the person; rubric is spent on them. */
function needsYou(status: string): boolean {
  return status === 'waiting' || status === 'blocked';
}

/** Rubric for what needs the person, counter for work in progress, faint for the rest. */
function statusTone(status: string): string {
  if (needsYou(status)) return ' live';
  if (status === 'running' || status === 'working') return ' origin';
  if (status === 'failed') return ' live';
  return ' faint';
}

interface AgentRow {
  name: string;
  canStop: boolean;
  status: string;
  /** Who does its work (`agents.agent.worker`): `local`, `claude` or `openai`. */
  worker: string;
  role: string | null;
  sessionId: string | null;
  title: string | null;
  updated: number;
  /** The session that started it (its session's parent): a conversation, or another agent's session. */
  parent: string | null;
}

/**
 * The agents waiting for a place to run in this project (`agents.scheduler`, `detail.waiting`).
 * An agent's record says `working` from the moment it is made; only the scheduler knows that it
 * has not started.
 */
function useWaiting(projectId: string): Set<string> {
  const scheduler = useQuery<{ detail?: { waiting?: Array<{ project_id: string; name: string }> } }>('agents.scheduler', (c) => c.call('agents.scheduler', {}), { topics: ['agents.changed'] });
  return new Set((scheduler.data?.detail?.waiting ?? []).filter((entry) => entry.project_id === projectId).map((entry) => entry.name));
}

/**
 * The sessions the model answers now: the keys of its busy slots (`model.slots`; a session's model
 * calls are keyed by its id). Read again when a request is queued, starts or ends.
 */
function useModelSlots() {
  return useQuery<{ slots?: Array<{ busy: boolean; cache_key?: string | null }>; queued?: number }>('model.slots', (c) => c.call('model.slots', {}), {
    topics: ['model.progress'],
    when: (_topic, data) => {
      const event = data as { phase?: string; prefill_done?: number } | null;
      return !!event && (event.phase === 'queued' || event.phase === 'done' || (event.phase === 'prefill' && (event.prefill_done ?? 0) === 0));
    },
  });
}

function ModelActivity({ compact = false }: { compact?: boolean }) {
  const slots = useModelSlots();
  const busy = slots.data?.slots?.filter((slot) => slot.busy) ?? [];
  const queued = slots.data?.queued ?? 0;
  if (!busy.length && !queued) return null;
  const details = [busy.length ? `${busy.length} running` : '', queued ? `${queued} queued` : ''].filter(Boolean).join(', ');
  const triaging = busy.some((slot) => slot.cache_key === 'security-filter');
  const compactLabel = busy.length ? `Model ${busy.length}` : `Queue ${queued}`;
  const label = `Local model · ${details}${triaging ? ' · Security triage' : ''}`;
  return <div className="ap origin cx-model-activity" aria-label={label} title={label}>{compact ? compactLabel : label}</div>;
}

function useServed(): Set<string> {
  const slots = useModelSlots();
  return new Set((slots.data?.slots ?? []).filter((slot) => slot.busy && slot.cache_key).map((slot) => slot.cache_key as string));
}

/** The listed conversation at the top of an agent's chain of starters, if there is one. */
function conversationOf(parent: string | null, parentOf: Map<string, string | null>, chatIds: Set<string>): string | null {
  const seen = new Set<string>();
  for (let id = parent; id && !seen.has(id); id = parentOf.get(id) ?? null) {
    if (chatIds.has(id)) return id;
    seen.add(id);
  }
  return null;
}

/** Who does a session's or an agent's work, as a short tag: the local model or a frontier CLI. */
const WORKER_LABEL: Record<string, string> = { local: 'Local', claude: 'Claude Code', openai: 'Codex' };

function workerLabel(worker: string): string {
  return WORKER_LABEL[worker] ?? worker;
}

/** A tag saying who does the work: the local model (blue with the computer's name when its model
 * calls run on another computer) or a frontier CLI. */
function WorkerTag({ worker, away }: { worker: string; away?: string }) {
  if (worker === 'local' && away) return <span className="ap cx-worker cx-away" data-worker="local" title={`The local model, on ${away}`}>{away}</span>;
  const label = workerLabel(worker);
  return <span className={`ap cx-worker${worker === 'local' ? ' faint' : ' cx-frontier'}`} data-worker={worker} title={worker === 'local' ? 'Runs on the local model' : `Runs on ${label}`}>{label}</span>;
}

/**
 * One state per agent, in one vocabulary: `queued` (made, waiting for a place), `working` (its
 * run goes), then what its record says. A session's own `running` is never shown for an agent.
 */
function mergeAgents(records: AgentRecord[], sessions: Session[], waiting: Set<string>): AgentRow[] {
  const rows = new Map<string, AgentRow>();
  const otherActiveSessions: AgentRow[] = [];
  for (const record of records) {
    rows.set(record.name, {
      name: record.name,
      canStop: true,
      status: record.status === 'working' && waiting.has(record.name) ? 'queued' : record.status,
      worker: (record as AgentRecord & { worker?: string }).worker || 'local',
      role: record.role,
      sessionId: record.session_id ?? null,
      title: record.task_id ?? null,
      updated: record.updated_ms,
      parent: null,
    });
  }
  for (const session of orderSessions(sessions)) {
    const name = session.agent ?? session.title;
    const existing = rows.get(name);
    if (existing) {
      // A name can be reused. A still-active older session opens by ID, but stopping
      // by name here would stop the current agent instead.
      if (existing.sessionId && existing.sessionId !== session.id) {
        if (isActive(session.status)) otherActiveSessions.push(rowFromSession(session, name));
        continue;
      }
      existing.sessionId = existing.sessionId ?? session.id;
      existing.title = session.title || existing.title;
      existing.parent = session.parent ?? existing.parent;
      if (isActive(session.status) && !isActive(existing.status)) existing.status = session.status === 'running' ? 'working' : session.status;
      if (session.status === 'cancelled' && existing.status !== 'done') existing.status = 'stopped';
      existing.updated = Math.max(existing.updated, session.updated_ms);
    } else {
      rows.set(name, rowFromSession(session, name));
    }
  }
  return [...rows.values(), ...otherActiveSessions].filter((row) => !leavesList(row.status)).sort((a, b) => Number(isActive(b.status)) - Number(isActive(a.status)) || b.updated - a.updated);
}

function rowFromSession(session: Session, name: string): AgentRow {
  return {
    name, canStop: false, status: session.status === 'running' ? 'working' : session.status,
    worker: 'local', role: null, sessionId: session.id, title: session.title || null,
    updated: session.updated_ms, parent: session.parent ?? null,
  };
}

export default definePlugin({ slot: 'workbench.sidebar@1', component: SidebarRoot });

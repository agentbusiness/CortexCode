/**
 * The Stage: the right pane over the whole window (`layout.stage`), the sidebar and the
 * conversation folded away. The conversation stays as a slim bar at the foot ("Tell Cortex what to
 * change"); it opens upward into the conversation itself (the chat's own slot, the same instance,
 * moved and never mounted again) to show what is running. Esc, or Leave full window, goes back;
 * Full screen puts the Stage into the system's full screen as well.
 *
 * The bar sends a message the way the composer does: a turn, or a steer of the run that is going;
 * an agent's session is steered through the agents plugin.
 */

import { useEffect, useRef, useState } from 'react';
import {
  errorMessage,
  flowMethod,
  kinds,
  setShared,
  useClient,
  useQuery,
  useSelection,
  useShared,
  type Client,
  type FlowState,
  type JournalPatch,
  type Selection,
  type Session,
  type ShellBridge,
} from '@cortex/sdk';

/** The conversation a message goes to: the open one, or a new one in the project. */
async function sessionFor(client: Client, selection: Selection): Promise<Session> {
  if (selection.session) return selection.session;
  if (selection.sessionId) return client.call<Session>('frame.session.get', { id: selection.sessionId });
  if (!selection.projectId) throw new Error('Open a project first.');
  const created = await client.call<Session>('frame.session.create', { project_id: selection.projectId, kind: 'chat', title: '', flow: 'coding' });
  selection.select(selection.projectId, created.id);
  return created;
}

async function say(client: Client, session: Session, text: string, mode: 'ask' | 'auto'): Promise<void> {
  setShared('chat.stick', Date.now());
  if (session.kind === 'agent' && session.agent) {
    await client.call('agents.steer', { project_id: session.project_id, agent: session.agent, text, kind: 'steer' });
    return;
  }
  const state = await client.call<FlowState>(flowMethod(session.flow, 'state'), { session_id: session.id });
  if (state?.running) await client.call(flowMethod(session.flow, 'steer'), { session_id: session.id, text, kind: 'steer' });
  else await client.call(flowMethod(session.flow, 'turn'), { session_id: session.id, text, mode });
}

/** Leave the Stage (and the system's full screen with it). */
export function leaveStage(shell: ShellBridge | null): void {
  void shell?.setFullScreen?.(false).catch(() => false);
  setShared('layout.stageFromFullScreen', false);
  setShared('layout.stage', false);
  setShared('layout.talk', false);
}

/**
 * The Stage's keys, on the whole window: Cmd+\ (Ctrl+\ elsewhere) turns it on and off; Esc leaves
 * it, unless something on the page used Esc already or a text field has it (the field's own Esc).
 */
export function useStageKeys(shell: ShellBridge | null, enabled: boolean): void {
  const [stage, setStage] = useShared<boolean>('layout.stage', false);
  const [talk, setTalk] = useShared<boolean>('layout.talk', false);
  const live = useRef({ stage, talk });
  live.current = { stage, talk };
  useEffect(() => {
    if (!enabled) return undefined;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === '\\' && (event.metaKey || event.ctrlKey) && !event.altKey) {
        event.preventDefault();
        if (live.current.stage) leaveStage(shell);
        else setStage(true);
        return;
      }
      if (event.key !== 'Escape' || event.defaultPrevented || !live.current.stage) return;
      const target = event.target as HTMLElement | null;
      if (target && (target.isContentEditable || /^(INPUT|TEXTAREA|SELECT)$/.test(target.tagName))) return;
      event.preventDefault();
      // The open conversation folds first; then the Stage goes.
      if (live.current.talk) setTalk(false);
      else leaveStage(shell);
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [enabled, shell, setStage, setTalk]);
}

/** The bar at the foot of the Stage. */
export function StageBar({ shell }: { shell: ShellBridge | null }) {
  const client = useClient();
  const selection = useSelection();
  const { sessionId, session } = selection;
  const [talk, setTalk] = useShared<boolean>('layout.talk', false);
  const [fullScreen] = useShared<boolean>('layout.fullScreen', false);
  const [defaultMode] = useShared<'ask' | 'auto'>('agents.defaultMode', 'auto');
  const [text, setText] = useState('');
  const [sending, setSending] = useState(false);
  const [problem, setProblem] = useState<string | null>(null);
  const field = useRef<HTMLInputElement>(null);

  // The same query (and cache) the conversation keeps: whether a run is going.
  const flow = useQuery<FlowState>(
    sessionId && session?.kind !== 'agent' ? `chatflow.state:${sessionId}` : null,
    (c) => c.call<FlowState>(flowMethod(session?.flow, 'state'), { session_id: sessionId }),
    {
      topics: sessionId ? [`journal.${sessionId}`] : [],
      when: (_topic, data) => {
        const patch = data as JournalPatch;
        return patch?.op === 'create' && (patch.entry.kind === kinds.STATUS || patch.entry.kind === kinds.STEER || patch.entry.kind === kinds.APPROVAL);
      },
    },
  );
  const running = flow.data?.running === true;

  const send = async () => {
    const message = text.trim();
    if (!message || sending) return;
    setSending(true);
    setProblem(null);
    try {
      await say(client, await sessionFor(client, selection), message, defaultMode);
      setText('');
      // What the message started is shown: the conversation opens upward.
      setTalk(true);
    } catch (cause) {
      setProblem(errorMessage(cause));
    } finally {
      setSending(false);
    }
  };

  const toggleFullScreen = () => {
    if (!shell?.setFullScreen) return;
    void shell.setFullScreen(!fullScreen).then((on) => {
      setShared('layout.fullScreen', on);
      setShared('layout.stageFromFullScreen', on);
    }).catch(() => undefined);
  };

  return (
    <div className="bar cx-stage-bar" data-running={running ? 'true' : 'false'} data-talk={talk ? 'open' : 'closed'}>
      <button type="button" className="detent" data-action="leave-stage" title="Back to the conversation and the sidebar (Esc)" onClick={() => leaveStage(shell)}>Leave full window</button>
      {!talk && (
        <label className="field cx-stage-say">
          <input
            ref={field}
            type="text"
            value={text}
            placeholder="Tell Cortex what to change"
            aria-label="Tell Cortex what to change"
            disabled={!selection.projectId}
            onChange={(event) => setText(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Enter') {
                event.preventDefault();
                void send();
              } else if (event.key === 'Escape') {
                // Esc in the field lets go of it; a second Esc (outside a field) leaves the Stage.
                event.preventDefault();
                field.current?.blur();
              }
            }}
          />
        </label>
      )}
      {!talk && (
        <button type="button" className="detent send" data-action="stage-send" disabled={!text.trim() || sending || !selection.projectId} onClick={() => void send()}>
          {sending ? 'Sending…' : 'Send'}
        </button>
      )}
      {talk && <span className="grow" />}
      {running && <span className="ap live cx-stage-running" role="status">Cortex is working</span>}
      <button type="button" className="detent" data-action="talk" aria-pressed={talk}
        title={talk ? 'Fold the conversation into this bar' : 'Open the conversation above this bar'} onClick={() => setTalk(!talk)}>
        {talk ? 'Hide the conversation' : 'Show the conversation'}
      </button>
      {shell?.setFullScreen && (
        <button type="button" className="detent" data-action="full-screen" aria-pressed={fullScreen}
          title={fullScreen ? 'Leave the system’s full screen' : 'Use the whole screen'} onClick={toggleFullScreen}>
          {fullScreen ? 'Leave full screen' : 'Full screen'}
        </button>
      )}
      {problem && <span className="ap live cx-stage-problem" role="alert" title={problem}>Not sent: {problem}</span>}
    </div>
  );
}

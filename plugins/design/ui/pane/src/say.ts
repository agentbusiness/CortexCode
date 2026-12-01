/**
 * Telling the conversation something from the Design view, the way the composer does: a message
 * starts a turn, or steers the run that is going; an agent's session is steered through the agents
 * plugin. A hand edit is written as a note the model reads, without starting a run.
 */

import { flowMethod, setShared, type Client, type FlowState, type Selection, type Session } from '@cortex/sdk';

/** The conversation a message from the view goes to: the open one, or a new one in the project. */
export async function sessionFor(client: Client, selection: Selection): Promise<Session> {
  if (selection.session) return selection.session;
  if (selection.sessionId) return client.call<Session>('frame.session.get', { id: selection.sessionId });
  if (!selection.projectId) throw new Error('Open a project first.');
  const created = await client.call<Session>('frame.session.create', { project_id: selection.projectId, kind: 'chat', title: '', flow: 'coding' });
  selection.select(selection.projectId, created.id);
  return created;
}

/** Send `text` to the session as the person's message. */
export async function say(client: Client, session: Session, text: string, mode: 'ask' | 'auto'): Promise<void> {
  // The conversation follows its end, as after a message sent from the composer.
  setShared('chat.stick', Date.now());
  if (session.kind === 'agent' && session.agent) {
    await client.call('agents.steer', { project_id: session.project_id, agent: session.agent, text, kind: 'steer' });
    return;
  }
  const state = await client.call<FlowState>(flowMethod(session.flow, 'state'), { session_id: session.id });
  if (state?.running) await client.call(flowMethod(session.flow, 'steer'), { session_id: session.id, text, kind: 'steer' });
  else await client.call(flowMethod(session.flow, 'turn'), { session_id: session.id, text, mode });
}

/** One hand edit the board reported, with what it was made on. */
export interface HandEdit {
  sessionId: string;
  mockupId: string;
  title: string;
  screenId: string;
  screen: string;
  version: number;
  summary: string;
}

function sentence(text: string): string {
  const trimmed = text.trim();
  return /[.!?]$/.test(trimmed) ? trimmed : `${trimmed}.`;
}

/**
 * Write a run of hand edits of one mockup into its conversation: one `note` entry the model reads
 * as a host message (`host_message: true`; the chat flow's projection gives every such note to the
 * model in its place) and the conversation draws as "You moved …" lines (purpose `design_edit`,
 * `edits`). No run starts. The frame takes `frame.journal.append` from the app's own window for
 * any session that exists; where it does not (a frame that refuses it), the edits go as a steer.
 */
export async function noteEdits(client: Client, edits: HandEdit[]): Promise<void> {
  const last = edits.at(-1);
  if (!last) return;
  const summaries = edits.map((edit) => sentence(edit.summary));
  const screens = [...new Set(edits.map((edit) => `"${edit.screen}"`))].join(', ');
  const text = `The person edited the mockup "${last.title}" by hand (screen ${screens}): ${summaries.join(' ')} It is now version ${last.version}. Keep these edits when you change the mockup.`;
  try {
    await client.call('frame.journal.append', {
      session_id: last.sessionId,
      kind: 'note',
      data: {
        text,
        host_message: true,
        purpose: 'design_edit',
        mockup_id: last.mockupId,
        screen_id: last.screenId,
        version: last.version,
        edits: edits.map((edit) => edit.summary),
      },
    });
  } catch {
    await client.call(flowMethod(undefined, 'steer'), { session_id: last.sessionId, text: `I edited the mockup by hand: ${summaries.join(' ')}`, kind: 'steer' });
  }
}

/**
 * Write a run of hand edits on the running app into the conversation: one `note` the model reads
 * as a host message (`purpose: "design_edit"`, drawn as one line per edit, `source: "live"`). The
 * files are saved already; no run starts.
 */
export async function noteLiveEdits(client: Client, sessionId: string, summaries: string[], previewName: string): Promise<void> {
  if (summaries.length === 0) return;
  const said = summaries.map(sentence);
  const text = `The person changed the running app "${previewName}" by hand, and the files are saved: ${said.join(' ')} Keep these changes when you change the app.`;
  try {
    await client.call('frame.journal.append', {
      session_id: sessionId,
      kind: 'note',
      data: { text, host_message: true, purpose: 'design_edit', source: 'live', edits: summaries },
    });
  } catch {
    await client.call(flowMethod(undefined, 'steer'), { session_id: sessionId, text: `I changed the running app by hand: ${said.join(' ')}`, kind: 'steer' });
  }
}

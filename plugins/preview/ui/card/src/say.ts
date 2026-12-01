/**
 * A message from the Preview section to the conversation, sent the way the composer sends one: it
 * starts a turn, or steers the run that is going; an agent's session is steered through the agents
 * plugin.
 */

import { flowMethod, setShared, type Client, type FlowState, type Selection, type Session } from '@cortex/sdk';

/** The conversation the message goes to: the open one, or a new one in the project. */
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

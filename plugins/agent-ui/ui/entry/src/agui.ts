/**
 * The conversation as an AG-UI event stream.
 *
 * The chat flow already says everything a front end needs, in two places: the session's journal
 * (entries and their patches, topic `journal.<session_id>`) and `chatflow.live` (a decision's
 * text while it is written). This file maps both onto AG-UI's events. The plugin's backend
 * (`backend/src/agui.rs`) holds the same table in Rust and serves it over HTTP to outside front
 * ends; the two are kept in step, rule for rule, and this one serves a front end inside the
 * workbench.
 *
 * THE TABLE (journal entry or patch -> AG-UI events)
 *
 *   status {state: running}            RUN_STARTED {threadId: session, runId}; its stage: STEP_STARTED
 *   status.stage changes, or
 *   chatflow.live names a new stage     STEP_FINISHED (the old one), STEP_STARTED (the new one)
 *   status {state: done}               STEP_FINISHED, RUN_FINISHED
 *   status {state: failed|cancelled}   STEP_FINISHED, RUN_ERROR {message, code}
 *   user_message                       TEXT_MESSAGE_START {role: user}, _CONTENT, _END
 *   assistant_message                  TEXT_MESSAGE_START {role: assistant}; each `append` on
 *                                      `text`: TEXT_MESSAGE_CONTENT; `streaming` set false: _END
 *   reasoning                          REASONING_START, REASONING_MESSAGE_START, _CONTENT, _END,
 *                                      REASONING_END, the same way
 *   tool_call                          TOOL_CALL_START, TOOL_CALL_ARGS (the arguments as JSON),
 *                                      TOOL_CALL_END
 *   tool_result                        TOOL_CALL_RESULT {messageId, toolCallId, content, role: tool}
 *   ui {format: a2ui}                  CUSTOM {name: "a2ui", value: {ui_id, title, from, state, messages}}
 *   ui (form, mcp-app)                 CUSTOM {name: "cortex.ui", value: the entry without a page's HTML}
 *   a change to a ui entry             CUSTOM {name: "cortex.ui.state", value: {ui_id, field, value}}
 *   chatflow.live                      CUSTOM {name: "cortex.live", value: {stage, fields, done}}
 *   context, usage                     nothing (the prompt prefix and token counts stay inside)
 *   every other kind                   CUSTOM {name: "cortex.<kind>", value: the entry's data}
 *
 * On connecting: RUN_STARTED when a run is going, then STATE_SNAPSHOT {session_id, running,
 * run_id, stage, interfaces} and MESSAGES_SNAPSHOT (finished messages, tool calls and results);
 * a message still being written follows as TEXT_MESSAGE_START with its text so far.
 *
 * uncertain: the REASONING_* event names (older AG-UI drafts said THINKING_*), and a cancelled
 * run as RUN_ERROR with code "cancelled" (AG-UI has no event of its own for it).
 */

import { errorMessage, kinds, type Client, type Json, type JournalEntry, type JournalPatch } from '@cortex/sdk';
import { isObj, obj, pretty, show, str, type Obj } from './json';

export interface AgUiEvent {
  type: string;
  timestamp: number;
  [key: string]: Json;
}

/** Kinds that never leave the app. */
const WITHHELD = new Set<string>([kinds.CONTEXT, kinds.USAGE]);

interface Tracked {
  kind: string;
  /** The message, tool call or interface id the entry became. */
  id: string;
  open: boolean;
}

export class AgUiMapper {
  private readonly sessionId: string;
  private runId: string | null = null;
  private step: string | null = null;
  private lastError = '';
  private readonly tracked = new Map<number, Tracked>();

  constructor(sessionId: string) {
    this.sessionId = sessionId;
  }

  private event(type: string, fields: Obj, at: number): AgUiEvent {
    return { type, timestamp: at, ...fields };
  }

  private setStep(next: string, at: number, out: AgUiEvent[]): void {
    if (next === (this.step ?? '')) return;
    if (this.step) out.push(this.event('STEP_FINISHED', { stepName: this.step }, at));
    this.step = next || null;
    if (next) out.push(this.event('STEP_STARTED', { stepName: next }, at));
  }

  private status(seq: number, data: Obj, at: number, out: AgUiEvent[]): void {
    const state = str(data.state);
    const stage = str(data.stage).toLowerCase();
    if (state === 'running') {
      if (!this.runId) {
        this.runId = str(data.run_id) || `run-${seq}`;
        this.lastError = '';
        out.push(this.event('RUN_STARTED', { threadId: this.sessionId, runId: this.runId }, at));
      }
      this.setStep(stage, at, out);
      return;
    }
    if (!this.runId) return;
    this.setStep('', at, out);
    const runId = this.runId;
    this.runId = null;
    if (state === 'failed' || state === 'cancelled') {
      const fallback = state === 'failed' ? 'The run failed.' : 'The run was cancelled.';
      out.push(this.event('RUN_ERROR', { message: this.lastError || str(data.detail) || fallback, code: state }, at));
    } else {
      out.push(this.event('RUN_FINISHED', { threadId: this.sessionId, runId }, at));
    }
  }

  private interfaceEvent(data: Obj, at: number): AgUiEvent {
    const payload = obj(data.payload);
    if (str(data.format) === 'a2ui') {
      const messages = Array.isArray(payload.messages) ? payload.messages : [];
      return this.event('CUSTOM', { name: 'a2ui', value: { ui_id: str(data.ui_id), title: str(data.title), from: str(data.from), state: str(data.state), messages } }, at);
    }
    // A sealed page's HTML is for the frame that seals it, not for a stream: only what names it.
    const shown: Json = str(data.format) === 'mcp-app'
      ? { server: str(payload.server), resource_uri: str(payload.resource_uri), tool_name: str(payload.tool_name) }
      : payload;
    return this.event('CUSTOM', { name: 'cortex.ui', value: { ui_id: str(data.ui_id), format: str(data.format), title: str(data.title), from: str(data.from), state: str(data.state), payload: shown } }, at);
  }

  /** The events one new entry becomes. */
  private created(entry: JournalEntry, out: AgUiEvent[]): void {
    const { seq, kind, data, ts_ms: at } = entry;
    const messageId = `m${seq}`;
    switch (kind) {
      case kinds.STATUS:
        this.tracked.set(seq, { kind, id: '', open: true });
        this.status(seq, data, at, out);
        return;
      case kinds.USER_MESSAGE:
        out.push(this.event('TEXT_MESSAGE_START', { messageId, role: 'user' }, at));
        if (str(data.text)) out.push(this.event('TEXT_MESSAGE_CONTENT', { messageId, delta: str(data.text) }, at));
        out.push(this.event('TEXT_MESSAGE_END', { messageId }, at));
        return;
      case kinds.ASSISTANT_MESSAGE: {
        const streaming = data.streaming === true;
        this.tracked.set(seq, { kind, id: messageId, open: streaming });
        out.push(this.event('TEXT_MESSAGE_START', { messageId, role: 'assistant' }, at));
        if (str(data.text)) out.push(this.event('TEXT_MESSAGE_CONTENT', { messageId, delta: str(data.text) }, at));
        if (!streaming) out.push(this.event('TEXT_MESSAGE_END', { messageId }, at));
        return;
      }
      case kinds.REASONING: {
        const streaming = data.streaming === true;
        this.tracked.set(seq, { kind, id: messageId, open: streaming });
        out.push(this.event('REASONING_START', { messageId }, at), this.event('REASONING_MESSAGE_START', { messageId, role: 'assistant' }, at));
        if (str(data.text)) out.push(this.event('REASONING_MESSAGE_CONTENT', { messageId, delta: str(data.text) }, at));
        if (!streaming) out.push(this.event('REASONING_MESSAGE_END', { messageId }, at), this.event('REASONING_END', { messageId }, at));
        return;
      }
      case kinds.TOOL_CALL: {
        const toolCallId = str(data.call_id) || `c${seq}`;
        out.push(
          this.event('TOOL_CALL_START', { toolCallId, toolCallName: str(data.tool) }, at),
          this.event('TOOL_CALL_ARGS', { toolCallId, delta: JSON.stringify(data.args ?? {}) }, at),
          this.event('TOOL_CALL_END', { toolCallId }, at),
        );
        return;
      }
      case kinds.TOOL_RESULT:
        out.push(this.event('TOOL_CALL_RESULT', { messageId, toolCallId: str(data.call_id) || `c${seq}`, content: resultText(data), role: 'tool' }, at));
        return;
      case kinds.ERROR:
        this.lastError = str(data.message);
        out.push(this.event('CUSTOM', { name: 'cortex.error', value: data }, at));
        return;
      case 'ui':
        this.tracked.set(seq, { kind, id: str(data.ui_id), open: true });
        out.push(this.interfaceEvent(data, at));
        return;
      default:
        if (WITHHELD.has(kind)) return;
        this.tracked.set(seq, { kind, id: '', open: true });
        out.push(this.event('CUSTOM', { name: `cortex.${kind}`, value: data }, at));
    }
  }

  /** The events one journal patch becomes. */
  patch(patch: JournalPatch, at: number = Date.now()): AgUiEvent[] {
    const out: AgUiEvent[] = [];
    if (patch.op === 'create') {
      if (patch.entry.session_id === this.sessionId) this.created(patch.entry, out);
      return out;
    }
    if (patch.session_id !== this.sessionId) return out;
    const tracked = this.tracked.get(patch.seq);
    if (!tracked) return out;
    const text = tracked.kind === kinds.ASSISTANT_MESSAGE || tracked.kind === kinds.REASONING;
    const prefix = tracked.kind === kinds.REASONING ? 'REASONING_MESSAGE' : 'TEXT_MESSAGE';
    if (patch.op === 'append') {
      if (text && tracked.open && patch.field === 'text' && patch.text) out.push(this.event(`${prefix}_CONTENT`, { messageId: tracked.id, delta: patch.text }, at));
      return out;
    }
    if (text) {
      if (patch.field === 'streaming' && patch.value === false && tracked.open) {
        tracked.open = false;
        out.push(this.event(`${prefix}_END`, { messageId: tracked.id }, at));
        if (tracked.kind === kinds.REASONING) out.push(this.event('REASONING_END', { messageId: tracked.id }, at));
      } else if (patch.field === 'text') {
        // The whole text was written again: AG-UI has no event for that, so it is said as it is.
        out.push(this.event('CUSTOM', { name: 'cortex.message.replaced', value: { messageId: tracked.id, text: show(patch.value) } }, at));
      }
      return out;
    }
    if (tracked.kind === kinds.STATUS) {
      if (patch.field === 'state') this.status(patch.seq, { state: patch.value }, at, out);
      else if (patch.field === 'stage' && this.runId) this.setStep(show(patch.value).toLowerCase(), at, out);
      return out;
    }
    if (tracked.kind === 'ui') {
      out.push(this.event('CUSTOM', { name: 'cortex.ui.state', value: { ui_id: tracked.id, field: patch.field, value: patch.value } }, at));
      return out;
    }
    out.push(this.event('CUSTOM', { name: `cortex.${tracked.kind}.changed`, value: { seq: patch.seq, field: patch.field, value: patch.value } }, at));
    return out;
  }

  /** The events one `chatflow.live` event becomes. */
  live(data: unknown, at: number = Date.now()): AgUiEvent[] {
    const out: AgUiEvent[] = [];
    if (!isObj(data) || data.session_id !== this.sessionId || !this.runId) return out;
    const stage = str(data.stage).toLowerCase();
    if (stage) this.setStep(stage, at, out);
    out.push(this.event('CUSTOM', { name: 'cortex.live', value: { stage, fields: data.fields ?? [], done: data.done === true } }, at));
    return out;
  }

  /** What a front end is told when it connects, from the journal as it stands. */
  snapshot(entries: readonly JournalEntry[], at: number = Date.now()): AgUiEvent[] {
    // Replay to learn the state (run, step, what is still being written), keeping nothing it says.
    const replayed: AgUiEvent[] = [];
    for (const entry of entries) if (entry.session_id === this.sessionId) this.created(entry, replayed);
    const messages: Json[] = [];
    const interfaces: Json[] = [];
    const writing: AgUiEvent[] = [];
    for (const entry of entries) {
      const { seq, kind, data } = entry;
      const id = `m${seq}`;
      if (kind === kinds.USER_MESSAGE) messages.push({ id, role: 'user', content: str(data.text) });
      else if (kind === kinds.ASSISTANT_MESSAGE) {
        if (this.tracked.get(seq)?.open) {
          writing.push(this.event('TEXT_MESSAGE_START', { messageId: id, role: 'assistant' }, at));
          if (str(data.text)) writing.push(this.event('TEXT_MESSAGE_CONTENT', { messageId: id, delta: str(data.text) }, at));
        } else messages.push({ id, role: 'assistant', content: str(data.text) });
      } else if (kind === kinds.TOOL_CALL) {
        const callId = str(data.call_id) || `c${seq}`;
        messages.push({ id: `a${seq}`, role: 'assistant', toolCalls: [{ id: callId, type: 'function', function: { name: str(data.tool), arguments: JSON.stringify(data.args ?? {}) } }] });
      } else if (kind === kinds.TOOL_RESULT) messages.push({ id, role: 'tool', toolCallId: str(data.call_id) || `c${seq}`, content: resultText(data) });
      else if (kind === 'ui') interfaces.push({ ui_id: str(data.ui_id), format: str(data.format), title: str(data.title), from: str(data.from), state: str(data.state) });
    }
    const out: AgUiEvent[] = [];
    if (this.runId) out.push(this.event('RUN_STARTED', { threadId: this.sessionId, runId: this.runId }, at));
    out.push(
      this.event('STATE_SNAPSHOT', { snapshot: { session_id: this.sessionId, running: this.runId !== null, run_id: this.runId, stage: this.step, interfaces } }, at),
      this.event('MESSAGES_SNAPSHOT', { messages }, at),
    );
    if (this.runId && this.step) out.push(this.event('STEP_STARTED', { stepName: this.step }, at));
    out.push(...writing);
    return out;
  }
}

/** A tool result as the text a `tool` message carries. */
function resultText(data: Obj): string {
  return typeof data.output === 'string' ? data.output : data.output === undefined || data.output === null ? '' : pretty(data.output);
}

/**
 * Follow one conversation as AG-UI events: the snapshot first, then every change as it happens.
 * Returns what stops it. Patches that arrive while the journal is being read are held and applied
 * after it, by revision, so none is lost and none is said twice.
 */
export function followAgUi(client: Client, sessionId: string, emit: (event: AgUiEvent) => void): () => void {
  const mapper = new AgUiMapper(sessionId);
  let rev = -1;
  let stopped = false;
  const held: JournalPatch[] = [];
  const apply = (patch: JournalPatch) => {
    const patchRev = patch.rev ?? 0;
    if (patchRev !== 0 && patchRev <= rev) return;
    for (const event of mapper.patch(patch)) emit(event);
  };
  const offJournal = client.on(`journal.${sessionId}`, (_topic, data) => {
    if (stopped || !isObj(data)) return;
    const patch = data as unknown as JournalPatch;
    if (rev < 0) held.push(patch);
    else apply(patch);
  });
  const offLive = client.on('chatflow.live', (_topic, data) => {
    if (stopped || rev < 0) return;
    for (const event of mapper.live(data)) emit(event);
  });
  client.call<{ entries: JournalEntry[]; rev?: number }>('frame.journal.read', { session_id: sessionId }).then(
    (journal) => {
      if (stopped) return;
      for (const event of mapper.snapshot(journal.entries ?? [])) emit(event);
      rev = journal.rev ?? 0;
      for (const patch of held.splice(0)) apply(patch);
    },
    (cause) => {
      if (!stopped) emit({ type: 'RUN_ERROR', timestamp: Date.now(), message: `The conversation could not be read: ${errorMessage(cause)}`, code: 'journal_unavailable' });
    },
  );
  return () => {
    stopped = true;
    offJournal();
    offLive();
  };
}

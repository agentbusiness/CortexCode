/**
 * chat.entry.ui@1 — an interface a tool or an agent answered with, drawn in the conversation.
 *
 * The conversation hands every `ui` journal entry to this slot with `{entry, sessionId}`. The
 * entry's data is `{ui_id, format, title, from, payload, state, answer?}`:
 *
 *   mcp-app   a tool's own page, in the sealed frame (`frame.tsx`). Header: "sealed · asks
 *             before it acts".
 *   a2ui      a described interface, drawn with the app's controls (`a2ui.tsx`). An Adaptive
 *             Card, a json-render tree or an Open-JSON-UI tree in the payload is translated to
 *             the same thing first (`translate.ts`).
 *   form      a few questions (`form.tsx`); an MCP elicitation schema in the payload is read as
 *             one. Header for both: "drawn by CortexCode".
 *
 * An answer goes to the chat flow as `chatflow.ui.answer {session_id, ui_id, action, value}`
 * (the session's own flow: `chatflow-<flow>.ui.answer`), with action `submit` or `cancel`. Once
 * the entry is `answered` or `closed` it shows what was answered and takes no more input.
 *
 * A tool's page that is a mockup of this app's design plugin (its `resource_uri` is
 * `ui://design/<mockup_id>`) also offers Open in Design, when the Design view is installed.
 */

import './agent-ui.css';
import { useMemo, useState, type ReactNode } from 'react';
import { definePlugin, errorMessage, flowMethod, setShared, showPane, useClient, useHost, useQuery, useUiPlugins, type JournalEntry, type Json, type Session } from '@cortex/sdk';
import { A2uiView } from './a2ui';
import { FormView, readForm } from './form';
import { readApp, SealedFrame } from './frame';
import { arr, isObj, obj, show, str, type Obj } from './json';
import { detect, elicitationToForm, toMessages } from './translate';

/** What was answered, as rows a person reads: an A2UI action by its name and values, a plain object by its keys. */
function answerRows(answer: Json | undefined): Array<[string, string]> {
  if (answer === undefined || answer === null) return [];
  if (!isObj(answer)) return [['Answer', show(answer)]];
  const rows: Array<[string, string]> = [];
  const push = (values: Obj) => {
    for (const [key, value] of Object.entries(values)) {
      if (value !== null && value !== '' && !rows.some(([seen]) => seen === key)) rows.push([key, show(value)]);
    }
  };
  if (isObj(answer.action)) {
    if (str(answer.action.name)) rows.push(['Pressed', str(answer.action.name)]);
    push(obj(answer.action.context));
    push(obj(answer.dataModel));
    return rows;
  }
  if (isObj(answer.model_context)) {
    const context = answer.model_context;
    return [['Told the model', show(obj(arr(context.content)[0]).text ?? context.structuredContent)]];
  }
  push(answer);
  return rows;
}

function Answer({ answer }: { answer: Json | undefined }) {
  const rows = answerRows(answer);
  if (rows.length === 0) return null;
  return (
    <ul className="cx-aui-answer">
      {rows.map(([key, value]) => (
        <li key={key}>
          <span className="ap faint">{key}</span>
          <span className="cx-aui-answer-v">{value}</span>
        </li>
      ))}
    </ul>
  );
}

/** `ui://design/<mockup_id>` (anything after the id is a place inside the mockup). */
const DESIGN_RESOURCE = 'ui://design/';

/** The mockup a design resource names, or '' when the address names none. */
function designMockup(resourceUri: string): string {
  if (!resourceUri.startsWith(DESIGN_RESOURCE)) return '';
  const id = resourceUri.slice(DESIGN_RESOURCE.length).split(/[/?#]/)[0] ?? '';
  try {
    return decodeURIComponent(id);
  } catch {
    return id;
  }
}

function Interface({ entry, sessionId }: { entry: JournalEntry; sessionId: string }) {
  const client = useClient();
  const host = useHost();
  const data = entry.data;
  const uiId = str(data.ui_id);
  const format = str(data.format);
  const title = str(data.title);
  const from = str(data.from);
  const payload = data.payload;
  const state = str(data.state) || 'open';

  // The session's flow names where its calls go (`chatflow-<flow>.<verb>`).
  const session = useQuery<Session>(sessionId ? `frame.session.get:${sessionId}` : null, (c) => c.call<Session>('frame.session.get', { id: sessionId }));
  const flow = session.data?.flow || 'coding';

  const kind = useMemo(() => detect(format, payload), [format, payload]);
  const messages = useMemo(() => toMessages(kind, payload), [kind, payload]);
  const form = useMemo(() => (kind === 'form' ? readForm(payload) : kind === 'elicitation' ? elicitationToForm(payload) : null), [kind, payload]);
  const app = useMemo(() => (kind === 'mcp-app' ? readApp(payload) : null), [kind, payload]);

  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // What this window sent, shown at once; the journal's own state replaces it when it arrives.
  const [sent, setSent] = useState<{ action: 'submit' | 'cancel'; value: Json | undefined } | null>(null);
  const [link, setLink] = useState<string | null>(null);

  const open = state === 'open' && sent === null;
  const cancelled = state === 'closed' || (state === 'open' && sent?.action === 'cancel');
  const answer = data.answer ?? sent?.value;

  const send = async (action: 'submit' | 'cancel', value?: Json) => {
    if (busy || !open) return;
    setBusy(true);
    setError(null);
    try {
      // chatflow.ui.answer, on the session's flow.
      await client.call(flowMethod(flow, 'ui.answer'), value === undefined ? { session_id: sessionId, ui_id: uiId, action } : { session_id: sessionId, ui_id: uiId, action, value });
      setSent({ action, value });
    } catch (cause) {
      setError(`Not sent: ${errorMessage(cause)}`);
    } finally {
      setBusy(false);
    }
  };

  const openLink = async (url: string) => {
    setLink(null);
    const problem = host.shell?.openExternal ? await host.shell.openExternal(url) : 'this needs the CortexCode app';
    if (problem) setError(`Could not open the browser (${problem}): go to ${url} yourself.`);
  };

  const sealed = kind === 'mcp-app';
  // A mockup served as an interface opens in the Design view as well, where it can be commented
  // on and edited.
  const designView = useUiPlugins().some((plugin) => plugin.slot === 'pane.design@1');
  const mockupId = sealed && app && designView ? designMockup(app.resourceUri) : '';
  const openInDesign = () => {
    setShared('design.compare', null);
    setShared('design.mode', 'look');
    setShared('design.mockup', mockupId);
    showPane('design');
  };
  const origin = !from ? (sealed ? `From ${app?.server || 'a tool'}` : 'From an agent') : !sealed && from.startsWith('@') ? `${from} asks` : `From ${from}`;

  let body: ReactNode;
  if (sealed && app) {
    body = state === 'closed' ? (
      <p className="cx-aui-text">This interface is closed.</p>
    ) : !app.html.trim() ? (
      <p className="ap faint cx-aui-notshown">not shown: the tool sent no page</p>
    ) : !uiId || !sessionId ? (
      <p className="ap faint cx-aui-notshown">not shown: an interface with no id</p>
    ) : (
      <>
        <SealedFrame app={app} uiId={uiId} sessionId={sessionId} flow={flow} title={title} open={state === 'open'} />
        <Answer answer={data.answer} />
      </>
    );
  } else if (form) {
    body = <FormView form={form} answer={answer} disabled={!open} busy={busy} onSubmit={(answers) => void send('submit', answers)} onCancel={() => void send('cancel')} />;
  } else if (kind === 'unknown') {
    body = <p className="ap faint cx-aui-notshown">not shown: an interface described in a way this app does not draw{format ? ` (${format})` : ''}</p>;
  } else {
    body = (
      <>
        <A2uiView messages={messages} disabled={!open || busy} onAction={(value) => void send('submit', value)} onOpenUrl={setLink} />
        {open && (
          <div className="cx-aui-acts">
            <button type="button" className="detent" disabled={busy} onClick={() => void send('cancel')}>Not now</button>
          </div>
        )}
        {!open && !cancelled && <Answer answer={answer} />}
      </>
    );
  }

  return (
    <div className="cx-aui" data-seq={entry.seq} data-ui={uiId} data-format={kind} data-state={open ? 'open' : cancelled ? 'closed' : 'answered'} data-build={__CORTEX_BUILD__}>
      <div className="cx-aui-h">
        <span className="ap origin">{origin}</span>
        <span className="grow" />
        <span className="ap faint">{sealed ? 'sealed · asks before it acts' : 'drawn by CortexCode'}</span>
      </div>
      <div className="cx-aui-b">
        {title && <p className="cx-aui-title">{title}</p>}
        {body}
        {mockupId && (
          <div className="cx-aui-acts">
            <button type="button" className="detent" data-action="open-design" title="Open this mockup in the Design view, to comment on it or edit it" onClick={openInDesign}>Open in Design</button>
          </div>
        )}
        {link && (
          <div className="notice commitment cx-aui-consent" role="alert">
            <span className="kindmark" />
            <span className="ap lbl">It wants to open a link</span>
            <p className="cx-aui-address">{link}</p>
            <div className="acts">
              <button type="button" className="detent" onClick={() => void openLink(link)}>Open</button>
              <button type="button" className="detent warn" onClick={() => setLink(null)}>Leave it</button>
            </div>
          </div>
        )}
        {!sealed && !open && <span className="ap faint cx-aui-state">{cancelled ? 'Closed without an answer' : 'Answered'}</span>}
        {error && <p className="inline-error">{error}</p>}
      </div>
    </div>
  );
}

export default definePlugin<{ entry: JournalEntry; sessionId: string }>({ slot: 'chat.entry.ui@1', component: Interface });

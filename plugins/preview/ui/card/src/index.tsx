/**
 * card.preview@1 — the project's running app, in the card.
 *
 * - Each service on one row: its name and, in plain words, how it is (starting, with the line it
 *   printed last; running, with its address; stopped). Show brings its tab forward; Restart and
 *   Stop are there while it runs.
 * - The app starts by itself the first time a project is opened in this window, when the project
 *   says how it runs. Nothing declared: one line says to tell the chat how the app starts.
 * - Something wrong is one card: the cause in plain words and one button, Fix this, which sends
 *   the whole of it to the conversation. A preview that did not start says why; errors on a
 *   running page (build errors, the error screen, exceptions, failed requests) are gathered as
 *   they come.
 */

import { useEffect, useRef, useState } from 'react';
import { RpcError, definePlugin, errorMessage, setShared, showPane, useClient, useHost, useQuery, useSelection, useShared, useUiPlugins } from '@cortex/sdk';
import { say, sessionFor } from './say';
import './preview.css';

interface Preview {
  preview_id: string;
  project_id: string;
  name: string;
  url: string;
  status: 'starting' | 'ready' | 'failed' | 'stopped';
  tab_id?: string;
  note?: string;
  source: string;
  command: string;
  workspace?: string;
}

interface PreviewEvent {
  seq: number;
  at_ms: number;
  kind: string;
  text: string;
  url?: string;
  source?: string;
}

/** Projects whose app this window already started by itself (once each). */
const autoStarted = new Set<string>();

/** What an event is, in a few words. */
const KIND_WORDS: Record<string, string> = {
  build_error: 'Build error',
  overlay: 'Error screen',
  exception: 'Uncaught error',
  console_error: 'Console error',
  request_failed: 'Request failed',
  http_error: 'Error answer',
  crash: 'The server stopped',
  restart: 'Started again',
};

/** The message Fix this sends: the problem whole, then the step. */
function fixMessage(preview: Preview, problems: string[]): string {
  return [
    `The app's service \`${preview.name}\` (preview ${preview.preview_id}) has a problem:`,
    '',
    ...problems,
    '',
    `Find the cause in the code and fix it. Read what is new with \`cx preview events ${preview.preview_id}\` until it is empty.`,
  ].join('\n');
}

function PreviewSection() {
  const client = useClient();
  const host = useHost();
  const selection = useSelection();
  const { projectId } = selection;
  const [open] = useShared<boolean>('card.open', false);
  const [defaultMode] = useShared<'ask' | 'auto'>('agents.defaultMode', 'auto');
  const design = useUiPlugins().some((plugin) => plugin.slot === 'pane.design@1');
  const previews = useQuery<Preview[]>(
    projectId ? `preview.list:${projectId}` : null,
    async (c) => (await c.call<{ previews: Preview[] }>('preview.list', { project_id: projectId }))?.previews ?? [],
    { topics: ['preview.changed'] },
  );
  const [busy, setBusy] = useState<string | null>(null);
  const [nothingDeclared, setNothingDeclared] = useState(false);
  // The line each starting preview printed last.
  const [lastLine, setLastLine] = useState<Record<string, string>>({});
  const logAfter = useRef<Record<string, number>>({});
  // Problems on running pages not yet sent or put away, by preview.
  const [problems, setProblems] = useState<Record<string, PreviewEvent[]>>({});
  const eventsAfter = useRef<Record<string, number>>({});

  const list = (previews.data ?? []).filter((preview) => !preview.workspace);

  // Started by itself once per project in this window, when the project says how it runs.
  useEffect(() => {
    if (!projectId || previews.data === undefined || autoStarted.has(projectId)) return;
    autoStarted.add(projectId);
    if (list.some((preview) => preview.status === 'starting' || preview.status === 'ready')) return;
    void start(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [projectId, previews.data === undefined]);

  // Live progress of starting services, and new problems of running ones.
  useEffect(() => {
    if (!projectId) return;
    let stopped = false;
    const look = async () => {
      for (const preview of list) {
        if (stopped) return;
        if (preview.status === 'starting') {
          try {
            const read = await client.call<{ lines: string[]; next: number }>('preview.logs.read', { preview_id: preview.preview_id, after: logAfter.current[preview.preview_id] ?? 0 });
            logAfter.current[preview.preview_id] = read.next;
            const shown = [...read.lines].reverse().find((line) => line.trim() !== '');
            if (shown) setLastLine((current) => ({ ...current, [preview.preview_id]: shown.trim() }));
          } catch {
            // The next look tries again.
          }
        }
        if (preview.status === 'ready') {
          try {
            const after = eventsAfter.current[preview.preview_id];
            const read = await client.call<{ events: PreviewEvent[]; next: number }>('preview.events.read', after === undefined ? { preview_id: preview.preview_id } : { preview_id: preview.preview_id, after });
            eventsAfter.current[preview.preview_id] = read.next;
            // Only what comes after the card first looked: the problems of earlier runs were seen.
            const fresh = after === undefined ? [] : read.events.filter((event) => event.kind !== 'restart');
            if (fresh.length > 0) setProblems((current) => ({ ...current, [preview.preview_id]: [...(current[preview.preview_id] ?? []), ...fresh] }));
          } catch {
            // The next look tries again.
          }
        }
      }
    };
    void look();
    const timer = setInterval(() => void look(), open ? 1000 : 3000);
    return () => {
      stopped = true;
      clearInterval(timer);
    };
    // `list` is read fresh from the query on each render.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [projectId, open, previews.data]);

  async function start(fromButton: boolean) {
    if (!projectId) return;
    setBusy('start');
    try {
      await client.call('preview.start.run', { project_id: projectId });
      setNothingDeclared(false);
    } catch (cause) {
      if (cause instanceof RpcError && cause.code === 'not_found') setNothingDeclared(true);
      else if (fromButton) host.notify(errorMessage(cause));
    } finally {
      setBusy(null);
      void previews.refresh();
    }
  }

  async function act(preview: Preview, method: 'preview.restart.run' | 'preview.stop') {
    setBusy(preview.preview_id);
    try {
      if (method === 'preview.stop') await client.call(method, { project_id: preview.project_id, name: preview.name });
      else await client.call(method, { preview_id: preview.preview_id });
    } catch (cause) {
      host.notify(errorMessage(cause));
    } finally {
      setBusy(null);
      void previews.refresh();
    }
  }

  async function show(preview: Preview) {
    // "Show it to me": the Design view's Live surface with this preview, the pane brought forward.
    if (design) {
      setShared('design.preview', preview.preview_id);
      setShared('design.surface', 'live');
      setShared('design.pick', null);
      showPane('design');
      return;
    }
    // No Design view installed: the address in a browser tab of its own.
    try {
      await client.call('browser.open', { url: preview.url, ...(selection.sessionId ? { session_id: selection.sessionId } : {}) });
    } catch (cause) {
      host.notify(errorMessage(cause));
    }
  }

  async function fix(preview: Preview, lines: string[]) {
    setBusy(`fix:${preview.preview_id}`);
    try {
      const session = await sessionFor(client, selection);
      await say(client, session, fixMessage(preview, lines), defaultMode);
      setProblems((current) => ({ ...current, [preview.preview_id]: [] }));
    } catch (cause) {
      host.notify(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  }

  if (!projectId) return null;

  const failed = list.find((preview) => preview.status === 'failed');
  const troubled = list.find((preview) => (problems[preview.preview_id]?.length ?? 0) > 0);

  return (
    <section className="cx-cs cx-preview" data-section="preview" data-build={__CORTEX_BUILD__}>
      <div className="cx-cs-l"><span className="ap">App</span></div>
      <div className="cx-cs-b">
        {list.length === 0 && !nothingDeclared && (
          <div className="cx-cs-row">
            <span className="t">Not running.</span>
            <span className="grow" />
            <button type="button" className="detent tiny primary" disabled={busy === 'start'} onClick={() => void start(true)}>
              {busy === 'start' ? 'Starting' : 'Run the app'}
            </button>
          </div>
        )}
        {list.length === 0 && nothingDeclared && (
          <div className="cx-preview-say">Nothing says how this app starts yet. Say it once in the chat, for example: run it with npm run dev.</div>
        )}
        {list.map((preview) => {
          const pending = busy === preview.preview_id;
          return (
            <div key={preview.preview_id} className="cx-preview-item" data-preview={preview.preview_id} data-status={preview.status}>
              <div className="cx-cs-row" title={preview.command}>
                <span className={`pip cx-preview-pip ${preview.status}`} />
                <span className="t">{preview.name}</span>
                <span className="grow" />
                {preview.status === 'ready' && (
                  <button type="button" className="detent tiny" onClick={() => void show(preview)}>Show</button>
                )}
                {(preview.status === 'ready' || preview.status === 'starting') && (
                  <>
                    <button type="button" className="detent tiny" disabled={pending} onClick={() => void act(preview, 'preview.restart.run')}>Restart</button>
                    <button type="button" className="detent tiny" disabled={pending} onClick={() => void act(preview, 'preview.stop')}>Stop</button>
                  </>
                )}
                {preview.status === 'stopped' && (
                  <button type="button" className="detent tiny" disabled={pending} onClick={() => void act(preview, 'preview.restart.run')}>Run</button>
                )}
              </div>
              <div className="cx-preview-state">
                {preview.status === 'starting' && <span className="cx-mono" aria-live="polite">{preview.note ?? lastLine[preview.preview_id] ?? 'Starting…'}</span>}
                {preview.status === 'ready' && <span className="cx-mono">{preview.url}</span>}
                {preview.status === 'ready' && preview.note && <span className="faint"> · {preview.note}</span>}
                {preview.status === 'stopped' && <span className="faint">Stopped.</span>}
              </div>
            </div>
          );
        })}
        {failed && (
          <div className="cx-preview-card" role="alert" data-preview={failed.preview_id}>
            {/* No command: an app the person runs themself. It is looked for by itself, and there
                is nothing here to start again or to fix. */}
            <div className="cx-preview-card-title">{failed.name} {failed.command ? 'does not start' : 'is not running'}</div>
            <pre className="cx-preview-card-text">{failed.note ?? 'It stopped and did not come back.'}</pre>
            {failed.command && <div className="cx-preview-card-acts">
              <button type="button" className="detent tiny" disabled={busy === failed.preview_id} onClick={() => void act(failed, 'preview.restart.run')}>Try again</button>
              <span className="grow" />
              <button type="button" className="detent tiny primary" disabled={busy === `fix:${failed.preview_id}`} onClick={() => void fix(failed, [failed.note ?? 'It does not start.'])}>Fix this</button>
            </div>}
          </div>
        )}
        {!failed && troubled && (
          <div className="cx-preview-card" role="alert" data-preview={troubled.preview_id}>
            <div className="cx-preview-card-title">{troubled.name}: {(problems[troubled.preview_id] ?? []).length === 1 ? 'a problem' : `${(problems[troubled.preview_id] ?? []).length} problems`} on the page</div>
            {(problems[troubled.preview_id] ?? []).map((event) => (
              <pre key={event.seq} className="cx-preview-card-text">
                {KIND_WORDS[event.kind] ?? event.kind}: {event.text}
                {event.source ? `\n${event.source}` : ''}
              </pre>
            ))}
            <div className="cx-preview-card-acts">
              <button type="button" className="detent tiny" onClick={() => setProblems((current) => ({ ...current, [troubled.preview_id]: [] }))}>Put away</button>
              <span className="grow" />
              <button
                type="button"
                className="detent tiny primary"
                disabled={busy === `fix:${troubled.preview_id}`}
                onClick={() =>
                  void fix(
                    troubled,
                    (problems[troubled.preview_id] ?? []).map((event) => `${KIND_WORDS[event.kind] ?? event.kind}: ${event.text}${event.url ? ` (${event.url})` : ''}${event.source ? `\nAt ${event.source}.` : ''}`),
                  )
                }
              >
                Fix this
              </button>
            </div>
          </div>
        )}
      </div>
    </section>
  );
}

export default definePlugin({ slot: 'card.preview@1', component: PreviewSection });

/** The project card shows each service’s state, address and controls. */

import { useEffect, useState } from 'react';
import { RpcError, definePlugin, errorMessage, setShared, showPane, useClient, useHost, useQuery, useSelection, useUiPlugins } from '@cortex/sdk';
import './preview.css';

interface Preview {
  preview_id: string;
  project_id: string;
  name: string;
  url: string;
  status: 'starting' | 'ready' | 'failed' | 'stopped';
  command: string;
  workspace?: string;
}

/** Projects whose app this window already started by itself (once each). */
const autoStarted = new Set<string>();

function PreviewSection() {
  const client = useClient();
  const host = useHost();
  const selection = useSelection();
  const { projectId } = selection;
  const design = useUiPlugins().some((plugin) => plugin.slot === 'pane.design@1');
  const previews = useQuery<Preview[]>(
    projectId ? `preview.list:${projectId}` : null,
    async (c) => (await c.call<{ previews: Preview[] }>('preview.list', { project_id: projectId }))?.previews ?? [],
    { topics: ['preview.changed'] },
  );
  const [busy, setBusy] = useState<string | null>(null);
  const [nothingDeclared, setNothingDeclared] = useState(false);
  const list = (previews.data ?? []).filter((preview) => !preview.workspace);

  // Started by itself once per project in this window, when the project says how it runs.
  useEffect(() => {
    if (!projectId || previews.data === undefined || autoStarted.has(projectId)) return;
    autoStarted.add(projectId);
    if (list.some((preview) => preview.status === 'starting' || preview.status === 'ready')) return;
    void start(false);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [projectId, previews.data === undefined]);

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

  if (!projectId) return null;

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
                {preview.status === 'failed' && preview.command && (
                  <button type="button" className="detent tiny" disabled={pending} onClick={() => void act(preview, 'preview.restart.run')}>Try again</button>
                )}
                {preview.status === 'stopped' && (
                  <button type="button" className="detent tiny" disabled={pending} onClick={() => void act(preview, 'preview.restart.run')}>Run</button>
                )}
              </div>
              <div className="cx-preview-state">
                {preview.status === 'starting' && <span className="cx-mono" aria-live="polite">Starting…</span>}
                {preview.status === 'ready' && <span className="cx-mono">{preview.url}</span>}
                {preview.status === 'failed' && <span className="faint">Not running.</span>}
                {preview.status === 'stopped' && <span className="faint">Stopped.</span>}
              </div>
            </div>
          );
        })}
      </div>
    </section>
  );
}

export default definePlugin({ slot: 'card.preview@1', component: PreviewSection });

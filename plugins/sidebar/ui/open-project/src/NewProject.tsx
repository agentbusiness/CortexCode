/**
 * New project, a sheet in two steps.
 *
 * 1. "What do you want to make?": one field and a gallery of starters under it (picture, title,
 *    one line), from the template library (`templates.list {kind: "starter"}`). Typing orders the
 *    gallery by the library's search (`templates.search {kind: "starter", query}`), best first;
 *    Enter takes the first. A click takes that one.
 * 2. Only that starter's variables, their defaults filled (text, a row of choices, a switch), and
 *    where the folder goes (`~/Projects`, Change… opens the native folder dialog). Make runs
 *    `templates.project.create.run`; its lines (`templates.progress`) show as they come, with the
 *    time. A starter that takes a backend (`meta.backend` not `none`) asks one more thing as one
 *    row of choices, "Where should this run?"; the backend is picked from the answer as the
 *    conversation's route NEW picks it (`templates.search {kind: "backend", facts}`: the
 *    `default`-tagged fit for this computer or later, the best fit for a place) and passed with
 *    its `host`. The new project is selected, a conversation starts in it, and the sentence typed in
 *    step 1 is sent there as the first message, so it runs as a normal plan on the running app.
 *
 * Escape goes back a step, then closes.
 */

import { useEffect, useMemo, useRef, useState } from 'react';
import { createPortal } from 'react-dom';
import { duration, errorMessage, useClient, useEvent, useHost, useNow, useQuery, useSlotInfo, type Project } from '@cortex/sdk';

interface Starter { name: string; kind: string; title: string; summary: string; tags: string[]; preview: boolean }
interface Variable { name: string; type: 'text' | 'choice' | 'toggle'; label: string; default?: unknown; choices?: string[] }
interface StarterItem { name: string; title: string; description: string; variables?: Variable[]; meta?: { backend?: string; framework?: string } }
interface BackendHit { name: string; title: string; tags?: string[] }
interface Created { project_id: string; root: string; preview: boolean }
interface ProgressEvent { job_id?: string; line?: string; state?: string }

const FLOW = 'chatflow-coding';
const DEFAULT_PARENT = '~/Projects';

/** The places "Where should this run?" offers, in order (host ids, as the route NEW offers them). */
const PLACES: Array<{ id: string; label: string }> = [
  { id: 'local', label: 'On my computer only' },
  { id: 'own-server', label: 'My own server' },
  { id: 'vercel', label: 'Vercel' },
  { id: 'netlify', label: 'Netlify' },
  { id: 'cloudflare', label: 'Cloudflare' },
  { id: 'render', label: 'Render' },
  { id: 'fly', label: 'Fly.io' },
  { id: 'railway', label: 'Railway' },
  { id: 'later', label: 'Decide later' },
];
/** For a starter whose backend is optional: no accounts and no saved data, so no backend. */
const NO_DATA = { id: 'none', label: 'Nothing to save' };

const hasTag = (hit: BackendHit, tag: string) => (hit.tags ?? []).includes(tag);

/** The backend for a starter and a place, as the route NEW picks it without a model step. */
async function backendFor(client: ReturnType<typeof useClient>, query: string, framework: string, place: string): Promise<{ backend: string; host: string }> {
  const host = place === 'later' ? '' : `host-${place}`;
  const search = async (hosts: string[] | null) => {
    const facts: Record<string, unknown> = {};
    if (framework) facts.framework = framework;
    if (hosts) facts.hosts = hosts;
    const found = await client.call<{ hits: BackendHit[] }>('templates.search', { kind: 'backend', query, facts, limit: 6 });
    return (found?.hits ?? []).filter((hit) => !hasTag(hit, 'no-data'));
  };
  const byDefault = (hits: BackendHit[]) => hits.find((hit) => hasTag(hit, 'default')) ?? hits[0];
  if (place === 'local' || place === 'later') return { backend: byDefault(await search(null))?.name ?? '', host };
  const fits = await search([place]);
  const hit = fits[0] ?? byDefault(await search(null));
  return { backend: hit?.name ?? '', host };
}

/** A starter's picture, or a plain tile with its initial when it has none. */
function Picture({ starter }: { starter: Starter }) {
  const picture = useQuery<string>(starter.preview ? `templates.preview:${starter.name}` : null,
    async (c) => (await c.call<{ data_url: string }>('templates.preview.get', { name: starter.name }))?.data_url ?? '');
  if (picture.data) return <img className="cx-newp-pic" src={picture.data} alt="" />;
  return <span className="cx-newp-pic cx-newp-tile" aria-hidden="true">{starter.title.charAt(0)}</span>;
}

export function NewProject({ onClose, onOpened }: { onClose: () => void; onOpened: (project: Project) => Promise<void> }) {
  const client = useClient();
  const host = useHost();
  const owner = useSlotInfo();
  const starters = useQuery<Starter[]>('templates.list:starter', async (c) => (await c.call<{ items: Starter[] }>('templates.list', { kind: 'starter' }))?.items ?? [],
    { topics: ['templates.changed', 'plugin.swapped'] });
  const [wish, setWish] = useState('');
  const [ranked, setRanked] = useState<string[] | null>(null);
  const [chosen, setChosen] = useState<StarterItem | null>(null);
  const [values, setValues] = useState<Record<string, unknown>>({});
  const [parent, setParent] = useState(DEFAULT_PARENT);
  const [place, setPlace] = useState('later');
  const [busy, setBusy] = useState<{ job: string; started: number } | null>(null);
  const [lines, setLines] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);
  const now = useNow(500, busy !== null);
  const dialog = useRef<HTMLDivElement>(null);
  const back = useRef<() => void>(onClose);
  back.current = () => {
    if (busy) return;
    if (chosen) { setChosen(null); setError(null); } else onClose();
  };

  // The dialog pattern: focus moves in, Escape goes back a step, focus returns where it was.
  useEffect(() => {
    const before = document.activeElement instanceof HTMLElement ? document.activeElement : null;
    dialog.current?.querySelector('input')?.focus({ preventScroll: true });
    const onKey = (event: KeyboardEvent) => {
      if (event.key !== 'Escape' || event.defaultPrevented) return;
      event.preventDefault();
      back.current();
    };
    document.addEventListener('keydown', onKey);
    return () => {
      document.removeEventListener('keydown', onKey);
      if (before?.isConnected) before.focus({ preventScroll: true });
    };
  }, []);

  // The library orders the gallery by what is typed (a moment after the last key).
  useEffect(() => {
    const query = wish.trim();
    if (!query) { setRanked(null); return; }
    let live = true;
    const timer = setTimeout(() => {
      client.call<{ hits: Array<{ name: string }> }>('templates.search', { kind: 'starter', query, limit: 24 })
        .then((found) => { if (live) setRanked(found?.hits?.map((hit) => hit.name) ?? []); })
        .catch(() => { if (live) setRanked(null); });
    }, 250);
    return () => { live = false; clearTimeout(timer); };
  }, [client, wish]);

  const gallery = useMemo(() => {
    const all = starters.data ?? [];
    if (!ranked) return all;
    const order = new Map(ranked.map((name, at) => [name, at]));
    return all.filter((starter) => order.has(starter.name)).sort((a, b) => (order.get(a.name) ?? 0) - (order.get(b.name) ?? 0));
  }, [starters.data, ranked]);

  // The job's lines, by its id (a ref: the handler sees the job started after it was made).
  const job = useRef<string | null>(null);
  useEvent('templates.progress', (_topic, data) => {
    const event = data as ProgressEvent;
    if (job.current && event.job_id === job.current && event.line) setLines((current) => [...current, event.line as string]);
  });

  const choose = async (starter: Starter) => {
    setError(null);
    try {
      const item = await client.call<StarterItem>('templates.get', { name: starter.name });
      const initial: Record<string, unknown> = {};
      for (const variable of item.variables ?? []) initial[variable.name] = variable.default ?? (variable.type === 'toggle' ? false : '');
      setValues(initial);
      setPlace(item.meta?.backend === 'optional' ? NO_DATA.id : 'later');
      setChosen(item);
      setTimeout(() => dialog.current?.querySelector<HTMLInputElement>('.cx-newp-vars input')?.focus({ preventScroll: true }), 0);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const changeFolder = async () => {
    if (!host.shell) { setError('Choosing a folder needs the CortexCode app.'); return; }
    const path = await host.shell.pickFolder('Where should the new project go?');
    if (path) setParent(path);
  };

  const make = async () => {
    if (!chosen || busy) return;
    const id = `job-${Math.random().toString(36).slice(2, 14)}`;
    job.current = id;
    setError(null);
    setLines([]);
    setBusy({ job: id, started: Date.now() });
    try {
      const slot = chosen.meta?.backend ?? 'none';
      const backend = slot !== 'none' && place !== NO_DATA.id
        ? await backendFor(client, wish.trim() || chosen.title, chosen.meta?.framework ?? '', place)
        : { backend: '', host: '' };
      const made = await client.call<Created>('templates.project.create.run', {
        starter: chosen.name, parent_dir: parent, variables: values, job_id: id, preview: true, backend: backend.backend, host: backend.host,
      });
      const project = await client.call<Project>('frame.project.get', { id: made.project_id });
      await onOpened(project);
      const sentence = wish.trim();
      if (sentence) {
        const session = await client.call<{ id: string }>('frame.session.create', { project_id: made.project_id, kind: 'chat', title: '' });
        await client.call(`${FLOW}.turn`, { session_id: session.id, text: sentence, mode: 'auto' });
      }
      onClose();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const set = (name: string, value: unknown) => setValues((current) => ({ ...current, [name]: value }));
  const root = document.getElementById('cc') ?? document.body;
  return createPortal(
    <div className="sheet-scrim open" data-slot={owner.slot} data-plugin-id={owner.pluginId} data-portal="new-project">
      <div ref={dialog} className="sheet cx-np cx-newp" role="dialog" aria-modal="true" aria-label="New project">
        <form onSubmit={(event) => {
          event.preventDefault();
          if (chosen) void make();
          else if (gallery[0]) void choose(gallery[0]);
        }}>
          <div className="sheet-h">
            <span className="ap">{chosen ? chosen.title : 'New project'}</span>
            <span className="grow" />
            <button className="detent" type="button" onClick={() => back.current()} disabled={busy !== null}>{chosen ? 'Back' : 'Close'}</button>
          </div>
          {!chosen ? (
            <div className="sheet-b">
              <label className="fld">
                <span className="ap faint">What do you want to make?</span>
                <input type="text" value={wish} placeholder="A site for my bakery with the opening hours" spellCheck autoComplete="off" data-field="wish"
                  onChange={(event) => setWish(event.target.value)} />
              </label>
              {starters.data ? (
                gallery.length ? (
                  <ul className="cx-newp-gallery" role="listbox" aria-label="Starters">
                    {gallery.map((starter, at) => (
                      <li key={starter.name}>
                        <button type="button" role="option" aria-selected={at === 0 && ranked !== null} data-starter={starter.name} onClick={() => void choose(starter)}>
                          <Picture starter={starter} />
                          <span className="t">{starter.title}</span>
                          <span className="d">{starter.summary}</span>
                        </button>
                      </li>
                    ))}
                  </ul>
                ) : <p className="hint">No starter fits these words; try what the project is for (a shop, a blog, a phone app).</p>
              ) : starters.error ? <p className="inline-error">The template library did not answer: {starters.error}. Check the Templates plugin in Settings &gt; Plugins.</p>
                : <p className="hint">Reading the starters…</p>}
              {error && <p className="inline-error" role="alert">{error}</p>}
            </div>
          ) : (
            <div className="sheet-b">
              <p className="hint">{chosen.description}</p>
              <div className="cx-newp-vars">
                {(chosen.variables ?? []).map((variable) => (
                  variable.type === 'choice' ? (
                    <div className="fld" key={variable.name}>
                      <span className="ap faint">{variable.label}</span>
                      <div className="cx-newp-choices" role="radiogroup" aria-label={variable.label}>
                        {(variable.choices ?? []).map((choice) => (
                          <button key={choice} type="button" role="radio" aria-checked={values[variable.name] === choice} className="detent"
                            onClick={() => set(variable.name, choice)}>{choice}</button>
                        ))}
                      </div>
                    </div>
                  ) : variable.type === 'toggle' ? (
                    <label className="fld cx-newp-toggle" key={variable.name}>
                      <input type="checkbox" checked={values[variable.name] === true} onChange={(event) => set(variable.name, event.target.checked)} />
                      <span>{variable.label}</span>
                    </label>
                  ) : (
                    <label className="fld" key={variable.name}>
                      <span className="ap faint">{variable.label}</span>
                      <input type="text" value={String(values[variable.name] ?? '')} spellCheck={false} autoComplete="off" data-field={variable.name}
                        onChange={(event) => set(variable.name, event.target.value)} />
                    </label>
                  )
                ))}
                {(chosen.meta?.backend ?? 'none') !== 'none' && (
                  <div className="fld">
                    <span className="ap faint">Where should this run?</span>
                    <div className="cx-newp-choices" role="radiogroup" aria-label="Where should this run?">
                      {(chosen.meta?.backend === 'optional' ? [NO_DATA, ...PLACES] : PLACES).map((option) => (
                        <button key={option.id} type="button" role="radio" aria-checked={place === option.id} className="detent"
                          disabled={busy !== null} onClick={() => setPlace(option.id)}>{option.label}</button>
                      ))}
                    </div>
                  </div>
                )}
                <div className="fld">
                  <span className="ap faint">Folder</span>
                  <div className="cx-np-row">
                    <span className="cx-mono cx-np-path">{parent}/{String(values.name ?? chosen.name)}</span>
                    <span className="grow" />
                    <button className="detent" type="button" disabled={busy !== null} onClick={() => void changeFolder()}>Change…</button>
                  </div>
                </div>
              </div>
              {(busy || lines.length > 0) && (
                <ol className="cx-newp-lines" aria-live="polite">
                  {lines.map((line, at) => <li key={at}>{line}</li>)}
                  {busy && !lines.length && <li>Starting…</li>}
                </ol>
              )}
              {error && <p className="inline-error" role="alert">{error}</p>}
            </div>
          )}
          <div className="sheet-f">
            {busy && <span className="ap faint">{duration(now - busy.started)}</span>}
            <span className="grow" />
            {chosen && (
              <button className="detent" type="submit" data-action="make-project" disabled={busy !== null}>
                {busy ? 'Making…' : 'Make the project'}
              </button>
            )}
          </div>
        </form>
      </div>
    </div>,
    root,
  );
}

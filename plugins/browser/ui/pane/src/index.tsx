/**
 * pane.browser@1 — the agent browser's chrome: tabs, an address field and its buttons, and the
 * region the shell lays the live page over (an Electron `WebContentsView`, positioned from the
 * bounds this pane reports). The page itself is the shell's; agents drive the same tabs through
 * `browser.*`, so the person watches what the agent sees. Two things start from a page: Make a
 * mockup copies it into an editable screen of the Design view (`design.capture.run`, when the
 * design plugin is installed), and Comment lets the person click a part of it (`browser.pick`,
 * topic `browser.picked`) and say what should change there; the comment goes to the conversation
 * with the part's selector and, where the page can say, its place in the source, so Cortex can
 * look at exactly that part. A page of the project's running app (a preview's) is commented on in
 * the Design view's Live surface instead, where the same picker runs: Comment goes there.
 *
 * Tabs kept by another view (`owner`: a preview's, the Design view's All sizes) are not in the
 * strip; this view stays a plain browser.
 */

import { useEffect, useRef, useState } from 'react';
import {
  definePlugin,
  errorMessage,
  runtime,
  setShared,
  showPane,
  useBrowserPlacement,
  useClient,
  useEvent,
  useHost,
  useQuery,
  useSelection,
  useShared,
  useUiPlugins,
  type BrowserTab,
  type BrowserTabsEvent,
  type SourcePlace,
  ServiceProblem,
} from '@cortex/sdk';
import { say, sessionFor } from './say';
import './browser.css';

/** A part of the page the person clicked while picking (topic `browser.picked`). */
interface Picked {
  tab_id: string;
  selector: string;
  tag: string;
  text: string;
  /** The component that drew the part, where the page's framework names one. */
  component?: string | null;
  /** Where the part comes from in the source, where the page can say. */
  source?: SourcePlace | null;
  session_id?: string | null;
}

/** A preview of the project's app (`preview.list`), as far as this view needs it. */
interface PreviewRef {
  preview_id: string;
  url: string;
  tab_id?: string | null;
}

/** The same site: scheme, host and port. */
function sameOrigin(a: string, b: string): boolean {
  try {
    return new URL(a).origin === new URL(b).origin;
  } catch {
    return false;
  }
}

function BrowserPane({ active }: { active?: boolean }) {
  const client = useClient();
  const host = useHost();
  const selection = useSelection();
  const { sessionId, projectId } = selection;
  // Make a mockup is the design plugin's: offered only while its view is installed.
  const design = useUiPlugins().some((plugin) => plugin.slot === 'pane.design@1');
  const [defaultMode] = useShared<'ask' | 'auto'>('agents.defaultMode', 'auto');
  const [busy, setBusy] = useState<'mockup' | 'comment' | null>(null);
  // The tab the person is picking a part on (null: not picking), the part picked, the comment on it.
  const [picking, setPicking] = useState<string | null>(null);
  const [picked, setPicked] = useState<Picked | null>(null);
  const [comment, setComment] = useState('');
  const tabs = useQuery<BrowserTabsEvent>('browser.tabs', (c) => c.call<BrowserTabsEvent>('browser.tabs', {}));
  const [address, setAddress] = useState('');
  const [editing, setEditing] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const region = useRef<HTMLDivElement>(null);

  // The shell publishes the tab list whenever it changes; the cache takes it as it comes.
  useEffect(() => runtime().client.on('browser.tabs', (_topic, data) => {
    runtime().queries.write<BrowserTabsEvent>('browser.tabs', () => data as BrowserTabsEvent);
  }), []);

  const all = tabs.data?.tabs ?? [];
  // Tabs another view keeps (a preview's, the Design view's) are shown there, not here.
  const list = all.filter((tab) => !tab.owner);
  const activeId = tabs.data?.active ?? list.at(-1)?.tab_id ?? null;
  const current = all.find((tab) => tab.tab_id === activeId) ?? null;
  useEffect(() => {
    if (!editing) setAddress(current?.url ?? '');
  }, [current?.url, editing]);

  // Report where the page goes; nothing is shown while the pane is not in front.
  // A floating panel (the card, settings) over the pane: the native page steps back while it is open.
  const [overlay] = useShared<boolean>('overlay.open', false);
  // The place `browser` shows the Browser view's own tab (the shell's active tab).
  const shown = Boolean(active) && current !== null && !overlay;
  useBrowserPlacement(host.shell, 'browser', null, region, { shown });

  const run = async (method: string, params: Record<string, unknown>) => {
    setError(null);
    try {
      await client.call(method, params);
      await tabs.refresh();
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const go = async () => {
    const url = address.trim();
    if (!url) return;
    setEditing(false);
    if (current) await run('browser.navigate', { tab_id: current.tab_id, url });
    else await run('browser.open', { url, session_id: sessionId });
  };

  // ─── from a page: a mockup of it, a comment on one part of it ────────────────────────────────
  const makeMockup = async () => {
    if (!current || !projectId) return;
    setBusy('mockup');
    setError(null);
    try {
      const made = await client.call<{ mockup: { id: string } }>('design.capture.run', { project_id: projectId, tab_id: current.tab_id, ...(sessionId ? { session_id: sessionId } : {}) });
      setShared('design.compare', null);
      setShared('design.mode', 'look');
      setShared('design.mockup', made.mockup.id);
      showPane('design');
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  // The comment row belongs to the tab in front; the toggle shows the tab's own `picking` flag (the
  // picker is on in the page), which the shell publishes with the tab list.
  const pickingHere = picking !== null && picking === activeId;
  const pickerOn = current?.picking ?? (pickingHere && picked === null);
  const pick = async (on: boolean) => {
    if (!current) return;
    setError(null);
    try {
      // A page of the project's running app is commented on in the Design view's Live surface.
      if (on && design && projectId) {
        const preview = await previewOf(current);
        if (preview) {
          setShared('design.preview', preview.preview_id);
          setShared('design.surface', 'live');
          setShared('design.mode', 'comment');
          setShared('design.pick', null);
          showPane('design');
          return;
        }
      }
      await client.call('browser.pick', { tab_id: current.tab_id, on, hold: on, ...(sessionId ? { session_id: sessionId } : {}) });
      setPicking(on ? current.tab_id : null);
      setPicked(null);
      if (!on) setComment('');
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };
  /** The preview whose page this tab shows: the tab it keeps, or one at the same address. */
  const previewOf = async (tab: BrowserTab): Promise<PreviewRef | null> => {
    let previews: PreviewRef[] = [];
    try {
      previews = (await client.call<{ previews: PreviewRef[] }>('preview.list', { project_id: projectId }))?.previews ?? [];
    } catch {
      // No preview plugin: every page is commented on here.
      return null;
    }
    return previews.find((item) => tab.owner === `preview:${item.preview_id}` || item.tab_id === tab.tab_id)
      ?? previews.find((item) => item.url && sameOrigin(item.url, tab.url))
      ?? null;
  };
  // Picking belongs to one tab: another tab in front (or this pane gone) ends it on the page. The
  // page itself stops picking at each click (`browser.picked`); Pick another turns it on again.
  const pickingRef = useRef<string | null>(null);
  pickingRef.current = picking;
  useEffect(() => {
    if (picking === null || picking === activeId) return;
    void client.call('browser.pick', { tab_id: picking, on: false }).catch(() => undefined);
    setPicking(null);
    setPicked(null);
    setComment('');
  }, [picking, activeId, client]);
  useEffect(() => () => {
    if (pickingRef.current !== null) void client.call('browser.pick', { tab_id: pickingRef.current, on: false }).catch(() => undefined);
  }, [client]);
  // The tab's flag is the truth about the page: picking turned on from elsewhere opens the row
  // here, and picking that ended with no part picked (the page went elsewhere) closes it. A click
  // on a part also ends picking on the page; then the part picked keeps the row open.
  const pickedRef = useRef<Picked | null>(null);
  pickedRef.current = picked;
  const flagTab = current?.tab_id ?? null;
  const flag = current?.picking;
  useEffect(() => {
    if (flagTab === null || flag === undefined) return;
    if (flag) {
      if (pickingRef.current !== flagTab) {
        setPicking(flagTab);
        setPicked(null);
        setComment('');
      }
    } else if (pickingRef.current === flagTab && pickedRef.current === null) {
      setPicking(null);
    }
  }, [flagTab, flag]);
  useEvent('browser.picked', (_topic, data) => {
    const part = data as Partial<Picked> | null;
    // A pick on the tab in front counts whichever of the two arrived first: this event, or the tab
    // list saying that picking is off again.
    if (!part || typeof part.selector !== 'string' || typeof part.tab_id !== 'string' || part.tab_id !== (picking ?? activeId)) return;
    setPicking(part.tab_id);
    setPicked({
      tab_id: part.tab_id,
      selector: part.selector,
      tag: typeof part.tag === 'string' ? part.tag : '',
      text: typeof part.text === 'string' ? part.text.trim() : '',
      component: typeof part.component === 'string' ? part.component : null,
      source: part.source && typeof part.source.file === 'string' ? part.source : null,
    });
  });
  const sendComment = async () => {
    const text = comment.trim();
    if (!picked || !text) return;
    setBusy('comment');
    setError(null);
    try {
      const session = await sessionFor(client, selection);
      const page = all.find((tab) => tab.tab_id === picked.tab_id)?.url ?? '';
      const about = [
        `About one part of the page ${page} (tab:${picked.tab_id}):`,
        `selector: ${picked.selector}`,
        picked.tag ? `tag: ${picked.tag}` : '',
        picked.text ? `text: ${picked.text}` : '',
        picked.component ? `component: ${picked.component}` : '',
        picked.source ? `source: ${picked.source.file}${picked.source.line > 0 ? `:${picked.source.line}` : ''}` : '',
        `Look at that part first (look tab:${picked.tab_id} ${picked.selector}), then: ${text}`,
      ].filter(Boolean).join('\n');
      await say(client, session, about, defaultMode);
      setPicking(null);
      setPicked(null);
      setComment('');
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };

  const unavailable = tabs.error && !tabs.data;
  return (
    <div className="cx-browser" data-build={__CORTEX_BUILD__} data-tabs={list.length} data-active-tab={activeId ?? ''}>
      <div className="bar cx-browser-bar">
        <button className="detent" type="button" disabled={!current} onClick={() => current && void run('browser.back', { tab_id: current.tab_id })}>Back</button>
        <button className="detent" type="button" disabled={!current} onClick={() => current && void run('browser.forward', { tab_id: current.tab_id })}>Forward</button>
        <button className="detent" type="button" disabled={!current} onClick={() => current && void run('browser.reload', { tab_id: current.tab_id })}>Reload</button>
        <label className="field cx-address">
          <input
            type="text"
            value={address}
            placeholder="Address"
            aria-label="Address"
            spellCheck={false}
            onFocus={() => setEditing(true)}
            onBlur={() => setEditing(false)}
            onChange={(event) => setAddress(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Enter') {
                event.preventDefault();
                void go();
              }
            }}
          />
        </label>
        <button className="detent send" type="button" disabled={!address.trim()} onClick={() => void go()}>Go</button>
        {design && (
          <button className="detent" type="button" data-action="mockup" disabled={!current || !projectId || busy !== null}
            title="Copy this page as it looks now into an editable screen in Design" onClick={() => void makeMockup()}>
            {busy === 'mockup' ? 'Copying the page…' : 'Make a mockup'}
          </button>
        )}
        {current && (
          <button className="detent" type="button" data-action="pick" aria-pressed={pickerOn}
            title={pickerOn || pickingHere ? 'Stop commenting on this page' : 'Click a part of the page and say what should change there'}
            onClick={() => void pick(!(pickerOn || pickingHere))}>Comment</button>
        )}
      </div>
      <div className="cx-browser-tabs">
        {list.map((tab: BrowserTab) => (
          <span key={tab.tab_id} className={`cx-btab${tab.tab_id === activeId ? ' on' : ''}`}>
            <button type="button" className="cx-btab-pick" onClick={() => void run('browser.select', { tab_id: tab.tab_id })} title={tab.url}>
              {tab.loading ? '… ' : ''}{tab.title || tab.url || 'New tab'}
            </button>
            <button type="button" className="cx-btab-close" onClick={() => void run('browser.close', { tab_id: tab.tab_id })} aria-label={`Close ${tab.title || tab.url}`}>Close</button>
          </span>
        ))}
        <button className="detent" type="button" onClick={() => void run('browser.open', { url: address.trim() || 'about:blank', session_id: sessionId })}>New tab</button>
      </div>
      {pickingHere && (
        <div className="cx-browser-pick" data-picked={picked ? 'true' : 'false'}>
          {picked ? (
            <>
              <span className="ap live cx-browser-picked" title={picked.selector}>{picked.component || picked.tag || 'part'}{picked.text ? ` · ${picked.text}` : ''}</span>
              <label className="field cx-browser-comment">
                <input
                  type="text"
                  value={comment}
                  autoFocus
                  placeholder="What should change here"
                  aria-label="Comment on this part"
                  onChange={(event) => setComment(event.target.value)}
                  onKeyDown={(event) => {
                    if (event.key === 'Enter') {
                      event.preventDefault();
                      void sendComment();
                    } else if (event.key === 'Escape') {
                      // Escape leaves commenting: the picker is turned off on the page too.
                      event.preventDefault();
                      void pick(false);
                    }
                  }}
                />
              </label>
              <button className="detent send" type="button" data-action="send-comment" disabled={!comment.trim() || busy !== null} onClick={() => void sendComment()}>{busy === 'comment' ? 'Sending…' : 'Send'}</button>
              <button className="detent" type="button" data-action="another" disabled={busy !== null} onClick={() => void pick(true)}>Pick another</button>
            </>
          ) : (
            <>
              <span className="ap faint">Click a part of the page to comment on it.</span>
              <span className="grow" />
              <button className="detent" type="button" data-action="stop-pick" onClick={() => void pick(false)}>Cancel</button>
            </>
          )}
        </div>
      )}
      {error && <p className="inline-error" role="alert">{error}</p>}
      <div className="cx-browser-region" ref={region} data-visible={shown ? 'true' : 'false'}>
        {unavailable && <ServiceProblem service="browser" state={tabs} className="empty-line" />}
        {!unavailable && list.length === 0 && <p className="empty-line">No page open. Type an address, or let an agent open one.</p>}
        {!host.shell && <p className="hint">Pages show here inside the CortexCode app.</p>}
      </div>
    </div>
  );
}

export default definePlugin({ slot: 'pane.browser@1', component: BrowserPane });

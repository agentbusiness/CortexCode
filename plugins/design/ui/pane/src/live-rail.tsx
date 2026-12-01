/**
 * The live comment rail, beside the Live surface while Comment is on (plan 4.2-4.4).
 *
 * - A pick (`design.pick`) opens the comment field; saving keeps it as a record
 *   (`design.live.comment.create`) with its source place, selector, text hash, route, device and a
 *   crop, and the picker runs again (`design.pick` back to null).
 * - The comments are listed across routes and sizes, the page in view first, newest first in each.
 *   Their pins are drawn in the page by its helper (`live-world.ts`), found again after a reload by
 *   source place, then selector, then text; one found nowhere stays here, "Lost its place", with
 *   its picture.
 * - A press on a comment goes to its route at its size and lights its pin; a press on a pin in the
 *   page lights its comment here.
 * - "Pin after I open it": the picker waits while the person opens a menu or a dialog (the clicks
 *   are kept as the steps to reach it), then Pin it brings the picker back, held still.
 * - Send all (the one primary act): every open comment as one message, numbered like the pins.
 * - A member's app (from the mesh): the comments are not kept here. Each goes to the member as it
 *   is saved, with its crop taken here (`design.boards.live.comment.send`); the member's computer
 *   keeps it and sends it to its own conversation. This rail lists them as "Sent to <computer>".
 */

import { useEffect, useMemo, useRef, useState } from 'react';
import { errorMessage, useClient, useHost, useQuery, useSelection, useShared, type BrowserDevice } from '@cortex/sdk';
import type { LivePick, LiveTarget } from './live';
import { inPage, routeOf, stampOf, textHash, urlOf, usePageEvents } from './live-world';
import { cropOf, sendRemoteComments } from './mesh';
import { sessionFor } from './say';
import type { LiveComment } from './types';

/** A comment on a member's app, sent from here (kept on the member's computer, listed here until the rail goes). */
interface SentComment extends LiveComment {
  /** sent: in the member's conversation; kept: on the member's computer, not yet sent there. */
  delivered: 'sent' | 'kept';
}

/** Where an element comes from, in a few words: `src/app.tsx, line 12`. */
export function sourceWords(pick: { source?: { file: string; line: number } | null }): string {
  const source = pick.source;
  if (!source) return '';
  return source.line > 0 ? `${source.file}, line ${source.line}` : source.file;
}

const KIND: Record<string, string> = {
  a: 'link', button: 'button', img: 'picture', input: 'field', textarea: 'field', select: 'choice', nav: 'navigation', ul: 'list', ol: 'list', li: 'list item',
  h1: 'heading', h2: 'heading', h3: 'heading', h4: 'heading', h5: 'heading', h6: 'heading', p: 'paragraph', svg: 'icon', form: 'form', table: 'table', header: 'header',
  footer: 'footer', main: 'main part', section: 'section', aside: 'side part', label: 'label', span: 'text', div: 'box',
};

/** What a person calls an element: "the button", "an area". */
export function elementName(tag: string, area?: boolean): string {
  if (area) return 'an area';
  return KIND[tag] ?? (tag || 'part');
}

const STATE_WORDS: Record<string, string> = { open: 'not sent yet', sent: 'sent', resolved: 'resolved' };

/** A comment's picture, read when it is shown (`design.live.crop.read`). */
function Crop({ comment }: { comment: LiveComment }) {
  const pictures = useQuery<string>(
    comment.crop_path ? `design.live.crop.read:${comment.id}` : null,
    async (c) => {
      const read = await c.call<{ mime: string; data: string }>('design.live.crop.read', { comment_id: comment.id });
      return `data:${read.mime};base64,${read.data}`;
    },
  );
  if (!pictures.data) return null;
  return <img className="cx-live-crop" src={pictures.data} alt={`What comment ${comment.text.slice(0, 40)} was on`} />;
}

export function LiveRail({ target, pick, devices, onPickDone }: {
  /** The running page in view; null while there is none. */
  target: LiveTarget | null;
  /** The part picked; null while the person is picking. */
  pick: LivePick | null;
  devices: readonly BrowserDevice[];
  /** The pick is done with (saved, Pick another, Esc): the picker runs again. */
  onPickDone: () => void;
}) {
  const client = useClient();
  const host = useHost();
  const selection = useSelection();
  const projectId = target?.projectId ?? selection.projectId ?? null;
  const [defaultMode] = useShared<'ask' | 'auto'>('agents.defaultMode', 'auto');
  const [paused, setPaused] = useShared<boolean>('design.pickPaused', false);
  const [, setDevice] = useShared<string | null>('design.device', null);
  const [, setLandscape] = useShared<boolean>('design.landscape', false);
  const [, setAllSizes] = useShared<boolean>('design.allSizes', false);
  const [text, setText] = useState('');
  const [busy, setBusy] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [hot, setHot] = useState<string | null>(null);
  const [found, setFound] = useState<Map<string, string | null>>(new Map());
  // The clicks that opened the state commented on ("Pin after I open it"), for the next comment.
  const steps = useRef<string[]>([]);
  const rail = useRef<HTMLElement>(null);

  const member = target?.member ?? null;
  const [sentHere, setSentHere] = useState<SentComment[]>([]);
  const memberKey = member && target ? `${member.node}|${target.previewId}` : '';
  useEffect(() => setSentHere([]), [memberKey]);
  const list = useQuery<LiveComment[]>(
    projectId && !member ? `design.live.comment.list:${projectId}` : null,
    async (c) => (await c.call<{ comments: LiveComment[] }>('design.live.comment.list', { project_id: projectId }))?.comments ?? [],
    { topics: ['design.live.changed'], when: (_topic, data) => (data as { project_id?: string } | null)?.project_id === projectId },
  );
  const previewId = target?.previewId ?? null;
  const comments = useMemo<LiveComment[]>(
    () => (member ? sentHere : (list.data ?? []).filter((comment) => !previewId || comment.preview_id === previewId)),
    [member, sentHere, list.data, previewId],
  );
  // A pin's number: its place among the comments not resolved, oldest first (as the message says).
  const numbers = useMemo(() => new Map(comments.filter((comment) => comment.state !== 'resolved').map((comment, index) => [comment.id, index + 1])), [comments]);
  const route = target ? routeOf(target.url) : null;
  const here = useMemo(() => comments.filter((comment) => comment.route === route && comment.state !== 'resolved'), [comments, route]);
  const open = comments.filter((comment) => comment.state === 'open').length;
  const drawing = Boolean(target && !target.loading && !target.allSizes);

  // ─── the pins in the page ──────────────────────────────────────────────────────────────────
  const pinKey = drawing ? `${target!.tabId}|${target!.url}|${here.map((comment) => `${comment.id}:${comment.state}`).join(',')}` : '';
  useEffect(() => {
    if (!drawing || !target) return;
    const pins = here.map((comment) => ({
      id: comment.id, n: numbers.get(comment.id) ?? 0, src: stampOf(comment.source), selector: comment.selector, hash: comment.text_hash,
      tag: comment.tag, box: comment.box, area: comment.area ?? null, state: comment.state, text: comment.text,
    }));
    void inPage<{ found?: Array<{ id: string; how: string | null }> }>(client, target.tabId, { op: 'pins', pins })
      .then((answer) => setFound(new Map((answer.found ?? []).map((item) => [item.id, item.how]))))
      .catch(() => undefined);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pinKey, client]);
  useEffect(() => {
    if (!drawing || !target) return;
    void inPage(client, target.tabId, { op: 'light', id: hot ?? '' }).catch(() => undefined);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [hot, pinKey, client]);
  usePageEvents(client, target?.tabId ?? null, drawing, `${target?.url ?? ''}|${target?.loading ?? ''}`, (event) => {
    if (event.type === 'pin' && event.id) setHot(event.id);
    else if (event.type === 'pins' && event.found) setFound(new Map(event.found.map((item) => [item.id, item.how])));
  });
  useEffect(() => {
    if (!hot) return;
    rail.current?.querySelector<HTMLElement>(`[data-comment="${CSS.escape(hot)}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [hot]);

  // ─── acts ──────────────────────────────────────────────────────────────────────────────────
  const act = async (name: string, run: () => Promise<unknown>) => {
    setBusy(name);
    setProblem(null);
    try {
      await run();
    } catch (cause) {
      setProblem(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };
  const done = () => {
    setText('');
    onPickDone();
  };
  /** A member's app: the comment goes to the member now, with its crop taken here. */
  const sendToMember = async () => {
    if (!pick || !target || !member) return;
    const words = text.trim();
    const comment = {
      route: routeOf(pick.url),
      device: pick.device,
      landscape: pick.landscape,
      selector: pick.selector,
      text_hash: textHash(pick.text ?? ''),
      tag: pick.tag,
      ...(pick.source ? { source: pick.source } : {}),
      box: pick.box,
      ...(pick.area ? { area: pick.area } : {}),
      text: words,
      steps: steps.current,
      crop: await cropOf(client, pick.tab_id, pick.area ?? pick.box),
    };
    const result = await sendRemoteComments(client, member.node, target.previewId, [comment]);
    const id = `sent-${Date.now().toString(36)}`;
    setSentHere((current) => [...current, {
      id, project_id: target.projectId, preview_id: target.previewId, route: comment.route, device: comment.device, landscape: comment.landscape,
      selector: comment.selector, text_hash: comment.text_hash, tag: comment.tag, source: pick.source ?? null, box: comment.box, area: pick.area ?? null,
      text: words, state: 'sent', created_ms: Date.now(), delivered: result.sent > 0 ? 'sent' : 'kept',
    }]);
    steps.current = [];
    setHot(id);
    host.notify(result.sent > 0 ? `Sent to ${member.computer}.` : `${member.computer} keeps it; it goes to its conversation there.`);
    done();
  };
  const save = () => void act('save', async () => {
    if (member) return sendToMember();
    if (!pick || !projectId || !text.trim()) return;
    const previewOf = pick.preview_id ?? previewId;
    if (!previewOf) throw new Error('The running app is not known. Show it here, then pick the part again.');
    const made = await client.call<{ comment: LiveComment }>('design.live.comment.create', {
      project_id: projectId,
      preview_id: previewOf,
      tab_id: pick.tab_id,
      route: routeOf(pick.url),
      device: pick.device,
      landscape: pick.landscape,
      selector: pick.selector,
      text_hash: textHash(pick.text ?? ''),
      tag: pick.tag,
      ...(pick.source ? { source: pick.source } : {}),
      box: pick.box,
      ...(pick.area ? { area: pick.area } : {}),
      text: text.trim(),
      steps: steps.current,
    });
    steps.current = [];
    setHot(made.comment.id);
    await list.refresh();
    done();
  });
  const edit = (comment: LiveComment, state: string) => void act(`c:${comment.id}`, async () => {
    await client.call('design.live.comment.edit', { comment_id: comment.id, state });
    await list.refresh();
  });
  const remove = (comment: LiveComment) => void act(`c:${comment.id}`, async () => {
    await client.call('design.live.comment.delete', { comment_id: comment.id });
    if (hot === comment.id) setHot(null);
    await list.refresh();
  });
  const sendAll = () => void act('send', async () => {
    if (!projectId) return;
    const session = await sessionFor(client, selection);
    const result = await client.call<{ sent: number }>('design.live.comment.send', { project_id: projectId, ...(previewId ? { preview_id: previewId } : {}), session_id: session.id, mode: defaultMode });
    host.notify(result.sent === 1 ? 'Sent 1 comment to Cortex.' : `Sent ${result.sent} comments to Cortex.`);
    await list.refresh();
  });
  /** Go to the comment's page at its size, and light its pin. */
  const show = (comment: LiveComment) => {
    setHot(comment.id);
    if (!target) return;
    if (target.allSizes) setAllSizes(false);
    if ((comment.device ?? null) !== target.device || comment.landscape !== target.landscape) {
      setDevice(comment.device ?? null);
      setLandscape(comment.device ? comment.landscape : false);
    }
    if (comment.route !== routeOf(target.url)) {
      void client.call('browser.navigate', { tab_id: target.tabId, url: urlOf(target.url, comment.route) }).catch((cause) => setProblem(errorMessage(cause)));
    }
  };
  // "Pin after I open it": the page is the person's while they open it; the clicks are kept.
  const openFirst = () => void act('open', async () => {
    if (!target) return;
    await inPage(client, target.tabId, { op: 'record', on: true });
    setPaused(true);
  });
  const pinNow = () => void act('open', async () => {
    if (target) {
      const answer = await inPage<{ steps?: string[] }>(client, target.tabId, { op: 'record', on: false }).catch(() => ({ steps: [] as string[] }));
      steps.current = Array.isArray(answer.steps) ? answer.steps : [];
    }
    setPaused(false);
  });
  const cancelOpen = () => {
    steps.current = [];
    if (target) void inPage(client, target.tabId, { op: 'record', on: false }).catch(() => undefined);
    setPaused(false);
  };
  // Leaving the rail leaves "Pin after I open it" too.
  // eslint-disable-next-line react-hooks/exhaustive-deps
  useEffect(() => () => setPaused(false), []);

  // ─── what is shown ─────────────────────────────────────────────────────────────────────────
  const deviceWords = (key: string | null | undefined, landscape: boolean) => {
    if (!key) return '';
    const on = devices.find((item) => item.key === key);
    return on ? `${on.label}${landscape ? ' on its side' : ''}` : key;
  };
  const routes = useMemo(() => {
    const by = new Map<string, LiveComment[]>();
    for (const comment of [...comments].sort((a, b) => b.created_ms - a.created_ms)) {
      if (!by.has(comment.route)) by.set(comment.route, []);
      by.get(comment.route)!.push(comment);
    }
    return [...by.entries()].sort((a, b) => (a[0] === route ? -1 : b[0] === route ? 1 : b[1][0]!.created_ms - a[1][0]!.created_ms));
  }, [comments, route]);

  const more = pick ? (pick.elements?.length ?? 1) - 1 : 0;
  const where = pick ? sourceWords(pick) : '';
  return (
    <aside className="cx-design-rail" ref={rail} data-rail="live-comments" aria-label="Comments on the running app"
      onKeyDown={(event) => {
        if (event.key === 'Escape' && paused) {
          event.preventDefault();
          cancelOpen();
        }
      }}>
      <div className="cx-design-rail-h">
        <span className="ap">Comments · {comments.length}</span>
      </div>
      {problem && <p className="inline-error" role="alert">{problem}</p>}
      {pick ? (
        <div className="nota hot cx-design-nota" data-comment="new">
          <span className="ap live lbl">{numbers.size + 1} · {pick.area ? 'an area' : pick.component || elementName(pick.tag)}{more > 0 ? ` and ${more} more` : ''}</span>
          {pick.text && <p>{pick.text.length > 140 ? `${pick.text.slice(0, 139)}…` : pick.text}</p>}
          {where && <p className="cx-design-file" title={pick.source?.tier === 'stamped' ? 'Marked by the dev server' : 'Read from the running app'}>{where}</p>}
          {steps.current.length > 0 && <p className="hint">Kept with how you opened it.</p>}
          <textarea className="write cx-design-write" rows={3} value={text} autoFocus placeholder="What should change here" aria-label="Comment on this part"
            onChange={(event) => setText(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Escape') {
                event.preventDefault();
                steps.current = [];
                done();
              } else if (event.key === 'Enter' && (event.metaKey || event.ctrlKey) && text.trim() && !busy) {
                save();
              }
            }} />
          <div className="cx-design-acts">
            <button type="button" className="detent" data-action="pick-another" disabled={busy !== null} onClick={() => { steps.current = []; done(); }}>Pick another</button>
            <span className="grow" />
            <button type="button" className={`detent${member ? ' send' : ''}`} data-action="save-comment" disabled={!text.trim() || busy !== null} onClick={save}>
              {busy === 'save' ? (member ? 'Sending…' : 'Saving…') : member ? `Send to ${member.computer}` : 'Save'}
            </button>
          </div>
        </div>
      ) : paused ? (
        <div className="nota hot cx-design-nota" data-comment="opening">
          <p>Open what you want to comment on in the page: a menu, a dialog, a tab. Then press Pin it and click the part.</p>
          <div className="cx-design-acts">
            <button type="button" className="detent" data-action="cancel-open" onClick={cancelOpen}>Cancel</button>
            <span className="grow" />
            <button type="button" className="detent" data-action="pin-now" disabled={busy !== null} onClick={pinNow}>Pin it</button>
          </div>
        </div>
      ) : (
        <>
          <p className="hint">Click a part of the page, or drag a box over an area. Shift adds more parts; the arrow keys step to the part around it and back.</p>
          {member && <p className="hint">This app runs on {member.computer}. Each comment goes there with your name and a picture of the part.</p>}
          <button type="button" className="cx-design-act" data-action="open-first" disabled={!target || busy !== null}
            title="Let the page be used first: open a menu or a dialog, then pin a comment in it" onClick={openFirst}>Pin after I open it</button>
        </>
      )}
      {routes.map(([at, items]) => (
        <section key={at} className="cx-design-set" data-route={at}>
          <span className="ap faint">{at === route ? `This page · ${at}` : at}</span>
          {items.map((comment) => {
            const n = numbers.get(comment.id);
            const lost = comment.route === route && drawing && comment.state !== 'resolved' && found.has(comment.id) && !found.get(comment.id);
            const delivered = (comment as Partial<SentComment>).delivered;
            const state = lost ? 'Lost its place'
              : member ? (delivered === 'kept' ? `Waiting on ${member.computer}` : `Sent to ${member.computer}`)
                : STATE_WORDS[comment.state] ?? comment.state;
            const working = busy === `c:${comment.id}`;
            const size = deviceWords(comment.device, comment.landscape);
            return (
              <div key={comment.id} className={`nota cx-design-nota${hot === comment.id ? ' hot' : ''}`} data-comment={comment.id} data-state={lost ? 'orphaned' : comment.state}
                role="button" tabIndex={0} onClick={() => show(comment)}
                onKeyDown={(event) => {
                  if (event.target === event.currentTarget && (event.key === 'Enter' || event.key === ' ')) {
                    event.preventDefault();
                    show(comment);
                  }
                }}>
                <span className={`ap lbl ${hot === comment.id ? 'live' : 'faint'}`}>
                  {n ? `${n} · ` : ''}{elementName(comment.tag, Boolean(comment.area))}{size ? ` · ${size}` : ''}
                  <span className={`cx-design-state${lost ? ' hot' : ''}`}> · {state}</span>
                </span>
                <p>{comment.text}</p>
                {lost && !member && <Crop comment={comment} />}
                {!member && <div className="cx-design-acts">
                  {comment.state === 'resolved'
                    ? <button type="button" className="cx-design-act" disabled={working} onClick={(event) => { event.stopPropagation(); edit(comment, 'open'); }}>Open again</button>
                    : <button type="button" className="cx-design-act" disabled={working} onClick={(event) => { event.stopPropagation(); edit(comment, 'resolved'); }}>Resolve</button>}
                  <button type="button" className="cx-design-act warn" disabled={working} onClick={(event) => { event.stopPropagation(); remove(comment); }}>Delete</button>
                </div>}
              </div>
            );
          })}
        </section>
      ))}
      {!member && (
        <button type="button" className="detent send cx-design-send" data-action="send-all" disabled={open === 0 || busy !== null} onClick={sendAll}
          title={open === 0 ? 'No comment is waiting to be sent' : 'Cortex gets each comment with its place in the code and a picture of it'}>
          {busy === 'send' ? 'Sending…' : open === 0 ? 'Send all' : `Send all ${open}`}
        </button>
      )}
    </aside>
  );
}

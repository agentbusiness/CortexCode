/**
 * Hand edits on the running page (Live, Edit; plan 5.1-5.2): the person picks a part, then uses the
 * board's controls on it (the project's colours, size, space and corners as named steps, Row,
 * Stack or Grid, the text by double-click in the page, a drag among its siblings, Delete,
 * Duplicate), or tells Cortex what to change there.
 *
 * One gesture:
 * 1. is tried in the page at once (an inline style, or the text edited in place), by the page's
 *    helper (`live-world.ts`);
 * 2. is written as a change to the source by the language plugin that edits the file
 *    (`design.live.edit`, the project's tokens first), and one line by the part says where it
 *    lands ("Changes Button.tsx: all 3 uses");
 * 3. is kept with Enter or Keep (`design.live.keep`: one undoable step), or dropped with Esc;
 * 4. is checked against the page once it has taken the change (its hot reload, or a reload): the
 *    same: the tried style goes; different: "The page did not take this change", and it goes to
 *    Cortex;
 * 5. goes to Cortex as one small step instead when the host does not write it (text from data,
 *    computed classes, styles in code, a move across components): "Cortex will make this change",
 *    after the same Keep.
 * Kept edits are told to the conversation in runs (one note), and Undo and Redo take back the
 * steps kept here.
 *
 * A member's app (from the mesh): pointing happens here, writing happens there. The pick's place
 * is made project-relative and read on the member once, for its hash (`preview.remote.file.read`);
 * Keep writes the gesture with the member's own language plugin and saves it as one undoable step
 * there (`preview.remote.rewrite.edit`); a file changed since the pick is refused ("That file
 * changed. Pick it again."). What the member's tools do not write goes to the member as a comment.
 */

import { useEffect, useMemo, useRef, useState } from 'react';
import { errorMessage, useClient, useHost, useSelection, useShared, type BrowserDevice } from '@cortex/sdk';
import type { LivePick, LiveTarget } from './live';
import { elementName, sourceWords } from './live-rail';
import { cropOf, isConflict, remoteFile, remoteRewrite, sendRemoteComments, type RemotePlace, type RemoteRewrite } from './mesh';
import { inPage, loaded, routeOf, usePageEvents, type PageEvent } from './live-world';
import { noteLiveEdits, sessionFor } from './say';
import { handoffLine, reachLine, repeatedLine } from './texts';
import type { LiveEditResult, LiveSource, Token } from './types';

/** The computed values the controls read to say which step is on. */
const READ = ['display', 'flex-direction', 'grid-template-columns', 'padding-top', 'padding-right', 'padding-bottom', 'padding-left', 'row-gap', 'column-gap', 'font-size', 'border-top-left-radius', 'color', 'background-color'];

/** A run of kept edits is told to the conversation after this long without another. */
const NOTE_AFTER_MS = 4000;

interface Step {
  label: string;
  /** What is set in the page (a token as `var(--name)` when it is a custom property). */
  css: string;
  /** What the source is asked for (the token's value: the language plugin writes it as the token). */
  value: string;
  px: number;
}

function px(value: string): number {
  const match = /^(-?\d*\.?\d+)(px|rem|em)?$/.exec(value.trim());
  if (!match) return Number.NaN;
  const n = Number.parseFloat(match[1]!);
  return match[2] === 'rem' || match[2] === 'em' ? n * 16 : n;
}

function stepOf(token: Token, label: string): Step {
  return { label, css: token.name.startsWith('--') ? `var(${token.name})` : token.value, value: token.value, px: px(token.value) };
}

/** Three named steps from a project's tokens of one kind (smallest, middle, largest), else defaults. */
function ladder(tokens: Token[], labels: [string, string, string], defaults: [number, number, number]): Step[] {
  const usable = tokens.filter((token) => Number.isFinite(px(token.value)) && px(token.value) > 0).sort((a, b) => px(a.value) - px(b.value));
  const seen = new Set<number>();
  const unique = usable.filter((token) => !seen.has(px(token.value)) && seen.add(px(token.value)));
  if (unique.length >= 3) return [stepOf(unique[0]!, labels[0]), stepOf(unique[Math.floor((unique.length - 1) / 2)]!, labels[1]), stepOf(unique[unique.length - 1]!, labels[2])];
  return defaults.map((value, index) => ({ label: labels[index]!, css: `${value}px`, value: `${value}px`, px: value }));
}

/** Two values are the same to the eye (white space, `0px` and `0`). */
function same(a: string | undefined, b: string | undefined): boolean {
  const norm = (value: string | undefined) => (value ?? '').replace(/\s+/g, ' ').replace(/\b0px\b/g, '0').trim();
  return norm(a) === norm(b);
}

/** `file:line:col` as an `At`. */
function atOf(src: string): { line: number; col: number } | null {
  const match = /:(\d+):(\d+)$/.exec(src);
  return match ? { line: Number(match[1]), col: Number(match[2]) } : null;
}

/** One gesture, before it is kept. */
interface Gesture {
  id: string;
  /** In words, for the note to the conversation and the timeline ("Space inside: Roomy"). */
  words: string;
  op: Record<string, unknown>;
  /** Styles tried in the page, and their values asked of the source. */
  styles?: Record<string, string>;
  values?: Record<string, string>;
  /** The text tried in the page (edited in place). */
  text?: string;
  /** A second gesture proposed once this one is kept (Grid: the grid, then its columns). */
  then?: Omit<Gesture, 'id'>;
}

/** A gesture waiting for Keep or Drop. */
interface Proposal {
  gesture: Gesture;
  /** remote: written on the member's computer at Keep. */
  kind: 'write' | 'repeated' | 'handoff' | 'remote';
  result: LiveEditResult | null;
  line: string;
  keep: string;
  /** The page's computed values with the change tried, to check the page against. */
  intended: Record<string, string>;
  /** The values before the change. */
  before: Record<string, string>;
}

interface Selected {
  key: string;
  editable: boolean;
  computed: Record<string, string>;
  parent: string;
}

export function LiveEdit({ target, pick, tokens, devices, onPickDone }: {
  target: LiveTarget | null;
  /** The part selected (the picker's pick); null while the person picks. */
  pick: LivePick | null;
  tokens: Token[];
  devices: readonly BrowserDevice[];
  /** Pick another part: the picker runs again. */
  onPickDone: () => void;
}) {
  const client = useClient();
  const host = useHost();
  const selection = useSelection();
  const [defaultMode] = useShared<'ask' | 'auto'>('agents.defaultMode', 'auto');
  const [sel, setSel] = useState<Selected | null>(null);
  const [proposal, setShown] = useState<Proposal | null>(null);
  // The gesture waiting for Keep or Drop, known at once (a kept Grid proposes its columns next).
  const pending = useRef<Proposal | null>(null);
  const setProposal = (next: Proposal | null) => {
    pending.current = next;
    setShown(next);
  };
  const [status, setStatus] = useState<string | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [ask, setAsk] = useState('');
  const [undo, setUndo] = useState<Array<{ step: number; words: string }>>([]);
  const [redo, setRedo] = useState<Array<{ words: string }>>([]);
  const kept = useRef<string[]>([]);
  const noteTimer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const tabId = target?.tabId ?? null;
  const source: LiveSource | null = pick?.source && pick.source.line > 0 ? pick.source : null;
  const name = pick ? (pick.component || elementName(pick.tag)) : '';
  const deviceLabel = target?.device ? devices.find((item) => item.key === target.device)?.label ?? target.device : null;
  const member = target?.member ?? null;
  // A member's app: the picked place on the member, with the file's hash at pick time.
  const [place, setPlace] = useState<RemotePlace | null>(null);
  const [placing, setPlacing] = useState(false);
  useEffect(() => {
    setPlace(null);
    if (!member || !target || !source) return undefined;
    let gone = false;
    setPlacing(true);
    void remoteFile(client, member.node, target.previewId, source.file)
      .then((found) => { if (!gone) setPlace(found); })
      .finally(() => { if (!gone) setPlacing(false); });
    return () => {
      gone = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pick?.at, member?.node, client]);

  const steps = useMemo(() => {
    const of = (kind: string) => tokens.filter((token) => token.kind === kind);
    const radius = ladder(of('radius'), ['Square', 'Soft', 'Round'], [0, 6, 9999]);
    return {
      space: ladder(of('space'), ['Tight', 'Regular', 'Roomy'], [8, 16, 24]),
      type: ladder(of('size').filter((token) => px(token.value) <= 72), ['Small', 'Regular', 'Large'], [14, 16, 20]),
      corners: [{ label: 'Square', css: '0', value: '0', px: 0 }, radius[1]!, { ...radius[2]!, label: 'Round' }],
      colours: of('color').filter((token) => !/var\(/.test(token.value)).slice(0, 16),
    };
  }, [tokens]);

  // ─── the selection ─────────────────────────────────────────────────────────────────────────
  const selKey = pick && target ? `${target.tabId}|${pick.at}|${target.url}|${target.loading}` : '';
  useEffect(() => {
    setSel(null);
    if (!pick || !target || target.loading || target.allSizes) return;
    let gone = false;
    void inPage<{ ok?: boolean; editable?: boolean; computed?: Record<string, string>; parent?: string }>(client, target.tabId, {
      op: 'select', selector: pick.selector, src: source ? `${source.file}:${source.line}:${source.col}` : '', tag: pick.tag, props: READ,
    }).then((answer) => {
      if (gone) return;
      if (!answer.ok) {
        setProblem('That part is not on the page any more. Pick it again.');
        return;
      }
      setSel({ key: selKey, editable: Boolean(answer.editable), computed: answer.computed ?? {}, parent: answer.parent ?? '' });
    }).catch((cause) => setProblem(errorMessage(cause)));
    return () => {
      gone = true;
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [selKey, client]);
  // Another part, or leaving Edit: a change not kept is dropped.
  useEffect(() => {
    setStatus(null);
    setProblem(null);
    return () => {
      const left = pending.current;
      if (left && tabId) void inPage(client, tabId, { op: 'revert', id: left.gesture.id }).catch(() => undefined);
      setProposal(null);
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [pick?.at]);
  // The run of kept edits is told when the rail goes.
  useEffect(() => () => flushNotes(), []); // eslint-disable-line react-hooks/exhaustive-deps

  // ─── telling the conversation ──────────────────────────────────────────────────────────────
  const flushNotes = () => {
    if (noteTimer.current) clearTimeout(noteTimer.current);
    noteTimer.current = null;
    const run = kept.current;
    kept.current = [];
    const session = selection.sessionId;
    if (!session || run.length === 0) return;
    void noteLiveEdits(client, session, run, target?.previewName ?? 'the app').catch((cause) => host.notify(`The conversation was not told about your edits: ${errorMessage(cause)}`));
  };
  const remember = (words: string) => {
    kept.current.push(words);
    if (!noteTimer.current) noteTimer.current = setTimeout(flushNotes, NOTE_AFTER_MS);
  };

  // ─── one gesture ───────────────────────────────────────────────────────────────────────────
  const act = async (label: string, run: () => Promise<unknown>) => {
    setBusy(label);
    setProblem(null);
    try {
      await run();
    } catch (cause) {
      setProblem(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };
  const showBar = (text: string | null, keep?: string) => {
    if (!tabId) return;
    void inPage(client, tabId, text ? { op: 'bar', text, keep: keep ? `${keep} · Enter` : '', drop: 'Drop · Esc' } : { op: 'bar', text: null }).catch(() => undefined);
  };

  const gesture = (spec: Omit<Gesture, 'id'>) => void act('gesture', async () => {
    if (!target || !pick || !sel || pending.current) return;
    const made: Gesture = { ...spec, id: `g${Date.now().toString(36)}` };
    setStatus(null);
    // 1. At once, in the page.
    let intended: Record<string, string> = {};
    if (made.styles) {
      const tried = await inPage<{ computed?: Record<string, string> }>(client, target.tabId, { op: 'apply', id: made.id, styles: made.styles });
      intended = tried.computed ?? {};
    } else if (made.text !== undefined) {
      await inPage(client, target.tabId, { op: 'apply', id: made.id, text: true });
    }
    const before: Record<string, string> = {};
    for (const prop of Object.keys(made.styles ?? {})) before[prop] = sel.computed[prop] ?? '';
    // 2. Where it lands.
    if (!source) {
      const next: Proposal = { gesture: made, kind: 'handoff', result: null, line: handoffLine('the page does not say where this part is written'), keep: member ? `Send to ${member.computer}` : 'Ask Cortex', intended, before };
      setProposal(next);
      showBar(next.line, next.keep);
      return;
    }
    if (member) {
      const next: Proposal = place
        ? { gesture: made, kind: 'remote', result: null, line: `Changes ${place.path} on ${member.computer}`, keep: 'Keep', intended, before }
        : { gesture: made, kind: 'handoff', result: null, line: `${member.computer} is told what to change: this part’s file is not found there`, keep: `Send to ${member.computer}`, intended, before };
      setProposal(next);
      showBar(next.line, next.keep);
      return;
    }
    const result = await client.call<LiveEditResult>('design.live.edit', { project_id: target.projectId, preview_id: target.previewId, source, op: made.op });
    let next: Proposal;
    if (result.applied && result.content != null) {
      const token = typeof made.op.name === 'string' ? made.op.name : undefined;
      next = { gesture: made, kind: 'write', result, line: reachLine({ reach: result.reach, path: result.path, places: result.places, token, note: result.note }), keep: 'Keep', intended, before };
    } else if (result.reason === 'repeated' && result.content != null) {
      next = { gesture: made, kind: 'repeated', result, line: repeatedLine({ count: result.places?.length ?? 0, name }), keep: 'Change them all', intended, before };
    } else {
      next = { gesture: made, kind: 'handoff', result, line: handoffLine(result.note), keep: 'Ask Cortex', intended, before };
    }
    setProposal(next);
    showBar(next.line, next.keep);
  });

  const dropIt = () => {
    const left = pending.current;
    setProposal(null);
    setStatus(null);
    showBar(null);
    if (left && tabId) void inPage(client, tabId, { op: 'revert', id: left.gesture.id }).catch(() => undefined);
  };

  /** The change to Cortex, as one small step. */
  const handOff = async (gesture: Gesture, reason: string | null, note: string | null, before: Record<string, string>) => {
    if (!target || !pick) return;
    if (member) {
      // The member's Cortex makes it: the change goes there as a comment on the part.
      const wanted = Object.entries(gesture.values ?? (gesture.text !== undefined ? { text: gesture.text } : {})).map(([prop, value]) => `${prop}: ${value}`).join('; ');
      const words = [`Please change this: ${gesture.words}.`, wanted ? `Wanted: ${wanted}.` : '', note ?? ''].filter(Boolean).join(' ');
      await sendRemoteComments(client, member.node, target.previewId, [{
        route: routeOf(target.url), device: target.device, landscape: target.landscape, selector: pick.selector, text_hash: '', tag: pick.tag,
        ...(pick.source ? { source: pick.source } : {}), box: pick.box, text: words, crop: await cropOf(client, target.tabId, pick.box),
      }]);
      return;
    }
    const session = await sessionFor(client, selection);
    await client.call('design.live.handoff', {
      project_id: target.projectId, preview_id: target.previewId, session_id: session.id, mode: defaultMode, tab_id: target.tabId,
      route: routeOf(target.url), ...(deviceLabel ? { device: deviceLabel } : {}), selector: pick.selector, tag: pick.tag, text: pick.text ?? '',
      ...(pick.source ? { source: pick.source } : {}), box: pick.box, intent: gesture.words,
      values: gesture.values ?? (gesture.text !== undefined ? { text: gesture.text } : {}), computed: before,
      ...(reason ? { reason } : {}), ...(note ? { note } : {}),
    });
  };

  /** After a kept edit: wait for the page to take it, then hold it against what was tried. */
  const confirm = async (made: Gesture, intended: Record<string, string>, before: Record<string, string>) => {
    if (!target) return;
    setStatus('Checking the page…');
    let reloaded = false;
    try {
      const watched = await inPage<{ changed?: boolean }>(client, target.tabId, { op: 'watch', ms: 4000 });
      if (!watched.changed) {
        // A server without hot reload: the page is loaded again to show the saved files.
        await client.call('browser.reload', { tab_id: target.tabId });
        reloaded = true;
      }
    } catch {
      // The page loaded again by itself (the dev server's full refresh).
      reloaded = true;
    }
    if (reloaded) await loaded(client, target.tabId);
    if (!reloaded) await inPage(client, target.tabId, { op: 'forget', id: made.id }).catch(() => undefined);
    const props = Object.keys(made.styles ?? {});
    const read = await inPage<{ ok?: boolean; computed?: Record<string, string>; text?: string }>(client, target.tabId, {
      op: 'read', selector: pick?.selector ?? '', src: source ? `${source.file}:${source.line}:${source.col}` : '', tag: pick?.tag ?? '', props,
    }).catch(() => ({ ok: false } as { ok?: boolean; computed?: Record<string, string>; text?: string }));
    if (!read.ok) {
      // The part is not where it was (moved, removed, or its place in the code changed): the page shows the result.
      setStatus(`Kept: ${made.words}`);
      return;
    }
    const took = made.text !== undefined
      ? same(read.text, made.text)
      : props.every((prop) => same(read.computed?.[prop], intended[prop]));
    if (took) {
      setStatus(`Kept: ${made.words}`);
      return;
    }
    if (made.styles) await inPage(client, target.tabId, { op: 'apply', id: made.id, styles: made.styles }).catch(() => undefined);
    setStatus('The page did not take this change. Cortex will make it.');
    await handOff(made, 'not_taken', 'The source was saved, but the page does not show the change: something else sets it.', before);
  };

  const keepIt = () => void act('keep', async () => {
    const chosen = pending.current;
    if (!chosen || !target) return;
    showBar(null);
    setProposal(null);
    if (chosen.kind === 'handoff') {
      if (tabId) await inPage(client, tabId, { op: 'revert', id: chosen.gesture.id }).catch(() => undefined);
      await handOff(chosen.gesture, chosen.result?.reason ?? null, chosen.result?.note ?? null, chosen.before);
      setStatus(member ? `Sent to ${member.computer}.` : handoffLine(null));
      return;
    }
    if (chosen.kind === 'remote' && member && place) {
      const at = source && source.line > 0 ? { line: source.line, col: Math.max(1, source.col) } : null;
      let written: RemoteRewrite;
      try {
        written = await remoteRewrite(client, member.node, target.previewId, place, at, chosen.gesture.op);
      } catch (cause) {
        if (tabId) await inPage(client, tabId, { op: 'revert', id: chosen.gesture.id }).catch(() => undefined);
        if (isConflict(cause)) {
          setPlace(null);
          throw new Error('That file changed. Pick it again.');
        }
        throw cause;
      }
      if (!written.rewrite?.applied) {
        // Not written there (text from data, a shared template, a style in code): the member's Cortex makes it.
        if (tabId) await inPage(client, tabId, { op: 'revert', id: chosen.gesture.id }).catch(() => undefined);
        await handOff(chosen.gesture, written.rewrite?.reason ?? null, written.rewrite?.note ?? null, chosen.before);
        setStatus(`Sent to ${member.computer}: its Cortex makes this change.`);
        return;
      }
      // The file changed there: its new hash is read for the next gesture on this part.
      void remoteFile(client, member.node, target.previewId, place.path).then((next) => setPlace(next)).catch(() => setPlace(null));
      remember(`${chosen.gesture.words} on the ${name} (on ${member.computer})`);
      await confirm(chosen.gesture, chosen.intended, chosen.before);
      if (chosen.gesture.then) gesture(chosen.gesture.then);
      return;
    }
    const result = chosen.result!;
    const saved = await client.call<{ step?: number }>('design.live.keep', {
      project_id: target.projectId, preview_id: target.previewId,
      files: [{ path: result.path, content: result.content ?? '', before_sha256: result.before_sha256 }],
      detail: `${chosen.gesture.words} (${name})`, route: routeOf(target.url), op: String(chosen.gesture.op.op ?? ''), ...(result.reach ? { reach: result.reach } : {}),
    });
    if (typeof saved.step === 'number') {
      setUndo((list) => [...list, { step: saved.step!, words: chosen.gesture.words }]);
      setRedo([]);
    }
    remember(`${chosen.gesture.words} on the ${name}${result.reach && result.reach !== 'element' ? ` (${reachLine({ reach: result.reach, path: result.path, places: result.places }).toLowerCase()})` : ''}`);
    await confirm(chosen.gesture, chosen.intended, chosen.before);
    if (chosen.gesture.then) gesture(chosen.gesture.then);
  });

  usePageEvents(client, tabId, Boolean(target && pick && !target.allSizes), `${target?.url ?? ''}|${target?.loading ?? ''}|${pick?.at ?? ''}`, (event: PageEvent) => {
    switch (event.type) {
      case 'keep':
        keepIt();
        break;
      case 'drop':
        dropIt();
        break;
      case 'text_start':
        setStatus('Type the new text. Enter keeps it, Esc leaves it as it was.');
        break;
      case 'text_refused':
        setStatus('This text is made of several parts. Tell Cortex what it should say, below.');
        break;
      case 'text_cancel':
        setStatus(null);
        break;
      case 'text':
        if (typeof event.text === 'string') gesture({ words: `Text: "${event.text}"`, op: { op: 'set_text', text: event.text }, text: event.text });
        break;
      case 'move': {
        const at = event.sibling?.src ? atOf(event.sibling.src) : null;
        const words = `Moved ${event.place === 'before' ? 'before' : 'after'} ${event.sibling?.text ? `"${event.sibling.text}"` : `the ${elementName(event.sibling?.tag ?? '')}`}`;
        gesture({ words, op: at ? { op: 'move', ...(event.place === 'before' ? { before_sibling: at } : { after_sibling: at }) } : { op: 'move' } });
        break;
      }
      case 'move_cancel':
        break;
    }
  });

  // ─── the controls ──────────────────────────────────────────────────────────────────────────
  const style = (thing: string, label: string, set: Record<string, Step | string>, then?: Omit<Gesture, 'id'>) => {
    const styles: Record<string, string> = {};
    const values: Record<string, string> = {};
    for (const [prop, step] of Object.entries(set)) {
      styles[prop] = typeof step === 'string' ? step : step.css;
      values[prop] = typeof step === 'string' ? step : step.value;
    }
    const [prop, value] = Object.entries(values)[0]!;
    gesture({ words: `${thing}: ${label}`, op: { op: 'set_style', prop, value }, styles, values, ...(then ? { then } : {}) });
  };
  const computed = sel?.computed ?? {};
  const display = computed.display ?? '';
  const flex = display.includes('flex');
  const grid = display.includes('grid');
  const layout = grid ? 'grid' : flex ? (computed['flex-direction']?.startsWith('column') ? 'stack' : 'row') : 'block';
  const columns = /repeat|\s/.test((computed['grid-template-columns'] ?? 'none').trim()) && computed['grid-template-columns'] !== 'none';
  const pad = computed['padding-top'];
  const even = ['padding-right', 'padding-bottom', 'padding-left'].every((prop) => computed[prop] === pad);
  const gap = computed['row-gap'] && computed['row-gap'] !== 'normal' ? computed['row-gap'] : computed['column-gap'];
  const on = (value: string | undefined, step: Step) => Number.isFinite(step.px) && Math.abs(px(value ?? '') - step.px) < 0.5;
  const free = Boolean(sel) && !proposal && busy === null;
  const seg = (label: string, items: Array<{ label: string; on: boolean; pick: () => void }>) => (
    <div className="cx-live-row">
      <span className="ap faint">{label}</span>
      <div className="seg-set" role="group" aria-label={label}>
        {items.map((item) => <button key={item.label} type="button" aria-pressed={item.on} disabled={!free} onClick={item.pick}>{item.label}</button>)}
      </div>
    </div>
  );

  const doUndo = () => void act('undo', async () => {
    const last = undo.at(-1);
    if (!last || !target) return;
    const result = await client.call<{ restored: string[]; blocked_by?: number[] }>('design.live.undo', { project_id: target.projectId, preview_id: target.previewId, step: last.step });
    if (result.blocked_by && result.blocked_by.length > 0) throw new Error('A later change touched the same file, so this one cannot be taken back alone. Undo that one first.');
    setUndo((list) => list.slice(0, -1));
    setRedo((list) => [...list, { words: last.words }]);
    setStatus(`Took back: ${last.words}`);
  });
  const doRedo = () => void act('redo', async () => {
    const last = redo.at(-1);
    if (!last || !target) return;
    await client.call('design.live.redo', { project_id: target.projectId, preview_id: target.previewId });
    setRedo((list) => list.slice(0, -1));
    setStatus(`Did again: ${last.words}`);
  });
  const tell = () => void act('tell', async () => {
    const words = ask.trim();
    if (!words || !target || !pick) return;
    await handOff({ id: 'ask', words, op: {} }, null, null, {});
    setAsk('');
    setStatus('Sent to Cortex.');
  });

  // ─── what is shown ─────────────────────────────────────────────────────────────────────────
  if (!target) {
    return (
      <aside className="cx-design-rail" data-rail="live-edit" aria-label="Change the running app">
        <div className="cx-design-rail-h"><span className="ap">Edit</span></div>
        <p className="hint">Edit works on the running app. Run it, then pick a part.</p>
      </aside>
    );
  }
  if (target.allSizes) {
    return (
      <aside className="cx-design-rail" data-rail="live-edit" aria-label="Change the running app">
        <div className="cx-design-rail-h"><span className="ap">Edit</span></div>
        <p className="hint">Edit works on one size at a time. Pick Phone, Tablet, Desktop or Fit above.</p>
      </aside>
    );
  }
  const where = pick ? sourceWords(pick) : '';
  return (
    <aside className="cx-design-rail" data-rail="live-edit" aria-label="Change the running app"
      onKeyDown={(event) => {
        if (event.key === 'Escape' && proposal) {
          event.preventDefault();
          dropIt();
        } else if (event.key === 'Enter' && proposal && !(event.target instanceof HTMLInputElement)) {
          event.preventDefault();
          keepIt();
        }
      }}>
      <div className="cx-design-rail-h">
        <span className="ap">Edit</span>
        <span className="grow" />
        {!member && <button type="button" className="cx-design-act" data-action="undo" disabled={undo.length === 0 || busy !== null} title={undo.at(-1) ? `Take back: ${undo.at(-1)!.words}` : 'Nothing to take back'} onClick={doUndo}>Undo</button>}
        {!member && <button type="button" className="cx-design-act" data-action="redo" disabled={redo.length === 0 || busy !== null} onClick={doRedo}>Redo</button>}
      </div>
      {problem && <p className="inline-error" role="alert">{problem}</p>}
      {!pick && <p className="hint">Click a part of the page to change it. The arrow keys step to the part around it and back.</p>}
      {pick && (
        <>
          <div className="nota cx-design-nota" data-selected="true">
            <span className="ap lbl">{name}</span>
            {pick.text && <p>{pick.text.length > 120 ? `${pick.text.slice(0, 119)}…` : pick.text}</p>}
            {where ? <p className="cx-design-file">{where}</p> : <p className="hint">The page does not say where this part is written: changes go to {member ? member.computer : 'Cortex'}.</p>}
            {member && where && <p className="hint" role="status">{placing ? `Finding this file on ${member.computer}…` : place ? `Changes are written on ${member.computer}.` : `This file is not found on ${member.computer}: changes go there as a comment.`}</p>}
          </div>
          {proposal && (
            <div className="nota hot cx-design-nota cx-live-proposal" role="status">
              <p>{proposal.line}</p>
              <div className="cx-design-acts">
                <button type="button" className="detent" data-action="drop" onClick={dropIt}>Drop</button>
                <span className="grow" />
                <button type="button" className="detent send" data-action="keep" disabled={busy === 'keep'} onClick={keepIt}>{busy === 'keep' ? 'Keeping…' : proposal.keep}</button>
              </div>
            </div>
          )}
          {!proposal && busy === 'gesture' && <p className="ap faint" role="status">Finding where this is written…</p>}
          {!proposal && status && <p className="ap faint cx-live-status" role="status">{status}</p>}
          {sel && (
            <section className="cx-design-set cx-live-controls">
              {steps.colours.length > 0 && (
                <>
                  <div className="cx-live-row">
                    <span className="ap faint">Fill</span>
                    <div className="cx-design-swatches">
                      {steps.colours.map((token) => (
                        <button key={`fill:${token.name}`} type="button" className="cx-design-swatch" style={{ background: token.value }} disabled={!free}
                          title={`${token.name.replace(/^--/, '')}`} aria-label={`Fill with ${token.name.replace(/^--/, '')}`}
                          onClick={() => style('Fill', token.name.replace(/^--/, ''), { 'background-color': stepOf(token, '') })} />
                      ))}
                    </div>
                  </div>
                  <div className="cx-live-row">
                    <span className="ap faint">Text colour</span>
                    <div className="cx-design-swatches">
                      {steps.colours.map((token) => (
                        <button key={`ink:${token.name}`} type="button" className="cx-design-swatch" style={{ background: token.value }} disabled={!free}
                          title={`${token.name.replace(/^--/, '')}`} aria-label={`Text in ${token.name.replace(/^--/, '')}`}
                          onClick={() => style('Text colour', token.name.replace(/^--/, ''), { color: stepOf(token, '') })} />
                      ))}
                    </div>
                  </div>
                </>
              )}
              {seg('Size', steps.type.map((step) => ({ label: step.label, on: on(computed['font-size'], step), pick: () => style('Text size', step.label, { 'font-size': step }) })))}
              {seg('Inside', steps.space.map((step) => ({ label: step.label, on: even && on(pad, step), pick: () => style('Space inside', step.label, { padding: step }) })))}
              {(flex || grid) && seg('Between', steps.space.map((step) => ({ label: step.label, on: on(gap, step), pick: () => style('Space between', step.label, { gap: step }) })))}
              {seg('Corners', steps.corners.map((step) => ({ label: step.label, on: on(computed['border-top-left-radius'], step), pick: () => style('Corners', step.label, { 'border-radius': step }) })))}
              {seg('Lay out', [
                { label: 'Row', on: layout === 'row', pick: () => (flex ? style('Lay out', 'a row', { 'flex-direction': 'row' }) : style('Lay out', 'a row', { display: 'flex' })) },
                { label: 'Stack', on: layout === 'stack' || (grid && !columns), pick: () => (flex ? style('Lay out', 'a stack', { 'flex-direction': 'column' }) : style('Lay out', 'a stack', { display: 'grid' })) },
                {
                  label: 'Grid', on: grid && columns,
                  pick: () => {
                    const template = 'repeat(2, minmax(0, 1fr))';
                    const columnsStep = { words: 'Lay out: a grid of two columns', op: { op: 'set_style', prop: 'grid-template-columns', value: template }, styles: { 'grid-template-columns': template }, values: { 'grid-template-columns': template } };
                    if (grid) gesture(columnsStep);
                    else style('Lay out', 'a grid', { display: 'grid' }, columnsStep);
                  },
                },
              ])}
              <div className="cx-design-acts">
                <button type="button" className="detent" data-action="edit-text" disabled={!free || !sel.editable} title={sel.editable ? 'Rewrite its text in the page (or double-click it there)' : 'This text is made of several parts; tell Cortex what it should say'}
                  onClick={() => { if (tabId) void inPage(client, tabId, { op: 'edit_text' }).then(() => setStatus('Type the new text. Enter keeps it, Esc leaves it as it was.')).catch(() => undefined); }}>Edit text</button>
                <button type="button" className="detent" data-action="duplicate" disabled={!free} onClick={() => gesture({ words: 'Duplicated', op: { op: 'duplicate' } })}>Duplicate</button>
                <button type="button" className="detent" data-action="delete" disabled={!free} onClick={() => gesture({ words: 'Deleted', op: { op: 'remove' }, styles: { display: 'none' }, values: {} })}>Delete</button>
              </div>
            </section>
          )}
          <input className="write cx-design-write" type="text" value={ask} placeholder="Tell Cortex what to change here" aria-label={`Tell Cortex what to change in the ${name}`}
            disabled={busy === 'tell'}
            onChange={(event) => setAsk(event.target.value)}
            onKeyDown={(event) => {
              if (event.key === 'Escape') setAsk('');
              else if (event.key === 'Enter' && ask.trim()) {
                event.preventDefault();
                tell();
              }
            }} />
          <div className="cx-design-acts">
            <button type="button" className="detent" data-action="pick-another" disabled={Boolean(proposal) || busy !== null} onClick={onPickDone}>Pick another</button>
          </div>
        </>
      )}
    </aside>
  );
}

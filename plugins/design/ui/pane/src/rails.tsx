/**
 * The Design view's margin, one at a time beside the board: the comments on the mockup (Comment),
 * the open screen's outline (Layers, in Edit), the project's own styles and parts (From the
 * project), the mockup's versions and what was exported (History), the project's mockups, and the
 * differences of a compare in words.
 */

import { useEffect, useMemo, useRef, useState, type DragEvent } from 'react';
import { ServiceProblem, ago, basename, bytes, clock, type QueryResult } from '@cortex/sdk';
import type { Artifact, Box, CompareResult, DesignComment, Mockup, OutlineNode, Screen, Styles, Token, Version } from './types';

/** A comment being written: the part the person clicked on the board. */
export interface Draft {
  screen_id: string;
  part: string;
  selector: string;
  box: Box;
}

/** What a comment is on, in a word or two: the last step of its selector, else its part id. */
function partName(selector: string, part: string): string {
  const last = selector.split(/\s*>\s*|\s+/).filter(Boolean).at(-1) ?? '';
  const name = last.replace(/:nth-(?:child|of-type)\(\d+\)/g, '').replace(/\[data-cx=[^\]]*\]/g, '');
  return name || part;
}

const STATE_LABEL: Record<string, string> = { sent: 'sent', resolved: 'resolved', orphaned: 'its part is gone' };

/** The field a comment is written in (the composer's `.write`), with Save and Cancel. */
function CommentField({ initial, busy, save, onSave, onCancel }: { initial: string; busy: boolean; save: string; onSave: (text: string) => void; onCancel: () => void }) {
  const [text, setText] = useState(initial);
  const ready = text.trim() !== '' && text.trim() !== initial.trim() && !busy;
  return (
    <>
      <textarea className="write cx-design-write" rows={3} value={text} autoFocus placeholder="What you think of this part" aria-label="Comment"
        onChange={(event) => setText(event.target.value)}
        onClick={(event) => event.stopPropagation()}
        onKeyDown={(event) => {
          if (event.key === 'Escape') onCancel();
          else if (event.key === 'Enter' && (event.metaKey || event.ctrlKey) && ready) onSave(text.trim());
        }} />
      <div className="cx-design-acts">
        <button type="button" className="detent" data-action="cancel" onClick={(event) => { event.stopPropagation(); onCancel(); }}>Cancel</button>
        <button type="button" className="detent send" data-action="save" disabled={!ready} onClick={(event) => { event.stopPropagation(); onSave(text.trim()); }}>{busy ? 'Saving…' : save}</button>
      </div>
    </>
  );
}

export function CommentRail({ comments, screens, numbers, orphaned, draft, hot, busy, open, onSaveDraft, onCancelDraft, onShow, onEdit, onDelete, onSend, from }: {
  comments: DesignComment[];
  screens: Screen[];
  /** The number each comment's pin carries on the board (a resolved comment has no pin). */
  numbers: ReadonlyMap<string, number>;
  /** Comments whose part is no longer in the screen, as the board found them. */
  orphaned: ReadonlySet<string>;
  draft: Draft | null;
  hot: string | null;
  busy: string | null;
  /** How many comments Send would send. */
  open: number;
  onSaveDraft: (text: string) => void;
  onCancelDraft: () => void;
  onShow: (comment: DesignComment) => void;
  onEdit: (comment: DesignComment, change: { text?: string; state?: string }) => void;
  onDelete: (comment: DesignComment) => void;
  onSend: () => void;
  /** Another computer's board: comments are only added here, each goes there as it is saved. */
  from?: string;
}) {
  const [editing, setEditing] = useState<string | null>(null);
  const rail = useRef<HTMLElement>(null);
  // The comment the board pointed at comes into view.
  useEffect(() => {
    if (!hot) return;
    const element = rail.current?.querySelector<HTMLElement>(`[data-comment="${CSS.escape(hot)}"]`);
    element?.scrollIntoView({ block: 'nearest' });
  }, [hot]);
  // A comment that was saved or is gone is no longer being edited.
  useEffect(() => {
    if (editing && !comments.some((comment) => comment.id === editing)) setEditing(null);
  }, [comments, editing]);
  const screenName = (id: string) => (screens.length > 1 ? screens.find((screen) => screen.id === id)?.name : undefined);
  return (
    <aside className="cx-design-rail" ref={rail} data-rail="comments" aria-label="Comments">
      <div className="ap cx-design-rail-h">Comments · {comments.length}</div>
      {draft && (
        <div className="nota hot cx-design-nota" data-comment="new">
          <span className="ap live lbl">{numbers.size + 1} · {partName(draft.selector, draft.part)}{screenName(draft.screen_id) ? ` · ${screenName(draft.screen_id)}` : ''}</span>
          <CommentField key={`${draft.screen_id}:${draft.part}`} initial="" busy={busy === 'comment'} save="Save" onSave={onSaveDraft} onCancel={onCancelDraft} />
        </div>
      )}
      {comments.length === 0 && !draft && <p className="hint">Click any part of a screen and write what you think. Each comment stays pinned to its part.</p>}
      {from && <p className="hint">This board is {from}’s. Each comment you save goes to {from} with your name.</p>}
      {comments.map((comment) => {
        const on = comment.id === hot;
        const working = busy === `comment:${comment.id}`;
        // The board sees a lost part before the service has marked the comment.
        const lost = comment.state === 'orphaned' || (orphaned.has(comment.id) && comment.state !== 'resolved');
        const state = lost ? STATE_LABEL.orphaned : STATE_LABEL[comment.state];
        const n = numbers.get(comment.id);
        return (
          <div key={comment.id} className={`nota cx-design-nota${on ? ' hot' : ''}`} data-comment={comment.id} data-state={lost ? 'orphaned' : comment.state}
            role="button" tabIndex={0} onClick={() => onShow(comment)}
            onKeyDown={(event) => {
              if (event.target === event.currentTarget && (event.key === 'Enter' || event.key === ' ')) {
                event.preventDefault();
                onShow(comment);
              }
            }}>
            <span className={`ap lbl ${on ? 'live' : 'faint'}`}>
              {n ? `${n} · ` : ''}{partName(comment.selector, comment.part)}{screenName(comment.screen_id) ? ` · ${screenName(comment.screen_id)}` : ''}
              {state && <span className={`cx-design-state${lost ? ' hot' : ''}`}> · {state}</span>}
            </span>
            {editing === comment.id
              ? (
                <CommentField initial={comment.text} busy={working} save="Save" onCancel={() => setEditing(null)}
                  onSave={(text) => { onEdit(comment, { text }); setEditing(null); }} />
              )
              : (
                <>
                  <p>{comment.text}</p>
                  {!from && <div className="cx-design-acts">
                    <button type="button" className="cx-design-act" disabled={working} onClick={(event) => { event.stopPropagation(); setEditing(comment.id); }}>Edit</button>
                    {comment.state === 'resolved'
                      ? <button type="button" className="cx-design-act" disabled={working} onClick={(event) => { event.stopPropagation(); onEdit(comment, { state: 'open' }); }}>Open again</button>
                      : <button type="button" className="cx-design-act" disabled={working} onClick={(event) => { event.stopPropagation(); onEdit(comment, { state: 'resolved' }); }}>Resolve</button>}
                    <button type="button" className="cx-design-act warn" disabled={working} onClick={(event) => { event.stopPropagation(); onDelete(comment); }}>Delete</button>
                  </div>}
                </>
              )}
          </div>
        );
      })}
      {!from && (
        <button type="button" className="detent send cx-design-send" data-action="send" disabled={open === 0 || busy !== null} onClick={onSend}
          title={open === 0 ? 'No comment is waiting to be sent' : 'Cortex gets each comment with its part and a picture of it'}>
          {busy === 'send' ? 'Sending…' : `Send ${open} comment${open === 1 ? '' : 's'}`}
        </button>
      )}
    </aside>
  );
}

/** A token's name as the project says it, without the custom-property dashes. */
function tokenName(token: Token): string {
  return token.name.replace(/^--/, '');
}

/** One kind of the project's steps (sizes, spaces, corners, typefaces), each by its name; in Edit a press sets it. */
function Steps({ tokens, label, onApply }: { tokens: Token[]; label: (token: Token) => string; onApply: ((token: Token) => void) | null }) {
  return (
    <div className="cx-design-steps">
      {tokens.map((token) => (onApply
        ? <button key={`${token.name}:${token.source}`} type="button" className="cx-design-step" title={`${tokenName(token)} · ${token.value}`} onClick={() => onApply(token)}>{label(token)}</button>
        : <span key={`${token.name}:${token.source}`} className="cx-design-step" title={`${tokenName(token)} · ${token.value}`}>{label(token)}</span>))}
    </div>
  );
}

/** A typeface token's first family, without its quotes. */
function family(token: Token): string {
  return token.value.split(',')[0]!.trim().replace(/^["']|["']$/g, '') || tokenName(token);
}

/**
 * "From the project": the colours as swatches, then type, spacing, corners and parts by name. In
 * Edit (`onApply`) a swatch or a step is pressed to set it on what is selected on the board.
 */
export function StylesRail({ styles, busy, selected, onApply, onRead }: {
  styles: QueryResult<Styles>;
  busy: boolean;
  /** How many parts are selected on the board (Edit). */
  selected: number;
  /** Set a token on the selection; null outside Edit. */
  onApply: ((token: Token) => void) | null;
  onRead: () => void;
}) {
  const tokens = styles.data?.tokens ?? [];
  const parts = styles.data?.parts ?? [];
  const of = (kind: string) => tokens.filter((token) => token.kind === kind);
  const colours = of('color');
  const fonts = of('font');
  const sizes = of('size');
  const spaces = of('space');
  const corners = of('radius');
  const shadows = of('shadow');
  const empty = styles.data !== undefined && tokens.length === 0 && parts.length === 0;
  const apply = onApply && selected > 0 ? onApply : null;
  return (
    <aside className="cx-design-rail" data-rail="styles" aria-label="From the project">
      <div className="ap cx-design-rail-h">From the project</div>
      {styles.error && !styles.data && <ServiceProblem service="design" state={styles} />}
      {!styles.data && !styles.error && <p className="hint">Reading the project’s styles…</p>}
      {empty && <p className="hint">No styles or shared parts were found in the project’s code. A mockup made from a page brings the page’s own.</p>}
      {onApply && tokens.length > 0 && (
        <p className="hint">{selected > 0 ? 'Press a colour or a step to set it on what is selected.' : 'Select a part on the screen, then press a colour or a step here.'}</p>
      )}
      {colours.length > 0 && (
        <section className="cx-design-set">
          <span className="ap faint">Colours</span>
          <div className="cx-design-swatches">
            {colours.map((token) => (apply
              ? <button key={`${token.name}:${token.source}`} type="button" className="cx-design-swatch" style={{ background: token.value }} title={`${tokenName(token)} · ${token.value}`} aria-label={`Use ${tokenName(token)}`} onClick={() => apply(token)} />
              : <span key={`${token.name}:${token.source}`} className="cx-design-swatch" style={{ background: token.value }} title={`${tokenName(token)} · ${token.value}`} role="img" aria-label={tokenName(token)} />))}
          </div>
        </section>
      )}
      {fonts.length + sizes.length > 0 && (
        <section className="cx-design-set">
          <span className="ap faint">Type</span>
          {fonts.length > 0 && <Steps tokens={fonts} label={family} onApply={apply} />}
          {sizes.length > 0 && <Steps tokens={sizes} label={tokenName} onApply={apply} />}
        </section>
      )}
      {spaces.length > 0 && (
        <section className="cx-design-set">
          <span className="ap faint">Spacing</span>
          <Steps tokens={spaces} label={tokenName} onApply={apply} />
        </section>
      )}
      {corners.length > 0 && (
        <section className="cx-design-set">
          <span className="ap faint">Corners</span>
          <Steps tokens={corners} label={tokenName} onApply={apply} />
        </section>
      )}
      {shadows.length > 0 && (
        <section className="cx-design-set">
          <span className="ap faint">Shadows</span>
          <Steps tokens={shadows} label={tokenName} onApply={apply} />
        </section>
      )}
      {parts.length > 0 && (
        <section className="cx-design-set">
          <span className="ap faint">Parts · {parts.length}</span>
          <p>{parts.map((part) => part.name).join(', ')}</p>
        </section>
      )}
      <button type="button" className="detent" data-action="read-styles" disabled={busy} onClick={onRead} title="Read the styles and parts from the project’s code again">{busy ? 'Reading…' : 'Read again'}</button>
    </aside>
  );
}

const BY: Record<string, string> = { model: 'Cortex', user: 'you', capture: 'from a page', import: 'imported' };

/** The mockup's versions, newest first, each with Restore; then the files made from this conversation. */
export function HistoryRail({ mockup, versions, artifacts, exported, busy, onRestore, onReveal, onClose }: {
  mockup: Mockup;
  versions: Version[];
  artifacts: QueryResult<Artifact[]>;
  /** The files the last export from this view wrote. */
  exported: string[];
  busy: string | null;
  onRestore: (n: number) => void;
  /** Show a file in the system's file manager (null: not in the app's own window). */
  onReveal: ((path: string) => void) | null;
  onClose: () => void;
}) {
  const files = artifacts.data ?? [];
  return (
    <aside className="cx-design-rail" data-rail="history" aria-label="History">
      <div className="cx-design-rail-h">
        <span className="ap">History · {versions.length}</span>
        <span className="grow" />
        <button type="button" className="cx-design-act" onClick={onClose}>Close</button>
      </div>
      {versions.map((version) => {
        const current = version.n === mockup.version;
        const approved = version.approved_ms != null || version.n === mockup.approved_version;
        return (
          <div key={version.n} className={`cx-design-version${current ? ' on' : ''}`} data-version={version.n}>
            <span className={`ap ${current ? 'live' : 'faint'}`}>Version {version.n}{current ? ' · shown' : ''}{approved ? ' · approved' : ''}</span>
            <p>{version.note?.trim() || `Made by ${BY[version.by] ?? version.by}`}</p>
            <div className="cx-design-acts">
              <span className="ap faint">{BY[version.by] ?? version.by} · {clock(version.created_ms)}</span>
              <span className="grow" />
              {!current && (
                <button type="button" className="cx-design-act" disabled={busy !== null} title={`Make version ${version.n} the newest again, as a new version`} onClick={() => onRestore(version.n)}>
                  {busy === `restore:${version.n}` ? 'Restoring…' : 'Restore'}
                </button>
              )}
            </div>
          </div>
        );
      })}
      {versions.length === 0 && <p className="hint">No version yet.</p>}
      {exported.length > 0 && (
        <>
          <div className="ap cx-design-rail-h cx-design-rail-next">Exported · {exported.length}</div>
          {exported.map((path) => (
            <div key={path} className="cx-design-version on" data-exported={path}>
              <p className="cx-design-file" title={path}>{basename(path)}</p>
              {onReveal && (
                <div className="cx-design-acts">
                  <span className="grow" />
                  <button type="button" className="cx-design-act" onClick={() => onReveal(path)}>Show the file</button>
                </div>
              )}
            </div>
          ))}
        </>
      )}
      <div className="ap cx-design-rail-h cx-design-rail-next">Files · {files.length}</div>
      {artifacts.error && !artifacts.data && <ServiceProblem service="tools" state={artifacts} />}
      {artifacts.data !== undefined && files.length === 0 && <p className="hint">Nothing was exported or captured in this conversation.</p>}
      {files.map((file) => (
        <div key={file.id} className="cx-design-version" data-artifact={file.id}>
          <span className="ap faint">{file.kind || file.mime} · {bytes(file.bytes)} · {clock(file.created_ms)}</span>
          <p className="cx-design-file" title={file.path}>{basename(file.path)}</p>
          {onReveal && (
            <div className="cx-design-acts">
              <span className="grow" />
              <button type="button" className="cx-design-act" onClick={() => onReveal(file.path)}>Show the file</button>
            </div>
          )}
        </div>
      ))}
    </aside>
  );
}

/**
 * What differs between the approved screen and the built page, in words, one difference each, as
 * the compare page measured it. A press on one lights its box up on the built page.
 */
/** What of a difference a hand fix can set: its text, or one CSS property (not the part's place or size). */
const NOT_SET_BY_HAND = new Set(['presence', 'x', 'y', 'width', 'height', 'overflow', 'overlap']);

/** A difference whose exact place the built page stamps (`file:line:col`) and whose value can be set by hand. */
export function fixable(difference: { property: string; source?: string | null }): boolean {
  return Boolean(difference.source && /:\d+:\d+$/.test(difference.source)) && !NOT_SET_BY_HAND.has(difference.property);
}

export function CompareRail({ result, running, problem, active, onShow, fix, busy, onFix, onKeep, onDrop }: {
  result: CompareResult | null;
  running: boolean;
  /** Why the last check could not be made. */
  problem: string | null;
  active: number;
  onShow: (index: number) => void;
  /** A hand fix waiting for Keep: which difference, the line saying where it lands, the Keep word. */
  fix?: { index: number; line: string; keep: string | null } | null;
  busy?: boolean;
  /** Set the approved value in the source (only differences with a stamped place). */
  onFix?: (index: number) => void;
  onKeep?: () => void;
  onDrop?: () => void;
}) {
  const rail = useRef<HTMLElement>(null);
  // The difference pressed on the built page comes into view here.
  useEffect(() => {
    if (active < 0) return;
    rail.current?.querySelector<HTMLElement>(`[data-difference="${active}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [active]);
  return (
    <aside className="cx-design-rail" ref={rail} data-rail="compare" aria-label="Differences">
      <div className="ap cx-design-rail-h">Differences{result ? ` · ${result.differences.length}` : ''}</div>
      {problem && <p className="inline-error" role="alert">{problem}</p>}
      {!result && !problem && <p className="hint">{running ? 'Comparing part by part…' : 'The approved screen and the built page are measured part by part; what differs is listed here.'}</p>}
      {result && result.differences.length === 0 && <p className="hint">The built page matches the approved screen: {result.matched} part{result.matched === 1 ? '' : 's'} match.</p>}
      {result?.differences.map((difference, index) => (
        <div key={`${difference.part}:${difference.property}:${index}`} className={`cx-design-version cx-design-difference${index === active ? ' on' : ''}`} data-difference={index} data-part={difference.part}
          role="button" tabIndex={0} onClick={() => onShow(index)}
          onKeyDown={(event) => {
            if (event.key === 'Enter' || event.key === ' ') {
              event.preventDefault();
              onShow(index);
            }
          }}>
          <span className="ap live">{index + 1} · {difference.property || 'part'}</span>
          <p>{difference.text || `${difference.property}: approved ${difference.expected}, built ${difference.actual}`}</p>
          {difference.source && <p className="cx-design-file" title={difference.source}>{difference.source}</p>}
          {fix && fix.index === index ? (
            <div className="cx-design-acts" role="status" onClick={(event) => event.stopPropagation()}
              onKeyDown={(event) => {
                event.stopPropagation();
                if (event.key === 'Escape') onDrop?.();
              }}>
              <p>{fix.line}</p>
              <button type="button" className="detent" data-action="drop-fix" onClick={onDrop}>Drop</button>
              <span className="grow" />
              {fix.keep && <button type="button" className="detent send" data-action="keep-fix" disabled={busy} autoFocus onClick={onKeep}>{busy ? 'Keeping…' : fix.keep}</button>}
            </div>
          ) : onFix && fixable(difference) && (
            <div className="cx-design-acts">
              <button type="button" className="cx-design-act" data-action="fix" disabled={busy || Boolean(fix)} title="Write the approved value into the code, by hand, without Cortex"
                onClick={(event) => { event.stopPropagation(); onFix(index); }}>Use the approved {difference.property === 'text' ? 'text' : 'value'}</button>
            </div>
          )}
        </div>
      ))}
    </aside>
  );
}

/** Where a dragged layer would land on the row under it. */
type Landing = 'before' | 'after' | 'into';

/**
 * Layers: the open screen's parts as an outline, as the board reports them. A press selects the
 * part on the board; a row dragged onto another moves the part before it, after it or into it.
 */
export function LayersRail({ outline, screenName, selected, onSelect, onMove, onClose }: {
  outline: { screen_id: string; nodes: OutlineNode[] } | null;
  screenName: string | undefined;
  /** The parts selected on the board. */
  selected: readonly string[];
  onSelect: (part: string) => void;
  /** Move `part` into `into`, before its child `before` (at the end when absent). */
  onMove: (part: string, into: string, before: string | undefined) => void;
  onClose: () => void;
}) {
  const nodes = outline?.nodes ?? [];
  const { byPart, children, depth } = useMemo(() => {
    const byPart = new Map(nodes.map((node) => [node.part, node]));
    const children = new Map<string, OutlineNode[]>();
    const depth = new Map<string, number>();
    for (const node of nodes) {
      // The outline is in document order: a part's parent always comes before it.
      const up = node.parent !== null && byPart.has(node.parent) ? node.parent : null;
      depth.set(node.part, up === null ? 0 : (depth.get(up) ?? 0) + 1);
      if (up !== null) children.set(up, [...(children.get(up) ?? []), node]);
    }
    return { byPart, children, depth };
  }, [nodes]);
  const [dragging, setDragging] = useState<string | null>(null);
  const [over, setOver] = useState<{ part: string; where: Landing } | null>(null);
  const rail = useRef<HTMLElement>(null);
  const first = selected[0];
  // What was selected on the board comes into view in the outline.
  useEffect(() => {
    if (!first) return;
    rail.current?.querySelector<HTMLElement>(`[data-part="${CSS.escape(first)}"]`)?.scrollIntoView({ block: 'nearest' });
  }, [first]);
  useEffect(() => {
    if (dragging && !byPart.has(dragging)) setDragging(null);
  }, [dragging, byPart]);

  /** A part never lands on itself or inside itself. */
  const within = (target: OutlineNode, part: string) => {
    for (let node: OutlineNode | undefined = target; node; node = node.parent !== null ? byPart.get(node.parent) : undefined) {
      if (node.part === part) return true;
    }
    return false;
  };
  const landing = (event: DragEvent<HTMLElement>, target: OutlineNode): Landing | null => {
    if (!dragging || within(target, dragging)) return null;
    const holds = (children.get(target.part)?.length ?? 0) > 0;
    // The screen's root has nothing beside it: a part can only go into it.
    if (target.parent === null || !byPart.has(target.parent)) return 'into';
    const rect = event.currentTarget.getBoundingClientRect();
    const at = rect.height > 0 ? (event.clientY - rect.top) / rect.height : 0.5;
    if (holds && at > 0.3 && at < 0.7) return 'into';
    return at < 0.5 ? 'before' : 'after';
  };
  const drop = (target: OutlineNode, where: Landing) => {
    const part = dragging;
    setDragging(null);
    setOver(null);
    if (!part) return;
    if (where === 'into') {
      onMove(part, target.part, undefined);
      return;
    }
    const into = target.parent;
    if (into === null) return;
    const siblings = (children.get(into) ?? []).filter((node) => node.part !== part);
    const at = siblings.findIndex((node) => node.part === target.part);
    const before = where === 'before' ? target.part : siblings[at + 1]?.part;
    onMove(part, into, before);
  };

  return (
    <aside className="cx-design-rail" ref={rail} data-rail="layers" aria-label="Layers">
      <div className="cx-design-rail-h">
        <span className="ap">Layers{screenName ? ` · ${screenName}` : ''}</span>
        <span className="grow" />
        <button type="button" className="cx-design-act" onClick={onClose}>Close</button>
      </div>
      {!outline && <p className="hint">Reading the screen…</p>}
      {outline && nodes.length === 0 && <p className="hint">This screen has no parts yet.</p>}
      {nodes.length > 1 && <p className="hint">Press a part to select it. Drag one onto another to move it before, after or into it.</p>}
      <div className="cx-design-layers" role="tree" aria-label={`Parts of ${screenName ?? 'the screen'}`}
        onDragLeave={(event) => { if (!event.currentTarget.contains(event.relatedTarget as Node | null)) setOver(null); }}>
        {nodes.map((node) => {
          const on = selected.includes(node.part);
          const level = depth.get(node.part) ?? 0;
          const movable = node.parent !== null && byPart.has(node.parent);
          return (
            <button key={node.part} type="button" role="treeitem" aria-level={level + 1} aria-selected={on}
              className={`cx-design-layer${on ? ' on' : ''}${dragging === node.part ? ' dragging' : ''}`}
              data-part={node.part} data-drop={over?.part === node.part ? over.where : undefined}
              style={{ paddingLeft: 6 + level * 10 }}
              title={movable ? `${node.name} · drag to move it` : node.name}
              draggable={movable}
              onClick={() => onSelect(node.part)}
              onDragStart={(event) => {
                event.dataTransfer.effectAllowed = 'move';
                event.dataTransfer.setData('text/plain', node.name);
                setDragging(node.part);
              }}
              onDragEnd={() => { setDragging(null); setOver(null); }}
              onDragOver={(event) => {
                const where = landing(event, node);
                if (!where) return;
                event.preventDefault();
                event.dataTransfer.dropEffect = 'move';
                if (over?.part !== node.part || over.where !== where) setOver({ part: node.part, where });
              }}
              onDrop={(event) => {
                const where = landing(event, node);
                if (!where) return;
                event.preventDefault();
                drop(node, where);
              }}>
              <span className="cx-design-layer-name">{node.name || node.tag}</span>
              <span className="cx-design-layer-tag">{node.tag}</span>
            </button>
          );
        })}
      </div>
    </aside>
  );
}

/**
 * The project's mockups, newest change first: open one, present it, or delete it. Delete asks
 * once more in place (Delete it, Keep). Import makes a mockup from a design file.
 */
export function MockupsRail({ mockups, loaded, shown, busy, onOpen, onPresent, onDelete, onImport, onClose }: {
  mockups: Mockup[];
  /** The list was read (an empty one is then "none yet"). */
  loaded: boolean;
  shown: string | null;
  busy: string | null;
  onOpen: (mockup: Mockup) => void;
  onPresent: (mockup: Mockup) => void;
  onDelete: (mockup: Mockup) => void;
  /** Pick a design file to import (null: not in the app's own window). */
  onImport: (() => void) | null;
  onClose: () => void;
}) {
  const [confirm, setConfirm] = useState<string | null>(null);
  useEffect(() => {
    if (confirm && !mockups.some((mockup) => mockup.id === confirm)) setConfirm(null);
  }, [confirm, mockups]);
  return (
    <aside className="cx-design-rail" data-rail="mockups" aria-label="Mockups">
      <div className="cx-design-rail-h">
        <span className="ap">Mockups · {mockups.length}</span>
        <span className="grow" />
        <button type="button" className="cx-design-act" onClick={onClose}>Close</button>
      </div>
      {!loaded && <p className="hint">Looking for the project’s mockups…</p>}
      {loaded && mockups.length === 0 && <p className="hint">No mockups yet. Ask Cortex for one, make one from a page in Browser, or import a design file.</p>}
      {mockups.map((mockup) => {
        const on = mockup.id === shown;
        const approved = mockup.status === 'approved';
        const deleting = busy === `delete:${mockup.id}`;
        return (
          <div key={mockup.id} className={`cx-design-version${on ? ' on' : ''}`} data-mockup={mockup.id} data-status={mockup.status}>
            <button type="button" className="cx-design-mockup" aria-current={on} title={on ? 'This mockup is open' : 'Open this mockup'} onClick={() => onOpen(mockup)}>{mockup.title || 'Untitled'}</button>
            <span className={`ap ${on ? 'live' : 'faint'} cx-design-when`}>
              {approved ? `approved · version ${mockup.approved_version ?? mockup.version}` : `draft · version ${mockup.version}`} · changed {ago(mockup.updated_ms)}
            </span>
            <div className="cx-design-acts">
              <button type="button" className="cx-design-act" disabled={busy !== null} title="Show its screens one after another, full size" onClick={() => onPresent(mockup)}>Present</button>
              <span className="grow" />
              {confirm === mockup.id
                ? (
                  <>
                    <button type="button" className="cx-design-act warn" data-action="confirm-delete" disabled={busy !== null} onClick={() => onDelete(mockup)}>{deleting ? 'Deleting…' : 'Delete it'}</button>
                    <button type="button" className="cx-design-act" onClick={() => setConfirm(null)}>Keep</button>
                  </>
                )
                : <button type="button" className="cx-design-act" data-action="delete" disabled={busy !== null} title="Delete this mockup with its screens and comments" onClick={() => setConfirm(mockup.id)}>Delete</button>}
            </div>
          </div>
        );
      })}
      <button type="button" className="detent" data-action="import" disabled={!onImport || busy !== null} onClick={() => onImport?.()}
        title={onImport ? 'Make a mockup from a design file: .pen, .fig, HTML, SVG, tokens or DESIGN.md' : 'Importing a file needs the CortexCode app; there you can also drop a file on this view'}>
        {busy === 'import' ? 'Importing…' : 'Import a file'}
      </button>
    </aside>
  );
}

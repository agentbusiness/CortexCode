/**
 * The Style strip: the template library's palettes, type pairs and scales as swatches, one row
 * per part, for the mockup on the board.
 *
 * - Pointing at a swatch restyles every screen at once without saving: the pane posts the item's
 *   custom properties to the board as `preview_vars` (`{cx: "design", type: "preview_vars", vars:
 *   [{name, value}] | null}`); leaving the strip posts `null` and the screens are as stored.
 * - A click keeps it: `templates.apply_style` changes only that part on every screen
 *   (`set_var`), one version per screen, undone like any edit.
 * - From a colour: the system colour well (`<input type="color">`); moving through colours
 *   previews the palette made from it (`templates.palette.from_color`), closing the well keeps it.
 * - From my logo: a picture dropped (or chosen) here gives a seed colour, found in the pane
 *   (`seedColor`), and its palette is kept.
 *
 * Swatches draw what a person sees, not numbers: a palette as its colours, a type pair as "Aa" in
 * its heading face (the system fallback until the font is installed), a scale as a box with its
 * corners and shadow.
 */

import { useCallback, useEffect, useRef, useState, type DragEvent } from 'react';
import { errorMessage, useClient, useQuery } from '@cortex/sdk';
import { seedColor } from './logo';
import './stylestrip.css';

interface Summary { name: string; kind: string; title: string; summary: string; swatch?: Record<string, string> }
interface Face { family: string; fallback: string }
interface Item {
  name: string;
  cssVars?: { theme?: Record<string, string>; light?: Record<string, string>; dark?: Record<string, string> };
  font?: { heading?: Face; body?: Face; mono?: Face };
  meta: { kind: string };
}
interface TokenValue { name: string; value: string }
type Axis = 'palette' | 'type-pair' | 'scale';

const AXES: ReadonlyArray<{ kind: Axis; label: string; param: 'palette' | 'type_pair' | 'scale' }> = [
  { kind: 'palette', label: 'Colours', param: 'palette' },
  { kind: 'type-pair', label: 'Fonts', param: 'type_pair' },
  { kind: 'scale', label: 'Spacing', param: 'scale' },
];

/** An item's custom properties, as `templates.mix` would give them for this one part. */
function varsOf(item: Item, dark: boolean): TokenValue[] {
  const vars = item.cssVars ?? {};
  const own = item.meta.kind === 'palette' ? (dark && vars.dark && Object.keys(vars.dark).length ? vars.dark : vars.light) : vars.theme;
  const out = Object.entries(own ?? {}).map(([name, value]) => ({ name: `--${name}`, value }));
  for (const role of ['heading', 'body', 'mono'] as const) {
    const face = item.font?.[role];
    if (face && !out.some((token) => token.name === `--font-${role}`)) out.push({ name: `--font-${role}`, value: `"${face.family}", ${face.fallback}` });
  }
  return out;
}

export interface StyleStripProps {
  /** The mockup on the board; the strip is empty without one. */
  mockupId: string | null;
  /** Post one message to the board (the pane adds `cx: "design"`). */
  post: (message: { type: 'preview_vars'; vars: TokenValue[] | null }) => void;
  /** The board's ground, for a palette's dark values. */
  dark?: boolean;
  /** Tell the person something went wrong (the pane's floating card). */
  onError?: (message: string) => void;
}

export function StyleStrip({ mockupId, post, dark = false, onError }: StyleStripProps) {
  const client = useClient();
  const lists = {
    palette: useQuery<Summary[]>('templates.list:palette', async (c) => (await c.call<{ items: Summary[] }>('templates.list', { kind: 'palette' }))?.items ?? [], { topics: ['templates.changed'] }),
    'type-pair': useQuery<Summary[]>('templates.list:type-pair', async (c) => (await c.call<{ items: Summary[] }>('templates.list', { kind: 'type-pair' }))?.items ?? [], { topics: ['templates.changed'] }),
    scale: useQuery<Summary[]>('templates.list:scale', async (c) => (await c.call<{ items: Summary[] }>('templates.list', { kind: 'scale' }))?.items ?? [], { topics: ['templates.changed'] }),
  };
  const items = useRef(new Map<string, Item>());
  const [kept, setKept] = useState<Partial<Record<Axis, string>>>({});
  const [busy, setBusy] = useState<string | null>(null);
  const [color, setColor] = useState('#3b6fd8');
  const [dropping, setDropping] = useState(false);
  const fileInput = useRef<HTMLInputElement>(null);
  const hovered = useRef<string | null>(null);

  // Another mockup: nothing previewed stays.
  useEffect(() => () => post({ type: 'preview_vars', vars: null }), [mockupId, post]);

  const item = useCallback(async (name: string): Promise<Item | null> => {
    const known = items.current.get(name);
    if (known) return known;
    try {
      const got = await client.call<Item>('templates.get', { name });
      items.current.set(name, got);
      return got;
    } catch {
      return null;
    }
  }, [client]);

  const preview = useCallback(async (name: string) => {
    hovered.current = name;
    const got = await item(name);
    if (got && hovered.current === name) post({ type: 'preview_vars', vars: varsOf(got, dark) });
  }, [item, post, dark]);

  const previewColor = useCallback(async (hex: string) => {
    hovered.current = hex;
    try {
      const palette = await client.call<{ light: TokenValue[]; dark: TokenValue[] }>('templates.palette.from_color', { color: hex });
      if (hovered.current === hex) post({ type: 'preview_vars', vars: dark ? palette.dark : palette.light });
    } catch { /* a colour that cannot be read previews nothing */ }
  }, [client, post, dark]);

  const leave = useCallback(() => {
    hovered.current = null;
    post({ type: 'preview_vars', vars: null });
  }, [post]);

  const keep = useCallback(async (param: 'palette' | 'type_pair' | 'scale', value: string, axis: Axis) => {
    if (!mockupId || busy) return;
    setBusy(value);
    try {
      await client.call('templates.apply_style', { mockup_id: mockupId, [param]: value, dark });
      setKept((current) => ({ ...current, [axis]: value }));
      post({ type: 'preview_vars', vars: null });
    } catch (cause) {
      onError?.(`The style was not kept: ${errorMessage(cause)}. Try again, or pick another.`);
    } finally {
      setBusy(null);
    }
  }, [mockupId, busy, client, dark, post, onError]);

  const fromLogo = async (file: File | undefined) => {
    if (!file) return;
    const seed = await seedColor(file);
    if (!seed) {
      onError?.('No colour could be read from that picture. Drop a PNG, JPEG, SVG or WebP logo, or pick a colour.');
      return;
    }
    setColor(seed);
    await keep('palette', seed, 'palette');
  };
  const onDrop = (event: DragEvent<HTMLElement>) => {
    event.preventDefault();
    setDropping(false);
    void fromLogo(event.dataTransfer.files[0]);
  };

  if (!mockupId) return null;
  return (
    <section className="cx-style-strip" aria-label="Style" onMouseLeave={leave}>
      {AXES.map((axis) => {
        const list = lists[axis.kind];
        return (
          <div className="cx-style-row" key={axis.kind}>
            <span className="ap faint cx-style-label">{axis.label}</span>
            <div className="cx-style-swatches" role="listbox" aria-label={axis.label}>
              {(list.data ?? []).map((entry) => (
                <button key={entry.name} type="button" role="option" aria-selected={kept[axis.kind] === entry.name}
                  className={`cx-swatch cx-swatch-${axis.kind}`} title={`${entry.title}: ${entry.summary}`} disabled={busy !== null}
                  onMouseEnter={() => void preview(entry.name)} onFocus={() => void preview(entry.name)}
                  onClick={() => void keep(axis.param, entry.name, axis.kind)}>
                  {axis.kind === 'palette' && (
                    <span className="cx-swatch-chip" style={{ background: entry.swatch?.background, borderColor: entry.swatch?.surface }}>
                      <span className="cx-swatch-accent" style={{ background: entry.swatch?.accent }} />
                      <span className="cx-swatch-text" style={{ background: entry.swatch?.text }} />
                    </span>
                  )}
                  {axis.kind === 'type-pair' && (
                    <span className="cx-swatch-aa" style={{ fontFamily: entry.swatch?.heading, fontWeight: Number(entry.swatch?.weight) || undefined }}>Aa</span>
                  )}
                  {axis.kind === 'scale' && (
                    <span className="cx-swatch-box" style={{ borderRadius: entry.swatch?.['radius-md'], boxShadow: entry.swatch?.['shadow-md']?.replace(/var\(--shadow-color\)/g, 'currentColor') }} />
                  )}
                  <span className="cx-swatch-name">{entry.title}</span>
                </button>
              ))}
              {list.error && <span className="ap faint">The library did not answer.</span>}
            </div>
            {axis.kind === 'palette' && (
              <div className="cx-style-own">
                <label className="detent cx-style-well" title="Pick a colour: its palette is made for you">
                  <input type="color" value={color} aria-label="From a colour"
                    onInput={(event) => { const hex = (event.target as HTMLInputElement).value; setColor(hex); void previewColor(hex); }}
                    onChange={(event) => void keep('palette', event.target.value, 'palette')} />
                  <span>From a colour</span>
                </label>
                <button type="button" className={`detent cx-style-logo${dropping ? ' over' : ''}`} title="Drop your logo here, or click to choose it"
                  onDragOver={(event) => { event.preventDefault(); setDropping(true); }} onDragLeave={() => setDropping(false)} onDrop={onDrop}
                  onClick={() => fileInput.current?.click()}>
                  From my logo
                </button>
                <input ref={fileInput} type="file" accept="image/*" hidden onChange={(event) => void fromLogo(event.target.files?.[0])} />
              </div>
            )}
          </div>
        );
      })}
    </section>
  );
}

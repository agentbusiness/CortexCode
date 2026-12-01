/**
 * The wire shapes of `design@1` the Design view reads (`protocol/src/contracts/design.rs`), and the
 * messages it exchanges with the pages it embeds: the board, the compare page and present mode
 * (`window.postMessage`, every message marked `cx: "design"`).
 */

export interface Mockup {
  id: string;
  project_id: string;
  session_id?: string | null;
  title: string;
  status: 'draft' | 'approved' | string;
  version: number;
  approved_version?: number | null;
  created_ms: number;
  updated_ms: number;
}

export interface Screen {
  id: string;
  mockup_id: string;
  name: string;
  width: number;
  height: number;
  /** The screen this one is an option of. */
  option_of?: string | null;
  order: number;
}

export interface Version {
  n: number;
  sha256: string;
  /** model | user | capture | import */
  by: string;
  note?: string | null;
  created_ms: number;
  approved_ms?: number | null;
}

/** CSS px, relative to the screen's root. */
export interface Box {
  x: number;
  y: number;
  w: number;
  h: number;
}

export interface DesignComment {
  id: string;
  mockup_id: string;
  screen_id: string;
  part: string;
  selector: string;
  box: Box;
  text: string;
  /** open | sent | resolved | orphaned */
  state: string;
  version: number;
  created_ms: number;
}

export interface Token {
  name: string;
  /** color | size | space | font | radius | shadow | other */
  kind: string;
  value: string;
  source: string;
}

/** A reusable piece of the project's UI. */
export interface Part {
  name: string;
  source: string;
  html?: string | null;
}

/** `design.mockup.get`. */
export interface MockupDetail {
  mockup: Mockup;
  screens: Screen[];
  versions: Version[];
  comments: DesignComment[];
  /** `http://127.0.0.1:<port>/<key>`: the design backend's page server on this computer. */
  base_url: string;
}

/** `design.styles.read`. */
export interface Styles {
  tokens: Token[];
  parts: Part[];
}

export interface Difference {
  part: string;
  property: string;
  expected: string;
  actual: string;
  /** One plain sentence. */
  text: string;
  source?: string | null;
  /** The page width it shows at, when several widths were compared. */
  width?: number | null;
}

/** `design.compare.run`. */
export interface CompareResult {
  pass: boolean;
  matched: number;
  differences: Difference[];
  reference_path?: string | null;
  built_path?: string | null;
}

/** `tools.artifact.list`. */
export interface Artifact {
  id: string;
  path: string;
  kind: string;
  mime: string;
  bytes: number;
  created_ms: number;
  session_id?: string | null;
}

/** Topic `design.changed`. */
export interface Changed {
  mockup_id: string;
  screen_id?: string | null;
  version?: number | null;
  /** mockup | screen | comment | approved | deleted */
  kind: string;
}

export type Mode = 'look' | 'comment' | 'edit';

/** Shared state `design.compare`: a built page to compare with a screen. */
export interface CompareTarget {
  mockup_id: string;
  screen_id: string;
  url: string;
}

/** How the compare page shows the approved screen and the built page. */
export type CompareView = 'side' | 'overlay' | 'swipe';

/** What the pane tells the board. */
export type ToBoard =
  | { type: 'mode'; mode: Mode }
  | { type: 'focus'; screen_id: string }
  | { type: 'zoom'; to: 'fit' | 'in' | 'out' }
  | { type: 'insert_part'; name: string; html: string }
  | { type: 'undo' }
  | { type: 'redo' }
  /** With `prop`: that property. Without: a token, and the board picks the property from its `kind`. */
  | { type: 'apply_style'; prop?: string; value: string; kind?: string; name?: string }
  | { type: 'select'; part: string; screen_id?: string }
  /** Reorder or reparent from the outline: the board makes it a `move` Op. */
  | { type: 'move_part'; part: string; into: string; before?: string; screen_id?: string }
  /** Light a comment's pin up and bring it into view (null: none). */
  | { type: 'comment_focus'; comment_id: string | null }
  /** The comment being written was saved or dropped: its pending pin goes. */
  | { type: 'comment_cancel' }
  /** The device bar's width (null: Fit): the board may show each screen's version at that width. */
  | { type: 'width'; width: number | null }
  /** A style tried on every screen without saving (the Style strip); null puts the stored values back. */
  | { type: 'preview_vars'; vars: Array<{ name: string; value: string }> | null }
  | { type: 'refresh' }
  /** Who else looks at this board now, and where (presence.js draws them). */
  | { type: 'presence'; people: PeerMark[] }
  /** Show what the followed person sees: the centre of their view (board px) and their zoom. */
  | { type: 'follow_view'; cx: number; cy: number; zoom: number };

/** Someone looking at the same board, as the board draws them. */
export interface PeerMark {
  node: string;
  name: string;
  x: number;
  y: number;
  screen_id?: string | null;
  part?: string | null;
  part_screen?: string | null;
  /** Which of the four marks' tones (0-3). */
  tone: number;
}

/** Our pointer on the board, as presence.js reports it (board px; never stored). */
export interface PointerData {
  x: number;
  y: number;
  screen_id?: string | null;
  part?: string | null;
  part_screen?: string | null;
  view?: { cx: number; cy: number; zoom: number };
}

/** What the pane tells the compare page. */
export type ToCompare =
  | { type: 'view'; view: CompareView }
  | { type: 'check'; session_id?: string }
  | { type: 'show_difference'; index: number };

export interface SelectedPart {
  part: string;
  tag: string;
  text: string;
}

/** The number a comment's pin carries on the board. */
export interface Pin {
  comment_id: string;
  n: number;
  screen_id: string;
  part: string;
}

/** One part of a screen in its outline: its parent part (null for the root), its tag, its name. */
export interface OutlineNode {
  part: string;
  parent: string | null;
  tag: string;
  name: string;
}

/** What the board tells the pane. */
export type FromBoard =
  | { type: 'ready'; mockup_id: string }
  | { type: 'selection'; screen_id: string; parts: SelectedPart[] }
  | { type: 'comment_draft'; screen_id: string; part: string; selector: string; box: Box }
  | { type: 'comment_open'; comment_id: string }
  /** The board dropped the comment being written (Escape, a click on nothing, its part gone). */
  | { type: 'comment_cancel' }
  /** Which number each pin carries, and the comments whose part is no longer in the screen. */
  | { type: 'comments'; pins: Pin[]; orphaned: string[] }
  | { type: 'outline'; screen_id: string; nodes: OutlineNode[] }
  | { type: 'edited'; screen_id: string; version: number; summary: string }
  | { type: 'ask'; screen_id: string; part: string; text: string }
  | { type: 'history'; can_undo: boolean; can_redo: boolean }
  | { type: 'pointer'; data: PointerData };

/** What the compare page tells the pane. */
export type FromCompare =
  | { type: 'comparing' }
  | { type: 'compared'; result: CompareResult }
  | { type: 'compare_failed'; text: string }
  | { type: 'difference'; index: number };

function record(value: unknown): Record<string, unknown> | null {
  return value !== null && typeof value === 'object' && !Array.isArray(value) ? (value as Record<string, unknown>) : null;
}

function text(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

function number(value: unknown): number {
  return typeof value === 'number' && Number.isFinite(value) ? value : 0;
}

/**
 * A message from the board, checked field by field: anything that is not one of the board's
 * messages in its whole shape is null (the pane acts on nothing else).
 */
export function fromBoard(data: unknown): FromBoard | null {
  const message = record(data);
  if (!message || message.cx !== 'design') return null;
  switch (message.type) {
    case 'ready':
      return { type: 'ready', mockup_id: text(message.mockup_id) };
    case 'selection': {
      const parts = Array.isArray(message.parts) ? message.parts : [];
      return {
        type: 'selection',
        screen_id: text(message.screen_id),
        parts: parts.flatMap((item) => {
          const part = record(item);
          return part && text(part.part) ? [{ part: text(part.part), tag: text(part.tag), text: text(part.text) }] : [];
        }),
      };
    }
    case 'comment_draft': {
      const box = record(message.box);
      if (!text(message.screen_id) || !text(message.part)) return null;
      return {
        type: 'comment_draft',
        screen_id: text(message.screen_id),
        part: text(message.part),
        selector: text(message.selector),
        box: { x: number(box?.x), y: number(box?.y), w: number(box?.w), h: number(box?.h) },
      };
    }
    case 'comment_open':
      return text(message.comment_id) ? { type: 'comment_open', comment_id: text(message.comment_id) } : null;
    case 'comment_cancel':
      return { type: 'comment_cancel' };
    case 'comments': {
      const pins = Array.isArray(message.pins) ? message.pins : [];
      const orphaned = Array.isArray(message.orphaned) ? message.orphaned : [];
      return {
        type: 'comments',
        pins: pins.flatMap((item) => {
          const pin = record(item);
          return pin && text(pin.comment_id) ? [{ comment_id: text(pin.comment_id), n: number(pin.n), screen_id: text(pin.screen_id), part: text(pin.part) }] : [];
        }),
        orphaned: orphaned.filter((id): id is string => typeof id === 'string' && id !== ''),
      };
    }
    case 'outline': {
      const nodes = Array.isArray(message.nodes) ? message.nodes : [];
      return {
        type: 'outline',
        screen_id: text(message.screen_id),
        nodes: nodes.flatMap((item) => {
          const node = record(item);
          return node && text(node.part) ? [{ part: text(node.part), parent: text(node.parent) || null, tag: text(node.tag), name: text(node.name) }] : [];
        }),
      };
    }
    case 'edited':
      return text(message.screen_id) ? { type: 'edited', screen_id: text(message.screen_id), version: number(message.version), summary: text(message.summary).trim() } : null;
    case 'ask':
      return text(message.text).trim() ? { type: 'ask', screen_id: text(message.screen_id), part: text(message.part), text: text(message.text).trim() } : null;
    case 'history':
      return { type: 'history', can_undo: message.can_undo === true, can_redo: message.can_redo === true };
    case 'pointer': {
      const data = record(message.data);
      if (!data || typeof data.x !== 'number' || typeof data.y !== 'number') return null;
      const view = record(data.view);
      return {
        type: 'pointer',
        data: {
          x: number(data.x),
          y: number(data.y),
          screen_id: text(data.screen_id) || null,
          part: text(data.part) || null,
          part_screen: text(data.part_screen) || null,
          ...(view ? { view: { cx: number(view.cx), cy: number(view.cy), zoom: number(view.zoom) || 1 } } : {}),
        },
      };
    }
    default:
      return null;
  }
}

/**
 * A message from the compare page, checked field by field (null for anything else).
 */
export function fromCompare(data: unknown): FromCompare | null {
  const message = record(data);
  if (!message || message.cx !== 'design') return null;
  switch (message.type) {
    case 'comparing':
      return { type: 'comparing' };
    case 'compared': {
      const differences = Array.isArray(message.differences) ? message.differences : [];
      return {
        type: 'compared',
        result: {
          pass: message.pass === true,
          matched: number(message.matched),
          differences: differences.flatMap((item) => {
            const difference = record(item);
            return difference
              ? [{
                part: text(difference.part),
                property: text(difference.property),
                expected: text(difference.expected),
                actual: text(difference.actual),
                text: text(difference.text),
                source: text(difference.source) || null,
                width: typeof difference.width === 'number' ? difference.width : null,
              }]
              : [];
          }),
        },
      };
    }
    case 'compare_failed':
      return { type: 'compare_failed', text: text(message.text) };
    case 'difference':
      return typeof message.index === 'number' && Number.isInteger(message.index) && message.index >= 0 ? { type: 'difference', index: message.index } : null;
    default:
      return null;
  }
}

/** True for present mode's last message: the person left the presentation. */
export function isPresentEnd(data: unknown): boolean {
  const message = record(data);
  return message !== null && message.cx === 'design' && message.type === 'present_end';
}

/**
 * The origin of the design backend's page server, when `base_url` is a page server on this
 * computer (plain http on a loopback address); null for anything else, which is never embedded.
 */
export function localOrigin(baseUrl: string | undefined): string | null {
  if (!baseUrl) return null;
  try {
    const url = new URL(baseUrl);
    const local = url.hostname === '127.0.0.1' || url.hostname === 'localhost' || url.hostname === '[::1]';
    return url.protocol === 'http:' && local ? url.origin : null;
  } catch {
    return null;
  }
}

// ─── the running app (Live) ────────────────────────────────────────────────────────────────────

/** Where an element of the running page comes from in the source. */
export interface LiveSource {
  file: string;
  line: number;
  col: number;
  tier?: string;
}

/** `design.live.comment.*`: a comment pinned to an element of a running page. */
export interface LiveComment {
  id: string;
  project_id: string;
  preview_id: string;
  route: string;
  device?: string | null;
  landscape: boolean;
  selector: string;
  text_hash: string;
  tag: string;
  source?: LiveSource | null;
  box: Box;
  area?: Box | null;
  text: string;
  /** open | sent | resolved */
  state: string;
  crop_path?: string | null;
  steps?: string[];
  created_ms: number;
}

/** `design.live.edit`: one hand edit as a change to the source, not yet saved. */
export interface LiveEditResult {
  applied: boolean;
  path: string;
  content?: string | null;
  before_sha256: string;
  /** element | component | list | rule | token */
  reach?: string | null;
  places?: Array<{ path: string; line: number }>;
  /** dynamic_text | repeated | computed_class | style_in_code | crosses_component | not_found | unsupported | no_writer */
  reason?: string | null;
  note?: string | null;
}

// ─── the mesh ──────────────────────────────────────────────────────────────────────────────────

/** A running app a member shares with this computer (`mesh.preview.list`). */
export interface MemberApp {
  member: string;
  computer: string;
  preview_id: string;
  project_id: string;
  project?: string;
  name: string;
  status: string;
  role: string;
  /** lan | direct | relay */
  path?: string;
  port?: number;
}

/** A member's board shared with this computer (`design.boards.list` there). */
export interface MemberBoard {
  member: string;
  computer: string;
  mockup: Mockup;
}

/**
 * What the Design view shows from another computer (shared state `design.remote`): a member's
 * board (read and comment) or a member's running app on the Live surface.
 */
export type RemoteShown =
  | { kind: 'board'; member: string; computer: string; mockup_id: string; title: string }
  | { kind: 'app'; member: string; computer: string; preview_id: string; project_id: string; name: string; role: string };

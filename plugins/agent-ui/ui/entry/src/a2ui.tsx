/**
 * The native A2UI renderer (v1.0, with the shapes 0.9 and 0.8 used for the same things).
 *
 * An agent describes an interface as messages: `createSurface`, `updateComponents` (a flat list
 * of components that name each other by id), `updateDataModel` (values the components bind to by
 * path) and `deleteSurface`. This file folds the messages into surfaces and draws them with the
 * app's own controls. Three rules hold everywhere:
 *
 * 1. Only the basic catalog is drawn. Anything else is one quiet line, "not shown: <component>".
 * 2. Every string is text. Nothing from a message is ever parsed as HTML, CSS or script, and a
 *    layout value is looked up in a fixed table, never passed through.
 * 3. Nothing leaves on its own. A press on a button is returned to the caller as an A2UI `action`
 *    event with the data model as it stands; a link is handed over to be shown before it opens.
 *
 * Wire details taken from a2ui.org/specification/v1.0-a2ui and its basic catalog: bindings are
 * `{"@path": "/x"}`, function calls `{"@call": name, "args": {…}}`, checks `@checks`. The older
 * spellings (`{"path": …}`, `{"call": …}`, `checks`, `literalString`, `beginRendering`,
 * `surfaceUpdate`, `dataModelUpdate`, `{"component": {"Text": {…}}}`) are read as the same things.
 */

import { useState, type CSSProperties, type ReactNode } from 'react';
import type { Json } from '@cortex/sdk';
import { Block, ChoiceRows, fitsSegments, MultiRows, Row, Segments, Steps, TextInput, Toggle, type InputKind, type Option } from './controls';
import { arr, getPointer, isObj, joinPointer, linkUrl, num, obj, pictureUrl, setPointer, show, str, type Obj } from './json';

// ─── surfaces ───────────────────────────────────────────────────────────────

export interface A2Component {
  id: string;
  type: string;
  props: Obj;
}

export interface Surface {
  id: string;
  catalogId: string;
  /** The id the tree starts at (`root`, or what a 0.8 `beginRendering` named). */
  root: string;
  sendDataModel: boolean;
  components: ReadonlyMap<string, A2Component>;
  data: Json;
}

interface Building {
  id: string;
  catalogId: string;
  root: string;
  sendDataModel: boolean;
  components: Map<string, A2Component>;
  data: Json;
}

function readComponent(raw: Json): A2Component | null {
  const item = obj(raw);
  const id = str(item.id);
  if (!id) return null;
  if (typeof item.component === 'string') {
    const props: Obj = {};
    for (const [key, value] of Object.entries(item)) if (key !== 'id' && key !== 'component') props[key] = value;
    return { id, type: item.component, props };
  }
  // 0.8: {"id": "t", "component": {"Text": {…}}, "weight": 1}
  if (isObj(item.component)) {
    const type = Object.keys(item.component)[0];
    if (!type) return null;
    const props: Obj = { ...obj(item.component[type]) };
    if (typeof item.weight === 'number') props.weight = item.weight;
    return { id, type, props };
  }
  return null;
}

/** 0.8 `dataModelUpdate.contents`: `[{key, valueString | valueNumber | valueBoolean | valueMap}]`. */
function readContents(contents: Json[]): Obj {
  const out: Obj = {};
  for (const raw of contents) {
    const item = obj(raw);
    const key = str(item.key);
    if (!key) continue;
    if ('valueString' in item) out[key] = item.valueString ?? null;
    else if ('valueNumber' in item) out[key] = item.valueNumber ?? null;
    else if ('valueBoolean' in item) out[key] = item.valueBoolean ?? null;
    else if (Array.isArray(item.valueMap)) out[key] = readContents(item.valueMap);
  }
  return out;
}

/** Fold a list of A2UI messages into the surfaces they leave, in the order they were created. */
export function readSurfaces(messages: readonly Json[]): Surface[] {
  const surfaces = new Map<string, Building>();
  const surface = (id: string): Building => {
    let found = surfaces.get(id);
    if (!found) {
      found = { id, catalogId: '', root: 'root', sendDataModel: false, components: new Map(), data: {} };
      surfaces.set(id, found);
    }
    return found;
  };
  const put = (target: Building, list: Json[]) => {
    for (const raw of list) {
      const component = readComponent(raw);
      if (component) target.components.set(component.id, component);
    }
  };
  for (const raw of messages) {
    const message = obj(raw);
    if (isObj(message.createSurface)) {
      const body = message.createSurface;
      const id = str(body.surfaceId);
      if (!id) continue;
      surfaces.delete(id);
      const made = surface(id);
      made.catalogId = str(body.catalogId);
      made.sendDataModel = body.sendDataModel === true;
      if (body.dataModel !== undefined && body.dataModel !== null) made.data = body.dataModel;
      put(made, arr(body.components));
    } else if (isObj(message.beginRendering)) {
      const body = message.beginRendering;
      const id = str(body.surfaceId);
      if (!id) continue;
      const made = surface(id);
      made.root = str(body.root) || 'root';
      made.catalogId = str(body.catalogId) || made.catalogId;
    } else if (isObj(message.updateComponents) || isObj(message.surfaceUpdate)) {
      const body = obj(message.updateComponents ?? message.surfaceUpdate);
      const id = str(body.surfaceId);
      if (id) put(surface(id), arr(body.components));
    } else if (isObj(message.updateDataModel)) {
      const body = message.updateDataModel;
      const id = str(body.surfaceId);
      if (!id) continue;
      const target = surface(id);
      target.data = setPointer(target.data, str(body.path) || '/', body.value ?? null);
    } else if (isObj(message.dataModelUpdate)) {
      const body = message.dataModelUpdate;
      const id = str(body.surfaceId);
      if (!id) continue;
      const target = surface(id);
      const base = str(body.path) || '/';
      for (const [key, value] of Object.entries(readContents(arr(body.contents)))) {
        target.data = setPointer(target.data, joinPointer(base, key.replace(/~/g, '~0').replace(/\//g, '~1')), value);
      }
    } else if (isObj(message.deleteSurface)) {
      surfaces.delete(str(message.deleteSurface.surfaceId));
    }
  }
  return [...surfaces.values()];
}

// ─── values: literals, bindings, functions ──────────────────────────────────

export interface Scope {
  data: Json;
  /** The pointer relative paths start from (an item of a templated list). */
  base: string;
}

/** The path a value is bound to, or null when it is not a binding. */
export function bindingOf(value: Json | undefined): string | null {
  if (!isObj(value)) return null;
  if (typeof value['@path'] === 'string') return value['@path'];
  if (typeof value.path !== 'string') return null;
  // 0.9 `{path}` and 0.8 `{path, literalString}`; `{path, componentId}` is a template, not a value.
  return Object.keys(value).every((key) => key === 'path' || key.startsWith('literal')) ? value.path : null;
}

function literalOf(value: Obj): Json | undefined {
  for (const key of ['literalString', 'literalNumber', 'literalBoolean', 'literalArray']) {
    if (key in value) return value[key];
  }
  return undefined;
}

const MAX_CALL_DEPTH = 8;

/** A dynamic value as it stands now: a literal, what a path holds, or a function's answer. */
export function resolve(value: Json | undefined, scope: Scope, depth = 0): Json | undefined {
  if (value === undefined || value === null) return value;
  if (Array.isArray(value)) return value.map((item) => resolve(item, scope, depth) ?? null);
  if (!isObj(value)) return value;
  const path = bindingOf(value);
  if (path !== null) {
    const found = getPointer(scope.data, joinPointer(scope.base, path));
    return found === undefined ? literalOf(value) : found;
  }
  const literal = literalOf(value);
  if (literal !== undefined) return literal;
  const name = str(value['@call']) || str(value.call);
  if (name) return depth >= MAX_CALL_DEPTH ? undefined : callFunction(name, obj(value.args), scope, depth + 1);
  return value;
}

function text(value: Json | undefined, scope: Scope): string {
  return show(resolve(value, scope));
}

/** `${/path}` and `${relative}` inside a string are replaced by what the path holds. */
function interpolate(template: string, scope: Scope): string {
  return template.replace(/\$\{([^}]*)\}/g, (_match, expression: string) => {
    const path = expression.trim();
    return /^[\w/~.-]+$/.test(path) ? show(getPointer(scope.data, joinPointer(scope.base, path))) : '';
  });
}

const DATE_TOKEN = /yyyy|yy|MMMM|MMM|MM|M|dd|d|EEEE|EEE|HH|H|hh|h|mm|m|ss|s|a/g;

function formatDate(value: Json | undefined, format: string): string {
  const date = typeof value === 'number' || typeof value === 'string' ? new Date(value) : null;
  if (!date || Number.isNaN(date.getTime())) return show(value);
  if (!format) return date.toLocaleString();
  const two = (n: number) => String(n).padStart(2, '0');
  const part = (options: Intl.DateTimeFormatOptions) => new Intl.DateTimeFormat(undefined, options).format(date);
  return format.replace(DATE_TOKEN, (token) => {
    switch (token) {
      case 'yyyy': return String(date.getFullYear());
      case 'yy': return two(date.getFullYear() % 100);
      case 'MMMM': return part({ month: 'long' });
      case 'MMM': return part({ month: 'short' });
      case 'MM': return two(date.getMonth() + 1);
      case 'M': return String(date.getMonth() + 1);
      case 'dd': return two(date.getDate());
      case 'd': return String(date.getDate());
      case 'EEEE': return part({ weekday: 'long' });
      case 'EEE': return part({ weekday: 'short' });
      case 'HH': return two(date.getHours());
      case 'H': return String(date.getHours());
      case 'hh': return two(date.getHours() % 12 || 12);
      case 'h': return String(date.getHours() % 12 || 12);
      case 'mm': return two(date.getMinutes());
      case 'm': return String(date.getMinutes());
      case 'ss': return two(date.getSeconds());
      case 's': return String(date.getSeconds());
      default: return date.getHours() < 12 ? 'AM' : 'PM';
    }
  });
}

function formatNumber(value: number, decimals: number | null, grouping: boolean, currency: string): string {
  const digits = decimals === null ? undefined : Math.min(Math.max(Math.round(decimals), 0), 20);
  try {
    return new Intl.NumberFormat(undefined, {
      style: currency ? 'currency' : 'decimal',
      currency: currency || undefined,
      minimumFractionDigits: digits,
      maximumFractionDigits: digits,
      useGrouping: grouping,
    }).format(value);
  } catch {
    // An unknown currency code: the number as it is, the code after it.
    return currency ? `${value} ${currency}` : String(value);
  }
}

/**
 * A pattern from a message is run on the interface's own thread, so it is held to a size where a
 * slow one cannot stall the conversation: short patterns on short values only.
 */
function matches(value: string, pattern: string): boolean {
  if (pattern.length > 200 || value.length > 2000) return false;
  try {
    return new RegExp(pattern).test(value);
  } catch {
    return false;
  }
}

/** The basic catalog's functions. A name outside it answers nothing. */
function callFunction(name: string, args: Obj, scope: Scope, depth: number): Json | undefined {
  const arg = (key: string) => resolve(args[key], scope, depth);
  const within = (n: number) => (num(args.min) === null || n >= num(args.min)!) && (num(args.max) === null || n <= num(args.max)!);
  switch (name) {
    case 'required': {
      const value = arg('value');
      return !(value === undefined || value === null || value === '' || (Array.isArray(value) && value.length === 0));
    }
    case 'regex':
      return matches(show(arg('value')), str(args.pattern));
    case 'length':
      return within(show(arg('value')).length);
    case 'numeric': {
      const value = arg('value');
      const n = typeof value === 'number' ? value : typeof value === 'string' && value.trim() ? Number(value) : Number.NaN;
      return Number.isFinite(n) && within(n);
    }
    case 'email':
      return /^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(show(arg('value')));
    case 'formatString':
      return interpolate(show(arg('value')), scope);
    case 'formatNumber':
    case 'formatCurrency': {
      const value = arg('value');
      const n = typeof value === 'number' ? value : Number(show(value));
      if (!Number.isFinite(n)) return show(value);
      return formatNumber(n, num(arg('decimals') ?? null), arg('grouping') !== false, name === 'formatCurrency' ? show(arg('currency')) : '');
    }
    case 'formatDate':
      return formatDate(arg('value'), show(arg('format')));
    case 'pluralize': {
      const n = Number(show(arg('value')));
      const category = Number.isFinite(n) ? new Intl.PluralRules().select(n) : 'other';
      return show(arg(category) ?? arg('other'));
    }
    case 'and':
      return arr(args.values).every((item) => resolve(item, scope, depth) === true);
    case 'or':
      return arr(args.values).some((item) => resolve(item, scope, depth) === true);
    case 'not':
      return arg('value') !== true;
    default:
      return undefined;
  }
}

/** The first failing check's message ('' when every check holds). */
function failing(props: Obj, scope: Scope): string {
  for (const raw of arr(props['@checks'] ?? props.checks)) {
    const rule = obj(raw);
    // v1.0: {condition, message}; 0.9: the rule is the call itself, with its message beside it.
    const condition = rule.condition !== undefined ? rule.condition : rule;
    if (resolve(condition, scope) === false) return str(rule.message) || 'This is not filled in as asked.';
  }
  return '';
}

// ─── actions ────────────────────────────────────────────────────────────────

/** An A2UI `action` event, as the renderer returns it to the agent. */
export interface ActionEvent {
  name: string;
  surfaceId: string;
  sourceComponentId: string;
  timestamp: string;
  context: Obj;
}

function resolveContext(context: Json | undefined, scope: Scope): Obj {
  const out: Obj = {};
  if (Array.isArray(context)) {
    // 0.8: [{key, value}]
    for (const raw of context) {
      const item = obj(raw);
      if (str(item.key)) out[str(item.key)] = resolve(item.value, scope) ?? null;
    }
    return out;
  }
  for (const [key, value] of Object.entries(obj(context))) out[key] = resolve(value, scope) ?? null;
  return out;
}

type Press = { kind: 'event'; name: string; context: Json | undefined } | { kind: 'link'; url: Json | undefined } | { kind: 'none' };

function pressOf(action: Json | undefined): Press {
  const body = obj(action);
  if (isObj(body.event)) return { kind: 'event', name: str(body.event.name), context: body.event.context };
  if (isObj(body.functionCall)) {
    const call = body.functionCall;
    const name = str(call['@call']) || str(call.call);
    // The one local function a button may run. Every other one does nothing here.
    return name === 'openUrl' ? { kind: 'link', url: obj(call.args).url } : { kind: 'none' };
  }
  if (typeof body.name === 'string') return { kind: 'event', name: body.name, context: body.context };
  return { kind: 'none' };
}

// ─── drawing ────────────────────────────────────────────────────────────────

interface Draw {
  surface: Surface;
  data: Json;
  disabled: boolean;
  /** Values of inputs that are bound to nothing, by component id. */
  loose: Readonly<Record<string, Json>>;
  write(pointer: string, value: Json): void;
  setLoose(id: string, value: Json): void;
  act(event: ActionEvent): void;
  openUrl(url: string): void;
}

const JUSTIFY: Record<string, CSSProperties['justifyContent']> = {
  start: 'flex-start',
  center: 'center',
  end: 'flex-end',
  spaceBetween: 'space-between',
  spaceAround: 'space-around',
  spaceEvenly: 'space-evenly',
  stretch: 'stretch',
};
const ALIGN: Record<string, CSSProperties['alignItems']> = { start: 'flex-start', center: 'center', end: 'flex-end', stretch: 'stretch' };
const FIT: Record<string, CSSProperties['objectFit']> = { contain: 'contain', cover: 'cover', fill: 'fill', none: 'none', scaleDown: 'scale-down' };
const IMAGE_SIZE: Record<string, number> = { icon: 20, avatar: 36, smallFeature: 72, mediumFeature: 160, largeFeature: 280, header: 200 };
const MAX_DEPTH = 40;

interface ChildRef {
  id: string;
  base: string;
  key: string;
}

/** The children a container names: a list of ids, or one component repeated over a list in the data. */
function childrenOf(value: Json | undefined, scope: Scope): ChildRef[] {
  if (Array.isArray(value)) return value.filter((id): id is string => typeof id === 'string').map((id, index) => ({ id, base: scope.base, key: `${index}:${id}` }));
  const body = obj(value);
  if (Array.isArray(body.explicitList)) return childrenOf(body.explicitList, scope);
  const template = isObj(body.template) ? body.template : body;
  const componentId = str(template.componentId);
  const path = str(template.path) || str(template.dataBinding);
  if (!componentId || !path) return [];
  const pointer = joinPointer(scope.base, path);
  const items = getPointer(scope.data, pointer);
  const keys = Array.isArray(items) ? items.map((_item, index) => String(index)) : isObj(items) ? Object.keys(items) : [];
  return keys.map((key) => ({ id: componentId, base: joinPointer(pointer, key.replace(/~/g, '~0').replace(/\//g, '~1')), key }));
}

/** What a button says: the text of its child, read through the simple containers. */
function labelOf(id: string, draw: Draw, scope: Scope, depth = 0): string {
  const component = draw.surface.components.get(id);
  if (!component || depth > 6) return '';
  const props = component.props;
  switch (component.type) {
    case 'Text':
    case 'Heading':
      return text(props.text, scope);
    case 'Icon':
      return typeof props.name === 'string' ? words(props.name) : '';
    case 'Button':
      return labelOf(str(props.child), draw, scope, depth + 1) || text(props.label, scope);
    case 'Row':
    case 'Column':
      return childrenOf(props.children, scope).map((child) => labelOf(child.id, draw, { data: scope.data, base: child.base }, depth + 1)).filter(Boolean).join(' ');
    default:
      return '';
  }
}

/** `arrowForward` -> `arrow forward`. */
function words(name: string): string {
  return name.replace(/([a-z0-9])([A-Z])/g, '$1 $2').replace(/[_-]+/g, ' ').toLowerCase();
}

function NotShown({ type }: { type: string }) {
  return <p className="ap faint cx-aui-notshown">not shown: {type || 'an unnamed component'}</p>;
}

function optionsOf(value: Json | undefined, scope: Scope): Option[] {
  return arr(value).map((raw) => {
    const item = obj(raw);
    const optionValue = show(item.value);
    return { value: optionValue, label: text(item.label, scope) || optionValue };
  }).filter((option) => option.value !== '');
}

function Tabs({ component, draw, scope, trail }: { component: A2Component; draw: Draw; scope: Scope; trail: readonly string[] }) {
  // 0.8 named the list `tabItems`.
  const tabs = arr(component.props.tabs ?? component.props.tabItems).map(obj).filter((tab) => str(tab.child));
  const [active, setActive] = useState(0);
  const shown = tabs[Math.min(active, tabs.length - 1)];
  if (!shown) return null;
  return (
    <div className="cx-aui-tabs">
      <Segments
        label="Sections"
        value={String(Math.min(active, tabs.length - 1))}
        options={tabs.map((tab, index) => ({ value: String(index), label: text(tab.title, scope) || `Section ${index + 1}` }))}
        onChange={(next) => setActive(Number(next))}
      />
      <div className="cx-aui-tab-body">
        <Part id={str(shown.child)} draw={draw} scope={scope} trail={trail} />
      </div>
    </div>
  );
}

/** A modal is drawn in place: its trigger opens what it would have shown, right under it. */
function Disclosure({ component, draw, scope, trail }: { component: A2Component; draw: Draw; scope: Scope; trail: readonly string[] }) {
  const [open, setOpen] = useState(false);
  // 0.8 named the two parts `entryPointChild` and `contentChild`.
  const trigger = str(component.props.trigger) || str(component.props.entryPointChild);
  const content = str(component.props.content) || str(component.props.contentChild);
  const label = labelOf(trigger, draw, scope) || 'More';
  return (
    <div className="cx-aui-disclosure">
      <button type="button" className="detent" aria-expanded={open} onClick={() => setOpen((was) => !was)}>{open ? `Close: ${label}` : label}</button>
      {open && content && (
        <div className="cx-aui-disclosed">
          <Part id={content} draw={draw} scope={scope} trail={trail} />
        </div>
      )}
    </div>
  );
}

function Part({ id, draw, scope, trail }: { id: string; draw: Draw; scope: Scope; trail: readonly string[] }): ReactNode {
  const component = draw.surface.components.get(id);
  // A component that is its own ancestor (through any number of others), or a tree deeper than any
  // real interface, is not followed. A template may still repeat one component side by side.
  if (!component || trail.length > MAX_DEPTH || trail.includes(id)) return null;
  const props = component.props;
  const next = [...trail, id];
  const child = (ref: ChildRef) => <Part key={ref.key} id={ref.id} draw={draw} scope={{ data: scope.data, base: ref.base }} trail={next} />;
  const weighted = (ref: ChildRef) => {
    const weight = num(draw.surface.components.get(ref.id)?.props.weight);
    return weight !== null && weight > 0 ? <div key={ref.key} className="cx-aui-weighted" style={{ flexGrow: weight }}>{child(ref)}</div> : child(ref);
  };
  // What an input holds, and where a change goes: its bound path, or the component itself.
  const bound = bindingOf(props.value ?? props.selections ?? props.text);
  const current = (fallback: Json | undefined): Json | undefined => (bound !== null ? resolve(fallback, scope) : id in draw.loose ? draw.loose[id] : resolve(fallback, scope));
  const change = (value: Json) => (bound !== null ? draw.write(joinPointer(scope.base, bound), value) : draw.setLoose(id, value));
  const label = text(props.label, scope);
  const problem = failing(props, scope);

  switch (component.type) {
    case 'Text': {
      const variant = str(props.variant) || str(props.usageHint) || 'body';
      const value = text(props.text, scope);
      if (/^h[1-5]$/.test(variant)) return <p className={`cx-aui-heading cx-aui-${variant}`} role="heading" aria-level={Number(variant.slice(1))}>{value}</p>;
      return <p className={variant === 'caption' ? 'cx-aui-caption' : 'cx-aui-text'}>{value}</p>;
    }
    case 'Heading': {
      const level = Math.min(Math.max(Number(show(props.level)) || 2, 1), 5);
      return <p className={`cx-aui-heading cx-aui-h${level}`} role="heading" aria-level={level}>{text(props.text, scope)}</p>;
    }
    case 'Image': {
      const url = pictureUrl(resolve(props.url, scope));
      const description = text(props.description ?? props.altText, scope);
      if (!url) return <p className="ap faint cx-aui-notshown">not shown: a picture from an address that is not https{description ? ` (${description})` : ''}</p>;
      const size = IMAGE_SIZE[str(props.variant) || str(props.usageHint)] ?? IMAGE_SIZE.mediumFeature!;
      return <img className="cx-aui-image" src={url} alt={description} loading="lazy" decoding="async" referrerPolicy="no-referrer" style={{ maxHeight: size, objectFit: FIT[str(props.fit)] ?? 'contain' }} />;
    }
    case 'Icon': {
      const name = resolve(props.name, scope);
      const path = isObj(name) ? text(name.svgPath, scope) : '';
      // A drawn path is geometry only (the `d` of one <path>); a named icon is said in words.
      if (path && /^[\sMmLlHhVvCcSsQqTtAaZz0-9.,+\-eE]+$/.test(path)) {
        return <svg className="cx-aui-icon" viewBox="0 0 24 24" aria-hidden="true"><path d={path} fill="currentColor" /></svg>;
      }
      return <span className="ap faint cx-aui-iconname">{words(show(name))}</span>;
    }
    case 'Row':
      return (
        <div className="cx-aui-rowbox" style={{ justifyContent: JUSTIFY[str(props.justify) || str(props.distribution)] ?? 'flex-start', alignItems: ALIGN[str(props.align) || str(props.alignment)] ?? 'center' }}>
          {childrenOf(props.children, scope).map(weighted)}
        </div>
      );
    case 'Column':
      return (
        <div className="cx-aui-colbox" style={{ justifyContent: JUSTIFY[str(props.justify) || str(props.distribution)] ?? 'flex-start', alignItems: ALIGN[str(props.align) || str(props.alignment)] ?? 'stretch' }}>
          {childrenOf(props.children, scope).map(weighted)}
        </div>
      );
    case 'List': {
      const items = childrenOf(props.children, scope);
      return (
        <ul className={`cx-aui-list${str(props.direction) === 'horizontal' ? ' across' : ''}`}>
          {items.map((ref) => <li key={ref.key}>{child(ref)}</li>)}
        </ul>
      );
    }
    case 'Card':
      return <div className="cx-aui-card">{str(props.child) ? child({ id: str(props.child), base: scope.base, key: 'child' }) : childrenOf(props.children, scope).map(child)}</div>;
    case 'Divider':
      return <span className={`cx-aui-rule${str(props.axis) === 'vertical' ? ' upright' : ''}`} role="separator" />;
    case 'Tabs':
      return <Tabs component={component} draw={draw} scope={scope} trail={next} />;
    case 'Modal':
      return <Disclosure component={component} draw={draw} scope={scope} trail={next} />;
    case 'Button': {
      const press = pressOf(props.action);
      const said = (str(props.child) ? labelOf(str(props.child), draw, scope) : '') || label || text(props.text, scope) || 'Continue';
      const primary = str(props.variant) === 'primary' || props.primary === true;
      const link = press.kind === 'link' ? linkUrl(resolve(press.url, scope)) : '';
      const run = () => {
        if (press.kind === 'event') {
          draw.act({ name: press.name, surfaceId: draw.surface.id, sourceComponentId: id, timestamp: new Date().toISOString(), context: resolveContext(press.context, scope) });
        } else if (link) draw.openUrl(link);
      };
      const idle = draw.disabled || problem !== '' || press.kind === 'none' || (press.kind === 'link' && !link);
      return (
        <span className="cx-aui-button">
          <button type="button" className={`detent${primary ? ' go' : ''}${str(props.variant) === 'borderless' ? ' quiet' : ''}`} disabled={idle} onClick={run}>{said}</button>
          {problem && <span className="cx-aui-problem" role="alert">{problem}</span>}
        </span>
      );
    }
    case 'TextField': {
      const variant = str(props.variant) || str(props.textFieldType) || str(props.type);
      const kind: InputKind = variant === 'longText' ? 'long' : variant === 'number' ? 'number' : variant === 'obscured' ? 'hidden' : variant === 'date' ? 'date' : 'text';
      const value = show(current(props.value ?? props.text));
      // A number is kept as a number once what was typed is one exactly ("1." stays text until "1.5").
      const set = (typed: string) => change(kind === 'number' && typed.trim() !== '' && String(Number(typed)) === typed.trim() ? Number(typed) : typed);
      return (
        <Block label={label} problem={problem}>
          <TextInput kind={kind} label={label || 'Text'} value={value} placeholder={text(props.placeholder, scope) || undefined} disabled={draw.disabled} onChange={set} />
        </Block>
      );
    }
    case 'CheckBox':
    case 'Switch':
      return (
        <Row label={label} problem={problem}>
          <Toggle on={current(props.value) === true} label={label || 'Switch'} disabled={draw.disabled} onChange={change} />
        </Row>
      );
    case 'Slider': {
      const min = num(resolve(props.min ?? props.minValue, scope)) ?? 0;
      const max = num(resolve(props.max ?? props.maxValue, scope)) ?? 100;
      const held = current(props.value);
      return (
        <Block label={label} problem={problem}>
          <Steps label={label || 'Amount'} min={min} max={max} count={num(props.steps)} value={typeof held === 'number' ? held : min} disabled={draw.disabled} onChange={change} />
        </Block>
      );
    }
    case 'ChoicePicker':
    case 'MultipleChoice': {
      const options = optionsOf(props.options, scope);
      const held = current(props.value ?? props.selections);
      const chosen = Array.isArray(held) ? held.map(show) : held === undefined || held === null || held === '' ? [] : [show(held)];
      const many = component.type === 'MultipleChoice'
        ? num(props.maxAllowedSelections) !== 1 && str(props.variant) !== 'mutuallyExclusive'
        : str(props.variant) === 'multipleSelection';
      if (many) {
        return (
          <Block label={label} problem={problem}>
            <MultiRows label={label || 'Choices'} options={options} values={chosen} disabled={draw.disabled} onChange={change} />
          </Block>
        );
      }
      // The value of a picker is a list of strings, one long for one of many.
      const pick = (value: string) => change([value]);
      return fitsSegments(options) ? (
        <Row label={label} problem={problem}>
          <Segments label={label || 'Choice'} options={options} value={chosen[0] ?? ''} disabled={draw.disabled} onChange={pick} />
        </Row>
      ) : (
        <Block label={label} problem={problem}>
          <ChoiceRows label={label || 'Choice'} options={options} value={chosen[0] ?? ''} disabled={draw.disabled} onChange={pick} />
        </Block>
      );
    }
    case 'DateTimeInput': {
      const date = props.enableDate === true;
      const time = props.enableTime === true;
      const kind: InputKind = date && time ? 'datetime' : time ? 'time' : 'date';
      return (
        <Row label={label} problem={problem}>
          <TextInput kind={kind} label={label || 'Date'} value={show(current(props.value))} min={text(props.min, scope) || undefined} max={text(props.max, scope) || undefined} disabled={draw.disabled} onChange={change} />
        </Row>
      );
    }
    default:
      return <NotShown type={component.type} />;
  }
}

function SurfaceView({ surface, disabled, onAction, onOpenUrl }: { surface: Surface; disabled: boolean; onAction: (value: Obj) => void; onOpenUrl: (url: string) => void }) {
  // What the person changed, as writes replayed over the data model the messages left: a later
  // message that updates the model does not undo a field the person already filled in.
  const [edits, setEdits] = useState<ReadonlyArray<readonly [string, Json]>>([]);
  const [loose, setLoose] = useState<Readonly<Record<string, Json>>>({});
  const data = edits.reduce<Json>((document, [pointer, value]) => setPointer(document, pointer, value), surface.data);
  const draw: Draw = {
    surface,
    data,
    disabled,
    loose,
    write: (pointer, value) => setEdits((list) => [...list.filter(([at]) => at !== pointer), [pointer, value] as const]),
    setLoose: (id, value) => setLoose((map) => ({ ...map, [id]: value })),
    // The event as A2UI defines it, with the data model as it stands, so the agent reads the
    // form's values without a second message.
    act: (event) => onAction({ version: '1.0', action: { ...event }, surfaceId: surface.id, dataModel: data, values: { ...loose } }),
    openUrl: onOpenUrl,
  };
  if (!surface.components.has(surface.root)) return <p className="ap faint cx-aui-notshown">not shown: an interface with no root component</p>;
  return (
    <div className="cx-aui-surface" data-surface={surface.id}>
      <Part id={surface.root} draw={draw} scope={{ data, base: '/' }} trail={[]} />
    </div>
  );
}

/**
 * Every surface a list of A2UI messages leaves, drawn with the app's controls. `onAction` gets
 * the value to answer with: `{version, action: {name, surfaceId, sourceComponentId, timestamp,
 * context}, dataModel, values}`. `onOpenUrl` gets an https address a button wants opened; the
 * caller shows it and asks first.
 */
export function A2uiView({ messages, disabled, onAction, onOpenUrl }: { messages: readonly Json[]; disabled: boolean; onAction: (value: Obj) => void; onOpenUrl: (url: string) => void }) {
  const surfaces = readSurfaces(messages);
  if (surfaces.length === 0) return <p className="ap faint cx-aui-notshown">not shown: an interface with nothing in it</p>;
  return (
    <>
      {surfaces.map((surface) => <SurfaceView key={surface.id} surface={surface} disabled={disabled} onAction={onAction} onOpenUrl={onOpenUrl} />)}
    </>
  );
}

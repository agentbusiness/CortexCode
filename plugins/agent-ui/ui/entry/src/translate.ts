/**
 * Other ways of describing an interface, turned into what this plugin draws.
 *
 * - `detect` says which description a payload is.
 * - MCP elicitation form schemas (a flat JSON Schema of strings, numbers, booleans and enums) become
 *   a form (`form.tsx`).
 * - Adaptive Cards, Vercel json-render trees and Open-JSON-UI trees become A2UI messages
 *   (`a2ui.tsx`), so one renderer, one catalog and one set of controls draw all of them.
 *
 * A part with no counterpart in the catalog degrades to its text, so nothing is dropped silently
 * and nothing outside the catalog is ever drawn.
 *
 * Wire details that could not be checked against a schema here and are read leniently:
 * json-render's binding spellings (`$path`, `$state`, `$bindState`, `valuePath`, `statePath`),
 * its action spellings (`action`, `on.press`), and Open-JSON-UI's node shape (read as
 * `{type, …properties, children}` with lower-case type names).
 */

import type { Json } from '@cortex/sdk';
import type { FormField, FormPayload } from './form';
import { arr, isObj, num, obj, show, str, type Obj } from './json';

// ─── which description is it ────────────────────────────────────────────────

export type Described = 'mcp-app' | 'a2ui' | 'form' | 'elicitation' | 'adaptive-card' | 'json-render' | 'open-json-ui' | 'unknown';

const A2UI_KEYS = ['createSurface', 'updateComponents', 'updateDataModel', 'deleteSurface', 'beginRendering', 'surfaceUpdate', 'dataModelUpdate'];

function isA2uiMessage(value: Json | undefined): boolean {
  return isObj(value) && A2UI_KEYS.some((key) => key in value);
}

/** The description inside a payload that wraps it (`{card: …}`, `{tree: …}`, `{spec: …}`, `{ui: …}`). */
function inner(payload: Obj): Json {
  for (const key of ['card', 'tree', 'spec', 'ui', 'content']) {
    if (isObj(payload[key])) return payload[key]!;
  }
  return payload;
}

/** Which description a `ui` entry carries, from its declared format and the payload's own shape. */
export function detect(format: string, payload: Json | undefined): Described {
  if (format === 'mcp-app') return 'mcp-app';
  if (Array.isArray(payload)) return payload.some(isA2uiMessage) ? 'a2ui' : 'unknown';
  const body = obj(payload);
  if (typeof body.html === 'string' && (typeof body.resource_uri === 'string' || typeof body.server === 'string')) return 'mcp-app';
  if (Array.isArray(body.messages)) return 'a2ui';
  if (isA2uiMessage(body)) return 'a2ui';
  if (Array.isArray(body.fields)) return 'form';
  // An MCP elicitation request: `{mode?: "form", message, requestedSchema}`.
  if (isObj(body.requestedSchema) || isObj(body.requested_schema)) return 'elicitation';
  const described = obj(inner(body));
  if (described.type === 'AdaptiveCard') return 'adaptive-card';
  if (typeof described.root === 'string' && isObj(described.elements)) return 'json-render';
  if (typeof described.type === 'string') return isObj(described.props) ? 'json-render' : 'open-json-ui';
  return 'unknown';
}

/** The A2UI messages of any payload the native renderer draws ([] for a form or a sealed page). */
export function toMessages(kind: Described, payload: Json | undefined): Json[] {
  const body = obj(payload);
  switch (kind) {
    case 'a2ui':
      return Array.isArray(payload) ? payload : Array.isArray(body.messages) ? body.messages : [body];
    case 'adaptive-card':
      return adaptiveCardToA2ui(inner(body));
    case 'json-render':
      return jsonRenderToA2ui(inner(body));
    case 'open-json-ui':
      return openJsonUiToA2ui(inner(body));
    default:
      return [];
  }
}

// ─── MCP elicitation -> form ────────────────────────────────────────────────

/** `[{const, title}]` (titled enums) or `enum` with the older `enumNames` beside it. */
function enumOptions(schema: Obj): { values: string[]; labels: string[] } | null {
  const titled = arr(schema.oneOf ?? schema.anyOf).map(obj).filter((item) => 'const' in item);
  if (titled.length > 0) return { values: titled.map((item) => show(item.const)), labels: titled.map((item) => str(item.title) || show(item.const)) };
  if (Array.isArray(schema.enum)) {
    const values = schema.enum.map(show);
    const names = arr(schema.enumNames).map(show);
    return { values, labels: values.map((value, index) => names[index] || value) };
  }
  return null;
}

const STRING_INPUT: Record<string, NonNullable<FormField['input']>> = { email: 'email', uri: 'url', url: 'url', date: 'date', 'date-time': 'datetime' };

/**
 * An MCP elicitation form schema as a form. The schema is flat by definition: an object whose
 * properties are strings (with a format or an enum), numbers, booleans, or lists of enum values.
 * A property of any other shape is asked for as plain text rather than left out, so the answer
 * still has every key the server asked for.
 */
export function elicitationToForm(request: Json | undefined): FormPayload {
  const body = obj(request);
  const schema = obj(body.requestedSchema ?? body.requested_schema ?? body.schema ?? body);
  const required = new Set(arr(schema.required).map(show));
  const fields: FormField[] = [];
  for (const [name, raw] of Object.entries(obj(schema.properties))) {
    const property = obj(raw);
    const field: FormField = { name, label: str(property.title) || name, kind: 'text' };
    if (str(property.description)) field.hint = str(property.description);
    if (required.has(name)) field.required = true;
    if (property.default !== undefined) field.default = property.default;
    const type = Array.isArray(property.type) ? show(property.type.find((item) => item !== 'null')) : str(property.type);
    const single = enumOptions(property);
    if (type === 'array') {
      const items = enumOptions(obj(property.items));
      field.kind = 'multi';
      field.options = items?.values ?? [];
      field.option_labels = items?.labels ?? [];
      if (num(property.minItems) !== null) field.min_items = num(property.minItems)!;
      if (num(property.maxItems) !== null) field.max_items = num(property.maxItems)!;
    } else if (single) {
      field.kind = 'choice';
      field.options = single.values;
      field.option_labels = single.labels;
    } else if (type === 'boolean') {
      field.kind = 'toggle';
    } else if (type === 'number' || type === 'integer') {
      field.input = type;
      if (num(property.minimum) !== null) field.min = num(property.minimum)!;
      if (num(property.maximum) !== null) field.max = num(property.maximum)!;
    } else {
      field.input = STRING_INPUT[str(property.format)] ?? 'text';
      if (num(property.minLength) !== null) field.min_length = num(property.minLength)!;
      if (num(property.maxLength) !== null) field.max_length = num(property.maxLength)!;
      if (str(property.pattern)) field.pattern = str(property.pattern);
    }
    fields.push(field);
  }
  return { fields, submit: str(body.submit) || 'Send', message: str(body.message) };
}

// ─── building A2UI ──────────────────────────────────────────────────────────

const SURFACE = 'main';
const CATALOG = 'https://a2ui.org/specification/v1_0/catalogs/basic/catalog.json';

/** Collects components and data, then writes them as the three messages that make a surface. */
class Builder {
  private readonly components: Json[] = [];
  private data: Obj = {};
  private count = 0;

  add(type: string, props: Obj): string {
    const id = `c${++this.count}`;
    this.components.push({ id, component: type, ...props });
    return id;
  }

  text(value: string, variant = 'body'): string {
    return this.add('Text', { text: value, variant });
  }

  column(children: string[]): string {
    return this.add('Column', { children });
  }

  /** Seed a value of the data model (a field's default) and answer the binding to it. */
  bind(group: string, name: string, initial: Json | undefined): Obj {
    const bucket = obj(this.data[group]);
    if (initial !== undefined && !(name in bucket)) this.data[group] = { ...bucket, [name]: initial };
    else if (!(group in this.data)) this.data[group] = bucket;
    return { '@path': `/${group}/${name.replace(/~/g, '~0').replace(/\//g, '~1')}` };
  }

  /** Lay a tree's own state under what was collected: where both name a value, the state's stays. */
  seed(state: Obj): void {
    const merged: Obj = { ...this.data, ...state };
    for (const [group, defaults] of Object.entries(this.data)) {
      if (isObj(defaults) && isObj(state[group])) merged[group] = { ...defaults, ...state[group] };
    }
    this.data = merged;
  }

  messages(children: string[]): Json[] {
    this.components.push({ id: 'root', component: 'Column', children });
    return [
      { version: '1.0', createSurface: { surfaceId: SURFACE, catalogId: CATALOG, sendDataModel: true } },
      { version: '1.0', updateComponents: { surfaceId: SURFACE, components: this.components } },
      { version: '1.0', updateDataModel: { surfaceId: SURFACE, path: '/', value: this.data } },
    ];
  }
}

function present(ids: Array<string | null>): string[] {
  return ids.filter((id): id is string => id !== null);
}

// ─── Adaptive Cards -> A2UI ─────────────────────────────────────────────────

function required(value: Obj, message: string): Json {
  return { condition: { '@call': 'required', args: { value } }, message };
}

function cardChecks(element: Obj, value: Obj): Json[] {
  const checks: Json[] = [];
  const label = str(element.label) || str(element.placeholder) || 'This';
  if (element.isRequired === true) checks.push(required(value, str(element.errorMessage) || `${label} is needed.`));
  if (str(element.regex)) checks.push({ condition: { '@call': 'regex', args: { value, pattern: str(element.regex) } }, message: str(element.errorMessage) || `${label} is not written as asked.` });
  if (num(element.maxLength) !== null) checks.push({ condition: { '@call': 'length', args: { value, max: num(element.maxLength) } }, message: `${label} is too long.` });
  if (element.type === 'Input.Number' && (num(element.min) !== null || num(element.max) !== null)) {
    const args: Obj = { value };
    if (num(element.min) !== null) args.min = num(element.min);
    if (num(element.max) !== null) args.max = num(element.max);
    // An empty number field is the required check's business, not the range's.
    checks.push({ condition: { '@call': 'or', args: { values: [{ '@call': 'not', args: { value: { '@call': 'required', args: { value } } } }, { '@call': 'numeric', args } ] } }, message: `${label} is outside the range asked for.` });
  }
  return checks;
}

function cardAction(b: Builder, raw: Json): string | null {
  const action = obj(raw);
  const title = str(action.title) || (action.type === 'Action.OpenUrl' ? 'Open' : 'Submit');
  const variant = action.style === 'positive' ? 'primary' : 'default';
  switch (action.type) {
    case 'Action.Submit':
    case 'Action.Execute':
      return b.add('Button', {
        child: b.text(title),
        variant,
        action: { event: { name: str(action.verb) || str(action.id) || 'submit', context: { data: action.data ?? null, inputs: { '@path': '/inputs' } } } },
      });
    case 'Action.OpenUrl':
      return b.add('Button', { child: b.text(title), variant, action: { functionCall: { '@call': 'openUrl', args: { url: str(action.url) } } } });
    case 'Action.ShowCard':
      return b.add('Modal', { trigger: b.text(title), content: b.column(cardBody(b, obj(action.card))) });
    default:
      // Action.ToggleVisibility and anything newer: said, not done.
      return b.text(`${title} (not available here)`, 'caption');
  }
}

function cardElement(b: Builder, raw: Json): string | null {
  const element = obj(raw);
  const id = str(element.id);
  const label = str(element.label);
  switch (element.type) {
    case 'TextBlock': {
      const heading = element.style === 'heading' || element.size === 'large' || element.size === 'extraLarge';
      return b.text(str(element.text), heading ? 'h3' : element.isSubtle === true || element.size === 'small' ? 'caption' : element.weight === 'bolder' ? 'h5' : 'body');
    }
    case 'RichTextBlock':
      return b.text(arr(element.inlines).map((inline) => (typeof inline === 'string' ? inline : str(obj(inline).text))).join(''));
    case 'Image':
      return b.add('Image', { url: str(element.url), description: str(element.altText), variant: element.size === 'small' ? 'smallFeature' : element.size === 'large' ? 'largeFeature' : 'mediumFeature', fit: 'contain' });
    case 'ImageSet':
      return b.add('Row', { children: present(arr(element.images).map((image) => cardElement(b, { ...obj(image), type: 'Image', size: 'small' }))) });
    case 'Container':
      return element.style && element.style !== 'default'
        ? b.add('Card', { child: b.column(present(arr(element.items).map((item) => cardElement(b, item)))) })
        : b.column(present(arr(element.items).map((item) => cardElement(b, item))));
    case 'ColumnSet':
      return b.add('Row', { align: 'start', children: present(arr(element.columns).map((column) => cardElement(b, { ...obj(column), type: 'Column' }))) });
    case 'Column': {
      const width = element.width;
      const props: Obj = { children: present(arr(element.items).map((item) => cardElement(b, item))) };
      if (typeof width === 'number' && width > 0) props.weight = width;
      else if (width === 'stretch' || width === undefined) props.weight = 1;
      return b.add('Column', props);
    }
    case 'FactSet':
      return b.column(arr(element.facts).map((fact) => b.add('Row', { children: [b.text(str(obj(fact).title), 'caption'), b.text(show(obj(fact).value))] })));
    case 'Table':
      return b.column(arr(element.rows).map((row) => b.add('Row', {
        align: 'start',
        children: arr(obj(row).cells).map((cell) => b.add('Column', { weight: 1, children: present(arr(obj(cell).items).map((item) => cardElement(b, item))) })),
      })));
    case 'ActionSet':
      return b.add('Row', { children: present(arr(element.actions).map((action) => cardAction(b, action))) });
    case 'Input.Text': {
      if (!id) return null;
      const bound = b.bind('inputs', id, str(element.value));
      return b.add('TextField', {
        label: label || str(element.placeholder),
        value: bound,
        placeholder: str(element.placeholder),
        variant: element.isMultiline === true ? 'longText' : element.style === 'password' ? 'obscured' : 'shortText',
        '@checks': cardChecks(element, bound),
      });
    }
    case 'Input.Number': {
      if (!id) return null;
      const bound = b.bind('inputs', id, num(element.value) ?? '');
      return b.add('TextField', { label: label || str(element.placeholder), value: bound, placeholder: str(element.placeholder), variant: 'number', '@checks': cardChecks(element, bound) });
    }
    case 'Input.Date':
    case 'Input.Time': {
      if (!id) return null;
      const bound = b.bind('inputs', id, str(element.value));
      const props: Obj = { label, value: bound, enableDate: element.type === 'Input.Date', enableTime: element.type === 'Input.Time', '@checks': cardChecks(element, bound) };
      if (str(element.min)) props.min = str(element.min);
      if (str(element.max)) props.max = str(element.max);
      return b.add('DateTimeInput', props);
    }
    case 'Input.Toggle': {
      if (!id) return null;
      // The card's own on and off values (`valueOn`, `valueOff`) are not kept: the answer says
      // true or false, which is what they stand for.
      const on = str(element.valueOn) || 'true';
      const bound = b.bind('inputs', id, show(element.value) === on);
      return b.add('CheckBox', { label: str(element.title) || label, value: bound });
    }
    case 'Input.ChoiceSet': {
      if (!id) return null;
      const many = element.isMultiSelect === true;
      const chosen = str(element.value) ? (many ? str(element.value).split(',') : [str(element.value)]) : [];
      const bound = b.bind('inputs', id, chosen);
      return b.add('ChoicePicker', {
        label: label || str(element.placeholder),
        value: bound,
        variant: many ? 'multipleSelection' : 'mutuallyExclusive',
        options: arr(element.choices).map((choice) => ({ label: str(obj(choice).title) || show(obj(choice).value), value: show(obj(choice).value) })),
        '@checks': element.isRequired === true ? [required(bound, str(element.errorMessage) || 'Choose one.')] : [],
      });
    }
    default: {
      // Unknown or not drawable here (Media, charts, newer elements): its own fallback text.
      if (isObj(element.fallback)) return cardElement(b, element.fallback);
      const fallback = str(element.fallbackText) || str(element.altText) || str(element.text) || str(element.title);
      return b.text(fallback || `not shown: ${str(element.type) || 'an unnamed element'}`, 'caption');
    }
  }
}

function cardBody(b: Builder, card: Obj): string[] {
  const body = present(arr(card.body).map((element) => cardElement(b, element)));
  const actions = present(arr(card.actions).map((action) => cardAction(b, action)));
  if (actions.length > 0) body.push(b.add('Row', { children: actions }));
  if (body.length === 0 && str(card.fallbackText)) body.push(b.text(str(card.fallbackText)));
  return body;
}

/** An Adaptive Card (schema 1.5 / 1.6) as A2UI messages. Inputs live under `/inputs/<id>`. */
export function adaptiveCardToA2ui(card: Json | undefined): Json[] {
  const b = new Builder();
  return b.messages(cardBody(b, obj(card)));
}

// ─── element trees (json-render, Open-JSON-UI) -> A2UI ──────────────────────

interface TreeNode {
  type: string;
  props: Obj;
  children: Array<TreeNode | string>;
}

type Lookup = (key: string) => Json | undefined;

/** How much of a tree is read: a spec whose elements name each other in a loop ends here. */
interface Budget {
  nodes: number;
}
const MAX_NODES = 4000;
const MAX_TREE_DEPTH = 40;

/** A node of either tree: json-render keeps properties under `props`, Open-JSON-UI beside `type`. */
function readNode(raw: Json | undefined, lookup: Lookup | null, budget: Budget, depth = 0): TreeNode | string | null {
  if (typeof raw === 'string') {
    // In a flat json-render spec a child is the key of another element.
    const found = lookup?.(raw);
    return found === undefined ? raw : readNode(found, lookup, budget, depth + 1);
  }
  if (typeof raw === 'number' || typeof raw === 'boolean') return String(raw);
  if (!isObj(raw) || depth > MAX_TREE_DEPTH || budget.nodes <= 0) return null;
  budget.nodes--;
  const type = str(raw.type) || str(raw.component);
  if (!type) return null;
  let props: Obj;
  if (isObj(raw.props)) props = raw.props;
  else {
    props = {};
    for (const [key, value] of Object.entries(raw)) if (key !== 'type' && key !== 'component' && key !== 'children') props[key] = value;
  }
  const kids = raw.children ?? props.children;
  const children = (Array.isArray(kids) ? kids : kids === undefined || kids === null ? [] : [kids])
    .map((kid) => readNode(kid, lookup, budget, depth + 1))
    .filter((kid): kid is TreeNode | string => kid !== null);
  return { type, props, children };
}

/** Which catalog part a tree's type name means: the names the common catalogs use, lower-cased. */
const KIND: Record<string, string> = {};
for (const [kind, names] of Object.entries({
  column: 'stack vstack column col box container section form fragment div grid view page root',
  row: 'row hstack flex inline group buttongroup actions toolbar',
  card: 'card panel',
  text: 'text paragraph p span label markdown code pre badge tag chip status',
  caption: 'caption hint helper description small muted',
  heading: 'heading title h1 h2 h3 h4 h5 h6 subtitle header',
  alert: 'alert callout banner notice',
  metric: 'metric stat kpi',
  image: 'image img avatar picture',
  icon: 'icon',
  divider: 'divider separator hr',
  nothing: 'spacer gap',
  button: 'button submit',
  link: 'link anchor a',
  input: 'input textfield textinput text-field',
  longinput: 'textarea longtext',
  numberinput: 'numberinput number numberfield',
  secret: 'password passwordinput',
  toggle: 'checkbox switch toggle',
  select: 'select dropdown radio radiogroup choice combobox segmented picker',
  multiselect: 'multiselect checkboxgroup multichoice',
  slider: 'slider range',
  date: 'datepicker date dateinput',
  time: 'timepicker time timeinput',
  datetime: 'datetime datetimepicker datetimeinput',
  list: 'list listview ul ol',
  item: 'listitem listviewitem li item',
  tabs: 'tabs tabgroup',
  modal: 'modal dialog popover collapsible accordion details disclosure',
  table: 'table datatable',
})) {
  for (const name of names.split(' ')) KIND[name] = kind;
}

function kindOf(type: string): string {
  return KIND[type.toLowerCase().replace(/[\s_]+/g, '')] ?? KIND[type.toLowerCase().replace(/[^a-z0-9]+/g, '')] ?? 'unknown';
}

/** The data path a tree's value names, in any of the spellings in use, or null for a plain value. */
function treePath(value: Json | undefined): string | null {
  if (!isObj(value)) return null;
  for (const key of ['$path', '$state', '$bindState', '@path', 'path']) {
    const path = value[key];
    if (typeof path === 'string') return path.startsWith('/') ? path : `/${path}`;
  }
  return null;
}

/** A tree's property as an A2UI dynamic value: a binding stays a binding, the rest is literal. */
function dynamic(value: Json | undefined): Json {
  const path = treePath(value);
  if (path !== null) return { '@path': path };
  return isObj(value) || Array.isArray(value) ? show(value) : value ?? '';
}

function firstText(props: Obj, keys: string[]): Json | undefined {
  for (const key of keys) {
    const value = props[key];
    if (value !== undefined && value !== null && value !== '') return value;
  }
  return undefined;
}

function nodeText(node: TreeNode): string {
  return node.children.map((kid) => (typeof kid === 'string' ? kid : show(firstText(kid.props, ['text', 'label', 'title', 'value', 'content'])) || nodeText(kid))).filter(Boolean).join(' ');
}

/** What a text part says: its own text (or the path it is bound to), else its children's text. */
function saidBy(node: TreeNode, said: Json | undefined): Json {
  if (said !== undefined && typeof said !== 'object') return said;
  return treePath(said) !== null ? dynamic(said) : nodeText(node);
}

function treeOptions(props: Obj): Json[] {
  return arr(props.options ?? props.items ?? props.choices).map((raw) => {
    if (!isObj(raw)) return { label: show(raw), value: show(raw) };
    const value = show(raw.value ?? raw.id ?? raw.key ?? raw.label);
    return { label: show(raw.label ?? raw.title ?? raw.text ?? raw.name) || value, value };
  });
}

/** Where an input's value lives: the path it names, else `/values/<its name>`. */
function inputBinding(b: Builder, props: Obj, initial: Json | undefined, fallbackName: string): Obj {
  const named = treePath(props.value) ?? treePath(props.checked) ?? (typeof props.valuePath === 'string' ? props.valuePath : null) ?? (typeof props.statePath === 'string' ? props.statePath : null) ?? (typeof props.bindPath === 'string' ? props.bindPath : null);
  if (named !== null) return { '@path': named.startsWith('/') ? named : `/${named}` };
  const name = str(props.name) || str(props.id) || str(props.key) || fallbackName;
  return b.bind('values', name, initial);
}

/** What a press does: open a link it names, else an event with its parameters and the form's values. */
function treeAction(props: Obj): Json {
  const press = isObj(props.on) ? props.on.press ?? props.on.click : undefined;
  const raw = props.action ?? press ?? props.onClickAction ?? props.onClick ?? props.onPress;
  const href = str(props.href) || str(props.url);
  if (raw === undefined && href) return { functionCall: { '@call': 'openUrl', args: { url: href } } };
  if (typeof raw === 'string') return { event: { name: raw, context: { values: { '@path': '/values' } } } };
  const action = obj(raw);
  const name = str(action.name) || str(action.action) || str(action.type) || str(props.name) || 'submit';
  if ((name === 'openUrl' || name === 'open_url') && str(obj(action.params ?? action.payload).url)) {
    return { functionCall: { '@call': 'openUrl', args: { url: str(obj(action.params ?? action.payload).url) } } };
  }
  return { event: { name, context: { params: action.params ?? action.payload ?? action.args ?? null, values: { '@path': '/values' } } } };
}

function treeNode(b: Builder, node: TreeNode | string): string | null {
  if (typeof node === 'string') return node.trim() ? b.text(node) : null;
  const props = node.props;
  const kids = () => present(node.children.map((kid) => treeNode(b, kid)));
  const said = firstText(props, ['text', 'label', 'title', 'content', 'value', 'children']);
  const label = show(firstText(props, ['label', 'title', 'placeholder'])) || str(props.name);
  const kind = kindOf(node.type);
  switch (kind) {
    case 'column':
    case 'item': {
      const across = ['horizontal', 'row'].includes(str(props.direction) || str(props.orientation));
      return b.add(across ? 'Row' : 'Column', { children: kids() });
    }
    case 'row':
      return b.add(['vertical', 'column'].includes(str(props.direction) || str(props.orientation)) ? 'Column' : 'Row', { children: kids() });
    case 'card': {
      const inside = kids();
      if (str(props.description)) inside.unshift(b.text(str(props.description), 'caption'));
      if (str(props.title)) inside.unshift(b.text(str(props.title), 'h4'));
      return b.add('Card', { child: b.column(inside) });
    }
    case 'text':
    case 'caption':
      return b.add('Text', { text: saidBy(node, said), variant: kind === 'caption' ? 'caption' : 'body' });
    case 'heading': {
      const level = /^h[1-6]$/i.test(node.type) ? Number(node.type.slice(1)) : num(props.level) ?? 3;
      return b.add('Text', { text: saidBy(node, said), variant: `h${Math.min(Math.max(level, 1), 5)}` });
    }
    case 'alert':
      return b.add('Card', { child: b.column(present([str(props.title) ? b.text(str(props.title), 'h5') : null, b.text(show(firstText(props, ['message', 'description', 'text', 'content'])) || nodeText(node))])) });
    case 'metric':
      return b.column([b.text(show(props.label ?? props.title), 'caption'), b.add('Text', { text: dynamic(props.value), variant: 'h3' })]);
    case 'image':
      return b.add('Image', { url: dynamic(props.src ?? props.url), description: show(props.alt ?? props.description), variant: node.type.toLowerCase() === 'avatar' ? 'avatar' : 'mediumFeature', fit: 'contain' });
    case 'icon':
      return b.add('Icon', { name: show(props.name ?? props.icon) });
    case 'divider':
      return b.add('Divider', { axis: str(props.orientation) === 'vertical' ? 'vertical' : 'horizontal' });
    case 'nothing':
      return null;
    case 'button':
    case 'link': {
      const action = treeAction(props);
      const text = show(firstText(props, ['label', 'text', 'title'])) || nodeText(node) || (kind === 'link' ? str(props.href) : 'Continue');
      const primary = kind === 'button' && ['primary', 'solid', 'filled'].includes(str(props.variant) || str(props.style));
      return b.add('Button', { child: b.text(text), variant: primary ? 'primary' : kind === 'link' ? 'borderless' : 'default', action });
    }
    case 'input':
    case 'longinput':
    case 'numberinput':
    case 'secret': {
      const type = str(props.type);
      const variant = kind === 'longinput' || props.multiline === true ? 'longText' : kind === 'numberinput' || type === 'number' ? 'number' : kind === 'secret' || type === 'password' ? 'obscured' : 'shortText';
      const initial = treePath(props.value) === null ? props.value ?? props.defaultValue ?? '' : undefined;
      const bound = inputBinding(b, props, initial, label || 'text');
      return b.add('TextField', { label, value: bound, placeholder: str(props.placeholder), variant, '@checks': props.required === true ? [required(bound, `${label || 'This'} is needed.`)] : [] });
    }
    case 'toggle': {
      const initial = treePath(props.checked ?? props.value) === null ? (props.checked ?? props.value ?? props.defaultChecked ?? props.defaultValue) === true : undefined;
      return b.add('CheckBox', { label: label || nodeText(node), value: inputBinding(b, props, initial, label || 'switch') });
    }
    case 'select':
    case 'multiselect': {
      const many = kind === 'multiselect' || props.multiple === true;
      const held = props.value ?? props.defaultValue;
      const initial = treePath(props.value) === null ? (Array.isArray(held) ? held.map(show) : held === undefined || held === null || held === '' ? [] : [show(held)]) : undefined;
      const bound = inputBinding(b, props, initial, label || 'choice');
      return b.add('ChoicePicker', { label, value: bound, options: treeOptions(props), variant: many ? 'multipleSelection' : 'mutuallyExclusive', '@checks': props.required === true ? [required(bound, 'Choose one.')] : [] });
    }
    case 'slider': {
      const min = num(props.min) ?? 0;
      const initial = treePath(props.value) === null ? num(props.value ?? props.defaultValue) ?? min : undefined;
      const slider: Obj = { label, value: inputBinding(b, props, initial, label || 'amount'), min, max: num(props.max) ?? 100 };
      if (num(props.step) !== null && num(props.step)! > 0) slider.steps = Math.max(1, Math.round(((num(props.max) ?? 100) - min) / num(props.step)!));
      return b.add('Slider', slider);
    }
    case 'date':
    case 'time':
    case 'datetime': {
      const initial = treePath(props.value) === null ? show(props.value ?? props.defaultValue) : undefined;
      return b.add('DateTimeInput', { label, value: inputBinding(b, props, initial, label || kind), enableDate: kind !== 'time', enableTime: kind !== 'date' });
    }
    case 'list': {
      const inside = kids();
      return b.add('List', { children: inside.length > 0 ? inside : arr(props.items).map((item) => b.text(show(isObj(item) ? item.label ?? item.title ?? item.text ?? item : item))) });
    }
    case 'tabs': {
      const tabs = node.children.filter((kid): kid is TreeNode => typeof kid !== 'string').map((tab, index) => ({
        title: show(firstText(tab.props, ['title', 'label', 'name'])) || `Section ${index + 1}`,
        child: b.column(present(tab.children.map((kid) => treeNode(b, kid)))),
      }));
      return tabs.length > 0 ? b.add('Tabs', { tabs }) : null;
    }
    case 'modal':
      return b.add('Modal', { trigger: b.text(show(firstText(props, ['title', 'label', 'trigger', 'summary'])) || 'More'), content: b.column(kids()) });
    case 'table': {
      const columns = arr(props.columns).map((column) => (isObj(column) ? { key: str(column.key) || str(column.id) || str(column.accessor), title: show(column.title ?? column.label ?? column.header ?? column.key) } : { key: show(column), title: show(column) }));
      const rows = arr(props.rows ?? props.data);
      const head = b.add('Row', { children: columns.map((column) => b.add('Text', { text: column.title, variant: 'caption', weight: 1 })) });
      const lines = rows.map((row) => b.add('Row', {
        children: (Array.isArray(row) ? row.map(show) : columns.map((column) => show(obj(row)[column.key]))).map((cell) => b.add('Text', { text: cell, variant: 'body', weight: 1 })),
      }));
      return b.column(columns.length > 0 ? [head, ...lines] : lines);
    }
    default: {
      // Outside every name known here: its text, so what it wanted to say is still read.
      const fallback = (said !== undefined && typeof said !== 'object' ? show(said) : '') || nodeText(node);
      return b.text(fallback || `not shown: ${node.type}`, fallback ? 'body' : 'caption');
    }
  }
}

function treeToA2ui(root: TreeNode | string | null, state: Json | undefined): Json[] {
  const b = new Builder();
  const top = root === null ? null : treeNode(b, root);
  b.seed(obj(state));
  return b.messages(top === null ? [b.text('not shown: an interface with nothing in it', 'caption')] : [top]);
}

/**
 * A Vercel json-render spec as A2UI messages: the flat form (`{root, elements: {key: {type, props,
 * children: [keys]}}}`) or a nested tree (`{type, props, children}`), with `state` (or `data`) as
 * the data model. Element names are read against the catalogs in common use (`KIND`).
 */
export function jsonRenderToA2ui(spec: Json | undefined): Json[] {
  const body = obj(spec);
  if (typeof body.root === 'string' && isObj(body.elements)) {
    const elements = body.elements;
    const lookup: Lookup = (key) => (Object.hasOwn(elements, key) ? elements[key] : undefined);
    return treeToA2ui(readNode(lookup(body.root), lookup, { nodes: MAX_NODES }), body.state ?? body.data);
  }
  return treeToA2ui(readNode(isObj(body.root) ? body.root : body, null, { nodes: MAX_NODES }), body.state ?? body.data);
}

/** An Open-JSON-UI tree (`{type, …properties, children}`) as A2UI messages. */
export function openJsonUiToA2ui(tree: Json | undefined): Json[] {
  const body = obj(tree);
  return treeToA2ui(readNode(body, null, { nodes: MAX_NODES }), body.state ?? body.data);
}

/**
 * The `form` format: a few questions drawn with the app's own controls.
 *
 * The wire form is small on purpose (the local model writes it under a grammar):
 * `{fields: [{name, label, kind: "text"|"choice"|"multi"|"toggle", options?, default?}], submit}`.
 * A field may also carry what a richer source knows (an MCP elicitation schema, through
 * `elicitationToForm`): labels for its options, what kind of text it is, whether it is needed, a
 * hint and bounds. The `form` tool sets none of those.
 *
 * The answer is one object, `{<field name>: value}`: a string for text and choice, a list of
 * strings for multi, true or false for a toggle, a number for a number field.
 */

import { useState } from 'react';
import type { Json } from '@cortex/sdk';
import { Block, ChoiceRows, fitsSegments, MultiRows, Row, Segments, TextInput, Toggle, type InputKind, type Option } from './controls';
import { arr, isObj, num, obj, show, str, type Obj } from './json';

export interface FormField {
  name: string;
  label: string;
  kind: 'text' | 'choice' | 'multi' | 'toggle';
  options?: string[];
  default?: Json;
  /** What a person reads for each option, in the options' order (default: the option itself). */
  option_labels?: string[];
  /** What kind of text a `text` field takes (default: one line of text). */
  input?: 'text' | 'long' | 'number' | 'integer' | 'email' | 'url' | 'date' | 'datetime';
  required?: boolean;
  hint?: string;
  min?: number;
  max?: number;
  min_length?: number;
  max_length?: number;
  pattern?: string;
  min_items?: number;
  max_items?: number;
}

export interface FormPayload {
  fields: FormField[];
  submit: string;
  /** What is being asked, shown above the fields (an elicitation's message). */
  message?: string;
}

const KINDS = ['text', 'choice', 'multi', 'toggle'] as const;
const INPUTS = ['text', 'long', 'number', 'integer', 'email', 'url', 'date', 'datetime'] as const;

/** A `form` payload off the wire: fields without a name, or of a kind not known here, are left out. */
export function readForm(payload: Json | undefined): FormPayload {
  const body = obj(payload);
  const fields: FormField[] = [];
  for (const raw of arr(body.fields)) {
    const item = obj(raw);
    const name = str(item.name);
    const kind = KINDS.find((known) => known === item.kind);
    if (!name || !kind || fields.some((field) => field.name === name)) continue;
    const field: FormField = { name, label: str(item.label) || name, kind };
    if (Array.isArray(item.options)) field.options = item.options.map(show).filter((option) => option !== '');
    if (Array.isArray(item.option_labels)) field.option_labels = item.option_labels.map(show);
    if (item.default !== undefined && item.default !== null) field.default = item.default;
    const input = INPUTS.find((known) => known === item.input);
    if (input) field.input = input;
    if (item.required === true) field.required = true;
    if (str(item.hint)) field.hint = str(item.hint);
    for (const key of ['min', 'max', 'min_length', 'max_length', 'min_items', 'max_items'] as const) {
      const bound = num(item[key]);
      if (bound !== null) field[key] = bound;
    }
    if (str(item.pattern)) field.pattern = str(item.pattern);
    fields.push(field);
  }
  return { fields, submit: str(body.submit) || 'Send', message: str(body.message) };
}

function optionsOf(field: FormField): Option[] {
  return (field.options ?? []).map((value, index) => ({ value, label: field.option_labels?.[index] || value }));
}

/** What a field holds before anyone touches it. */
function initial(field: FormField, given: Json | undefined): Json {
  const value = given !== undefined && given !== null ? given : field.default;
  switch (field.kind) {
    case 'toggle':
      return value === true || value === 'true';
    case 'multi':
      return Array.isArray(value) ? value.map(show) : typeof value === 'string' && value ? [value] : [];
    default:
      return value === undefined || value === null ? '' : show(value);
  }
}

const INPUT_KIND: Record<NonNullable<FormField['input']>, InputKind> = {
  text: 'text',
  long: 'long',
  number: 'number',
  integer: 'number',
  email: 'email',
  url: 'url',
  date: 'date',
  datetime: 'datetime',
};

/** Why a field cannot be sent as it stands ('' when it can). Said in the field's own words. */
function problemOf(field: FormField, value: Json): string {
  const empty = value === '' || value === null || (Array.isArray(value) && value.length === 0);
  if (empty) return field.required ? `${field.label} is needed.` : '';
  if (field.kind === 'multi' && Array.isArray(value)) {
    if (field.min_items !== undefined && value.length < field.min_items) return `Choose at least ${field.min_items}.`;
    if (field.max_items !== undefined && value.length > field.max_items) return `Choose at most ${field.max_items}.`;
    return '';
  }
  if (field.kind !== 'text' || typeof value !== 'string') return '';
  if (field.input === 'number' || field.input === 'integer') {
    const n = Number(value);
    if (!Number.isFinite(n)) return `${field.label} is a number.`;
    if (field.input === 'integer' && !Number.isInteger(n)) return `${field.label} is a whole number.`;
    if (field.min !== undefined && n < field.min) return `${field.label} is at least ${field.min}.`;
    if (field.max !== undefined && n > field.max) return `${field.label} is at most ${field.max}.`;
    return '';
  }
  if (field.min_length !== undefined && value.length < field.min_length) return `${field.label} is at least ${field.min_length} characters.`;
  if (field.max_length !== undefined && value.length > field.max_length) return `${field.label} is at most ${field.max_length} characters.`;
  if (field.input === 'email' && !/^[^\s@]+@[^\s@]+\.[^\s@]+$/.test(value)) return `${field.label} is an email address.`;
  if (field.input === 'url' && !URL.canParse(value)) return `${field.label} is a full address, like https://example.com.`;
  // A pattern from the asker runs on short values only, so a slow one cannot stall the window.
  if (field.pattern && field.pattern.length <= 200 && value.length <= 2000) {
    try {
      if (!new RegExp(field.pattern).test(value)) return `${field.label} is not written as asked.`;
    } catch {
      return '';
    }
  }
  return '';
}

/** The value as it is answered: a number field answers a number, a date and time field an instant. */
function answered(field: FormField, value: Json): Json {
  if (field.kind !== 'text' || typeof value !== 'string' || value === '') return value;
  if (field.input === 'number' || field.input === 'integer') return Number(value);
  if (field.input === 'datetime') {
    const date = new Date(value);
    return Number.isNaN(date.getTime()) ? value : date.toISOString();
  }
  return value;
}

/** A date and time as the field shows it (`YYYY-MM-DDTHH:mm`, local) from what was answered. */
function shown(field: FormField, value: Json): string {
  const text = show(value);
  if (field.input !== 'datetime' || !/[zZ]|[+-]\d\d:?\d\d$/.test(text)) return text;
  const date = new Date(text);
  if (Number.isNaN(date.getTime())) return text;
  const two = (n: number) => String(n).padStart(2, '0');
  return `${date.getFullYear()}-${two(date.getMonth() + 1)}-${two(date.getDate())}T${two(date.getHours())}:${two(date.getMinutes())}`;
}

/**
 * The form. While `disabled` it shows `answer` (what was sent) and takes no input. `onSubmit`
 * gets the answers object and resolves when they were taken; `onCancel` declines the form.
 */
export function FormView({ form, answer, disabled, busy, onSubmit, onCancel }: {
  form: FormPayload;
  answer: Json | undefined;
  disabled: boolean;
  busy: boolean;
  onSubmit: (answers: Obj) => void;
  onCancel: (() => void) | null;
}) {
  const given = isObj(answer) ? answer : {};
  const [values, setValues] = useState<Obj>(() => Object.fromEntries(form.fields.map((field) => [field.name, initial(field, undefined)] as const)));
  // Problems are said once the person has tried to send, not while they are still writing.
  const [tried, setTried] = useState(false);
  const valueOf = (field: FormField): Json => (disabled ? initial(field, given[field.name]) : values[field.name] ?? initial(field, undefined));
  const set = (name: string, value: Json) => setValues((current) => ({ ...current, [name]: value }));
  const problems = form.fields.map((field) => problemOf(field, valueOf(field)));
  const send = () => {
    setTried(true);
    if (problems.some(Boolean)) return;
    onSubmit(Object.fromEntries(form.fields.map((field) => [field.name, answered(field, valueOf(field))] as const)));
  };
  return (
    <div className="cx-aui-form">
      {form.message && <p className="cx-aui-text">{form.message}</p>}
      {form.fields.length === 0 && <p className="ap faint cx-aui-notshown">not shown: a form with no fields</p>}
      {form.fields.map((field, index) => {
        const value = valueOf(field);
        const problem = tried && !disabled ? problems[index] : '';
        const options = optionsOf(field);
        switch (field.kind) {
          case 'toggle':
            return (
              <Row key={field.name} label={field.label} hint={field.hint} problem={problem}>
                <Toggle on={value === true} label={field.label} disabled={disabled} onChange={(on) => set(field.name, on)} />
              </Row>
            );
          case 'choice':
            return fitsSegments(options) ? (
              <Row key={field.name} label={field.label} hint={field.hint} problem={problem}>
                <Segments label={field.label} options={options} value={show(value)} disabled={disabled} onChange={(next) => set(field.name, next)} />
              </Row>
            ) : (
              <Block key={field.name} label={field.label} hint={field.hint} problem={problem}>
                <ChoiceRows label={field.label} options={options} value={show(value)} disabled={disabled} onChange={(next) => set(field.name, next)} />
              </Block>
            );
          case 'multi':
            return (
              <Block key={field.name} label={field.label} hint={field.hint} problem={problem}>
                <MultiRows label={field.label} options={options} values={arr(value).map(show)} disabled={disabled} onChange={(next) => set(field.name, next)} />
              </Block>
            );
          default: {
            const kind = INPUT_KIND[field.input ?? 'text'];
            const control = (
              <TextInput
                kind={kind}
                label={field.label}
                value={shown(field, value)}
                min={field.min !== undefined && kind === 'number' ? String(field.min) : undefined}
                max={field.max !== undefined && kind === 'number' ? String(field.max) : undefined}
                disabled={disabled}
                onChange={(next) => set(field.name, next)}
              />
            );
            return kind === 'date' || kind === 'datetime' ? (
              <Row key={field.name} label={field.label} hint={field.hint} problem={problem}>{control}</Row>
            ) : (
              <Block key={field.name} label={field.label} hint={field.hint} problem={problem}>{control}</Block>
            );
          }
        }
      })}
      {!disabled && (
        <div className="cx-aui-acts">
          <button type="button" className="detent go" disabled={busy} onClick={send}>{busy ? 'Sending…' : form.submit}</button>
          {onCancel && <button type="button" className="detent" disabled={busy} onClick={onCancel}>Not now</button>}
        </div>
      )}
    </div>
  );
}

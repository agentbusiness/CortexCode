/**
 * Reading untyped JSON safely. Everything an interface carries is data from a tool or an agent:
 * nothing here trusts a shape, and every value drawn on screen goes through `show` as plain text.
 */

import type { Json } from '@cortex/sdk';

export type Obj = { [key: string]: Json };

export function isObj(value: unknown): value is Obj {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

export function obj(value: unknown): Obj {
  return isObj(value) ? value : {};
}

export function arr(value: unknown): Json[] {
  return Array.isArray(value) ? (value as Json[]) : [];
}

export function str(value: unknown): string {
  return typeof value === 'string' ? value : '';
}

export function num(value: unknown): number | null {
  return typeof value === 'number' && Number.isFinite(value) ? value : null;
}

/** Any value as the text a person reads: scalars as written, lists joined, objects as JSON. */
export function show(value: unknown): string {
  if (value === null || value === undefined) return '';
  if (typeof value === 'string') return value;
  if (typeof value === 'number' || typeof value === 'boolean') return String(value);
  if (Array.isArray(value)) return value.map(show).join(', ');
  try {
    return JSON.stringify(value);
  } catch {
    return '';
  }
}

/** A value as indented JSON, for the "what it would send" boxes. */
export function pretty(value: unknown): string {
  if (typeof value === 'string') return value;
  try {
    return JSON.stringify(value, null, 2) ?? '';
  } catch {
    return String(value);
  }
}

/**
 * A picture's address, or '' when it may not be loaded: only `https:` and `data:image/` are drawn.
 * A `data:` picture stays inside an `<img>`, where a script in it (SVG) never runs.
 */
export function pictureUrl(value: unknown): string {
  const url = str(value).trim();
  if (/^data:image\/[a-z0-9.+-]+[;,]/i.test(url)) return url;
  if (!/^https:\/\//i.test(url) || !URL.canParse(url)) return '';
  return new URL(url).protocol === 'https:' ? url : '';
}

/** A link's address when it is a full `https:` address, else ''. Nothing else is ever opened. */
export function linkUrl(value: unknown): string {
  const url = str(value).trim();
  if (!URL.canParse(url)) return '';
  const parsed = new URL(url);
  return parsed.protocol === 'https:' && !parsed.username && !parsed.password ? parsed.href : '';
}

// ─── JSON Pointer (RFC 6901) over an immutable document ──────────────────────

function tokens(pointer: string): string[] {
  if (!pointer || pointer === '/') return [];
  return pointer.replace(/^\//, '').split('/').map((part) => part.replace(/~1/g, '/').replace(/~0/g, '~'));
}

/** The pointer a path means inside `base` (a template's item): absolute when it starts with `/`. */
export function joinPointer(base: string, path: string): string {
  if (path.startsWith('/')) return path;
  if (!path || path === '.') return base || '/';
  return `${base === '/' ? '' : base}/${path}`;
}

/** Keys an interface may not write through: they reach the prototype of every object. */
const FORBIDDEN = new Set(['__proto__', 'prototype', 'constructor']);

export function getPointer(document: Json, pointer: string): Json | undefined {
  let at: Json | undefined = document;
  for (const key of tokens(pointer)) {
    if (FORBIDDEN.has(key)) return undefined;
    if (Array.isArray(at)) at = /^\d+$/.test(key) ? at[Number(key)] : undefined;
    else if (isObj(at)) at = Object.hasOwn(at, key) ? at[key] : undefined;
    else return undefined;
  }
  return at;
}

/** A copy of `document` with `value` at `pointer` (`undefined` or null at a key removes it). */
export function setPointer(document: Json, pointer: string, value: Json | undefined): Json {
  const path = tokens(pointer);
  if (path.some((key) => FORBIDDEN.has(key))) return document;
  const write = (at: Json | undefined, depth: number): Json => {
    if (depth === path.length) return value === undefined ? null : value;
    const key = path[depth]!;
    const last = depth === path.length - 1;
    if (Array.isArray(at) && (/^\d+$/.test(key) || key === '-')) {
      const copy = at.slice();
      const index = key === '-' ? copy.length : Number(key);
      if (last && (value === undefined || value === null)) copy.splice(index, 1);
      else copy[index] = write(copy[index], depth + 1);
      return copy;
    }
    const copy: Obj = isObj(at) ? { ...at } : {};
    if (last && (value === undefined || value === null)) delete copy[key];
    else copy[key] = write(Object.hasOwn(copy, key) ? copy[key] : undefined, depth + 1);
    return copy;
  };
  return write(document, 0);
}

/**
 * The Design view's helper inside the running page (`live-page.js`), reached through the browser's
 * debugging interface: an isolated world `cortex-design` of the page's main frame
 * (`browser.cdp` `Page.createIsolatedWorld`; the same name gives the same world for one document),
 * in which each command is one `Runtime.evaluate`. A page that loads again has a new world: the
 * next command makes it.
 *
 * The person's acts in the page come back through `next`, a call the page answers when the act
 * happens (a pin pressed, Enter or Esc on a change, a text edited, a drag let go): no asking again
 * and again.
 */

import { useEffect, useRef } from 'react';
import type { Client } from '@cortex/sdk';
import PAGE from './live-page.js?raw';

const WORLD = 'cortex-design';

/** The world's context in each tab, until its page loads again. */
const contexts = new Map<string, number>();

/** Whether a failure means the page (and the world with it) is gone. */
function gone(text: string): boolean {
  return /context was destroyed|Cannot find context|Execution context|Promise was collected|Inspected target navigated|no browser tab/i.test(text);
}

async function contextOf(client: Client, tabId: string, fresh: boolean): Promise<number> {
  const known = contexts.get(tabId);
  if (known !== undefined && !fresh) return known;
  const tree = await client.call<{ frameTree?: { frame?: { id?: string } } }>('browser.cdp', { tab_id: tabId, method: 'Page.getFrameTree', params: {} });
  const frameId = tree?.frameTree?.frame?.id;
  if (!frameId) throw new Error('The page is not there yet. Wait for it to load.');
  const made = await client.call<{ executionContextId?: number }>('browser.cdp', { tab_id: tabId, method: 'Page.createIsolatedWorld', params: { frameId, worldName: WORLD } });
  const id = made?.executionContextId;
  if (typeof id !== 'number') throw new Error('The page did not let the Design view in. Load it again.');
  contexts.set(tabId, id);
  return id;
}

/** One command to the page's helper; its answer. */
export async function inPage<T = Record<string, unknown>>(client: Client, tabId: string, command: Record<string, unknown>, signal?: AbortSignal): Promise<T> {
  const expression = `(${PAGE})(${JSON.stringify(command)})`;
  for (let attempt = 0; ; attempt += 1) {
    const contextId = await contextOf(client, tabId, attempt > 0);
    let problem = '';
    try {
      const response = await client.call<{ result?: { value?: unknown }; exceptionDetails?: { text?: string; exception?: { description?: string } } }>(
        'browser.cdp',
        { tab_id: tabId, method: 'Runtime.evaluate', params: { expression, contextId, returnByValue: true, awaitPromise: true } },
        signal ? { signal } : {},
      );
      if (!response?.exceptionDetails) return (response?.result?.value ?? {}) as T;
      problem = response.exceptionDetails.exception?.description ?? response.exceptionDetails.text ?? 'the page helper failed';
    } catch (cause) {
      problem = cause instanceof Error ? cause.message : String(cause);
      if (signal?.aborted) throw cause;
    }
    contexts.delete(tabId);
    if (attempt === 0 && gone(problem)) continue;
    throw new Error(gone(problem) ? 'The page loaded again before the Design view could read it.' : problem.split('\n')[0]);
  }
}

/** FNV-1a (32 bits) of text with white space collapsed, as 8 hex digits: what the page helper computes. */
export function textHash(text: string): string {
  const squashed = text.replace(/\s+/g, ' ').trim();
  let hash = 0x811c9dc5;
  for (let index = 0; index < squashed.length; index += 1) {
    hash ^= squashed.charCodeAt(index);
    hash = Math.imul(hash, 0x01000193) >>> 0;
  }
  return hash.toString(16).padStart(8, '0');
}

/** The route of a page's address: its path, and a hash route (`/#/reports`) when it has one. */
export function routeOf(url: string): string {
  try {
    const parsed = new URL(url);
    return `${parsed.pathname || '/'}${parsed.hash.startsWith('#/') ? parsed.hash : ''}`;
  } catch {
    return '/';
  }
}

/** The address of a route on the page's own server. */
export function urlOf(pageUrl: string, route: string): string {
  try {
    return new URL(route, new URL(pageUrl).origin).toString();
  } catch {
    return pageUrl;
  }
}

/** `file:line:col`, as the page's stamp writes it. */
export function stampOf(source: { file: string; line: number; col: number } | null | undefined): string {
  return source && source.line > 0 ? `${source.file}:${source.line}:${source.col}` : '';
}

/** Resolves when the tab has finished loading (a reload, the dev server's own refresh). */
export function loaded(client: Client, tabId: string): Promise<void> {
  return new Promise((resolve) => {
    let stop: (() => void) | null = null;
    const check = (tabs: Array<{ tab_id: string; loading?: boolean }> | undefined) => {
      const tab = tabs?.find((item) => item.tab_id === tabId);
      if (!tab || !tab.loading) {
        stop?.();
        resolve();
        return true;
      }
      return false;
    };
    stop = client.on('browser.tabs', (_topic, data) => {
      check((data as { tabs?: Array<{ tab_id: string; loading?: boolean }> } | null)?.tabs);
    });
    void client.call<{ tabs: Array<{ tab_id: string; loading?: boolean }> }>('browser.tabs', {}).then((answer) => check(answer?.tabs)).catch(() => undefined);
  });
}

/** One act of the person in the page (`next`). */
export interface PageEvent {
  type: 'pin' | 'pins' | 'keep' | 'drop' | 'text_start' | 'text' | 'text_cancel' | 'text_refused' | 'move' | 'move_cancel' | 'stopped' | 'replaced' | string;
  id?: string;
  found?: Array<{ id: string; how: string | null }>;
  text?: string;
  before?: string;
  place?: 'before' | 'after';
  sibling?: { src: string; selector: string; tag: string; text: string };
}

/**
 * Hear the person's acts in the page while `on`: one `next` at a time, asked again after each act.
 * A page that loads again ends the wait; it is asked again when the tab has loaded (`key` changes).
 * When `on` turns off, the helper takes everything it drew out of the page.
 */
export function usePageEvents(client: Client, tabId: string | null, on: boolean, key: string, handler: (event: PageEvent) => void): void {
  const latest = useRef(handler);
  latest.current = handler;
  useEffect(() => {
    if (!on || !tabId) return undefined;
    const controller = new AbortController();
    let stopped = false;
    void (async () => {
      while (!stopped) {
        let event: PageEvent;
        try {
          event = await inPage<PageEvent>(client, tabId, { op: 'next' }, controller.signal);
        } catch {
          return;
        }
        if (stopped || !event || event.type === 'stopped' || event.type === 'replaced') return;
        latest.current(event);
      }
    })();
    return () => {
      stopped = true;
      controller.abort();
    };
  }, [client, tabId, on, key]);
  // What it drew leaves the page when hearing ends (or when this view goes).
  useEffect(() => {
    if (!on || !tabId) return undefined;
    return () => {
      void inPage(client, tabId, { op: 'stop' }).catch(() => undefined);
    };
  }, [client, tabId, on]);
}

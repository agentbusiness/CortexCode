/**
 * Where a view shows a browser tab. A browser page is a native view the shell lays over the
 * window, so a view reports the box it keeps for it, and the shell puts the page there.
 *
 * Every view's reports are batched into one message per animation frame: a view that hides and
 * another that shows (a pane that moves, the Stage opening) arrive together, and the page is never
 * blank in between. A tab shows in the visible place that claimed it last; a hidden place lets
 * go of it, so two views never fight over one tab.
 */

import { useEffect, useLayoutEffect, useRef, type RefObject } from 'react';
import type { BrowserPlacement, ShellBridge } from './runtime';

const queued = new Map<string, BrowserPlacement>();
let flushing: { shell: ShellBridge; frame: number } | null = null;

function flush(shell: ShellBridge) {
  flushing = null;
  const list = [...queued.values()];
  queued.clear();
  if (list.length === 0) return;
  if (shell.placeBrowserTabs) {
    shell.placeBrowserTabs(list);
    return;
  }
  // An older shell knows only the Browser view's bounds.
  const browser = list.filter((item) => item.place === 'browser').at(-1);
  if (browser) shell.setBrowserBounds({ x: browser.x, y: browser.y, width: browser.width, height: browser.height, visible: browser.visible });
}

/** Report one place; sent with the others at the next animation frame. */
export function placeBrowser(shell: ShellBridge | null, placement: BrowserPlacement): void {
  if (!shell) return;
  queued.set(placement.place, placement);
  if (flushing) return;
  const frame = typeof requestAnimationFrame === 'function'
    ? requestAnimationFrame(() => flush(shell))
    : (setTimeout(() => flush(shell), 16) as unknown as number);
  flushing = { shell, frame };
}

/**
 * Keep the shell told where `element` is: the place `place` shows `tabId` there while `shown`.
 * The box is followed as it or any box around it changes size and as the window resizes; when
 * the view goes away its place is let go. `scale` is passed through for a tab drawn smaller than
 * its device size.
 */
export function useBrowserPlacement(
  shell: ShellBridge | null,
  place: string,
  tabId: string | null,
  element: RefObject<HTMLElement | null>,
  options: { shown: boolean; scale?: number; deps?: unknown[] },
): void {
  const { shown, scale = 1 } = options;
  const latest = useRef({ shown, scale, tabId });
  latest.current = { shown, scale, tabId };
  const report = useRef<() => void>(() => undefined);
  report.current = () => {
    const box = element.current;
    if (!box) return;
    const rect = box.getBoundingClientRect();
    const visible = latest.current.shown && rect.width > 0 && rect.height > 0 && !box.closest('[hidden]');
    placeBrowser(shell, { place, tab_id: latest.current.tabId, x: rect.left, y: rect.top, width: rect.width, height: rect.height, visible, scale: latest.current.scale });
  };
  useLayoutEffect(() => {
    const box = element.current;
    if (!box || !shell) return undefined;
    const run = () => report.current();
    run();
    // The box moves when anything around it changes size (a rail opening, the Stage), so every
    // box up to the window is watched, not only its own.
    const observer = new ResizeObserver(run);
    for (let node: HTMLElement | null = box; node; node = node.parentElement) observer.observe(node);
    window.addEventListener('resize', run);
    return () => {
      observer.disconnect();
      window.removeEventListener('resize', run);
    };
    // `deps`: what else moves the box (the caller knows: a device, a rotation).
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [shell, place, element, ...(options.deps ?? [])]);
  // Shown, hidden, another tab, another scale: told at once.
  useLayoutEffect(() => {
    report.current();
  }, [shown, scale, tabId]);
  // Gone: the place lets go of its tab (batched with whatever shows next).
  useEffect(() => () => {
    placeBrowser(shell, { place, tab_id: null, x: 0, y: 0, width: 0, height: 0, visible: false });
  }, [shell, place]);
}

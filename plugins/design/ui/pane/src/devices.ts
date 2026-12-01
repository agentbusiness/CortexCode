/**
 * Device sizes in the Design view: the devices the browser knows (`browser.devices`, shipped
 * data), the bar's three (Phone, Tablet, Desktop), and how a screen's width answers to them on the
 * board.
 */

import type { BrowserDevice } from '@cortex/sdk';
import type { Screen } from './types';

/** The bar's three, by the group of the device each stands for. */
export type BarClass = 'phone' | 'tablet' | 'desktop';

export const BAR: ReadonlyArray<{ cls: BarClass; label: string; title: string }> = [
  { cls: 'phone', label: 'Phone', title: 'See it on a phone' },
  { cls: 'tablet', label: 'Tablet', title: 'See it on a tablet' },
  { cls: 'desktop', label: 'Desktop', title: 'See it on a desktop screen' },
];

export const GROUP_LABEL: Record<string, string> = { phone: 'Phones', tablet: 'Tablets', laptop: 'Laptops', desktop: 'Desktops' };

/** The class a device belongs to on the bar (a laptop counts as a desktop). */
export function classOf(device: BrowserDevice): BarClass {
  return device.group === 'phone' ? 'phone' : device.group === 'tablet' ? 'tablet' : 'desktop';
}

/** The device a bar button stands for: the row marked `bar`, else the first of its class. */
export function barDevice(devices: readonly BrowserDevice[], cls: BarClass): BrowserDevice | undefined {
  const of = devices.filter((device) => classOf(device) === cls);
  return of.find((device) => device.bar) ?? of[0];
}

/** The class a width in CSS pixels belongs to. */
export function classOfWidth(width: number): BarClass {
  return width < 600 ? 'phone' : width < 1100 ? 'tablet' : 'desktop';
}

/** The size a device shows at, upright or on its side. */
export function deviceSize(device: BrowserDevice, landscape: boolean): { width: number; height: number } {
  return landscape ? { width: device.height, height: device.width } : { width: device.width, height: device.height };
}

/** How much smaller a box of `size` must be drawn to fit in `room` (at most 1: never larger). */
export function fitScale(size: { width: number; height: number }, room: { width: number; height: number }): number {
  if (size.width <= 0 || size.height <= 0 || room.width <= 0 || room.height <= 0) return 1;
  return Math.min(1, room.width / size.width, room.height / size.height);
}

/** The scale in words, only when it is not full size ("shown at half size"). */
export function scaleWords(scale: number): string | null {
  if (scale >= 0.995) return null;
  if (scale >= 0.7) return 'shown a little smaller';
  if (scale >= 0.45) return 'shown at about half size';
  if (scale >= 0.3) return 'shown at about a third of its size';
  return 'shown much smaller than it is';
}

// ─── screens at widths ─────────────────────────────────────────────────────────────────────────

/** What may stand between a screen's name and a width after it (the design backend's own list). */
const SEPARATORS = [' · ', ' • ', ' - ', ' – ', ' — ', ' | ', ' / ', ' @ ', ' @', ': ', ', '];
const WIDTH_WORDS = ['mobile', 'phone', 'tablet', 'desktop', 'laptop', 'wide', 'narrow', 'small', 'medium', 'large', 'sm', 'md', 'lg', 'xl'];
const WORD_CLASS: Record<string, BarClass> = { mobile: 'phone', phone: 'phone', narrow: 'phone', small: 'phone', sm: 'phone', tablet: 'tablet', medium: 'tablet', md: 'tablet' };

/** A screen's name taken apart: the name before a width suffix, and the width that suffix names. */
export function splitName(name: string): { base: string; width: number | null; word: string | null } {
  const trimmed = name.trim();
  let suffix = '';
  let before = trimmed;
  if (trimmed.endsWith(')') && trimmed.lastIndexOf('(') > 0) {
    const open = trimmed.lastIndexOf('(');
    before = trimmed.slice(0, open).trimEnd();
    suffix = trimmed.slice(open + 1, -1).trim();
  } else {
    let at = -1;
    let length = 0;
    for (const separator of SEPARATORS) {
      const found = trimmed.lastIndexOf(separator);
      if (found > at) {
        at = found;
        length = separator.length;
      }
    }
    if (at > 0) {
      before = trimmed.slice(0, at).trimEnd();
      suffix = trimmed.slice(at + length).trim();
    }
  }
  const lower = suffix.toLowerCase();
  const pixels = Number(lower.replace(/^@/, '').replace(/px$/, '').trim());
  if (suffix && Number.isInteger(pixels) && pixels >= 200 && pixels <= 7680) return { base: before, width: pixels, word: null };
  if (suffix && WIDTH_WORDS.includes(lower)) return { base: before, width: null, word: lower };
  return { base: trimmed, width: null, word: null };
}

/** A screen's width when a write names none (the design backend's `DEFAULT_WIDTH`). */
const DEFAULT_SCREEN_WIDTH = 1280;

/**
 * The class a screen is drawn for: its width (a property set by `design.screen.write`); a width or
 * a word after its name only for an old mockup whose screen kept the default width (the board's
 * own rule, `board.js` `screenKind`).
 */
export function screenClass(screen: Screen): BarClass {
  const named = splitName(screen.name);
  if (screen.width > 0 && (screen.width !== DEFAULT_SCREEN_WIDTH || (!named.width && !named.word))) return classOfWidth(screen.width);
  const width = named.width ?? 0;
  if (width > 0) return classOfWidth(width);
  if (named.word) return WORD_CLASS[named.word] ?? 'desktop';
  return 'desktop';
}

/** The screens that are one screen at several widths: the same name before a width suffix. */
export function sameScreen(screens: readonly Screen[], of: Screen): Screen[] {
  const base = splitName(of.name).base.toLowerCase();
  return screens.filter((screen) => !screen.option_of && splitName(screen.name).base.toLowerCase() === base);
}

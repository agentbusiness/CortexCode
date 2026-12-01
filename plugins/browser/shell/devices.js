// @ts-check
/**
 * The devices a tab can be laid out as: shipped data (`plugins/browser/data/devices.toml`), read
 * live from `<home>/live/plugins/browser/data/devices.toml` (the source manager merges the
 * installed package's data folder there), else from the installed package itself. Read at every
 * call, so a device added to the file is there at the next one.
 */

import fs from 'node:fs/promises';
import path from 'node:path';

/**
 * @typedef {{ key: string, label: string, group: string, width: number, height: number, dpr: number,
 *   touch: boolean, mobile: boolean, user_agent: string, bar: boolean, verified: string }} Device
 */

const GROUPS = ['phone', 'tablet', 'laptop', 'desktop'];

/** @param {string} home */
async function deviceFile(home) {
  const live = path.join(home, 'live', 'plugins', 'browser', 'data', 'devices.toml');
  try {
    return await fs.readFile(live, 'utf8');
  } catch {
    // Not merged into the live folder (yet): the installed package's own copy.
  }
  const plugin = path.join(home, 'plugins', 'browser');
  const current = (await fs.readFile(path.join(plugin, '.current'), 'utf8').catch(() => '')).trim();
  if (current && !current.includes('/') && !current.includes('..')) {
    try {
      return await fs.readFile(path.join(plugin, current, 'data', 'devices.toml'), 'utf8');
    } catch {
      // Fall through to the error below.
    }
  }
  // A protocol error with its CPP/1 code, as `RpcError` in browser-service.js makes one.
  throw Object.assign(new Error('The list of devices is missing from the browser plugin. Install the browser plugin again, then choose a device.'), { code: 'unavailable' });
}

/**
 * The devices, in the file's order.
 * @param {string} home
 * @returns {Promise<Device[]>}
 */
export async function readDevices(home) {
  const rows = parseTables(await deviceFile(home), 'device');
  /** @type {Device[]} */
  const devices = [];
  for (const row of rows) {
    const width = Number(row.width);
    const height = Number(row.height);
    const dpr = Number(row.dpr);
    if (typeof row.key !== 'string' || !row.key || !Number.isInteger(width) || !Number.isInteger(height) || width <= 0 || height <= 0 || !(dpr > 0)) continue;
    devices.push({
      key: row.key,
      label: typeof row.label === 'string' && row.label ? row.label : row.key,
      group: typeof row.group === 'string' && GROUPS.includes(row.group) ? row.group : 'desktop',
      width,
      height,
      dpr,
      touch: row.touch === true,
      mobile: row.mobile === true,
      user_agent: typeof row.user_agent === 'string' ? row.user_agent : '',
      bar: row.bar === true,
      verified: typeof row.verified === 'string' ? row.verified : '',
    });
  }
  return devices;
}

/**
 * `Emulation.setDeviceMetricsOverride` for a device, upright or on its side, drawn at `scale`.
 * @param {Device} device
 * @param {boolean} landscape
 * @param {number} scale
 */
export function deviceMetrics(device, landscape, scale) {
  const width = landscape ? device.height : device.width;
  const height = landscape ? device.width : device.height;
  return {
    width,
    height,
    deviceScaleFactor: device.dpr,
    mobile: device.mobile,
    scale: scale > 0 && scale < 1 ? scale : 1,
    screenWidth: width,
    screenHeight: height,
    screenOrientation: landscape ? { type: 'landscapePrimary', angle: 90 } : { type: 'portraitPrimary', angle: 0 },
  };
}

/**
 * The client hints that go with a Chromium user agent (`Emulation.setUserAgentOverride`'s
 * `userAgentMetadata`), read from the user agent itself; null for one that sends none (Safari).
 * @param {Device} device
 */
export function userAgentMetadata(device) {
  const ua = device.user_agent;
  const chrome = /Chrome\/(\d+)(?:\.([\d.]+))?/.exec(ua);
  if (!chrome) return null;
  const major = chrome[1] ?? '0';
  const full = `${major}.${chrome[2] ?? '0.0.0'}`;
  const android = /Android (\d+(?:\.\d+)*);\s*([^;)]+)\)/.exec(ua);
  const platform = android ? 'Android' : /Windows/.test(ua) ? 'Windows' : /Mac OS X/.test(ua) ? 'macOS' : /CrOS/.test(ua) ? 'Chrome OS' : 'Linux';
  const platformVersion = android ? android[1] ?? '' : platform === 'Windows' ? '15.0.0' : platform === 'macOS' ? '15.0.0' : '';
  const brands = [{ brand: 'Chromium', version: major }, { brand: 'Google Chrome', version: major }, { brand: 'Not.A/Brand', version: '99' }];
  return {
    brands,
    fullVersionList: brands.map((brand) => ({ ...brand, version: brand.brand === 'Not.A/Brand' ? '99.0.0.0' : full })),
    fullVersion: full,
    platform,
    platformVersion,
    architecture: android ? '' : 'x86',
    model: android ? (android[2] ?? '').trim() : '',
    mobile: device.mobile && device.group === 'phone',
  };
}

/**
 * The rows of `[[name]]` tables in a TOML text, with string, number and boolean values: what the
 * devices file uses, nothing more.
 * @param {string} text
 * @param {string} name
 * @returns {Array<Record<string, string | number | boolean>>}
 */
export function parseTables(text, name) {
  /** @type {Array<Record<string, string | number | boolean>>} */
  const rows = [];
  /** @type {Record<string, string | number | boolean> | null} */
  let row = null;
  for (const raw of text.split(/\r?\n/)) {
    const line = raw.trim();
    if (!line || line.startsWith('#')) continue;
    const table = /^\[\[\s*([A-Za-z0-9_.-]+)\s*\]\]$/.exec(line);
    if (table) {
      row = table[1] === name ? {} : null;
      if (row) rows.push(row);
      continue;
    }
    if (line.startsWith('[')) {
      row = null;
      continue;
    }
    if (!row) continue;
    const pair = /^([A-Za-z0-9_-]+)\s*=\s*(.*)$/.exec(line);
    if (!pair) continue;
    const value = tomlValue(pair[2] ?? '');
    if (value !== undefined) row[pair[1] ?? ''] = value;
  }
  return rows;
}

/** @param {string} raw */
function tomlValue(raw) {
  const text = raw.trim();
  if (text.startsWith('"')) {
    // A basic string up to its closing quote; what follows it (a comment) is dropped.
    let out = '';
    for (let index = 1; index < text.length; index += 1) {
      const char = text[index];
      if (char === '\\') {
        const next = text[index + 1];
        index += 1;
        out += next === 'n' ? '\n' : next === 't' ? '\t' : next ?? '';
        continue;
      }
      if (char === '"') return out;
      out += char;
    }
    return undefined;
  }
  const bare = text.replace(/\s+#.*$/, '');
  if (bare === 'true') return true;
  if (bare === 'false') return false;
  const number = Number(bare.replace(/_/g, ''));
  return bare !== '' && Number.isFinite(number) ? number : undefined;
}

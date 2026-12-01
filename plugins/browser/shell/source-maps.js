// @ts-check
/**
 * A place in a script a page runs, mapped back to the source file it was built from, through the
 * script's source map (`//# sourceMappingURL=`, inline as a data address or beside the script).
 * The script and its map are fetched through the browser's own profile, so a dev server that
 * wants its cookies gets them. Maps are kept for the last scripts asked about.
 */

const KEEP = 32;
const B64 = 'ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/';
/** @type {Record<string, number>} */
const B64_VALUE = Object.fromEntries([...B64].map((char, index) => [char, index]));

/**
 * @typedef {{ sources: string[], sourceRoot: string, lines: Array<number[][] | null>, mappings: string[] }} Decoded
 * @typedef {{ offsetLine: number, offsetCol: number, map: Decoded }} Section
 */

export class SourceMaps {
  /**
   * @param {{ fetch(url: string): Promise<Response> }} session
   * @param {(line: string) => void} log
   */
  constructor(session, log) {
    this.session = session;
    this.log = log;
    /** @type {Map<string, Promise<Section[] | null>>} */
    this.maps = new Map();
  }

  /**
   * The source place of `line`:`col` (from 1) in the script at `url`, or null when it has no map.
   * @param {string} url
   * @param {number} line
   * @param {number} col
   * @returns {Promise<{ file: string, line: number, col: number } | null>}
   */
  async original(url, line, col) {
    if (!/^https?:/i.test(url) || line < 1) return null;
    let sections = this.maps.get(url);
    if (!sections) {
      sections = this.load(url).catch((error) => {
        this.log(`no source map for ${url}: ${error}`);
        return null;
      });
      this.maps.set(url, sections);
      if (this.maps.size > KEEP) this.maps.delete(this.maps.keys().next().value ?? '');
    }
    const found = await sections;
    if (!found) return null;
    // An index map: the last section that starts at or before the place.
    const genLine = line - 1;
    const genCol = Math.max(0, col - 1);
    let section = null;
    for (const candidate of found) {
      if (candidate.offsetLine < genLine || (candidate.offsetLine === genLine && candidate.offsetCol <= genCol)) section = candidate;
    }
    if (!section) return null;
    const localLine = genLine - section.offsetLine;
    const localCol = localLine === 0 ? genCol - section.offsetCol : genCol;
    const segment = lookup(section.map, localLine, localCol);
    if (!segment) return null;
    const source = section.map.sources[segment[1] ?? -1];
    if (source === undefined) return null;
    return { file: sourcePath(section.map.sourceRoot, source, url), line: (segment[2] ?? 0) + 1, col: (segment[3] ?? 0) + 1 };
  }

  /** @param {string} url */
  async load(url) {
    const script = await this.text(url);
    const found = /\/[/*][#@]\s*sourceMappingURL=([^\s*'"]+)\s*(?:\*\/\s*)?$/m.exec(script.slice(-1_000_000));
    const reference = found?.[1];
    if (!reference) return null;
    let json;
    if (reference.startsWith('data:')) {
      const comma = reference.indexOf(',');
      const head = reference.slice(0, comma);
      const body = reference.slice(comma + 1);
      json = head.endsWith(';base64') ? Buffer.from(body, 'base64').toString('utf8') : decodeURIComponent(body);
    } else {
      json = await this.text(new URL(reference, url).href);
    }
    return sectionsOf(JSON.parse(json.replace(/^\)\]\}'[^\n]*\n/, '')));
  }

  /** @param {string} url */
  async text(url) {
    const response = await this.session.fetch(url);
    if (!response.ok) throw new Error(`${url} answered ${response.status}`);
    return response.text();
  }
}

/**
 * @param {any} raw
 * @returns {Section[]}
 */
function sectionsOf(raw) {
  if (Array.isArray(raw?.sections)) {
    return raw.sections
      .filter((/** @type {any} */ section) => section?.map)
      .map((/** @type {any} */ section) => ({ offsetLine: Number(section.offset?.line) || 0, offsetCol: Number(section.offset?.column) || 0, map: decoded(section.map) }));
  }
  return [{ offsetLine: 0, offsetCol: 0, map: decoded(raw) }];
}

/** @param {any} raw @returns {Decoded} */
function decoded(raw) {
  const mappings = typeof raw?.mappings === 'string' ? raw.mappings.split(';') : [];
  return {
    sources: Array.isArray(raw?.sources) ? raw.sources.map((/** @type {unknown} */ source) => String(source ?? '')) : [],
    sourceRoot: typeof raw?.sourceRoot === 'string' ? raw.sourceRoot : '',
    // Lines are decoded when first asked about: the running source, line and column carry over
    // from one line to the next, so the lines before are decoded with it.
    lines: new Array(mappings.length).fill(null),
    mappings,
  };
}

/**
 * The segment that covers a generated column: the last that starts at or before it.
 * @param {Decoded} map
 * @param {number} line from 0
 * @param {number} col from 0
 */
function lookup(map, line, col) {
  if (line < 0 || line >= map.mappings.length) return null;
  if (!map.lines[line]) decodeUpTo(map, line);
  const segments = map.lines[line] ?? [];
  let best = null;
  for (const segment of segments) {
    if ((segment[0] ?? 0) > col) break;
    if (segment.length >= 4) best = segment;
  }
  // A place before the first mapped column of its line takes that line's first mapping.
  return best ?? segments.find((segment) => segment.length >= 4) ?? null;
}

/**
 * Decode every line up to `last` (absolute source, line and column; generated column per line).
 * @param {Decoded} map
 * @param {number} last
 */
function decodeUpTo(map, last) {
  let source = 0;
  let sourceLine = 0;
  let sourceCol = 0;
  for (let line = 0; line <= last; line += 1) {
    /** @type {number[][]} */
    const segments = [];
    let genCol = 0;
    for (const text of (map.mappings[line] ?? '').split(',')) {
      if (!text) continue;
      const values = vlq(text);
      if (values.length === 0) continue;
      genCol += values[0] ?? 0;
      if (values.length >= 4) {
        source += values[1] ?? 0;
        sourceLine += values[2] ?? 0;
        sourceCol += values[3] ?? 0;
        segments.push([genCol, source, sourceLine, sourceCol]);
      } else {
        segments.push([genCol]);
      }
    }
    segments.sort((a, b) => (a[0] ?? 0) - (b[0] ?? 0));
    map.lines[line] = segments;
  }
}

/** @param {string} text */
function vlq(text) {
  /** @type {number[]} */
  const out = [];
  let value = 0;
  let shift = 0;
  for (const char of text) {
    const digit = B64_VALUE[char];
    if (digit === undefined) return out;
    value += (digit & 31) << shift;
    if (digit & 32) {
      shift += 5;
      continue;
    }
    out.push(value & 1 ? -(value >>> 1) : value >>> 1);
    value = 0;
    shift = 0;
  }
  return out;
}

/**
 * The source as a path: relative to the dev server's root when the map names it by the page's
 * address or as `/src/…`, with bundler prefixes (`webpack://app/./`) taken off; else as named.
 * @param {string} root
 * @param {string} source
 * @param {string} scriptUrl
 */
function sourcePath(root, source, scriptUrl) {
  let file = root && !/^[a-z]+:/i.test(source) && !source.startsWith('/') ? `${root.replace(/\/+$/, '')}/${source}` : source;
  file = file.replace(/^webpack:\/\/[^/]*\//, '').replace(/^(?:\.\/)+/, '');
  try {
    const origin = new URL(scriptUrl).origin;
    if (file.startsWith(origin)) file = file.slice(origin.length);
  } catch {
    // Not an address: the name stays.
  }
  file = file.replace(/[?#].*$/, '');
  // `/src/app.tsx` is the dev server's root; `/Users/…` is a path on this computer and stays.
  if (/^\/(src|app|pages|components|lib)\//.test(file)) file = file.slice(1);
  return file;
}

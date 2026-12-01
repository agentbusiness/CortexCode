// CortexCode's source-place stamp for Vite's development server (the preview plugin adds it from
// outside the project; nothing in the project changes). Every intrinsic element of a JSX/TSX file,
// and of a Vue, Svelte or Astro template, gets
//
//     data-cx-src="<project-relative path>:<line>:<column>"
//
// so a click on the running page names the exact place in the source. Development only
// (`apply: 'serve'`), before the framework's own transform (`enforce: 'pre'`). Dependency-free: the
// project's node_modules may lack a parser. The attribute is inserted right after the tag's name,
// on the same line, and no line is added, so every line keeps its number (columns after an
// inserted attribute on the same line move to the right).
//
// The scanner reads JavaScript (strings, template literals, comments, regular expressions,
// braces), JSX (tags, attributes, `{...}` expressions, text, fragments) and TypeScript's
// generics in .tsx (`<T,>(x: T) => x`, `useState<string>()`); when it is unsure, it adds nothing.

const ATTR = 'data-cx-src';

/** Keywords after which an expression starts (so `<` opens JSX and `/` opens a regular expression). */
const EXPRESSION_KEYWORDS = new Set([
  'return', 'yield', 'await', 'typeof', 'void', 'delete', 'new', 'in', 'of', 'instanceof', 'case', 'do', 'else', 'throw', 'default', 'extends',
]);

const isIdentStart = (c) => /[A-Za-z_$ -￿]/.test(c);
const isIdentPart = (c) => /[A-Za-z0-9_$ -￿]/.test(c);
const isSpace = (c) => c === ' ' || c === '\t' || c === '\n' || c === '\r' || c === '\f' || c === '\v';

/** Line starts of `code`, for a position's line and column. */
function lineStarts(code) {
  const starts = [0];
  for (let i = 0; i < code.length; i++) if (code[i] === '\n') starts.push(i + 1);
  return starts;
}

function place(starts, at) {
  let low = 0;
  let high = starts.length - 1;
  while (low < high) {
    const mid = (low + high + 1) >> 1;
    if (starts[mid] <= at) low = mid;
    else high = mid - 1;
  }
  return [low + 1, at - starts[low] + 1];
}

/** Whether a tag name is an intrinsic element: lower case first, no member access or namespace. */
function intrinsic(name) {
  return /^[a-z][a-z0-9-]*$/.test(name);
}

/**
 * The places of every intrinsic JSX opening tag of `code`: each is `{ at, tag }`, `at` the
 * position right after the tag's name (where the attribute goes) and `tag` the position of its `<`.
 */
export function scanJsx(code) {
  const out = [];
  const n = code.length;
  let i = 0;
  // The stack of what is open: { kind: 'js', depth, container } | { kind: 'template' } |
  // { kind: 'tag' } | { kind: 'children' }.
  const stack = [{ kind: 'js', depth: 0, container: false }];
  // In JavaScript: whether what came last ends an expression (then `<` compares and `/` divides).
  let valueBefore = false;

  const top = () => stack[stack.length - 1];

  const skipString = (quote) => {
    i++;
    while (i < n && code[i] !== quote) {
      if (code[i] === '\\') i++;
      else if (code[i] === '\n') break; // an unterminated string ends with its line
      i++;
    }
    i++;
  };

  const skipLineComment = () => {
    while (i < n && code[i] !== '\n') i++;
  };

  const skipBlockComment = () => {
    const end = code.indexOf('*/', i + 2);
    i = end < 0 ? n : end + 2;
  };

  const skipRegex = () => {
    i++;
    let inClass = false;
    while (i < n) {
      const c = code[i];
      if (c === '\\') {
        i += 2;
        continue;
      }
      if (c === '\n') break;
      if (c === '[') inClass = true;
      else if (c === ']') inClass = false;
      else if (c === '/' && !inClass) {
        i++;
        while (i < n && isIdentPart(code[i])) i++;
        return;
      }
      i++;
    }
  };

  /** Read a tag name at `i` (`div`, `Foo.Bar`, `svg:rect`, `my-el`); `i` moves past it. */
  const readTagName = () => {
    const start = i;
    while (i < n && (isIdentPart(code[i]) || code[i] === '.' || code[i] === ':' || code[i] === '-')) i++;
    return code.slice(start, i);
  };

  /**
   * At `<` in an expression position: whether it opens JSX (and if so, open it). A generic
   * (`<T,>`, `<T extends U>`) is not JSX.
   */
  const tryOpenJsx = () => {
    const lt = i;
    const next = code[i + 1];
    if (next === '>') {
      // A fragment.
      i += 2;
      stack.push({ kind: 'children' });
      return true;
    }
    if (next === undefined || !isIdentStart(next)) return false;
    i++;
    const name = readTagName();
    let j = i;
    while (j < n && isSpace(code[j])) j++;
    // `<T,>(...)`, `<T extends U>(...)`, `<T>(...) =>` in a type: generics, not elements.
    let k = j + 1;
    while (k < n && isSpace(code[k])) k++;
    const generic =
      code[j] === ',' ||
      (code.startsWith('extends ', j) && !/^[a-z]/.test(name)) ||
      (code[j] === '>' && code[k] === '(' && /^[A-Z][A-Za-z0-9]*$/.test(name) && name.length <= 2);
    if (generic) {
      i = lt;
      return false;
    }
    if (intrinsic(name)) out.push({ at: i, tag: lt });
    stack.push({ kind: 'tag' });
    return true;
  };

  while (i < n) {
    const frame = top();
    const c = code[i];

    if (frame.kind === 'template') {
      if (c === '\\') {
        i += 2;
      } else if (c === '`') {
        stack.pop();
        i++;
        valueBefore = true;
      } else if (c === '$' && code[i + 1] === '{') {
        i += 2;
        stack.push({ kind: 'js', depth: 0, container: true });
        valueBefore = false;
      } else {
        i++;
      }
      continue;
    }

    if (frame.kind === 'tag') {
      if (isSpace(c)) {
        i++;
      } else if (c === '/' && code[i + 1] === '>') {
        i += 2;
        stack.pop();
        valueBefore = true;
      } else if (c === '>') {
        i++;
        stack.pop();
        stack.push({ kind: 'children' });
      } else if (c === '{') {
        i++;
        stack.push({ kind: 'js', depth: 0, container: true });
        valueBefore = false;
      } else if (c === '"' || c === "'") {
        // JSX attribute strings have no escapes.
        const end = code.indexOf(c, i + 1);
        i = end < 0 ? n : end + 1;
      } else if (c === '/' && code[i + 1] === '/') {
        skipLineComment();
      } else if (c === '/' && code[i + 1] === '*') {
        skipBlockComment();
      } else if (c === '<') {
        // A generic component's type arguments: `<Select<Option> value={x}>`.
        let depth = 0;
        while (i < n) {
          if (code[i] === '<') depth++;
          else if (code[i] === '>' && --depth === 0) {
            i++;
            break;
          }
          i++;
        }
      } else {
        i++;
      }
      continue;
    }

    if (frame.kind === 'children') {
      if (c === '{') {
        i++;
        stack.push({ kind: 'js', depth: 0, container: true });
        valueBefore = false;
      } else if (c === '<' && code[i + 1] === '/') {
        // A closing tag: past its `>`, and the element is done.
        const end = code.indexOf('>', i);
        i = end < 0 ? n : end + 1;
        stack.pop();
        valueBefore = true;
      } else if (c === '<') {
        if (!tryOpenJsx()) i++;
      } else {
        i++;
      }
      continue;
    }

    // JavaScript.
    if (isSpace(c)) {
      i++;
      continue;
    }
    if (c === '/' && code[i + 1] === '/') {
      skipLineComment();
      continue;
    }
    if (c === '/' && code[i + 1] === '*') {
      skipBlockComment();
      continue;
    }
    if (c === '"' || c === "'") {
      skipString(c);
      valueBefore = true;
      continue;
    }
    if (c === '`') {
      i++;
      stack.push({ kind: 'template' });
      continue;
    }
    if (c === '/') {
      if (valueBefore) {
        i++;
        valueBefore = false;
      } else {
        skipRegex();
        valueBefore = true;
      }
      continue;
    }
    if (c === '{') {
      frame.depth++;
      i++;
      valueBefore = false;
      continue;
    }
    if (c === '}') {
      i++;
      if (frame.depth === 0 && frame.container) {
        stack.pop();
        // Back in a template literal, a tag's attributes or an element's children.
        valueBefore = top().kind === 'js';
      } else {
        frame.depth = Math.max(0, frame.depth - 1);
        // After a block a statement starts; after an object literal a value ends. A statement is
        // the safer guess for `<` (JSX after `}` is a new statement or a child).
        valueBefore = false;
      }
      continue;
    }
    if (c === '<') {
      if (!valueBefore && tryOpenJsx()) continue;
      i++;
      valueBefore = false;
      continue;
    }
    if (isIdentStart(c)) {
      const start = i;
      while (i < n && isIdentPart(code[i])) i++;
      const word = code.slice(start, i);
      // `a.return` is a property, not a keyword.
      const member = start > 0 && code[start - 1] === '.';
      valueBefore = member || !EXPRESSION_KEYWORDS.has(word);
      continue;
    }
    if (/[0-9]/.test(c)) {
      while (i < n && /[0-9A-Za-z_.]/.test(code[i])) i++;
      valueBefore = true;
      continue;
    }
    if (c === ')' || c === ']') {
      i++;
      valueBefore = true;
      continue;
    }
    // `++` and `--` after a value leave a value.
    if ((c === '+' || c === '-') && code[i + 1] === c && valueBefore) {
      i += 2;
      continue;
    }
    i++;
    valueBefore = false;
  }
  return out;
}

/**
 * The places of every intrinsic tag of HTML-like markup between `from` and `to` (a Vue template,
 * Svelte or Astro markup): raw text of `<script>` and `<style>`, comments, attribute values and
 * the template language's expressions (`{{ }}` in Vue, `{ }` in Svelte and Astro) are skipped.
 */
export function scanMarkup(code, from, to, braces) {
  const out = [];
  let i = from;
  while (i < to) {
    const c = code[i];
    if (code.startsWith('<!--', i)) {
      const end = code.indexOf('-->', i + 4);
      i = end < 0 ? to : end + 3;
      continue;
    }
    if (braces === 'double' && code.startsWith('{{', i)) {
      const end = code.indexOf('}}', i + 2);
      i = end < 0 ? to : end + 2;
      continue;
    }
    if (braces === 'single' && c === '{') {
      i = skipBraces(code, i, to);
      continue;
    }
    if (c === '<' && /[A-Za-z]/.test(code[i + 1] ?? '')) {
      const lt = i;
      i++;
      const start = i;
      while (i < to && /[A-Za-z0-9:._-]/.test(code[i])) i++;
      const name = code.slice(start, i);
      // Vue and Svelte components are PascalCase or hyphenated; only plain HTML names are stamped.
      if (/^[a-z][a-z0-9]*$/.test(name) && name !== 'template' && name !== 'slot') out.push({ at: i, tag: lt });
      // Past the tag's attributes.
      while (i < to && code[i] !== '>') {
        if (code[i] === '"' || code[i] === "'") {
          const end = code.indexOf(code[i], i + 1);
          i = end < 0 ? to : end + 1;
        } else if (braces === 'single' && code[i] === '{') {
          i = skipBraces(code, i, to);
        } else {
          i++;
        }
      }
      i++;
      // Raw text: up to its closing tag.
      if (name === 'script' || name === 'style' || name === 'textarea' || name === 'pre' && braces === 'none') {
        const end = code.indexOf(`</${name}`, i);
        i = end < 0 ? to : end;
      }
      continue;
    }
    i++;
  }
  return out;
}

/** Past a `{ ... }` expression of Svelte or Astro markup, its strings and nested braces whole. */
function skipBraces(code, i, to) {
  let depth = 0;
  while (i < to) {
    const c = code[i];
    if (c === '"' || c === "'" || c === '`') {
      i++;
      while (i < to && code[i] !== c) {
        if (code[i] === '\\') i++;
        i++;
      }
      i++;
      continue;
    }
    if (c === '{') depth++;
    else if (c === '}' && --depth === 0) return i + 1;
    i++;
  }
  return to;
}

/** The range of a Vue file's top-level `<template>` content: [from, to), or null. */
function vueTemplate(code) {
  const open = /<template(\s[^>]*)?>/g;
  let match;
  while ((match = open.exec(code))) {
    // A template inside a script block is not the file's template.
    const before = code.slice(0, match.index);
    const scripts = (before.match(/<script[\s>]/g) || []).length;
    const closed = (before.match(/<\/script>/g) || []).length;
    if (scripts > closed) continue;
    const from = match.index + match[0].length;
    // The matching close: inner `<template v-if>` blocks counted.
    let depth = 1;
    const tags = /<(\/?)template[\s>]/g;
    tags.lastIndex = from;
    let tag;
    while ((tag = tags.exec(code))) {
      depth += tag[1] ? -1 : 1;
      if (depth === 0) return [from, tag.index];
    }
    return null;
  }
  return null;
}

/** The markup of a Svelte file: everything but `<script>` and `<style>` blocks (skipped inside). */
function svelteRange(code) {
  return [0, code.length];
}

/** The markup of an Astro file: after its frontmatter (`---` ... `---`). */
function astroRange(code) {
  const lead = code.match(/^\s*---\r?\n/);
  if (!lead) return [0, code.length];
  const end = code.indexOf('\n---', lead[0].length - 1);
  if (end < 0) return [code.length, code.length];
  const after = code.indexOf('\n', end + 4);
  return [after < 0 ? code.length : after + 1, code.length];
}

/** `code` with the attribute inserted at each place. */
function insert(code, places, file) {
  if (places.length === 0) return null;
  const starts = lineStarts(code);
  let out = '';
  let last = 0;
  for (const { at, tag } of places) {
    const [line, column] = place(starts, tag);
    out += code.slice(last, at) + ` ${ATTR}="${file}:${line}:${column}"`;
    last = at;
  }
  return out + code.slice(last);
}

/** The project-relative path of `id`, with `/`; null outside the project. */
function relative(root, id) {
  const normal = (path) => path.replace(/\\/g, '/').replace(/\/+$/, '');
  const base = normal(root);
  const file = normal(id);
  if (!file.startsWith(base + '/')) return null;
  return file.slice(base.length + 1);
}

/** The Vite plugin. `root`: the project's folder (paths are written relative to it). */
export default function cortexStamp({ root } = {}) {
  let projectRoot = root;
  return {
    name: 'cortex-preview-stamp',
    enforce: 'pre',
    apply: 'serve',
    configResolved(config) {
      if (!projectRoot) projectRoot = config.root;
    },
    transform(code, id) {
      if (id.startsWith('\0') || id.includes('?') || id.includes('/node_modules/')) return null;
      const extension = (id.match(/\.([a-z]+)$/) || [])[1];
      const file = relative(projectRoot || process.cwd(), id);
      if (!file || file.includes('"')) return null;
      let places;
      try {
        if (extension === 'jsx' || extension === 'tsx') {
          places = scanJsx(code);
        } else if (extension === 'vue') {
          const range = vueTemplate(code);
          places = range ? scanMarkup(code, range[0], range[1], 'double') : [];
        } else if (extension === 'svelte') {
          const [from, to] = svelteRange(code);
          places = scanMarkup(code, from, to, 'single');
        } else if (extension === 'astro') {
          const [from, to] = astroRange(code);
          places = scanMarkup(code, from, to, 'single');
        } else {
          return null;
        }
      } catch {
        // A file the scanner cannot read is served as it is.
        return null;
      }
      const stamped = insert(code, places, file);
      // No line was added: the file's lines map to themselves.
      return stamped === null ? null : { code: stamped, map: null };
    },
  };
}

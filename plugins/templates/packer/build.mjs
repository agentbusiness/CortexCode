#!/usr/bin/env node
// The full pack builder (see README.md). Run by the owner on the Mac, never in CI:
//
//   node build.mjs --out <dir> [--version 1.0.0] [--only hyperui,fonttrio] [--head] [--no-previews] [--no-summaries]
//
// 1. Clone each source of sources.toml at its pinned commit (into <out>/.sources/<id>).
// 2. Convert it with its converter to items in the item format (../data/schema/item.schema.json)
//    and the mockup rules: plain HTML, classes, var(--token) for every colour, size and font, no
//    network loads. An item that cannot be converted cleanly is left out and listed in
//    <out>/report.md for a person, never shipped half-converted.
// 3. Draw each section's and page's picture through the app's browser (`cx call browser.*`, the
//    running CortexCode), unless --no-previews.
// 4. Write each item's summary (at most 100 characters), keywords and tags through a frontier CLI
//    when one is installed (`claude -p`, else `codex exec`); without one, the item keeps the
//    source's own words and is listed in report.md for a person to write.
// 5. Write registry.json, NOTICE (one block per source: url, commit, licence, attribution) and the
//    release archive templates-full-<version>.tar.gz with its SHA-256 and size, for the catalog
//    entry `templates-full`.

import { execFileSync, spawnSync } from 'node:child_process';
import { createHash } from 'node:crypto';
import { existsSync, mkdirSync, readFileSync, readdirSync, rmSync, statSync, writeFileSync, copyFileSync } from 'node:fs';
import { basename, dirname, extname, join, relative, resolve } from 'node:path';
import { fileURLToPath } from 'node:url';
import { parse as parseToml } from 'smol-toml';

const HERE = dirname(fileURLToPath(import.meta.url));
const args = process.argv.slice(2);
const flag = (name) => args.includes(`--${name}`);
const option = (name, fallback) => { const at = args.indexOf(`--${name}`); return at >= 0 && args[at + 1] ? args[at + 1] : fallback; };
const OUT = resolve(option('out', join(HERE, 'out')));
const VERSION = option('version', '1.0.0');
const ONLY = option('only', '').split(',').map((s) => s.trim()).filter(Boolean);
const PACK = join(OUT, 'full');
const report = [];
const notice = [];

const TOKENS = {
  color: ['background', 'surface', 'surface-2', 'text', 'muted', 'border', 'accent', 'accent-text', 'accent-soft', 'success', 'warning', 'danger', 'shadow-color'],
};

function run(command, argv, cwd) {
  const result = spawnSync(command, argv, { cwd, encoding: 'utf8', stdio: ['ignore', 'pipe', 'pipe'] });
  if (result.status !== 0) throw new Error(`${command} ${argv.join(' ')}: ${result.stderr || result.stdout}`);
  return result.stdout;
}

function slug(text) {
  return String(text).toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 60);
}

function writeItem(kind, item, files = {}) {
  const dir = join(PACK, 'items', kind, item.name);
  mkdirSync(dir, { recursive: true });
  for (const [path, content] of Object.entries(files)) {
    mkdirSync(dirname(join(dir, path)), { recursive: true });
    writeFileSync(join(dir, path), content);
  }
  writeFileSync(join(dir, 'item.json'), `${JSON.stringify(item, null, 2)}\n`);
  return dir;
}

function meta(source, kind, extra = {}) {
  return { kind, tags: [], keywords: [], mood: [], licence: source.licence, source: source.id, attribution: source.attribution, preview: '', verified: '', ...extra };
}

// ─── 1. sources ────────────────────────────────────────────────────────────────────────────────
function clone(source) {
  const dir = join(OUT, '.sources', source.id);
  if (!source.commit && !flag('head')) throw new Error(`${source.id}: no pinned commit in sources.toml (pin one, or run with --head)`);
  if (!existsSync(join(dir, '.git'))) {
    mkdirSync(dirname(dir), { recursive: true });
    run('git', ['clone', '--filter=blob:none', '--no-checkout', source.url, dir]);
  }
  run('git', ['fetch', '--quiet', 'origin'], dir);
  run('git', ['checkout', '--quiet', source.commit || 'origin/HEAD'], dir);
  const head = run('git', ['rev-parse', 'HEAD'], dir).trim();
  notice.push({ ...source, commit: head });
  return dir;
}

// ─── 2. converters ─────────────────────────────────────────────────────────────────────────────
// A colour in a theme file as CSS (hsl channels "222 47% 11%", oklch(...), hex): kept as written,
// channel lists wrapped in hsl().
function cssColor(value) {
  const text = String(value).trim();
  if (/^\d+(\.\d+)?\s+\d+(\.\d+)?%\s+\d+(\.\d+)?%$/.test(text)) return `hsl(${text})`;
  return text;
}

// shadcn's variable names to ours.
const SHADCN = {
  background: 'background', foreground: 'text', card: 'surface', muted: 'surface-2', 'muted-foreground': 'muted', border: 'border',
  primary: 'accent', 'primary-foreground': 'accent-text', accent: 'accent-soft', destructive: 'danger',
};

function themeItem(source, name, title, light, dark) {
  const map = (vars) => {
    const out = {};
    for (const [from, to] of Object.entries(SHADCN)) if (vars[from] != null) out[to] = cssColor(vars[from]);
    out.success ??= '#15803d';
    out.warning ??= '#b45309';
    out['shadow-color'] ??= out.text ?? '#000000';
    return out;
  };
  const lightVars = map(light);
  const darkVars = map(dark ?? light);
  const missing = TOKENS.color.filter((token) => !(token in lightVars));
  if (missing.length) { report.push(`${source.id}/${name}: no ${missing.join(', ')}; left out`); return; }
  writeItem('palette', {
    name: `palette-${source.id}-${slug(name)}`, type: 'registry:theme', title, description: `${title} colours from ${source.attribution}.`.slice(0, 100),
    cssVars: { light: lightVars, dark: darkVars }, categories: ['palette'], meta: meta(source, 'palette', { tags: ['palette', 'light', 'dark'] }),
  });
}

// Theme objects in a TS/JS file: `{ name: "...", cssVars: { light: {...}, dark: {...} } }` read by
// evaluating the file's object literals in a sandboxed Function after stripping types.
function evaluateModule(path) {
  const text = readFileSync(path, 'utf8')
    .replace(/^import .*$/gm, '')
    .replace(/export (const|default)/g, 'const')
    .replace(/:\s*[A-Z][A-Za-z<>[\]|, ]*(?=\s*=)/g, '')
    .replace(/ as const/g, '')
    .replace(/satisfies [A-Za-z<>[\]]+/g, '');
  const names = [...text.matchAll(/const\s+([A-Za-z_$][\w$]*)\s*=/g)].map((match) => match[1]);
  // eslint-disable-next-line no-new-func
  return Function(`${text}; return { ${names.join(', ')} };`)();
}

const converters = {
  'shadcn-theme'(source, dir) {
    for (const path of source.paths.map((p) => join(dir, p)).filter(existsSync)) {
      const module = evaluateModule(path);
      for (const value of Object.values(module)) {
        const list = Array.isArray(value) ? value : Object.entries(value ?? {}).map(([name, theme]) => ({ name, ...theme }));
        for (const theme of list) {
          const vars = theme.cssVars ?? theme.styles ?? {};
          if (vars.light) themeItem(source, theme.name ?? theme.label, theme.label ?? theme.name, vars.light, vars.dark);
        }
      }
    }
  },
  'daisyui-theme'(source, dir) {
    const folder = join(dir, source.paths[0]);
    for (const file of readdirSync(folder).filter((f) => f.endsWith('.css'))) {
      const text = readFileSync(join(folder, file), 'utf8');
      const vars = Object.fromEntries([...text.matchAll(/--color-([a-z0-9-]+):\s*([^;]+);/g)].map((m) => [m[1], m[2].trim()]));
      const light = {
        background: vars['base-100'], foreground: vars['base-content'], card: vars['base-100'], muted: vars['base-200'],
        'muted-foreground': vars['neutral'], border: vars['base-300'], primary: vars['primary'], 'primary-foreground': vars['primary-content'],
        accent: vars['accent'], destructive: vars['error'],
      };
      themeItem(source, basename(file, '.css'), basename(file, '.css').replace(/-/g, ' '), light, null);
    }
  },
  'radix-scales'(source, dir) {
    const light = evaluateModule(join(dir, source.paths[0]));
    const dark = evaluateModule(join(dir, source.paths[1]));
    const grays = ['gray', 'slate', 'mauve', 'sage', 'olive', 'sand'];
    for (const [name, scale] of Object.entries(light)) {
      if (!scale || typeof scale !== 'object' || name.endsWith('A') || grays.includes(name)) continue;
      const steps = Object.values(scale);
      const darkSteps = Object.values(dark[`${name}Dark`] ?? dark[name] ?? scale);
      const gray = Object.values(light.slate ?? light.gray ?? {});
      const grayDark = Object.values(dark.slateDark ?? dark.grayDark ?? {});
      if (steps.length < 12 || gray.length < 12) continue;
      themeItem(source, name, name.charAt(0).toUpperCase() + name.slice(1), {
        background: gray[0], foreground: gray[11], card: '#ffffff', muted: gray[2], 'muted-foreground': gray[10], border: gray[5],
        primary: steps[8], 'primary-foreground': '#ffffff', accent: steps[2], destructive: (light.red ? Object.values(light.red)[8] : '#dc2626'),
      }, {
        background: grayDark[0], foreground: grayDark[11], card: grayDark[1], muted: grayDark[2], 'muted-foreground': grayDark[10], border: grayDark[5],
        primary: darkSteps[8], 'primary-foreground': '#ffffff', accent: darkSteps[2], destructive: (dark.redDark ? Object.values(dark.redDark)[8] : '#f87171'),
      });
    }
  },
  'open-props'(source, dir) {
    const props = {};
    for (const path of source.paths) Object.assign(props, ...Object.values(evaluateModule(join(dir, path))).filter((v) => v && typeof v === 'object'));
    const pick = (name) => props[`--${name}`] ?? props[name];
    const theme = {
      'space-1': pick('size-1'), 'space-2': pick('size-2'), 'space-3': pick('size-3'), 'space-4': pick('size-5'), 'space-5': pick('size-6'),
      'space-6': pick('size-7'), 'space-7': pick('size-8'), 'space-8': pick('size-9'),
      'radius-sm': pick('radius-1'), 'radius-md': pick('radius-2'), 'radius-lg': pick('radius-3'), 'radius-full': pick('radius-round'),
      'shadow-sm': pick('shadow-1'), 'shadow-md': pick('shadow-3'), 'shadow-lg': pick('shadow-5'), ease: pick('ease-3'), duration: '180ms', container: '72rem',
    };
    if (Object.values(theme).some((value) => value == null)) { report.push('open-props: a step is missing; scale left out'); return; }
    for (const [key, value] of Object.entries(theme)) theme[key] = String(value).replace(/var\(--shadow-color\)/g, 'var(--shadow-color)');
    writeItem('scale', { name: 'scale-open-props', type: 'registry:style', title: 'Open Props', description: 'Open Props sizes, radii, shadows and easing as one scale.',
      cssVars: { theme }, categories: ['scale'], meta: meta(source, 'scale', { tags: ['scale', 'medium-density'] }) });
  },
  'fonttrio'(source, dir) {
    const folder = join(dir, source.paths[0]);
    const files = existsSync(folder) ? readdirSync(folder, { recursive: true }).filter((f) => String(f).endsWith('.json')) : [];
    for (const file of files) {
      const data = JSON.parse(readFileSync(join(folder, String(file)), 'utf8'));
      const fonts = data.fonts ?? data.meta?.fonts ?? data.cssVars?.theme;
      const heading = fonts?.heading ?? fonts?.['font-heading'];
      const body = fonts?.body ?? fonts?.['font-body'];
      const mono = fonts?.mono ?? fonts?.['font-mono'] ?? 'JetBrains Mono';
      if (!heading || !body) continue;
      const family = (value) => String(value?.family ?? value).split(',')[0].replace(/["']/g, '').trim();
      const face = (value, fallback) => ({ family: family(value), fallback, licence: 'OFL-1.1', source: 'Fontsource' });
      const name = `type-${slug(data.name ?? basename(String(file), '.json'))}`;
      writeItem('type-pair', {
        name, type: 'registry:style', title: data.title ?? data.name, description: String(data.description ?? `${family(heading)} with ${family(body)}`).slice(0, 100),
        cssVars: { theme: { 'weight-heading': '700', 'weight-body': '400', 'leading-tight': '1.15', 'leading-body': '1.6', 'tracking-heading': '-0.01em',
          'text-xs': '0.75rem', 'text-sm': '0.875rem', 'text-base': '1rem', 'text-lg': '1.25rem', 'text-xl': '1.5rem', 'text-2xl': '2rem', 'text-3xl': '2.5rem', 'text-4xl': '3.25rem' } },
        font: { heading: face(heading, 'ui-sans-serif, system-ui, sans-serif'), body: face(body, 'ui-sans-serif, system-ui, sans-serif'), mono: face(mono, 'ui-monospace, Menlo, monospace') },
        categories: ['typography'], meta: meta(source, 'type-pair', { tags: ['type-pair', ...(data.categories ?? [])] }),
      });
    }
  },
  'fontsource-files'(source, dir) {
    // The woff2 files of every family a type pair names, with the font's own licence file.
    const wanted = new Set();
    for (const folder of [join(PACK, 'items', 'type-pair'), join(HERE, '..', 'data', 'packs', 'core', 'items', 'type-pair')]) {
      if (!existsSync(folder)) continue;
      for (const item of readdirSync(folder)) {
        const data = JSON.parse(readFileSync(join(folder, item, 'item.json'), 'utf8'));
        for (const face of Object.values(data.font ?? {})) wanted.add(slug(face.family));
      }
    }
    for (const family of wanted) {
      const from = join(dir, source.paths[0], family);
      if (!existsSync(from)) { report.push(`fontsource: no files for ${family}`); continue; }
      const to = join(PACK, 'fonts', family);
      mkdirSync(to, { recursive: true });
      for (const file of readdirSync(from, { recursive: true }).map(String)) {
        if (file.endsWith('-normal.woff2') && /latin-(400|500|600|700)-/.test(file) || /LICEN[CS]E|OFL/i.test(file)) copyFileSync(join(from, file), join(to, basename(file)));
      }
    }
  },
  'tailwind-html'(source, dir) {
    const root = join(dir, source.paths[0]);
    const files = readdirSync(root, { recursive: true }).map(String).filter((f) => f.endsWith('.html'));
    for (const file of files) {
      const html = readFileSync(join(root, file), 'utf8');
      const converted = tailwindToTokens(html, slug(file.replace(extname(file), '')));
      if (!converted.ok) { report.push(`${source.id}/${file}: ${converted.why}; left out`); continue; }
      const name = `section-${source.id}-${slug(file.replace(extname(file), ''))}`;
      const role = slug(file.split('/')[1] ?? file.split('/')[0] ?? 'section');
      writeItem('section', {
        name, type: 'registry:block', title: file.replace(extname(file), '').replace(/[/-]/g, ' ').slice(0, 60), description: `A ${role} section from ${source.attribution}.`.slice(0, 100),
        files: [{ path: 'section.html', type: 'registry:file', role: 'markup' }, { path: 'section.css', type: 'registry:file', role: 'style' }],
        categories: ['marketing'], meta: meta(source, 'section', { role, tags: [role, 'section'] }),
      }, { 'section.html': converted.html, 'section.css': converted.css });
    }
  },
  'rendered-react'(source) {
    report.push(`${source.id}: React components are rendered to static HTML by the source's own dev server before conversion; not converted in this build (run its build, then point --rendered at the output)`);
  },
  'rendered-html'(source) {
    report.push(`${source.id}: pages need the source's own build before conversion; not converted in this build`);
  },
};

// Tailwind utility classes to CSS over our tokens: a section's elements get their own classes
// (`<name>__e<n>`) and the utilities become declarations. Colours map by role: white/gray-50 to
// surface, gray-100/200 to surface-2 or border, gray-500..600 to muted, gray-700..950 to text,
// any other hue's 500..700 to accent and its 50..100 to accent-soft. A utility without a mapping
// leaves the whole section out (listed in the report).
const SPACE = { 0: '0', 0.5: 'var(--space-1)', 1: 'var(--space-1)', 1.5: 'var(--space-2)', 2: 'var(--space-2)', 2.5: 'var(--space-3)', 3: 'var(--space-3)', 4: 'var(--space-4)', 5: 'var(--space-5)', 6: 'var(--space-5)', 8: 'var(--space-6)', 10: 'var(--space-7)', 12: 'var(--space-7)', 16: 'var(--space-8)', 20: 'var(--space-8)', 24: 'var(--space-8)' };
const TEXT = { xs: 'var(--text-xs)', sm: 'var(--text-sm)', base: 'var(--text-base)', lg: 'var(--text-lg)', xl: 'var(--text-xl)', '2xl': 'var(--text-2xl)', '3xl': 'var(--text-3xl)', '4xl': 'var(--text-4xl)', '5xl': 'var(--text-4xl)', '6xl': 'var(--text-4xl)' };
const RADIUS = { 'rounded-sm': 'var(--radius-sm)', rounded: 'var(--radius-sm)', 'rounded-md': 'var(--radius-md)', 'rounded-lg': 'var(--radius-md)', 'rounded-xl': 'var(--radius-lg)', 'rounded-2xl': 'var(--radius-lg)', 'rounded-full': 'var(--radius-full)' };
function colorToken(color) {
  const [hue, step] = color.split('-');
  const n = Number(step);
  if (color === 'white') return 'var(--surface)';
  if (color === 'black') return 'var(--text)';
  if (['gray', 'slate', 'zinc', 'neutral', 'stone'].includes(hue)) {
    if (n <= 50) return 'var(--background)';
    if (n <= 100) return 'var(--surface-2)';
    if (n <= 300) return 'var(--border)';
    if (n <= 600) return 'var(--muted)';
    return 'var(--text)';
  }
  if (['red', 'rose'].includes(hue) && n >= 500) return 'var(--danger)';
  if (['green', 'emerald'].includes(hue) && n >= 500) return 'var(--success)';
  if (['amber', 'yellow'].includes(hue) && n >= 500) return 'var(--warning)';
  if (n <= 100) return 'var(--accent-soft)';
  if (n >= 500) return 'var(--accent)';
  return null;
}
function utility(cls) {
  let m;
  if ((m = cls.match(/^(p|px|py|pt|pb|pl|pr|m|mx|my|mt|mb|ml|mr|gap|gap-x|gap-y|space-y|space-x)-(\d+(?:\.\d+)?)$/))) {
    const value = SPACE[m[2]]; if (!value) return null;
    const props = { p: ['padding'], px: ['padding-left', 'padding-right'], py: ['padding-top', 'padding-bottom'], pt: ['padding-top'], pb: ['padding-bottom'], pl: ['padding-left'], pr: ['padding-right'],
      m: ['margin'], mx: ['margin-left', 'margin-right'], my: ['margin-top', 'margin-bottom'], mt: ['margin-top'], mb: ['margin-bottom'], ml: ['margin-left'], mr: ['margin-right'],
      gap: ['gap'], 'gap-x': ['column-gap'], 'gap-y': ['row-gap'], 'space-y': ['row-gap'], 'space-x': ['column-gap'] }[m[1]];
    return props.map((prop) => `${prop}: ${value}`);
  }
  if ((m = cls.match(/^text-(xs|sm|base|lg|xl|[2-6]xl)$/))) return [`font-size: ${TEXT[m[1]]}`];
  if ((m = cls.match(/^(text|bg|border)-([a-z]+-\d+|white|black)$/))) {
    const token = colorToken(m[2]); if (!token) return null;
    return [`${{ text: 'color', bg: 'background', border: 'border-color' }[m[1]]}: ${token}`];
  }
  if (RADIUS[cls]) return [`border-radius: ${RADIUS[cls]}`];
  const plain = {
    flex: 'display: flex', grid: 'display: grid', block: 'display: block', 'inline-block': 'display: inline-block', 'inline-flex': 'display: inline-flex', hidden: 'display: none',
    'flex-col': 'flex-direction: column', 'flex-wrap': 'flex-wrap: wrap', 'items-center': 'align-items: center', 'items-start': 'align-items: flex-start', 'justify-center': 'justify-content: center',
    'justify-between': 'justify-content: space-between', 'text-center': 'text-align: center', 'font-bold': 'font-weight: var(--weight-heading)', 'font-semibold': 'font-weight: var(--weight-heading)',
    'font-medium': 'font-weight: var(--weight-heading)', border: 'border: 1px solid var(--border)', 'shadow-sm': 'box-shadow: var(--shadow-sm)', shadow: 'box-shadow: var(--shadow-md)',
    'shadow-lg': 'box-shadow: var(--shadow-lg)', 'w-full': 'width: 100%', 'mx-auto': 'margin-left: auto; margin-right: auto', 'max-w-screen-xl': 'max-width: var(--container)',
    'max-w-7xl': 'max-width: var(--container)', 'sm:flex': null, 'tracking-tight': 'letter-spacing: var(--tracking-heading)', 'leading-relaxed': 'line-height: var(--leading-body)',
    'overflow-hidden': 'overflow: hidden', relative: 'position: relative', 'object-cover': 'object-fit: cover', 'list-none': 'list-style: none',
  };
  if (cls in plain) return plain[cls] ? [plain[cls]] : [];
  if ((m = cls.match(/^grid-cols-(\d)$/))) return [`grid-template-columns: repeat(${m[1]}, 1fr)`];
  if (/^(sm|md|lg|xl|2xl|hover|focus|dark|group-hover|focus-visible|transition|duration|ease|sr-only)/.test(cls)) return [];
  return null;
}
function tailwindToTokens(html, name) {
  if (/<script|<link|@import|https?:\/\/(?!www\.w3\.org)/i.test(html.replace(/href="#[^"]*"/g, ''))) return { ok: false, why: 'it loads from the network or runs a script' };
  let n = 0;
  const rules = [];
  const unknown = new Set();
  const out = html.replace(/class="([^"]*)"/g, (_, list) => {
    const decls = [];
    for (const cls of list.split(/\s+/).filter(Boolean)) {
      const css = utility(cls);
      if (css === null) unknown.add(cls); else decls.push(...css);
    }
    n += 1;
    const own = `${name}__e${n}`;
    if (decls.length) rules.push(`.${own} { ${decls.join('; ')}; }`);
    return `class="${own}"`;
  });
  if (unknown.size) return { ok: false, why: `no mapping for ${[...unknown].slice(0, 6).join(', ')}` };
  const root = `.${name}__e1 { font-family: var(--font-body); color: var(--text); }`;
  return { ok: true, html: out.trim(), css: [root, ...rules].join('\n') };
}

// ─── 3. previews through the app's browser ─────────────────────────────────────────────────────
function cx(method, params) {
  return JSON.parse(execFileSync('cx', ['call', method, JSON.stringify(params)], { encoding: 'utf8' }));
}
function previews() {
  const core = JSON.parse(readFileSync(join(HERE, '..', 'data', 'packs', 'core', 'items', 'palette', 'palette-graphite', 'item.json'), 'utf8')).cssVars.light;
  const scale = JSON.parse(readFileSync(join(HERE, '..', 'data', 'packs', 'core', 'items', 'scale', 'scale-cozy', 'item.json'), 'utf8')).cssVars.theme;
  const type = JSON.parse(readFileSync(join(HERE, '..', 'data', 'packs', 'core', 'items', 'type-pair', 'type-clear-modern', 'item.json'), 'utf8')).cssVars.theme;
  const root = `:root { ${Object.entries({ ...core, ...scale, ...type }).map(([k, v]) => `--${k}: ${v}`).join('; ')} } body { margin: 0; background: var(--background); }`;
  const folder = join(PACK, 'items', 'section');
  if (!existsSync(folder)) return;
  for (const name of readdirSync(folder)) {
    const dir = join(folder, name);
    const page = join(dir, '.preview.html');
    writeFileSync(page, `<!doctype html><meta charset="utf-8"><style>${root}\n${readFileSync(join(dir, 'section.css'), 'utf8')}</style>${readFileSync(join(dir, 'section.html'), 'utf8')}`);
    try {
      const tab = cx('browser.open', { url: `file://${page}`, background: true });
      const shot = cx('browser.screenshot', { tab_id: tab.tab_id ?? tab.id, width: 1280 });
      if (shot.path && existsSync(shot.path)) {
        copyFileSync(shot.path, join(dir, 'preview.png'));
        const item = JSON.parse(readFileSync(join(dir, 'item.json'), 'utf8'));
        item.meta.preview = 'preview.png';
        writeFileSync(join(dir, 'item.json'), `${JSON.stringify(item, null, 2)}\n`);
      }
      cx('browser.close', { tab_id: tab.tab_id ?? tab.id });
    } catch (error) {
      report.push(`${name}: no picture (${String(error.message).split('\n')[0]}); is CortexCode running?`);
    } finally {
      rmSync(page, { force: true });
    }
  }
}

// ─── 4. summaries through a frontier CLI ───────────────────────────────────────────────────────
function frontier() {
  for (const [command, argv] of [['claude', ['-p']], ['codex', ['exec']]]) {
    if (spawnSync('which', [command]).status === 0) return (prompt) => run(command, [...argv, prompt], HERE);
  }
  return null;
}
function summaries() {
  const ask = frontier();
  for (const kindDir of readdirSync(join(PACK, 'items'))) {
    for (const name of readdirSync(join(PACK, 'items', kindDir))) {
      const path = join(PACK, 'items', kindDir, name, 'item.json');
      const item = JSON.parse(readFileSync(path, 'utf8'));
      if (!ask) { report.push(`${item.name}: summary and keywords for a person to write`); continue; }
      const files = (item.files ?? []).filter((f) => f.role === 'markup').map((f) => readFileSync(join(dirname(path), f.path), 'utf8')).join('\n').slice(0, 4000);
      const prompt = `Write JSON {"description": "...", "keywords": [...], "tags": [...], "mood": [...]} for this ${item.meta.kind} of a UI template library. description: at most 100 characters, what it is and when it fits, plain words, no brand names. keywords: 5-8 words a person would type. tags: role, density (low-density, medium-density, high-density), industries. mood: 1-3 words.\nTitle: ${item.title}\n${JSON.stringify(item.cssVars ?? {}).slice(0, 1500)}\n${files}`;
      try {
        const answer = JSON.parse(ask(prompt).match(/\{[\s\S]*\}/)[0]);
        item.description = String(answer.description).slice(0, 100);
        item.meta.keywords = answer.keywords ?? [];
        item.meta.tags = [...new Set([...(item.meta.tags ?? []), ...(answer.tags ?? [])])];
        item.meta.mood = answer.mood ?? [];
        writeFileSync(path, `${JSON.stringify(item, null, 2)}\n`);
      } catch (error) {
        report.push(`${item.name}: the summary was not written (${String(error.message).split('\n')[0]})`);
      }
    }
  }
}

// ─── 5. registry, NOTICE, archive ──────────────────────────────────────────────────────────────
function finish() {
  const items = [];
  for (const kind of readdirSync(join(PACK, 'items'))) for (const name of readdirSync(join(PACK, 'items', kind))) items.push({ name, kind });
  writeFileSync(join(PACK, 'registry.json'), `${JSON.stringify({ name: 'full', version: VERSION, title: 'Full library', licence: 'various (see NOTICE)', items }, null, 2)}\n`);
  const blocks = notice.map((s) => `${s.attribution}\n  ${s.url}\n  commit ${s.commit}\n  licence: ${s.licence}${s.verified ? ` (licence read ${s.verified})` : ' (licence not yet read by a person)'}\n`);
  writeFileSync(join(PACK, 'NOTICE'), `CortexCode templates: full library ${VERSION}\n\nItems were converted from these sources; each item names its source and attribution.\nFonts keep their own licence files under fonts/<family>/.\n\n${blocks.join('\n')}`);
  writeFileSync(join(OUT, 'report.md'), `# Full pack ${VERSION}: what a person must look at\n\n${report.map((line) => `- ${line}`).join('\n')}\n`);
  const archive = join(OUT, `templates-full-${VERSION}.tar.gz`);
  run('tar', ['-czf', archive, '-C', PACK, '.']);
  const bytes = readFileSync(archive);
  const entry = { name: basename(archive), sha256: createHash('sha256').update(bytes).digest('hex'), size: statSync(archive).size };
  writeFileSync(join(OUT, 'catalog-entry.json'), `${JSON.stringify({ 'templates-full': { version: VERSION, files: { any: entry } } }, null, 2)}\n`);
  console.log(`${items.length} items -> ${relative(process.cwd(), archive)} (${entry.size} bytes, sha256 ${entry.sha256})`);
}

const config = parseToml(readFileSync(join(HERE, 'sources.toml'), 'utf8'));
rmSync(PACK, { recursive: true, force: true });
mkdirSync(PACK, { recursive: true });
// Fonts come last: they follow the type pairs the other sources made.
const sources = config.source.filter((s) => !ONLY.length || ONLY.includes(s.id)).sort((a, b) => (a.converter === 'fontsource-files') - (b.converter === 'fontsource-files'));
for (const source of sources) {
  try {
    const dir = clone(source);
    converters[source.converter]?.(source, dir);
  } catch (error) {
    report.push(`${source.id}: ${String(error.message).split('\n')[0]}`);
  }
}
if (!flag('no-previews')) previews();
if (!flag('no-summaries')) summaries();
finish();

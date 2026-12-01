# The full pack builder

Builds `templates-full-<version>.tar.gz`, the release file the templates plugin fetches on first
use (catalog entry `templates-full`), from the open sources in `sources.toml`. Run by the owner on
the Mac; it is not part of the plugin's package and never runs in the app.

## What it does

1. Clones each source at its pinned `commit` into `<out>/.sources/<id>` (an empty commit is
   refused unless `--head`; the hash taken is written into the pack's NOTICE either way).
2. Converts it by its `converter` to items in the item format (`../data/schema/item.schema.json`)
   and the mockup rules (plain HTML, classes, `var(--token)` for every colour, size and font, no
   network loads):
   - `shadcn-theme`, `daisyui-theme`, `radix-scales`: palettes (their variables mapped to
     background, surface, text, muted, border, accent, accent-text, accent-soft, danger, …);
   - `open-props`: a scale; `fonttrio`: type pairs; `fontsource-files`: the woff2 files and
     licence of every family a type pair names, under `fonts/<family>/`;
   - `tailwind-html` (HyperUI): each component's utilities become CSS over the tokens; a component
     with a utility that has no mapping is left out and listed in `report.md`.
   - `rendered-react` (shadcn blocks, Tailark) and `rendered-html` (Tabler) need the source's own
     build first; this version lists them in `report.md` and converts nothing from them.
3. Draws each section's picture through the running app's browser (`cx call browser.open`,
   `browser.screenshot`, `browser.close`), in the graphite palette, the clear-modern pair and the
   cozy scale (skip with `--no-previews`).
4. Writes each item's summary (at most 100 characters), keywords, tags and mood with a frontier CLI
   when one is installed (`claude -p`, else `codex exec`); without one, `report.md` lists every
   item for a person to write (skip with `--no-summaries`).
5. Writes `registry.json`, `NOTICE` (one block per source: attribution, url, commit, licence),
   `report.md`, the archive and `catalog-entry.json` (its name, SHA-256 and size).

## How the owner runs it

```bash
cd plugins/templates/packer
npm install                       # smol-toml, once
# pin each source's commit in sources.toml, read its licence at that commit, set `verified`
node build.mjs --out ~/tmp/templates-pack --version 1.0.0
# read ~/tmp/templates-pack/report.md; fix or accept what it lists
```

Then upload `templates-full-<version>.tar.gz` to a GitHub release and add the entry from
`catalog-entry.json` to the release catalog's `plugins` map under `templates-full`, with the file's
download `url` (one file under `any`). The plugin downloads it on first use, checks size and
SHA-256, and unpacks it into `<home>/templates/full/<version>/`.

Nothing here was run when it was written: every converter's reading of its source's files
(paths, variable names, export shapes) is to be checked on the first build.

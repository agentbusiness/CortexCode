Choosing a style, a section or a starter from the template library instead of inventing one.

- The library holds palettes, type pairs, scales, page sections, pages, starters and backends.
- Each item has a name, a one-line summary and tags. A colour, a font or a space you use comes from an item, never from a new value.

## 1. Find candidates

```bash
cx templates search --kind palette "calm finance dashboard"     # best matches first: name, summary
cx templates search --kind section "pricing with three plans"
cx templates search --kind starter "online shop"
cx templates list --kind scale                                   # every item of a kind
```

Kinds: `palette`, `type-pair`, `scale`, `section`, `page`, `starter`, `backend`.

## 2. Read the one you pick

```bash
cx templates get section-name          # the item: its summary, tokens, and the section's HTML and CSS
cx templates mix palette-name type-name scale-name      # the custom properties of that style
```

## 3. Use it

1. A section's HTML is the structure to keep. Write the real words into the elements marked `data-fill`; keep the classes.
2. A section's CSS uses `var(--token)` only. Put the mix's custom properties in one `:root` rule and keep every value a token.
3. A page item lists its sections in order (`registryDependencies`). Build the page in that order.
4. A starter is made by the person's New project or by the host, never by hand: describe it by its name.
5. When nothing in the list fits, say so and pick the closest; do not write a new palette.

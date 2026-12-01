# Language plugin kit (`cc-lang-kit`)

The shared crate of CortexCode's language plugins (`lang@1`) and skills plugins (`skills@1`).
A language plugin is one `LanguagePack`; `run_pack` serves it over CPP/1 on the category
`lang-<id>`. How to write one: [docs/LANGUAGE-PLUGINS.md](../docs/LANGUAGE-PLUGINS.md).

| Module | What |
|---|---|
| `pack` | the `LanguagePack` trait and its runtime: method routing, extraction batches, skills, the language server's lifecycle, the probe |
| `lsp` | the language-server client (one server per workspace root, diagnostics settling) |
| `install` | toolchains under `$CORTEX_HOME/toolchains/` |
| `skills`, `skills_plugin` | `data/skills` and whole skills plugins |
| `syntax`, `manifest` | tree-sitter and manifest helpers of the extractors |
| `rewrite` | the writing side of `rewrite`: byte-range splices that change one node only (remove, copy and move with the node's own lines), literals for JS, JSX and HTML, inline style declarations, where a component, a class or a custom property is used |
| `markup` | element edits in tree-sitter-html trees: HTML pages and Vue, Svelte and Astro templates (bindings, loops and expressions answered with a reason) |
| `utility` | utility classes (Tailwind v3 and v4): detection, conflict groups (`p-4` replaces `p-2` and clears `px-2`), a CSS value as a class (tokens, then the scales) |

## Methods of `lang@1` a pack serves

| Method | Params | Result | Required |
|---|---|---|---|
| `describe` | — | `Description` (languages, server, verifiers, skills, servers, `rewrite` targets) | yes |
| `extract` | `{files: [{path, text}], root?}` | `{files: [FileFacts]}` | yes |
| `diagnostics` | `{root, paths, wait_ms?}` | `{server, diagnostics, partial}` | yes |
| `definition`, `references` | `{root, path, line, column}` | `{locations}` | yes |
| `hover` | `{root, path, line, column}` | `{text}` | yes |
| `skill` | `{name}` | `{name, text}` | yes |
| `install` | — | `{server, log}` | yes |
| `value_trace` | `{file, line, name, max_steps?}` | `ValueTrace` | when `has_value_trace` |
| `rewrite` | `{root, path, at?: {line, col}, op, tokens?: [{name, value}]}` | `{applied, path, content?, reach?, places?: [{path, line}], reason?, note?}` | when `rewrite_targets` is not empty |

`rewrite`'s `op` is one of `set_text {text}`, `set_style {prop, value}`, `set_attr {name, value |
null}`, `move {before_sibling | after_sibling: {line, col}, into_parent_end: true}`, `remove`,
`duplicate`, `set_class {add, remove}`, `set_var {name, value}`, `set_token {name, value}`. A
consumer sends it to the plugin whose `describe` lists the file and the operation
(`Description::rewrites(path, op)`); the caller saves `content` to `path` (`tools.save` or
`tools.save.many` with author `host`). Reasons: `dynamic_text`, `repeated` (comes with the
template's edit, kept once the person agrees), `computed_class`, `style_in_code`,
`crosses_component`, `not_found`, `unsupported`. Reaches: `element`, `component`, `list`, `rule`,
`token`.

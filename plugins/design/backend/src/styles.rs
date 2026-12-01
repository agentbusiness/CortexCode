//! `design.styles.read`: the project's own look, as design tokens and reusable parts.
//!
//! Tokens are read from the project's files, found through the memory plugin's file list:
//!
//! 1. CSS custom properties (`--name: value`) of every `.css`, `.scss`, `.less` and `.pcss` file.
//!    A property declared for several themes is answered with the default theme's value: a
//!    declaration on the root (`:root`, `html`, `body`, `:host`, a Tailwind v4 `@theme` block)
//!    comes before one of a light theme, that before one inside a component's rule, and that
//!    before one of a dark or named theme or of a media query.
//! 2. Token files: Design Tokens (DTCG) and Style Dictionary JSON (`crate::tokenfiles`).
//! 3. The Tailwind theme of `tailwind.config.*`, parsed by structure and never run.
//! 4. A `DESIGN.md`.
//!
//! Parts are the project's components from the code graph and its component classes
//! (`crate::parts`).
//!
//! The result is kept as records (`crate::store`: a `StyleSet` per project with its `Token` and
//! `Part` nodes; a part's markup is a file). A read answers from the records while the files it
//! was read from are the same ones and none is newer; `refresh` reads the code again. Tokens and
//! parts that a capture or an import put there (`origin`) stay through a refresh and come before
//! a code one of the same name.

use crate::color;
use crate::parts;
use crate::service::Core;
use crate::store::{PartRecord, StyleSetRecord, TokenRecord, origins};
use crate::tokenfiles;
use cc_protocol::contracts::design::{Part, StylesReadParams, StylesReadResult, Token, token_kinds};
use cc_protocol::contracts::now_ms;
use cc_protocol::{RpcError, codes};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// A stylesheet or token file larger than this is a built bundle, not a source of tokens.
const SHEET_BYTES: u64 = 2 << 20;
const SHEETS: &[&str] = &[".css", ".scss", ".less", ".pcss"];
const BUILT: &[&str] = &["node_modules/", "dist/", "build/", "target/", "vendor/", ".next/", "coverage/", "out/", ".svelte-kit/", ".nuxt/", ".output/", ".turbo/", ".cache/"];
const TAILWIND_CONFIGS: &[&str] = &["tailwind.config.js", "tailwind.config.ts", "tailwind.config.cjs", "tailwind.config.mjs"];
/// Tokens and parts that are not read from code come after the code's in the list.
const ADDED_FROM: u32 = 1_000_000;

/// The project's root folder.
pub async fn project_root(core: &Core, project_id: &str) -> Result<String, RpcError> {
    let project = core.frame.call("frame.project.get", json!({ "id": project_id })).await?;
    project.get("root").and_then(Value::as_str).filter(|root| !root.is_empty()).map(str::to_owned).ok_or_else(|| RpcError::internal(format!("frame.project.get gave no root for {project_id}")))
}

/// The project's indexed files, as repository-relative paths.
pub async fn project_files(core: &Core, project_id: &str) -> Result<Vec<String>, RpcError> {
    let listed = core.frame.call("memory.files", json!({ "project_id": project_id })).await.map_err(|error| {
        RpcError::new(codes::UNAVAILABLE, format!("the project's files could not be listed ({}). Open the project so it is indexed, then try again.", error.message))
    })?;
    Ok(listed.get("paths").and_then(Value::as_array).map(|paths| paths.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default())
}

/// Comments as spaces (line breaks kept, so line numbers hold): `/* ... */` everywhere, `// ...`
/// in the preprocessor formats.
pub fn without_comments(css: &str, line_comments: bool) -> String {
    let bytes = css.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    let mut quote: Option<u8> = None;
    while i < bytes.len() {
        let byte = bytes[i];
        if let Some(open) = quote {
            out.push(byte);
            if byte == b'\\' && i + 1 < bytes.len() {
                out.push(bytes[i + 1]);
                i += 2;
                continue;
            }
            if byte == open || byte == b'\n' {
                quote = None;
            }
            i += 1;
        } else if byte == b'"' || byte == b'\'' {
            quote = Some(byte);
            out.push(byte);
            i += 1;
        } else if byte == b'/' && bytes.get(i + 1) == Some(&b'*') {
            i += 2;
            out.extend_from_slice(b"  ");
            while i < bytes.len() && !(bytes[i] == b'*' && bytes.get(i + 1) == Some(&b'/')) {
                out.push(if bytes[i] == b'\n' { b'\n' } else { b' ' });
                i += 1;
            }
            if i < bytes.len() {
                out.extend_from_slice(b"  ");
                i += 2;
            }
        } else if line_comments && byte == b'/' && bytes.get(i + 1) == Some(&b'/') && (i == 0 || bytes[i - 1] != b':') {
            while i < bytes.len() && bytes[i] != b'\n' {
                out.push(b' ');
                i += 1;
            }
        } else {
            out.push(byte);
            i += 1;
        }
    }
    // Only whole comments were replaced, each byte by a space, so the text is still UTF-8.
    String::from_utf8_lossy(&out).into_owned()
}

/// Where a custom property is declared, in the order a declaration is preferred.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Scope {
    /// On the root: the default theme.
    Root,
    /// For a light theme.
    Light,
    /// Inside a component's rule.
    Local,
    /// For a dark or named theme, or inside a media query.
    Variant,
}

/// One rule's or at-rule's opening words (`:root`, `@media (min-width: 40rem)`) as a scope.
fn scope_of(prelude: &str) -> Scope {
    let lower = prelude.trim().to_ascii_lowercase();
    if let Some(rule) = lower.strip_prefix('@') {
        let name: String = rule.chars().take_while(|ch| ch.is_ascii_alphabetic() || *ch == '-').collect();
        return match name.as_str() {
            // A Tailwind v4 theme block declares the theme's own values; a layer or a feature
            // query says nothing about a theme.
            "theme" | "layer" | "supports" | "scope" | "container" => Scope::Root,
            "media" if lower.contains("prefers-color-scheme") && lower.contains("light") => Scope::Light,
            "media" => Scope::Variant,
            _ => Scope::Local,
        };
    }
    // `:root, :host` is the root; `:root.dark` and `[data-theme="dark"]` are themes.
    let themed = |selector: &str| selector.contains("dark") || selector.contains("[data-theme") || selector.contains("[data-mode") || selector.contains("[data-color") || selector.contains(".theme-") || selector.contains("contrast");
    let mut best = Scope::Variant;
    for selector in lower.split(',').map(str::trim) {
        let root_like = selector.starts_with(":root") || selector.starts_with("html") || selector.starts_with("body") || selector.starts_with(":host") || selector == "*" || selector.starts_with(":where(:root");
        let light = selector.contains("light") && (root_like || selector.contains("[data-") || selector.contains(".theme-") || selector == ".light" || selector.ends_with(".light"));
        let scope = if light {
            Scope::Light
        } else if themed(selector) {
            Scope::Variant
        } else if matches!(selector, ":root" | "html" | "body" | ":host" | "*" | ":root:root" | "html:root" | ":where(:root)" | ":where(html)") {
            Scope::Root
        } else if root_like {
            // The root with a condition (`:root[lang="de"]`, `html.compact`): a variant.
            Scope::Variant
        } else {
            Scope::Local
        };
        best = best.min(scope);
    }
    best
}

/// A custom property as a stylesheet declares it.
struct Declared {
    name: String,
    value: String,
    line: usize,
    scope: Scope,
}

/// One statement between `;`, `{` and `}`: a custom property when it starts with `--`.
fn declaration(clean: &str, start: usize, end: usize, stack: &[Scope], out: &mut Vec<Declared>) {
    let statement = &clean[start..end];
    let trimmed = statement.trim_start();
    if !trimmed.starts_with("--") {
        return;
    }
    let Some((name, value)) = trimmed.split_once(':') else { return };
    let name = name.trim();
    if name.len() <= 2 || !name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_') {
        return;
    }
    let value = value.split_whitespace().collect::<Vec<_>>().join(" ");
    let value = value.trim_end_matches("!default").trim().to_owned();
    if value.is_empty() {
        return;
    }
    // A rule inside a theme's rule is the theme's: the least preferred scope around it counts.
    let scope = stack.iter().copied().max().unwrap_or(Scope::Local);
    out.push(Declared { name: name.to_owned(), value, line: tokenfiles::line_of(clean, start + (statement.len() - trimmed.len())), scope });
}

/// Every custom property a stylesheet declares, with the scope each is declared in.
fn custom_properties(css: &str, line_comments: bool) -> Vec<Declared> {
    let clean = without_comments(css, line_comments);
    let bytes = clean.as_bytes();
    let mut out = Vec::new();
    let mut stack: Vec<Scope> = Vec::new();
    let mut start = 0;
    let mut depth = 0usize;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'"' | b'\'' => {
                let quote = bytes[i];
                i += 1;
                while i < bytes.len() && bytes[i] != quote && bytes[i] != b'\n' {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'(' => depth += 1,
            b')' => depth = depth.saturating_sub(1),
            // `#{...}` is a preprocessor's interpolation, part of the statement around it.
            b'#' if bytes.get(i + 1) == Some(&b'{') => {
                while i < bytes.len() && bytes[i] != b'}' {
                    i += 1;
                }
            }
            b';' if depth == 0 => {
                declaration(&clean, start, i, &stack, &mut out);
                start = i + 1;
            }
            b'{' if depth == 0 => {
                stack.push(scope_of(&clean[start..i]));
                start = i + 1;
            }
            b'}' if depth == 0 => {
                declaration(&clean, start, i, &stack, &mut out);
                stack.pop();
                start = i + 1;
            }
            _ => {}
        }
        i += 1;
    }
    out
}

fn is_length(value: &str) -> bool {
    let value = value.trim();
    let number = value.trim_end_matches(|c: char| c.is_ascii_alphabetic() || c == '%');
    !number.is_empty() && number.parse::<f64>().is_ok()
}

/// What a token is for, from its name and value.
pub fn kind_of(name: &str, value: &str) -> &'static str {
    let name = name.to_ascii_lowercase();
    let lower = value.to_ascii_lowercase();
    let has = |words: &[&str]| words.iter().any(|word| name.contains(word));
    let colour_function = ["rgb(", "rgba(", "hsl(", "hsla(", "hwb(", "lab(", "lch(", "oklab(", "oklch(", "color(", "color-mix(", "light-dark("].iter().any(|start| lower.starts_with(start));
    if has(&["shadow", "elevation"]) {
        token_kinds::SHADOW
    } else if color::parse(value).is_some() || colour_function || (lower.starts_with("var(") && has(&["color", "colour", "-bg", "-fg", "background", "foreground", "border", "accent", "surface", "ink"])) {
        token_kinds::COLOR
    } else if has(&["radius", "rounded", "corner"]) {
        token_kinds::RADIUS
    } else if has(&["space", "spacing", "gap", "pad", "margin", "gutter", "inset"]) {
        token_kinds::SPACE
    } else if has(&["font", "family", "typeface"]) && !has(&["size", "weight", "height"]) {
        token_kinds::FONT
    } else if is_length(value) || has(&["size", "width", "height", "leading", "weight"]) {
        token_kinds::SIZE
    } else {
        token_kinds::OTHER
    }
}

/// Custom properties gathered over stylesheets: for each name the most preferred declaration,
/// the first of equals; names in the order they were first seen.
#[derive(Default)]
struct Properties {
    order: Vec<String>,
    best: HashMap<String, (Scope, Token)>,
}

impl Properties {
    fn add(&mut self, path: &str, css: &str) {
        let line_comments = !path.to_ascii_lowercase().ends_with(".css");
        for declared in custom_properties(css, line_comments) {
            let better = match self.best.get(&declared.name) {
                Some((scope, _)) => declared.scope < *scope,
                None => {
                    self.order.push(declared.name.clone());
                    true
                }
            };
            if better {
                let token = Token { kind: kind_of(&declared.name, &declared.value).to_owned(), name: declared.name.clone(), value: declared.value, source: format!("{path}:{}", declared.line) };
                self.best.insert(declared.name, (declared.scope, token));
            }
        }
    }

    fn tokens(mut self) -> Vec<Token> {
        self.order.iter().filter_map(|name| self.best.remove(name)).map(|(_, token)| token).collect()
    }
}

/// The custom properties of one stylesheet as tokens, each with the default theme's value.
pub fn sheet_tokens(path: &str, css: &str) -> Vec<Token> {
    let mut properties = Properties::default();
    properties.add(path, css);
    properties.tokens()
}

fn base_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

fn built(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    BUILT.iter().any(|folder| lower.starts_with(folder) || lower.contains(&format!("/{folder}")))
}

fn is_sheet(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    SHEETS.iter().any(|ending| lower.ends_with(ending)) && !lower.ends_with(".min.css")
}

/// A Design Tokens or Style Dictionary file, by its name or its folder.
fn is_token_file(path: &str) -> bool {
    let lower = path.to_ascii_lowercase();
    let name = base_name(&lower);
    lower.ends_with(".tokens.json")
        || lower.ends_with(".tokens")
        || matches!(name, "tokens.json" | "design-tokens.json" | "design.tokens.json")
        || (lower.ends_with(".json") && (lower.starts_with("tokens/") || lower.contains("/tokens/") || lower.starts_with("design-tokens/") || lower.contains("/design-tokens/")))
}

fn is_design_md(path: &str) -> bool {
    base_name(path).eq_ignore_ascii_case("DESIGN.md")
}

/// The files of the project a read of its styles looks at, sorted.
fn sources_of(files: &[String]) -> Vec<String> {
    let components: HashSet<String> = parts::component_files(files).into_iter().collect();
    let mut sources: Vec<String> = files
        .iter()
        .filter(|path| !built(path))
        .filter(|path| is_sheet(path) || is_token_file(path) || TAILWIND_CONFIGS.contains(&base_name(path)) || is_design_md(path) || components.contains(*path))
        .cloned()
        .collect();
    sources.sort();
    sources.dedup();
    sources
}

fn modified_ms(path: &Path) -> Option<u64> {
    let modified = std::fs::metadata(path).ok()?.modified().ok()?;
    modified.duration_since(std::time::UNIX_EPOCH).ok().map(|since| since.as_millis() as u64)
}

fn read_small(root: &str, path: &str) -> Option<String> {
    let full = Path::new(root).join(path);
    if std::fs::metadata(&full).map(|meta| meta.len() > SHEET_BYTES).unwrap_or(true) {
        return None;
    }
    std::fs::read_to_string(&full).ok()
}

/// Whether the records are older than the project's files: nothing was read yet, the files to
/// read are not the ones that were read, or one of them changed since. When the files cannot
/// be listed, records that exist are answered as they are.
async fn stale(core: &Core, project_id: &str) -> Result<bool, RpcError> {
    let Some(set) = core.store.style_set(project_id).await?.filter(|set| set.read_ms > 0) else { return Ok(true) };
    let (Ok(root), Ok(files)) = (project_root(core, project_id).await, project_files(core, project_id).await) else { return Ok(false) };
    let sources = sources_of(&files);
    if sources != set.sources {
        return Ok(true);
    }
    Ok(sources.iter().any(|path| modified_ms(&Path::new(&root).join(path)).is_some_and(|modified| modified > set.read_ms)))
}

/// Read the project's files for tokens and parts and write them as its records: what the code
/// declares now replaces what it declared before; what a capture or an import added stays.
async fn read_code(core: &Core, project_id: &str) -> Result<(), RpcError> {
    let started = now_ms();
    let root = project_root(core, project_id).await?;
    let files: Vec<String> = project_files(core, project_id).await?.into_iter().filter(|path| !built(path)).collect();
    let sources = sources_of(&files);

    // Tokens: custom properties first, then token files, the Tailwind theme and DESIGN.md; the
    // first declaration of a name stands.
    let mut properties = Properties::default();
    let mut sheets: Vec<(String, String)> = Vec::new();
    let mut from_files: Vec<Token> = Vec::new();
    // The project's own DESIGN.md at its root is read before one further down.
    let mut ordered: Vec<&String> = sources.iter().collect();
    ordered.sort_by(|a, b| a.matches('/').count().cmp(&b.matches('/').count()).then_with(|| a.cmp(b)));
    for path in ordered {
        if is_sheet(path) {
            if let Some(css) = read_small(&root, path) {
                properties.add(path, &css);
                sheets.push((path.clone(), css));
            }
        } else if is_token_file(path) {
            if let Some(text) = read_small(&root, path) {
                from_files.extend(tokenfiles::json_tokens(path, &text));
            }
        } else if TAILWIND_CONFIGS.contains(&base_name(path)) {
            if let Some(text) = read_small(&root, path) {
                from_files.extend(tokenfiles::tailwind_tokens(path, &text));
            }
        } else if is_design_md(path)
            && let Some(text) = read_small(&root, path)
        {
            from_files.extend(tokenfiles::design_md_tokens(path, &text));
        }
    }
    sheets.sort_by(|a, b| a.0.cmp(&b.0));
    let mut tokens = properties.tokens();
    let mut named: HashSet<String> = tokens.iter().map(|token| token.name.clone()).collect();
    for token in from_files {
        if named.insert(token.name.clone()) {
            tokens.push(token);
        }
    }

    // Parts: components of the code graph, then component classes.
    let (mut found, _) = parts::components(core, project_id, &root, &files).await;
    let taken: HashSet<String> = found.iter().map(|part| part.name.clone()).collect();
    found.extend(parts::component_classes(&root, &files, &sheets, &taken));

    let old_tokens = core.store.tokens(project_id).await?;
    let old_parts = core.store.parts(project_id).await?;
    core.store.put_style_set(project_id, Some(&StyleSetRecord { read_ms: started, sources })).await?;

    // What a capture or an import put there stands before a code token or part of its name.
    let kept_tokens: HashSet<&str> = old_tokens.iter().filter(|record| record.origin != origins::CODE).map(|record| record.token.name.as_str()).collect();
    let new_tokens: Vec<TokenRecord> = tokens
        .into_iter()
        .filter(|token| !kept_tokens.contains(token.name.as_str()))
        .enumerate()
        .map(|(position, token)| TokenRecord { token, origin: origins::CODE.to_owned(), position: position as u32 })
        .collect();
    core.store.put_tokens(project_id, &new_tokens).await?;
    let now_named: HashSet<&str> = new_tokens.iter().map(|record| record.token.name.as_str()).collect();
    let gone_tokens: Vec<String> = old_tokens.iter().filter(|record| record.origin == origins::CODE && !now_named.contains(record.token.name.as_str())).map(|record| record.token.name.clone()).collect();

    let kept_parts: HashSet<&str> = old_parts.iter().filter(|record| record.origin != origins::CODE).map(|record| record.part.name.as_str()).collect();
    let mut new_parts: Vec<PartRecord> = Vec::new();
    for part in found.into_iter().filter(|part| !kept_parts.contains(part.name.as_str())) {
        let html_path = match &part.html {
            Some(html) => Some(core.files.write_part(project_id, &part.name, html)?),
            None => None,
        };
        let position = new_parts.len() as u32;
        new_parts.push(PartRecord { part: Part { html: None, ..part }, origin: origins::CODE.to_owned(), position, html_path });
    }
    core.store.put_parts(project_id, &new_parts, started).await?;
    let now_parts: HashMap<&str, Option<&str>> = new_parts.iter().map(|record| (record.part.name.as_str(), record.html_path.as_deref())).collect();
    let mut gone_parts: Vec<PartRecord> = Vec::new();
    let mut gone_files: Vec<String> = Vec::new();
    for record in old_parts.iter().filter(|record| record.origin == origins::CODE) {
        match (now_parts.get(record.part.name.as_str()), &record.html_path) {
            // The part is gone: its record goes, and its markup file with it.
            (None, path) => {
                if let Some(path) = path {
                    let _ = std::fs::remove_file(path);
                }
                gone_parts.push(record.clone());
            }
            // The part stays but has no static form any more: its file goes, and the node that named it.
            (Some(None), Some(path)) => {
                let _ = std::fs::remove_file(path);
                gone_files.push(path.clone());
            }
            _ => {}
        }
    }
    core.store.retire_styles(project_id, &gone_tokens, &gone_parts, "no longer in the project's code").await?;
    core.store.retire_part_files(&gone_files).await
}

/// The project's styles as its records hold them; a part's markup is read from its file.
async fn stored(core: &Core, project_id: &str) -> Result<StylesReadResult, RpcError> {
    let tokens = core.store.tokens(project_id).await?.into_iter().map(|record| record.token).collect();
    let parts = core
        .store
        .parts(project_id)
        .await?
        .into_iter()
        .map(|record| Part { html: record.html_path.as_deref().and_then(|path| std::fs::read_to_string(path).ok()).filter(|html| !html.trim().is_empty()), ..record.part })
        .collect();
    let (mood, template_tags) = from_templates(core, project_id).await;
    Ok(StylesReadResult { tokens, parts, mood, template_tags })
}

/// The moods and tags of the template items the project's look was mixed from
/// (`(:StyleSet)-[:FROM]->(:Template)`, the templates plugin's edge, read with one read-only
/// statement; the moods from `templates.get`). Only live edges: not retired, not put aside by a
/// later style (`current: false`), and of the newest choice (`chosen_ms`, for edges written before
/// `current` was). Empty when the look was not mixed from templates, or the templates plugin is
/// not there.
async fn from_templates(core: &Core, project_id: &str) -> (Vec<String>, Vec<String>) {
    let mut mood: Vec<String> = Vec::new();
    let mut tags: Vec<String> = Vec::new();
    let answer = core
        .frame
        .call(
            "memory.graph.query",
            json!({
                "cypher": "MATCH (s:StyleSet)-[r:FROM]->(t:Template) WHERE s.key = $project AND s.ended_ms IS NULL AND r.ended_ms IS NULL AND (r.current IS NULL OR r.current = true) AND t.ended_ms IS NULL RETURN t.name, t.tags, r.chosen_ms",
                "params": { "project": project_id },
                "limit": 50
            }),
        )
        .await;
    let Ok(answer) = answer else { return (mood, tags) };
    let rows: Vec<Value> = answer.get("rows").and_then(Value::as_array).cloned().unwrap_or_default();
    let newest = rows.iter().filter_map(|row| row.get(2).and_then(Value::as_u64)).max();
    // One choice's edges share one `chosen_ms`; edges written before that each took their own
    // moment, a few milliseconds apart: the newest choice is what is within ten seconds of it.
    let rows = rows.into_iter().filter(|row| match (newest, row.get(2).and_then(Value::as_u64)) {
        (Some(newest), Some(chosen)) => chosen.saturating_add(10_000) >= newest,
        (Some(_), None) => false,
        (None, _) => true,
    });
    let add = |list: &mut Vec<String>, value: &str| {
        let value = value.trim();
        if !value.is_empty() && !list.iter().any(|known| known == value) {
            list.push(value.to_owned());
        }
    };
    for row in rows {
        let Some(name) = row.get(0).and_then(Value::as_str).filter(|name| !name.is_empty()) else { continue };
        for tag in row.get(1).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
            add(&mut tags, tag);
        }
        if let Ok(item) = core.frame.call("templates.get", json!({ "name": name })).await {
            for word in item.get("meta").and_then(|meta| meta.get("mood")).and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str) {
                add(&mut mood, word);
            }
        }
    }
    (mood, tags)
}

pub async fn read(core: &Core, p: StylesReadParams) -> Result<StylesReadResult, RpcError> {
    let project_id = p.project_id.trim();
    if project_id.is_empty() {
        return Err(RpcError::invalid_params("`project_id` is empty. Styles belong to a project."));
    }
    if p.refresh || stale(core, project_id).await? {
        read_code(core, project_id).await?;
    }
    stored(core, project_id).await
}

/// The project's tokens (read from its code when its records are older than its files).
pub async fn tokens(core: &Core, project_id: &str) -> Result<Vec<Token>, RpcError> {
    Ok(read(core, StylesReadParams { project_id: project_id.to_owned(), refresh: false }).await?.tokens)
}

/// Put parts into the project's styles from outside its code (`origin`: a capture, an import).
/// A part of the same name is replaced. Answers the names written.
pub async fn register_parts(core: &Core, project_id: &str, parts: Vec<Part>, origin: &str) -> Result<Vec<String>, RpcError> {
    if parts.is_empty() {
        return Ok(Vec::new());
    }
    core.store.put_style_set(project_id, None).await?;
    let known = core.store.parts(project_id).await?;
    let mut next = known.iter().map(|record| record.position + 1).max().unwrap_or(0).max(ADDED_FROM);
    let mut records = Vec::with_capacity(parts.len());
    let mut names = Vec::with_capacity(parts.len());
    for part in parts {
        let name = part.name.trim().to_owned();
        if name.is_empty() || names.contains(&name) {
            continue;
        }
        let html_path = match part.html.as_deref().filter(|html| !html.trim().is_empty()) {
            Some(html) => Some(core.files.write_part(project_id, &name, html)?),
            None => None,
        };
        // A part that is there keeps its place in the list.
        let position = known.iter().find(|record| record.part.name == name).map(|record| record.position).unwrap_or_else(|| {
            next += 1;
            next - 1
        });
        names.push(name.clone());
        records.push(PartRecord { part: Part { name, source: part.source, html: None }, origin: origin.to_owned(), position, html_path });
    }
    core.store.put_parts(project_id, &records, now_ms()).await?;
    Ok(names)
}

/// Put tokens into the project's styles from outside its code (`origin`: an import). They
/// stand before a code token of the same name. With `replace` they are the whole set of that
/// origin: tokens an earlier import set and this one does not name are retired (a token file
/// sets the project's tokens); without, they are added to it (a design file brings its own
/// variables along). Answers how many were written.
pub async fn set_tokens(core: &Core, project_id: &str, tokens: Vec<Token>, origin: &str, replace: bool) -> Result<u32, RpcError> {
    if tokens.is_empty() {
        return Ok(0);
    }
    core.store.put_style_set(project_id, None).await?;
    let known = core.store.tokens(project_id).await?;
    let mut next = known.iter().map(|record| record.position + 1).max().unwrap_or(0).max(ADDED_FROM);
    let mut seen = HashSet::new();
    let mut records: Vec<TokenRecord> = Vec::with_capacity(tokens.len());
    for token in tokens {
        if token.name.trim().is_empty() || !seen.insert(token.name.clone()) {
            continue;
        }
        // A token that is there keeps its place in the list.
        let position = known.iter().find(|record| record.token.name == token.name).map(|record| record.position).unwrap_or_else(|| {
            next += 1;
            next - 1
        });
        records.push(TokenRecord { token, origin: origin.to_owned(), position });
    }
    core.store.put_tokens(project_id, &records).await?;
    if replace {
        let gone: Vec<String> = known.iter().filter(|record| record.origin == origin && !seen.contains(&record.token.name)).map(|record| record.token.name.clone()).collect();
        core.store.retire_styles(project_id, &gone, &[], "replaced by a newer import").await?;
    }
    Ok(records.len() as u32)
}

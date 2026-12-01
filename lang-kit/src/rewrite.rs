//! Exact edits to source: the shared side of `lang@1`'s `rewrite`.
//!
//! A rewrite changes only the bytes of the node it is about: every edit is a list of byte-range
//! [`Splice`]s applied to the file's text as it is, so formatting, comments and everything else
//! stay byte for byte. What is here is structural and the same for every language: positions,
//! lines and indentation, the splices that remove, copy and move a node with its own lines, the
//! quoting of literals, inline style declarations, and the walk that finds where a component,
//! a class or a custom property is used (how far a change reaches).

use cc_protocol::contracts::lang::{At, Place, RewriteResult, reasons};
use cc_protocol::{RpcError, codes};
use std::path::{Component, Path, PathBuf};

/// The byte offset of a 1-based line and column (columns in characters; 0 is read as 1). The
/// column may point one past the line's last character. None past the end of the file.
pub fn offset_of(text: &str, at: At) -> Option<usize> {
    let line = at.line.max(1) as usize;
    let mut start = 0usize;
    for _ in 1..line {
        start += text[start..].find('\n')? + 1;
    }
    let end = text[start..].find('\n').map(|n| start + n).unwrap_or(text.len());
    let column = at.col.max(1) as usize - 1;
    let row = &text[start..end];
    if column == 0 {
        return Some(start);
    }
    match row.char_indices().nth(column) {
        Some((byte, _)) => Some(start + byte),
        None if row.chars().count() == column => Some(end),
        None => None,
    }
}

/// The 1-based line of a byte offset.
pub fn line_of(text: &str, byte: usize) -> u32 {
    text.as_bytes()[..byte.min(text.len())].iter().filter(|b| **b == b'\n').count() as u32 + 1
}

/// The offset where the line holding `byte` starts.
pub fn line_start(text: &str, byte: usize) -> usize {
    text[..byte.min(text.len())].rfind('\n').map(|n| n + 1).unwrap_or(0)
}

/// The offset of the newline ending the line holding `byte` (the text's end on the last line).
pub fn line_end(text: &str, byte: usize) -> usize {
    let byte = byte.min(text.len());
    text[byte..].find('\n').map(|n| byte + n).unwrap_or(text.len())
}

/// The leading whitespace of the line holding `byte`.
pub fn indent_at(text: &str, byte: usize) -> &str {
    let start = line_start(text, byte);
    let row = &text[start..line_end(text, byte)];
    &row[..row.len() - row.trim_start_matches([' ', '\t']).len()]
}

/// Whether `start..end` has nothing but whitespace before it on its first line and after it on
/// its last line: it stands on lines of its own.
pub fn alone_on_lines(text: &str, start: usize, end: usize) -> bool {
    text[line_start(text, start)..start].trim().is_empty() && text[end..line_end(text, end)].trim().is_empty()
}

/// The whole lines `start..end` stands on, with the newline that ends the last one.
pub fn line_block(text: &str, start: usize, end: usize) -> (usize, usize) {
    let to = line_end(text, end);
    (line_start(text, start), if to < text.len() { to + 1 } else { to })
}

/// Replace `start..end` with `text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Splice {
    pub start: usize,
    pub end: usize,
    pub text: String,
}

impl Splice {
    pub fn new(start: usize, end: usize, text: impl Into<String>) -> Splice {
        Splice { start, end, text: text.into() }
    }

    pub fn insert(at: usize, text: impl Into<String>) -> Splice {
        Splice { start: at, end: at, text: text.into() }
    }

    pub fn delete(start: usize, end: usize) -> Splice {
        Splice { start, end, text: String::new() }
    }
}

/// The text with the splices applied. Splices may not overlap (an insertion may stand at the
/// start or end of a replaced range; insertions go first). None when two overlap or one is out
/// of the text or splits a character.
pub fn apply(text: &str, mut splices: Vec<Splice>) -> Option<String> {
    splices.sort_by(|a, b| a.start.cmp(&b.start).then((a.end > a.start).cmp(&(b.end > b.start))));
    let mut out = String::with_capacity(text.len() + splices.iter().map(|s| s.text.len()).sum::<usize>());
    let mut at = 0usize;
    for splice in &splices {
        if splice.start < at || splice.end < splice.start || splice.end > text.len() || !text.is_char_boundary(splice.start) || !text.is_char_boundary(splice.end) {
            return None;
        }
        out.push_str(&text[at..splice.start]);
        out.push_str(&splice.text);
        at = splice.end;
    }
    out.push_str(&text[at..]);
    Some(out)
}

/// The splice that takes `start..end` away: with its lines when it stands on lines of its own,
/// else with the spaces before it on its line.
pub fn removal(text: &str, start: usize, end: usize) -> Splice {
    if alone_on_lines(text, start, end) {
        let (from, to) = line_block(text, start, end);
        return Splice::delete(from, to);
    }
    let before = &text[line_start(text, start)..start];
    if before.trim().is_empty() {
        // First on its line: the indentation stays, the spaces after the node go with it.
        let after = &text[end..line_end(text, end)];
        let spaces = after.len() - after.trim_start_matches([' ', '\t']).len();
        return Splice::delete(start, end + spaces);
    }
    let spaces = before.len() - before.trim_end_matches([' ', '\t']).len();
    // Keep one space between what stays on both sides.
    let keep_one = spaces > 0 && text[end..].starts_with(|c: char| !c.is_whitespace());
    Splice::delete(start - spaces + usize::from(keep_one), end)
}

/// The splice that puts a copy of `start..end` right after it: on lines of its own, with the
/// same indentation, when the original stands on lines of its own.
pub fn copy_after(text: &str, start: usize, end: usize) -> Splice {
    let copy = &text[start..end];
    if alone_on_lines(text, start, end) {
        let indent = indent_at(text, start);
        return Splice::insert(end, format!("\n{indent}{copy}"));
    }
    Splice::insert(end, copy.to_owned())
}

/// Where a moved node goes, relative to a sibling or its parent's closing tag.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Destination {
    /// Before the node at `start..end`.
    Before(usize, usize),
    /// After the node at `start..end`.
    After(usize, usize),
    /// Before the closing tag at `start..end` (the parent's last child).
    End(usize, usize),
}

/// The splices that move `start..end` to `to` within the same parent. Whole lines move when the
/// node and the place it goes to stand on lines of their own (siblings share their indentation);
/// otherwise the node's bytes move alone. Empty when the node is already there.
pub fn movement(text: &str, start: usize, end: usize, to: Destination) -> Vec<Splice> {
    let node_alone = alone_on_lines(text, start, end);
    let (target_start, target_end) = match to {
        Destination::Before(s, e) | Destination::After(s, e) | Destination::End(s, e) => (s, e),
    };
    let target_alone = match to {
        Destination::End(s, _) => text[line_start(text, s)..s].trim().is_empty(),
        _ => alone_on_lines(text, target_start, target_end),
    };
    if node_alone && target_alone {
        let (from, to_byte) = line_block(text, start, end);
        let at = match to {
            Destination::Before(s, _) | Destination::End(s, _) => line_start(text, s),
            Destination::After(s, e) => line_block(text, s, e).1,
        };
        if at >= from && at <= to_byte {
            return Vec::new();
        }
        let mut block = text[from..to_byte].to_owned();
        if !block.ends_with('\n') {
            block.push('\n');
        }
        return vec![Splice::delete(from, to_byte), Splice::insert(at, block)];
    }
    let at = match to {
        Destination::Before(s, _) | Destination::End(s, _) => s,
        Destination::After(_, e) => e,
    };
    if at >= start && at <= end {
        return Vec::new();
    }
    vec![removal(text, start, end), Splice::insert(at, text[start..end].to_owned())]
}

/// Where an attribute goes at the end of a tag's attributes: after `last` (the end of the last
/// attribute, or of the tag's name), on a line of its own with the last attribute's indentation
/// when the tag puts its attributes on lines of their own.
pub fn attribute_insertion(text: &str, tag_start: usize, last_start: usize, last_end: usize, attribute: &str) -> Splice {
    if line_of(text, last_start) > line_of(text, tag_start) && text[line_start(text, last_start)..last_start].trim().is_empty() {
        let indent = indent_at(text, last_start);
        return Splice::insert(last_end, format!("\n{indent}{attribute}"));
    }
    Splice::insert(last_end, format!(" {attribute}"))
}

// ----- literals -----

/// A JavaScript string literal of `value` in the quotes of `like` (a literal as written: `'x'`,
/// `"x"` or a template without substitutions), escaped for them.
pub fn js_string(like: &str, value: &str) -> String {
    let quote = like.chars().next().filter(|c| matches!(c, '\'' | '"' | '`')).unwrap_or('"');
    let mut out = String::with_capacity(value.len() + 2);
    out.push(quote);
    let mut chars = value.chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '\n' if quote != '`' => out.push_str("\\n"),
            '\r' if quote != '`' => out.push_str("\\r"),
            '$' if quote == '`' && chars.peek() == Some(&'{') => out.push_str("\\$"),
            c if c == quote => {
                out.push('\\');
                out.push(c);
            }
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

/// The inside of a JavaScript string literal for `value` in the quotes of `like` (what goes
/// between the quotes that stay).
pub fn js_string_inner(like: &str, value: &str) -> String {
    let literal = js_string(like, value);
    literal[1..literal.len() - 1].to_owned()
}

/// A JSX attribute value for `value`: JSX strings have no escapes, so the quotes of `like` when
/// the value holds none of them, the other quotes when it holds none of those, else an
/// expression with a string literal.
pub fn jsx_attribute_value(like: &str, value: &str) -> String {
    let first = if like.starts_with('\'') { '\'' } else { '"' };
    let second = if first == '"' { '\'' } else { '"' };
    if !value.contains(first) && !value.contains('\n') {
        return format!("{first}{value}{first}");
    }
    if !value.contains(second) && !value.contains('\n') {
        return format!("{second}{value}{second}");
    }
    format!("{{{}}}", js_string("\"", value))
}

/// Text for HTML or JSX element content: markup characters as character references; `braces`
/// also escapes `{` and `}` (JSX, Svelte, Astro and Vue read them as code).
pub fn markup_text(value: &str, braces: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '{' if braces => out.push_str("&#123;"),
            '}' if braces => out.push_str("&#125;"),
            c => out.push(c),
        }
    }
    out
}

/// An HTML attribute value for `value` in the quotes of `like` (an attribute value as written;
/// an unquoted one gets double quotes).
pub fn html_attribute_value(like: &str, value: &str) -> String {
    let quote = if like.starts_with('\'') { '\'' } else { '"' };
    let mut out = String::with_capacity(value.len() + 2);
    out.push(quote);
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' if quote == '"' => out.push_str("&quot;"),
            '\'' if quote == '\'' => out.push_str("&#39;"),
            c => out.push(c),
        }
    }
    out.push(quote);
    out
}

// ----- CSS declarations -----

/// `backgroundColor` -> `background-color`; a custom property (`--x`) and a kebab name stay.
pub fn kebab(prop: &str) -> String {
    if prop.starts_with("--") {
        return prop.to_owned();
    }
    let mut out = String::with_capacity(prop.len() + 4);
    for ch in prop.chars() {
        if ch.is_ascii_uppercase() {
            out.push('-');
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// `background-color` -> `backgroundColor` (React's style keys); a custom property stays.
pub fn camel(prop: &str) -> String {
    if prop.starts_with("--") {
        return prop.to_owned();
    }
    let mut out = String::with_capacity(prop.len());
    let mut upper = false;
    for ch in prop.chars() {
        if ch == '-' {
            upper = !out.is_empty();
        } else if upper {
            out.push(ch.to_ascii_uppercase());
            upper = false;
        } else {
            out.push(ch);
        }
    }
    out
}

/// One declaration of a declaration list (`color: red; padding: 4px`): byte ranges in the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Declaration {
    /// The property as written, lowercased.
    pub prop: String,
    /// The declaration from its property to the end of its value (no `;`).
    pub start: usize,
    pub end: usize,
    /// The value, without surrounding spaces and without `!important`.
    pub value_start: usize,
    pub value_end: usize,
    /// Where the `;` after it ends (`end` when it has none).
    pub after_semicolon: usize,
}

/// The declarations of a declaration list (an inline `style` attribute, a rule's block inside its
/// braces), split at `;` outside parentheses and quotes.
pub fn declarations(list: &str) -> Vec<Declaration> {
    let mut out = Vec::new();
    let bytes = list.as_bytes();
    let mut depth = 0i32;
    let mut quote: Option<u8> = None;
    let mut start = 0usize;
    let mut i = 0usize;
    let push = |start: usize, end: usize, after: usize, out: &mut Vec<Declaration>| {
        let piece = &list[start..end];
        let Some(colon) = piece.find(':') else { return };
        let lead = piece.len() - piece.trim_start().len();
        let prop = piece[..colon].trim().to_ascii_lowercase();
        if prop.is_empty() {
            return;
        }
        let raw_value = &piece[colon + 1..];
        let value_lead = raw_value.len() - raw_value.trim_start().len();
        let mut value = raw_value.trim();
        if let Some(at) = value.to_ascii_lowercase().rfind("!important") {
            value = value[..at].trim_end();
        }
        let value_start = start + colon + 1 + value_lead;
        let trimmed_end = start + piece.trim_end().len();
        out.push(Declaration { prop, start: start + lead, end: trimmed_end, value_start, value_end: value_start + value.len(), after_semicolon: after });
    };
    while i < bytes.len() {
        let b = bytes[i];
        match quote {
            Some(q) => {
                if b == b'\\' {
                    i += 1;
                } else if b == q {
                    quote = None;
                }
            }
            None => match b {
                b'"' | b'\'' => quote = Some(b),
                b'(' => depth += 1,
                b')' => depth -= 1,
                b';' if depth <= 0 => {
                    push(start, i, i + 1, &mut out);
                    start = i + 1;
                }
                _ => {}
            },
        }
        i += 1;
    }
    if start < list.len() {
        push(start, list.len(), list.len(), &mut out);
    }
    out
}

/// The splices that set `prop` to `value` in a declaration list (an empty value removes it):
/// the value in place when the property is declared (the last declaration of it wins), else a
/// declaration added at the end. The list's own spacing stays.
pub fn set_declaration(list: &str, prop: &str, value: &str) -> Vec<Splice> {
    let prop = kebab(prop).to_ascii_lowercase();
    let found = declarations(list).into_iter().rev().find(|d| d.prop == prop);
    match (found, value.is_empty()) {
        (Some(d), false) => vec![Splice::new(d.value_start, d.value_end, value.to_owned())],
        (Some(d), true) => {
            // The declaration, its `;` and the spaces up to the next one.
            let rest = &list[d.after_semicolon..];
            let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
            let before = &list[..d.start];
            let lead = if d.after_semicolon + spaces >= list.len() { before.len() - before.trim_end_matches([' ', '\t']).len() } else { 0 };
            vec![Splice::delete(d.start - lead, d.after_semicolon + spaces)]
        }
        (None, true) => Vec::new(),
        (None, false) => {
            let trimmed = list.trim_end();
            if trimmed.trim().is_empty() {
                return vec![Splice::new(0, list.len(), format!("{prop}: {value}"))];
            }
            let at = trimmed.len();
            if trimmed.ends_with(';') { vec![Splice::insert(at, format!(" {prop}: {value};"))] } else { vec![Splice::insert(at, format!("; {prop}: {value}"))] }
        }
    }
}

/// A CSS value as compared with another: lowercase, spaces collapsed, none after commas or
/// inside parentheses, short hex colours spelled out, zero lengths as `0`.
pub fn normalize_value(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut space = false;
    for ch in value.trim().chars() {
        if ch.is_whitespace() {
            space = true;
            continue;
        }
        if space && !out.is_empty() && !out.ends_with(['(', ',']) && ch != ')' && ch != ',' {
            out.push(' ');
        }
        space = false;
        out.push(ch.to_ascii_lowercase());
    }
    if let Some(hex) = out.strip_prefix('#')
        && (hex.len() == 3 || hex.len() == 4)
        && hex.chars().all(|c| c.is_ascii_hexdigit())
    {
        return format!("#{}", hex.chars().flat_map(|c| [c, c]).collect::<String>());
    }
    if matches!(out.as_str(), "0px" | "0rem" | "0em" | "0%") {
        return "0".to_owned();
    }
    out
}

// ----- the project -----

/// The file `path` (relative) of the project at `root`, with its text. A path that leaves the
/// root is the caller's mistake.
pub fn read_source(root: &str, path: &str) -> Result<(PathBuf, String), RpcError> {
    let relative = Path::new(path);
    if relative.is_absolute() || relative.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(RpcError::invalid_params(format!("{path}: give the path relative to the project root")));
    }
    let full = Path::new(root).join(relative);
    let text = std::fs::read_to_string(&full).map_err(|error| RpcError::new(codes::NOT_FOUND, format!("{path}: {error}")))?;
    Ok((full, text))
}

/// The file name of a path.
pub fn file_name(path: &str) -> &str {
    path.rsplit('/').next().unwrap_or(path)
}

/// A path's extension, lowercased (`tsx`); empty when it has none.
pub fn extension(path: &str) -> String {
    file_name(path).rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase()).unwrap_or_default()
}

/// A file name without its extension (`Button` of `src/Button.tsx`).
pub fn stem(path: &str) -> &str {
    let name = file_name(path);
    name.split_once('.').map(|(stem, _)| stem).unwrap_or(name)
}

/// Directories a project walk never enters: what is installed, built or a tool's own.
const SKIPPED_DIRS: &[&str] = &["node_modules", "dist", "build", "out", "target", "coverage", "vendor", "bower_components"];

/// Repository-relative paths of the project's files that `accept` takes, sorted: hidden
/// directories (`.git`, `.next`, `.svelte-kit`), installed and built folders and minified files
/// are left out; links to directories are not followed.
pub fn project_files(root: &Path, accept: &dyn Fn(&str) -> bool) -> Vec<String> {
    let mut out = Vec::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else { continue };
            let relative = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if kind.is_dir() {
                if !name.starts_with('.') && !SKIPPED_DIRS.contains(&name.as_str()) {
                    stack.push((entry.path(), relative));
                }
            } else if kind.is_file() && !name.contains(".min.") && accept(&relative) {
                out.push(relative);
            }
        }
    }
    out.sort();
    out
}

fn identifier_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

/// Where `<Name` opens an element in the project's files of `extensions` (a component's uses).
/// `kebab_too`: also `<name-in-kebab>` (Vue templates).
pub fn tag_uses(root: &Path, name: &str, extensions: &[&str], kebab_too: bool) -> Vec<Place> {
    let mut needles = vec![format!("<{name}")];
    if kebab_too {
        // One word in kebab case is an HTML tag (`Button` -> `button`): only names of two words.
        let kebab_name = kebab(name).trim_start_matches('-').to_owned();
        if kebab_name.contains('-') {
            needles.push(format!("<{kebab_name}"));
        }
    }
    let files = project_files(root, &|path| extensions.contains(&extension(path).as_str()));
    let mut out = Vec::new();
    for path in files {
        let Ok(text) = std::fs::read_to_string(root.join(&path)) else { continue };
        for needle in &needles {
            for (at, _) in text.match_indices(needle.as_str()) {
                let next = text[at + needle.len()..].chars().next();
                if next.is_some_and(|c| identifier_char(c) || c == '.' || c == '-' || c == ':') {
                    continue;
                }
                out.push(Place { path: path.clone(), line: line_of(&text, at) });
            }
        }
    }
    out.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    out.dedup();
    out
}

/// Where `var(--name)` reads a custom property in the project's files of `extensions`.
pub fn var_uses(root: &Path, name: &str, extensions: &[&str]) -> Vec<Place> {
    let needle = format!("var({name}");
    let files = project_files(root, &|path| extensions.contains(&extension(path).as_str()));
    let mut out = Vec::new();
    for path in files {
        let Ok(text) = std::fs::read_to_string(root.join(&path)) else { continue };
        for (at, _) in text.match_indices(needle.as_str()) {
            let next = text[at + needle.len()..].chars().next();
            if next.is_some_and(|c| identifier_char(c) || c == '-') {
                continue;
            }
            out.push(Place { path: path.clone(), line: line_of(&text, at) });
        }
    }
    out
}

/// Where a class name stands as a whole word inside a `class` / `className` value in the
/// project's files of `extensions` (the elements a class rule reaches).
pub fn class_uses(root: &Path, class: &str, extensions: &[&str]) -> Vec<Place> {
    let files = project_files(root, &|path| extensions.contains(&extension(path).as_str()));
    let word = |c: char| identifier_char(c) || c == '-' || c == ':' || c == '/';
    let mut out = Vec::new();
    for path in files {
        let Ok(text) = std::fs::read_to_string(root.join(&path)) else { continue };
        for (at, _) in text.match_indices(class) {
            let before = text[..at].chars().next_back();
            let after = text[at + class.len()..].chars().next();
            if before.is_some_and(word) || after.is_some_and(word) {
                continue;
            }
            let row_start = line_start(&text, at);
            if !text[row_start..at].contains("class") {
                continue;
            }
            out.push(Place { path: path.clone(), line: line_of(&text, at) });
        }
    }
    out
}

/// Extensions of files that hold markup or styles (where uses are looked for).
pub const MARKUP_FILES: &[&str] = &["html", "htm", "jsx", "tsx", "js", "ts", "mjs", "vue", "svelte", "astro", "mdx", "css", "scss", "less"];

// ----- one edit -----

/// What an element operation decided: splices of the file's text, or why there are none.
pub type Step = Result<Edit, Refusal>;

/// The splices of one edit, and a sentence for the person when the way it was written matters
/// ("written as an inline style").
#[derive(Debug, Clone, Default)]
pub struct Edit {
    pub splices: Vec<Splice>,
    pub note: Option<String>,
}

impl Edit {
    pub fn of(splices: Vec<Splice>) -> Edit {
        Edit { splices, note: None }
    }

    pub fn noted(mut self, note: impl Into<String>) -> Edit {
        self.note = Some(note.into());
        self
    }
}

/// No edit: a reason ([`reasons`]) and a sentence saying why.
#[derive(Debug, Clone)]
pub struct Refusal {
    pub reason: &'static str,
    pub note: String,
}

pub fn refuse(reason: &'static str, note: impl Into<String>) -> Refusal {
    Refusal { reason, note: note.into() }
}

pub fn unsupported(note: impl Into<String>) -> Refusal {
    refuse(reasons::UNSUPPORTED, note)
}

pub fn not_found(note: impl Into<String>) -> Refusal {
    refuse(reasons::NOT_FOUND, note)
}

impl From<Refusal> for RewriteResult {
    fn from(refusal: Refusal) -> RewriteResult {
        RewriteResult::refused("", refusal.reason, refusal.note)
    }
}

/// The answer for `path`: its new text with the edit's splices, reaching `reach`.
pub fn written(path: &str, text: &str, edit: Edit, reach: &str) -> RewriteResult {
    match apply(text, edit.splices) {
        Some(content) => {
            let mut result = RewriteResult::written(path, content, reach);
            result.note = edit.note;
            result
        }
        None => RewriteResult::refused(path, reasons::UNSUPPORTED, "The change overlaps itself; Cortex will make it."),
    }
}

/// The answer for a refusal about `path`.
pub fn refused(path: &str, refusal: Refusal) -> RewriteResult {
    RewriteResult::refused(path, refusal.reason, refusal.note)
}

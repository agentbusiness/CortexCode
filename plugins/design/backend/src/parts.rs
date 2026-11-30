//! The project's reusable pieces of interface, found in its code:
//!
//! - **Components** of the code graph: the memory plugin lists the project's files
//!   (`memory.files`) and the symbols of each component file (`memory.outline`); a component is an
//!   exported function or class of a `.tsx` / `.jsx` file whose name is capitalised, and a `.vue`
//!   or `.svelte` file is one component named after the file.
//! - **Component classes**: a class a stylesheet of the project declares on its own (`.card { }`)
//!   and three or more markup files use.
//!
//! Each part gets its name, where it is declared (`path:line`) and, when its markup is plain
//! elements, a small static HTML form (`crate::jsx`).

use crate::jsx;
use crate::service::Core;
use crate::styles::without_comments;
use crate::tokenfiles::line_of;
use cc_protocol::contracts::design::Part;
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::path::Path;

/// A source file larger than this is generated, not written.
const FILE_BYTES: u64 = 2 << 20;
/// A class is a component class when at least this many files use it.
const MANY_FILES: usize = 3;

const COMPONENT_FILES: &[&str] = &[".tsx", ".jsx", ".vue", ".svelte"];
const MARKUP_FILES: &[&str] = &[".html", ".htm", ".tsx", ".jsx", ".vue", ".svelte", ".astro", ".erb", ".php", ".hbs", ".ejs", ".twig", ".liquid", ".njk"];
/// Files that show or check components but are not the components themselves.
const BESIDE: &[&str] = &[".test.", ".spec.", ".stories.", ".story.", ".d.ts", "__tests__/", "__mocks__/", "__snapshots__/", ".storybook/"];

fn ends_with_any(path: &str, endings: &[&str]) -> bool {
    let lower = path.to_ascii_lowercase();
    endings.iter().any(|ending| lower.ends_with(ending))
}

/// The project's component files among `files` (already without built and dependency folders).
pub fn component_files(files: &[String]) -> Vec<String> {
    files.iter().filter(|path| ends_with_any(path, COMPONENT_FILES) && !BESIDE.iter().any(|mark| path.contains(mark))).cloned().collect()
}

/// `user-card` -> `UserCard`.
fn pascal(name: &str) -> String {
    let mut out = String::new();
    let mut upper = true;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(if upper { ch.to_ascii_uppercase() } else { ch });
            upper = false;
        } else {
            upper = true;
        }
    }
    out
}

/// A component's name: capitalised, and not a constant written in capitals.
fn component_name(name: &str) -> bool {
    name.starts_with(|ch: char| ch.is_ascii_uppercase()) && name.chars().any(|ch| ch.is_ascii_lowercase()) && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$')
}

/// Whether the file exports `name`: on its declaration, as the default, or in an export list.
fn exported(lines: &[&str], start_line: usize, name: &str) -> bool {
    let word = |line: &str| line.split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '$')).any(|token| token == name);
    if lines.get(start_line.saturating_sub(1)).is_some_and(|line| line.trim_start().starts_with("export")) {
        return true;
    }
    lines.iter().any(|line| {
        let line = line.trim_start();
        (line.starts_with("export default") || line.starts_with("export {") || line.starts_with("module.exports")) && word(line)
    })
}

/// The components of one `.tsx` / `.jsx` file, as the code graph names its symbols.
fn script_components(path: &str, text: &str, symbols: &[Value], seen: &mut HashSet<String>, out: &mut Vec<Part>) {
    let lines: Vec<&str> = text.lines().collect();
    for symbol in symbols {
        let field = |name: &str| symbol.get(name).and_then(Value::as_str).unwrap_or("");
        let (kind, name, qname) = (field("kind"), field("name"), field("qname"));
        let top_level = qname.is_empty() || qname == name;
        if !matches!(kind, "component" | "function" | "class" | "const" | "variable") || !top_level || !component_name(name) {
            continue;
        }
        let line = |key: &str| symbol.get(key).and_then(Value::as_u64).unwrap_or(0) as usize;
        let (start, end) = (line("start_line").max(1), line("end_line").max(line("start_line")).max(1));
        if !exported(&lines, start, name) || seen.contains(name) {
            continue;
        }
        let body = lines.get(start - 1..end.min(lines.len())).map(|body| body.join("\n")).unwrap_or_default();
        // A capitalised constant that is no function is data, not a component.
        if matches!(kind, "const" | "variable") && !body.contains("=>") && !body.contains("function") {
            continue;
        }
        seen.insert(name.to_owned());
        // A class component returns its markup from `render`; the same search finds it.
        out.push(Part { name: name.to_owned(), source: format!("{path}:{start}"), html: jsx::html_of_jsx(&body, name) });
    }
}

/// The project's components. Answers them with the files that were read for them.
pub async fn components(core: &Core, project_id: &str, root: &str, files: &[String]) -> (Vec<Part>, Vec<String>) {
    let mut out = Vec::new();
    let mut seen = HashSet::new();
    let candidates = component_files(files);
    let mut graph_answers = true;
    for path in &candidates {
        let full = Path::new(root).join(path);
        if std::fs::metadata(&full).map(|meta| meta.len() > FILE_BYTES).unwrap_or(true) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&full) else { continue };
        let lower = path.to_ascii_lowercase();
        if lower.ends_with(".vue") || lower.ends_with(".svelte") {
            let file = Path::new(path);
            let stem = file.file_stem().map(|stem| stem.to_string_lossy().into_owned()).unwrap_or_default();
            // `Card/index.vue` is the component `Card`.
            let stem = if stem.eq_ignore_ascii_case("index") || stem.starts_with('+') {
                file.parent().and_then(Path::file_name).map(|name| name.to_string_lossy().into_owned()).unwrap_or(stem)
            } else {
                stem
            };
            let name = pascal(&stem);
            if !component_name(&name) || !seen.insert(name.clone()) {
                continue;
            }
            let html = if lower.ends_with(".vue") { jsx::html_of_vue(&text, &name) } else { jsx::html_of_svelte(&text, &name) };
            out.push(Part { name, source: format!("{path}:1"), html });
            continue;
        }
        if !graph_answers {
            continue;
        }
        match core.frame.call("memory.outline", json!({ "project_id": project_id, "path": path })).await {
            Ok(outline) => {
                let symbols = outline.get("symbols").and_then(Value::as_array).cloned().unwrap_or_default();
                script_components(path, &text, &symbols, &mut seen, &mut out);
            }
            // A file the graph does not hold yet has no symbols to give.
            Err(error) if error.code == cc_protocol::codes::NOT_FOUND || error.code == cc_protocol::codes::INVALID_PARAMS => {}
            Err(error) => {
                tracing::info!("design: the project's components are read without the code graph ({})", error.message);
                graph_answers = false;
            }
        }
    }
    (out, candidates)
}

/// A class a stylesheet declares on its own: its declarations and where.
struct ClassRule {
    source: String,
    declarations: String,
}

fn class_name(selector: &str) -> Option<&str> {
    let name = selector.trim().strip_prefix('.')?;
    let valid = name.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_') && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_');
    valid.then_some(name)
}

/// Every rule of a stylesheet whose selector is one class alone (`.card`, `.card, .panel`), with
/// plain declarations inside. Rules inside `@media`, `@layer` and `@supports` count too.
fn class_rules(path: &str, css: &str, line_comments: bool, out: &mut HashMap<String, ClassRule>) {
    let clean = without_comments(css, line_comments);
    let bytes = clean.as_bytes();
    let mut prelude_start = 0;
    let mut at = 0;
    while at < bytes.len() {
        match bytes[at] {
            b'"' | b'\'' => {
                let quote = bytes[at];
                at += 1;
                while at < bytes.len() && bytes[at] != quote {
                    at += if bytes[at] == b'\\' { 2 } else { 1 };
                }
                at += 1;
            }
            b';' | b'}' => {
                at += 1;
                prelude_start = at;
            }
            b'{' => {
                let prelude = clean[prelude_start..at].trim();
                // A group rule: its inside is read as rules.
                if prelude.starts_with('@') {
                    at += 1;
                    prelude_start = at;
                    continue;
                }
                let Some(close) = clean[at + 1..].find('}').map(|close| at + 1 + close) else { return };
                let block = &clean[at + 1..close];
                // A nested rule inside (SCSS, CSS nesting) is not a plain block: step into it.
                if block.contains('{') {
                    at += 1;
                    prelude_start = at;
                    continue;
                }
                let names: Vec<&str> = prelude.split(',').filter_map(class_name).collect();
                if !names.is_empty() && names.len() == prelude.split(',').count() {
                    let declarations = block.split(';').map(|declaration| declaration.split_whitespace().collect::<Vec<_>>().join(" ")).filter(|declaration| declaration.contains(':')).collect::<Vec<_>>().join("; ");
                    let line = line_of(&clean, prelude_start + (clean[prelude_start..at].len() - clean[prelude_start..at].trim_start().len()));
                    for name in names {
                        out.entry(name.to_owned()).or_insert_with(|| ClassRule { source: format!("{path}:{line}"), declarations: declarations.clone() });
                    }
                }
                at = close + 1;
                prelude_start = at;
            }
            _ => at += 1,
        }
    }
}

/// The class names a markup file uses: the words of every `class`, `className` and `:class`
/// attribute that holds fixed text.
fn used_classes(text: &str) -> HashSet<&str> {
    let bytes = text.as_bytes();
    let mut out = HashSet::new();
    let mut search = 0;
    while let Some(found) = text[search..].find("class") {
        let mut at = search + found + "class".len();
        search = at;
        if text[at..].starts_with("Name") {
            at += 4;
        }
        while bytes.get(at).is_some_and(|byte| *byte == b' ') {
            at += 1;
        }
        if bytes.get(at) != Some(&b'=') {
            continue;
        }
        at += 1;
        while bytes.get(at).is_some_and(|byte| matches!(*byte, b' ' | b'{' | b'(')) {
            at += 1;
        }
        let Some(quote) = bytes.get(at).copied().filter(|byte| matches!(*byte, b'"' | b'\'' | b'`')) else { continue };
        let start = at + 1;
        let Some(end) = text[start..].find(quote as char).map(|end| start + end) else { continue };
        for word in text[start..end].split(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')) {
            if !word.is_empty() {
                out.insert(word);
            }
        }
        search = end;
    }
    out
}

/// What a component class is, from the words of its name: the markup that shows it.
fn class_markup(name: &str, style: &str) -> Option<String> {
    let lower = name.to_ascii_lowercase();
    let words: Vec<&str> = lower.split(['-', '_']).collect();
    let has = |needles: &[&str]| words.iter().any(|word| needles.contains(word));
    let attrs = if style.is_empty() { format!("class=\"{name}\"") } else { format!("class=\"{name}\" style=\"{}\"", crate::html::escape_attr(style)) };
    if has(&["btn", "button"]) {
        Some(format!("<button type=\"button\" {attrs}>Button</button>"))
    } else if has(&["chip", "badge", "tag", "pill", "label"]) {
        Some(format!("<span {attrs}>Label</span>"))
    } else if has(&["card", "panel", "tile"]) {
        Some(format!("<div {attrs}><h3>Title</h3><p>Text</p></div>"))
    } else if has(&["field", "input", "textbox"]) {
        Some(format!("<input type=\"text\" {attrs} placeholder=\"Text\">"))
    } else if has(&["table"]) {
        Some(format!("<table {attrs}><thead><tr><th>Name</th><th>Value</th></tr></thead><tbody><tr><td>First</td><td>1</td></tr><tr><td>Second</td><td>2</td></tr></tbody></table>"))
    } else {
        None
    }
}

/// The project's component classes: declared by one of `sheets` (path and text) and used by
/// [`MANY_FILES`] or more of its markup files. `taken` are names components already have.
pub fn component_classes(root: &str, files: &[String], sheets: &[(String, String)], taken: &HashSet<String>) -> Vec<Part> {
    let mut rules: HashMap<String, ClassRule> = HashMap::new();
    for (path, css) in sheets {
        class_rules(path, css, !path.to_ascii_lowercase().ends_with(".css"), &mut rules);
    }
    if rules.is_empty() {
        return Vec::new();
    }
    let mut uses: HashMap<String, usize> = HashMap::new();
    for path in files.iter().filter(|path| ends_with_any(path, MARKUP_FILES)) {
        let full = Path::new(root).join(path);
        if std::fs::metadata(&full).map(|meta| meta.len() > FILE_BYTES).unwrap_or(true) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&full) else { continue };
        for class in used_classes(&text) {
            if rules.contains_key(class) {
                *uses.entry(class.to_owned()).or_insert(0) += 1;
            }
        }
    }
    let mut out: Vec<Part> = rules
        .into_iter()
        .filter(|(name, _)| uses.get(name).copied().unwrap_or(0) >= MANY_FILES && !taken.contains(name))
        .map(|(name, rule)| Part { html: class_markup(&name, &rule.declarations), name, source: rule.source })
        .collect();
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

//! A component's markup as a small piece of static HTML, when it can be derived from its source
//! without running it: JSX that returns plain elements, a Vue `<template>`, a Svelte file's markup.
//!
//! "Plain" is decided by structure. Every tag is an HTML or SVG element (a component inside makes
//! the form unknown), attributes with fixed text are kept (`className` becomes `class`), event
//! handlers and computed attributes are dropped, a name written into the markup (`{label}`,
//! `{{ title }}`, `{children}`, a `<slot>`) becomes that name as text, and anything that is
//! computed (a call, a condition, a loop) gives no form at all. A form larger than
//! [`MOST_ELEMENTS`] elements is no small part.

use crate::html::{Element, Node, escape_attr, escape_text, is_void_name, serialize};

/// A part's static form holds at most this many elements.
const MOST_ELEMENTS: usize = 40;

const HTML_TAGS: &[&str] = &[
    "a", "abbr", "address", "article", "aside", "audio", "b", "blockquote", "br", "button", "caption", "cite", "code", "col", "colgroup", "dd", "del", "details", "dfn",
    "dialog", "div", "dl", "dt", "em", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5", "h6", "header", "hr", "i", "img", "input",
    "ins", "kbd", "label", "legend", "li", "main", "mark", "menu", "meter", "nav", "ol", "optgroup", "option", "output", "p", "picture", "pre", "progress", "q", "s",
    "samp", "section", "select", "small", "source", "span", "strong", "sub", "summary", "sup", "table", "tbody", "td", "textarea", "tfoot", "th", "thead", "time", "tr",
    "u", "ul", "var", "video", "wbr",
];
const SVG_TAGS: &[&str] = &[
    "svg", "g", "path", "circle", "ellipse", "line", "polygon", "polyline", "rect", "defs", "use", "symbol", "title", "desc", "text", "tspan", "linearGradient",
    "radialGradient", "stop", "clipPath", "mask", "pattern", "marker", "filter", "feGaussianBlur", "feOffset", "feBlend", "feColorMatrix", "feMerge", "feMergeNode",
    "feFlood", "feComposite", "image",
];
/// SVG attributes whose names are written in camelCase in SVG itself.
const SVG_CAMEL: &[&str] = &[
    "viewBox", "preserveAspectRatio", "gradientUnits", "gradientTransform", "patternUnits", "patternTransform", "patternContentUnits", "clipPathUnits",
    "maskUnits", "maskContentUnits", "markerWidth", "markerHeight", "markerUnits", "refX", "refY", "textLength", "lengthAdjust", "stdDeviation", "baseFrequency",
    "numOctaves", "tableValues", "spreadMethod", "startOffset", "pathLength", "primitiveUnits", "filterUnits",
];

fn known_tag(name: &str, in_svg: bool) -> bool {
    HTML_TAGS.contains(&name) || name == "svg" || (in_svg && SVG_TAGS.contains(&name))
}

/// `strokeWidth` -> `stroke-width`.
fn kebab(name: &str) -> String {
    let mut out = String::with_capacity(name.len() + 4);
    for ch in name.chars() {
        if ch.is_ascii_uppercase() {
            out.push('-');
            out.push(ch.to_ascii_lowercase());
        } else {
            out.push(ch);
        }
    }
    out
}

/// `props.buttonLabel` -> `Button label`: a name written into markup, as the text that stands for it.
fn words_of(expression: &str, component: &str) -> Option<String> {
    let expression = expression.trim();
    let plain = !expression.is_empty() && expression.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '.' | '$' | '?'));
    if !plain || expression.starts_with(|ch: char| ch.is_ascii_digit()) {
        return None;
    }
    let last = expression.rsplit('.').next().unwrap_or(expression).trim_end_matches('?');
    let name = if matches!(last, "children" | "props" | "slot" | "$slots" | "default") { component } else { last };
    let mut out = String::new();
    for (at, ch) in name.chars().enumerate() {
        if ch == '_' || ch == '$' {
            if !out.is_empty() && !out.ends_with(' ') {
                out.push(' ');
            }
        } else if ch.is_ascii_uppercase() && at > 0 && !out.ends_with(' ') && !out.is_empty() {
            out.push(' ');
            out.push(ch.to_ascii_lowercase());
        } else if out.is_empty() {
            out.push(ch.to_ascii_uppercase());
        } else {
            out.push(ch);
        }
    }
    let out = out.trim().to_owned();
    (!out.is_empty()).then_some(out)
}

fn count(nodes: &[Node]) -> usize {
    nodes.iter().map(|node| if let Node::Element(element) = node { 1 + count(&element.children) } else { 0 }).sum()
}

fn finish(nodes: Vec<Node>) -> Option<String> {
    let elements = count(&nodes);
    if elements == 0 || elements > MOST_ELEMENTS {
        return None;
    }
    Some(serialize(&nodes).trim().to_owned()).filter(|html| !html.is_empty())
}

// ---- JSX ----

struct Jsx<'a> {
    text: &'a str,
    bytes: &'a [u8],
    at: usize,
    component: &'a str,
}

impl<'a> Jsx<'a> {
    fn peek(&self) -> Option<u8> {
        self.bytes.get(self.at).copied()
    }

    fn skip_space(&mut self) {
        while self.peek().is_some_and(|byte| byte.is_ascii_whitespace()) {
            self.at += 1;
        }
    }

    /// A string literal at the cursor; None for a template that computes.
    fn string(&mut self) -> Option<String> {
        let quote = self.peek()?;
        let start = self.at + 1;
        self.at += 1;
        while let Some(byte) = self.peek() {
            if byte == b'\\' {
                self.at += 2;
                continue;
            }
            if byte == quote {
                let inner = &self.text[start..self.at];
                self.at += 1;
                return (!(quote == b'`' && inner.contains("${"))).then(|| inner.to_owned());
            }
            self.at += 1;
        }
        None
    }

    /// The text between the `{` at the cursor and the `}` that closes it; the cursor ends after it.
    fn braces(&mut self) -> Option<&'a str> {
        let start = self.at + 1;
        let mut depth = 0usize;
        while let Some(byte) = self.peek() {
            match byte {
                b'"' | b'\'' | b'`' => {
                    self.string_any();
                    continue;
                }
                b'{' => depth += 1,
                b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        let inner = &self.text[start..self.at];
                        self.at += 1;
                        return Some(inner);
                    }
                }
                _ => {}
            }
            self.at += 1;
        }
        None
    }

    /// Step over any string literal, a computing template too.
    fn string_any(&mut self) {
        let Some(quote) = self.peek() else { return };
        self.at += 1;
        while let Some(byte) = self.peek() {
            self.at += if byte == b'\\' { 2 } else { 1 };
            if byte == quote {
                return;
            }
        }
    }

    /// An expression in braces as fixed text: a string literal, or a name.
    fn fixed(&self, expression: &str) -> Option<String> {
        let expression = expression.trim();
        let bytes = expression.as_bytes();
        if bytes.len() >= 2 && matches!(bytes[0], b'"' | b'\'' | b'`') && bytes[bytes.len() - 1] == bytes[0] {
            let inner = &expression[1..expression.len() - 1];
            let fixed = !inner.contains(bytes[0] as char) && !(bytes[0] == b'`' && inner.contains("${"));
            return fixed.then(|| inner.to_owned());
        }
        words_of(expression, self.component)
    }

    /// The element at the cursor (`<`); None when it is not plain. A fragment answers its children.
    fn element(&mut self, in_svg: bool) -> Option<Vec<Node>> {
        self.at += 1;
        let start = self.at;
        while self.peek().is_some_and(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'-' | b'_' | b':')) {
            self.at += 1;
        }
        let name = &self.text[start..self.at];
        if name.is_empty() {
            // A fragment: `<> ... </>`.
            self.skip_space();
            if self.peek() != Some(b'>') {
                return None;
            }
            self.at += 1;
            return self.children("", in_svg);
        }
        let svg = in_svg || name == "svg";
        if !known_tag(name, in_svg) {
            return None;
        }
        let mut element = Element::new(name);
        loop {
            self.skip_space();
            match self.peek()? {
                b'/' => {
                    if self.bytes.get(self.at + 1) != Some(&b'>') {
                        return None;
                    }
                    self.at += 2;
                    element.void = is_void_name(name) || svg;
                    return Some(vec![Node::Element(element)]);
                }
                b'>' => {
                    self.at += 1;
                    break;
                }
                // A spread of computed attributes is dropped.
                b'{' => {
                    self.braces()?;
                }
                _ => {
                    let key_start = self.at;
                    while self.peek().is_some_and(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b':')) {
                        self.at += 1;
                    }
                    let key = &self.text[key_start..self.at];
                    if key.is_empty() {
                        return None;
                    }
                    self.skip_space();
                    let value = if self.peek() == Some(b'=') {
                        self.at += 1;
                        self.skip_space();
                        match self.peek()? {
                            b'"' | b'\'' => Some(self.string()),
                            b'{' => {
                                let expression = self.braces()?;
                                // Only a string literal is a fixed attribute; a name is computed.
                                let bytes = expression.trim().as_bytes();
                                let literal = bytes.len() >= 2 && matches!(bytes[0], b'"' | b'\'' | b'`');
                                Some(if literal { self.fixed(expression) } else { None })
                            }
                            _ => return None,
                        }
                    } else {
                        None
                    };
                    let handler = key.len() > 2 && key.starts_with("on") && key.as_bytes()[2].is_ascii_uppercase();
                    if handler || matches!(key, "key" | "ref" | "dangerouslySetInnerHTML" | "style" | "suppressHydrationWarning") {
                        continue;
                    }
                    let written = match key {
                        "className" => "class".to_owned(),
                        "htmlFor" => "for".to_owned(),
                        "tabIndex" => "tabindex".to_owned(),
                        "readOnly" => "readonly".to_owned(),
                        "autoFocus" => "autofocus".to_owned(),
                        "xlinkHref" => "href".to_owned(),
                        key if svg && !SVG_CAMEL.contains(&key) && key.chars().any(|ch| ch.is_ascii_uppercase()) => kebab(key),
                        key if svg => key.to_owned(),
                        key => key.to_ascii_lowercase(),
                    };
                    match value {
                        // No value: a flag.
                        None => element.attrs.push((written, None)),
                        Some(Some(text)) => element.attrs.push((written, Some(escape_attr(&text)))),
                        // A computed value: the attribute is left out.
                        Some(None) => {}
                    }
                }
            }
        }
        if is_void_name(name) {
            element.void = true;
            return Some(vec![Node::Element(element)]);
        }
        element.children = self.children(name, svg)?;
        Some(vec![Node::Element(element)])
    }

    /// Children up to the end tag of `name` (`</name>`, or `</>` for a fragment).
    fn children(&mut self, name: &str, in_svg: bool) -> Option<Vec<Node>> {
        let mut out: Vec<Node> = Vec::new();
        let mut text = String::new();
        // JSX drops the white space around line breaks and joins words with one space.
        let flush = |text: &mut String, out: &mut Vec<Node>| {
            let has_break = text.contains('\n');
            let joined = text.split_whitespace().collect::<Vec<_>>().join(" ");
            if !joined.is_empty() {
                let lead = if !has_break && text.starts_with(char::is_whitespace) { " " } else { "" };
                let trail = if !has_break && text.ends_with(char::is_whitespace) { " " } else { "" };
                out.push(Node::Text(escape_text(&format!("{lead}{joined}{trail}"))));
            }
            text.clear();
        };
        loop {
            match self.peek()? {
                b'<' if self.bytes.get(self.at + 1) == Some(&b'/') => {
                    flush(&mut text, &mut out);
                    self.at += 2;
                    let start = self.at;
                    while self.peek().is_some_and(|byte| byte != b'>') {
                        self.at += 1;
                    }
                    let closed = self.text[start..self.at].trim();
                    self.at += 1;
                    return (closed == name).then_some(out);
                }
                b'<' => {
                    flush(&mut text, &mut out);
                    out.extend(self.element(in_svg)?);
                }
                b'{' => {
                    let expression = self.braces()?.trim();
                    // A comment in braces is nothing.
                    if expression.is_empty() || (expression.starts_with("/*") && expression.ends_with("*/")) {
                        continue;
                    }
                    text.push_str(&self.fixed(expression)?);
                }
                _ => {
                    let start = self.at;
                    while self.peek().is_some_and(|byte| byte != b'<' && byte != b'{') {
                        self.at += 1;
                    }
                    text.push_str(&self.text[start..self.at]);
                }
            }
        }
    }
}

/// Where the markup a component returns starts (its `<`): after `return` or `=>`, with or
/// without a parenthesis.
fn returned_markup(source: &str) -> Option<usize> {
    let bytes = source.as_bytes();
    let mut search = 0;
    while search < bytes.len() {
        let after_return = source[search..].find("return").map(|at| search + at + "return".len());
        let after_arrow = source[search..].find("=>").map(|at| search + at + 2);
        let next = match (after_return, after_arrow) {
            (Some(a), Some(b)) => a.min(b),
            (Some(a), None) => a,
            (None, Some(b)) => b,
            (None, None) => return None,
        };
        let mut at = next;
        while bytes.get(at).is_some_and(|byte| byte.is_ascii_whitespace() || *byte == b'(') {
            at += 1;
        }
        // `<` then a tag name or `>`: markup, not a comparison or a type argument.
        if bytes.get(at) == Some(&b'<') && bytes.get(at + 1).is_some_and(|byte| byte.is_ascii_alphabetic() || *byte == b'>') {
            return Some(at);
        }
        search = next;
    }
    None
}

/// The static form of what a JSX component returns; None when it is not plain elements.
/// `component` is its name, which stands in for its children.
pub fn html_of_jsx(source: &str, component: &str) -> Option<String> {
    let start = returned_markup(source)?;
    let mut jsx = Jsx { text: source, bytes: source.as_bytes(), at: start, component };
    finish(jsx.element(false)?)
}

// ---- Vue and Svelte ----

/// `{{ name }}` (Vue) or `{name}` (Svelte) in a text as the name's words; None when one computes.
fn fill_names(text: &str, open: &str, close: &str, component: &str) -> Option<String> {
    let mut out = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(open) {
        out.push_str(&rest[..at]);
        let end = rest[at + open.len()..].find(close)?;
        out.push_str(&escape_text(&words_of(&rest[at + open.len()..at + open.len() + end], component)?));
        rest = &rest[at + open.len() + end + close.len()..];
    }
    out.push_str(rest);
    Some(out)
}

/// Markup of a template as static nodes; None when it is not plain.
fn template_nodes(nodes: Vec<Node>, vue: bool, in_svg: bool, component: &str) -> Option<Vec<Node>> {
    let mut out = Vec::new();
    for node in nodes {
        match node {
            Node::Text(text) => {
                let (open, close) = if vue { ("{{", "}}") } else { ("{", "}") };
                out.push(Node::Text(fill_names(&text, open, close, component)?));
            }
            Node::Element(mut element) => {
                let name = element.name.clone();
                if name == "slot" {
                    out.push(Node::Text(escape_text(&words_of("children", component)?)));
                    continue;
                }
                if matches!(name.as_str(), "script" | "style") {
                    continue;
                }
                let svg = in_svg || name == "svg";
                if !known_tag(&name, in_svg) {
                    return None;
                }
                // A loop repeats an unknown number of times: no fixed form.
                if element.attrs.iter().any(|(key, _)| key == "v-for") {
                    return None;
                }
                element.attrs.retain(|(key, value)| {
                    let computed = key.starts_with("v-") || key.starts_with([':', '@', '#']) || key.contains(':') && !key.starts_with("xlink:") && !key.starts_with("xml:");
                    let braced = value.as_deref().is_some_and(|value| value.contains('{'));
                    !computed && !braced && !key.starts_with('{') && !key.starts_with("on")
                });
                element.children = template_nodes(std::mem::take(&mut element.children), vue, svg, component)?;
                out.push(Node::Element(element));
            }
            // Comments and declarations are not part of the form.
            _ => {}
        }
    }
    Some(out)
}

/// A capitalised tag (`<UserCard`) is a component: the markup is not plain elements.
fn names_component(markup: &str) -> bool {
    markup.as_bytes().windows(2).any(|pair| pair[0] == b'<' && pair[1].is_ascii_uppercase())
}

/// The static form of a Vue file's `<template>`.
pub fn html_of_vue(source: &str, component: &str) -> Option<String> {
    let open = source.find("<template")?;
    let start = open + source[open..].find('>')? + 1;
    let end = source.rfind("</template>").filter(|end| *end > start)?;
    let markup = &source[start..end];
    if names_component(markup) {
        return None;
    }
    finish(template_nodes(crate::html::parse(markup.trim()), true, false, component)?)
}

/// `source` without its `<script>` and `<style>` blocks.
fn markup_only(source: &str) -> String {
    let mut out = String::with_capacity(source.len());
    let mut rest = source;
    loop {
        let next = ["<script", "<style"].iter().filter_map(|open| rest.find(open).map(|at| (at, *open))).min();
        let Some((at, open)) = next else { break };
        out.push_str(&rest[..at]);
        let close = if open == "<script" { "</script>" } else { "</style>" };
        match rest[at..].find(close) {
            Some(end) => rest = &rest[at + end + close.len()..],
            None => {
                rest = "";
                break;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The static form of a Svelte file's markup (what is outside `<script>` and `<style>`).
pub fn html_of_svelte(source: &str, component: &str) -> Option<String> {
    let markup = markup_only(source);
    // A block (`{#if}`, `{#each}`, `{@html}`) computes what is shown.
    if names_component(&markup) || markup.contains("{#") || markup.contains("{@") {
        return None;
    }
    finish(template_nodes(crate::html::parse(markup.trim()), false, false, component)?)
}

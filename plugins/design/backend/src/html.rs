//! A screen's markup as a tree: a small HTML tokenizer and serializer of this plugin's own, the
//! part ids (`data-cx`) and every [`Op`] of the contract.
//!
//! - Text and attribute values are kept as written (entities are not decoded), so a screen that is
//!   read and written back is the same text apart from the stamped ids.
//! - A stored screen always has a `<body>`: a fragment is wrapped in one, so every screen has one
//!   root part (custom properties are set on it, boxes are measured from it).
//! - Elements that draw nothing (`html`, `head`, `meta`, `title`, `link`, `script`, `style`, `base`,
//!   `noscript`, `template`) carry no part id.

use cc_protocol::contracts::design::{Op, PART_ATTR};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq)]
pub enum Node {
    Element(Element),
    /// As written, entities not decoded.
    Text(String),
    /// Without `<!--` and `-->`.
    Comment(String),
    /// A doctype, CDATA section or processing instruction, without its `<` and `>`.
    Declaration(String),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct Element {
    /// Lowercase in HTML; as written inside `<svg>` and `<math>`.
    pub name: String,
    /// Values as written between their quotes; `None`: an attribute without a value.
    pub attrs: Vec<(String, Option<String>)>,
    pub children: Vec<Node>,
    /// Written without an end tag (`<br>`, `<path ... />`).
    pub void: bool,
}

const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];
const RAW_TEXT: &[&str] = &["script", "style", "textarea", "title"];
/// Elements that carry no part id.
const UNSTAMPED: &[&str] = &["html", "head", "meta", "title", "link", "script", "style", "base", "noscript", "template"];
/// Elements whose inside is not looked at for parts.
const OPAQUE: &[&str] = &["head", "script", "style", "noscript", "template", "title", "textarea"];
/// Inline elements a `<p>` stays open through.
const INLINE: &[&str] = &["a", "abbr", "b", "code", "em", "font", "i", "kbd", "label", "mark", "s", "small", "span", "strong", "sub", "sup", "u"];
/// Elements whose start closes an open `<p>`.
const CLOSES_P: &[&str] = &[
    "address", "article", "aside", "blockquote", "details", "div", "dl", "fieldset", "figcaption", "figure", "footer", "form", "h1", "h2", "h3", "h4", "h5",
    "h6", "header", "hr", "main", "menu", "nav", "ol", "p", "pre", "section", "table", "ul",
];

/// An HTML element that never has an end tag (`br`, `img`, `input`, ...).
pub fn is_void_name(name: &str) -> bool {
    VOID.contains(&name)
}

impl Element {
    pub fn new(name: &str) -> Self {
        Self { name: name.to_owned(), ..Self::default() }
    }

    /// An attribute's value as written (`""` for one without a value).
    pub fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(key, _)| key.eq_ignore_ascii_case(name)).map(|(_, value)| value.as_deref().unwrap_or(""))
    }

    /// Set an attribute to a value as it is written in markup (already escaped), or remove it.
    pub fn set_raw(&mut self, name: &str, value: Option<String>) {
        match value {
            None => self.attrs.retain(|(key, _)| !key.eq_ignore_ascii_case(name)),
            Some(value) => match self.attrs.iter_mut().find(|(key, _)| key.eq_ignore_ascii_case(name)) {
                Some(slot) => slot.1 = Some(value),
                None => self.attrs.push((name.to_owned(), Some(value))),
            },
        }
    }

    /// Set an attribute to plain text.
    pub fn set_text_attr(&mut self, name: &str, text: &str) {
        self.set_raw(name, Some(escape_attr(text)));
    }

    /// The part id.
    pub fn part(&self) -> Option<&str> {
        self.attr(PART_ATTR).filter(|id| !id.is_empty())
    }

    /// The inline style's declarations, in order.
    pub fn style(&self) -> Vec<(String, String)> {
        parse_style(&decode(self.attr("style").unwrap_or("")))
    }

    pub fn set_style(&mut self, declarations: &[(String, String)]) {
        if declarations.is_empty() {
            self.set_raw("style", None);
        } else {
            self.set_text_attr("style", &write_style(declarations));
        }
    }

    /// The element's text: its text nodes, entities decoded, white space collapsed.
    pub fn text(&self) -> String {
        let mut raw = String::new();
        collect_text(self, &mut raw);
        collapse(&decode(&raw))
    }

    fn element_children(&self) -> usize {
        self.children.iter().filter(|child| matches!(child, Node::Element(_))).count()
    }
}

fn collect_text(element: &Element, out: &mut String) {
    if matches!(element.name.as_str(), "script" | "style" | "template") {
        return;
    }
    for child in &element.children {
        match child {
            Node::Text(text) => out.push_str(text),
            Node::Element(inner) => {
                out.push(' ');
                collect_text(inner, out);
                out.push(' ');
            }
            _ => {}
        }
    }
}

/// What a person calls an element: its label (`aria-label`, `alt`, `title`, `placeholder`), else
/// its own text when that is short, else its tag.
pub fn label(element: &Element) -> String {
    for name in ["aria-label", "alt", "title", "placeholder"] {
        if let Some(value) = element.attr(name).map(|value| collapse(&decode(value))).filter(|value| !value.is_empty()) {
            return value;
        }
    }
    let text = element.text();
    if !text.is_empty() && text.chars().count() <= 60 { text } else { element.name.to_ascii_lowercase() }
}

/// White space runs as one space, none at the ends.
pub fn collapse(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

// ---- entities ----

fn entity(name: &str) -> Option<char> {
    Some(match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        "copy" => '\u{a9}',
        "reg" => '\u{ae}',
        "trade" => '\u{2122}',
        "hellip" => '\u{2026}',
        "mdash" => '\u{2014}',
        "ndash" => '\u{2013}',
        "larr" => '\u{2190}',
        "rarr" => '\u{2192}',
        "uarr" => '\u{2191}',
        "darr" => '\u{2193}',
        "times" => '\u{d7}',
        "middot" => '\u{b7}',
        "bull" => '\u{2022}',
        "laquo" => '\u{ab}',
        "raquo" => '\u{bb}',
        "deg" => '\u{b0}',
        "check" => '\u{2713}',
        _ => {
            let code = if let Some(hex) = name.strip_prefix("#x").or_else(|| name.strip_prefix("#X")) {
                u32::from_str_radix(hex, 16).ok()?
            } else {
                name.strip_prefix('#')?.parse::<u32>().ok()?
            };
            char::from_u32(code)?
        }
    })
}

/// Text with its character references decoded (the common named ones and every numeric one; an
/// unknown reference stays as written).
pub fn decode(text: &str) -> String {
    if !text.contains('&') {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        let tail = &rest[at..];
        let end = tail[1..].find(|c: char| !(c.is_ascii_alphanumeric() || c == '#')).map(|e| e + 1);
        let decoded = match end {
            Some(end) if tail.as_bytes()[end] == b';' => entity(&tail[1..end]).map(|ch| (ch, end + 1)),
            _ => None,
        };
        match decoded {
            Some((ch, used)) => {
                out.push(ch);
                rest = &tail[used..];
            }
            None => {
                out.push('&');
                rest = &tail[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

/// Plain text as an element's text.
pub fn escape_text(text: &str) -> String {
    text.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Plain text as a double-quoted attribute value.
pub fn escape_attr(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;")
}

// ---- inline styles ----

/// Split at `separator` outside quotes and parentheses.
fn split_top(text: &str, separator: char) -> Vec<&str> {
    let mut parts = Vec::new();
    let mut depth = 0usize;
    let mut quote: Option<char> = None;
    let mut start = 0;
    let mut escaped = false;
    for (at, ch) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match quote {
            Some(open) => {
                if ch == '\\' {
                    escaped = true;
                } else if ch == open {
                    quote = None;
                }
            }
            None => {
                if ch == '"' || ch == '\'' {
                    quote = Some(ch);
                } else if ch == '(' {
                    depth += 1;
                } else if ch == ')' {
                    depth = depth.saturating_sub(1);
                } else if ch == separator && depth == 0 {
                    parts.push(&text[start..at]);
                    start = at + ch.len_utf8();
                }
            }
        }
    }
    parts.push(&text[start..]);
    parts
}

/// `a: b; c: d` as declarations, in order.
pub fn parse_style(style: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for declaration in split_top(style, ';') {
        let Some((name, value)) = declaration.split_once(':') else { continue };
        let (name, value) = (name.trim(), value.trim());
        if !name.is_empty() && !value.is_empty() {
            out.push((name.to_owned(), value.to_owned()));
        }
    }
    out
}

pub fn write_style(declarations: &[(String, String)]) -> String {
    declarations.iter().map(|(name, value)| format!("{name}: {value}")).collect::<Vec<_>>().join("; ")
}

fn valid_property(name: &str) -> bool {
    !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A value that stays one declaration: no `;` outside quotes and parentheses, no braces or tags.
fn valid_value(value: &str) -> bool {
    split_top(value, ';').len() == 1 && !value.contains(['{', '}', '<', '>'])
}

/// Set (or with an empty value remove) one declaration, keeping the others in their order.
fn set_declaration(declarations: &mut Vec<(String, String)>, name: &str, value: &str) {
    let value = value.trim();
    if value.is_empty() {
        declarations.retain(|(key, _)| key != name);
        return;
    }
    match declarations.iter_mut().find(|(key, _)| key == name) {
        Some(slot) => slot.1 = value.to_owned(),
        None => declarations.push((name.to_owned(), value.to_owned())),
    }
}

// ---- parsing ----

#[derive(Default)]
struct Builder {
    roots: Vec<Node>,
    stack: Vec<Element>,
}

impl Builder {
    fn push(&mut self, node: Node) {
        match self.stack.last_mut() {
            Some(top) => top.children.push(node),
            None => self.roots.push(node),
        }
    }

    /// Inside `<svg>` or `<math>` (names keep their case, `/>` closes), unless a
    /// `<foreignObject>` nearer than that holds HTML again.
    fn foreign(&self) -> bool {
        for open in self.stack.iter().rev() {
            if open.name.eq_ignore_ascii_case("foreignobject") {
                return false;
            }
            if open.name == "svg" || open.name == "math" {
                return true;
            }
        }
        false
    }

    fn close_top(&mut self) {
        if let Some(element) = self.stack.pop() {
            self.push(Node::Element(element));
        }
    }

    /// An end tag: close up to the nearest open element of that name; none open: ignored.
    fn close(&mut self, name: &str) {
        if let Some(at) = self.stack.iter().rposition(|open| open.name.eq_ignore_ascii_case(name)) {
            while self.stack.len() > at {
                self.close_top();
            }
        }
    }

    /// Close the nearest open element named in `targets`, unless one named in `walls` is nearer.
    fn close_within(&mut self, targets: &[&str], walls: &[&str]) {
        for at in (0..self.stack.len()).rev() {
            let name = self.stack[at].name.as_str();
            if targets.contains(&name) {
                while self.stack.len() > at {
                    self.close_top();
                }
                return;
            }
            if walls.contains(&name) {
                return;
            }
        }
    }

    /// The end tags HTML leaves out: what the start of `name` closes.
    fn auto_close(&mut self, name: &str) {
        if self.foreign() {
            return;
        }
        match name {
            "li" => self.close_within(&["li"], &["ul", "ol", "menu"]),
            "dt" | "dd" => self.close_within(&["dt", "dd"], &["dl"]),
            "option" => self.close_within(&["option"], &["select", "datalist", "optgroup"]),
            "optgroup" => self.close_within(&["optgroup"], &["select"]),
            "tr" => self.close_within(&["tr"], &["table", "thead", "tbody", "tfoot"]),
            "td" | "th" => self.close_within(&["td", "th"], &["tr", "table"]),
            "thead" | "tbody" | "tfoot" => self.close_within(&["thead", "tbody", "tfoot"], &["table"]),
            _ => {}
        }
        if CLOSES_P.contains(&name) {
            for at in (0..self.stack.len()).rev() {
                let open = self.stack[at].name.as_str();
                if open == "p" {
                    while self.stack.len() > at {
                        self.close_top();
                    }
                    break;
                }
                if !INLINE.contains(&open) {
                    break;
                }
            }
        }
    }

    fn finish(mut self) -> Vec<Node> {
        while !self.stack.is_empty() {
            self.close_top();
        }
        self.roots
    }
}

/// A start tag read from `input[at..]` (`at` is its `<`): the name and attributes as written,
/// whether it ends with `/>`, and where the text after it starts.
fn read_tag(input: &str, at: usize) -> (String, Vec<(String, Option<String>)>, bool, usize) {
    let bytes = input.as_bytes();
    let mut i = at + 1;
    let start = i;
    while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' && bytes[i] != b'/' {
        i += 1;
    }
    let name = input[start..i].to_owned();
    let mut attrs = Vec::new();
    let mut self_closing = false;
    loop {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        if bytes[i] == b'>' {
            i += 1;
            break;
        }
        if bytes[i] == b'/' {
            if bytes.get(i + 1) == Some(&b'>') {
                self_closing = true;
                i += 2;
                break;
            }
            i += 1;
            continue;
        }
        let key_start = i;
        while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'=' && bytes[i] != b'>' && !(bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'>')) {
            i += 1;
        }
        let key = input[key_start..i].to_owned();
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        let mut value = None;
        if i < bytes.len() && bytes[i] == b'=' {
            i += 1;
            while i < bytes.len() && bytes[i].is_ascii_whitespace() {
                i += 1;
            }
            if i < bytes.len() && (bytes[i] == b'"' || bytes[i] == b'\'') {
                let quote = bytes[i];
                i += 1;
                let value_start = i;
                while i < bytes.len() && bytes[i] != quote {
                    i += 1;
                }
                value = Some(input[value_start..i].to_owned());
                if i < bytes.len() {
                    i += 1;
                }
            } else {
                let value_start = i;
                while i < bytes.len() && !bytes[i].is_ascii_whitespace() && bytes[i] != b'>' {
                    i += 1;
                }
                value = Some(input[value_start..i].to_owned());
            }
        }
        if !key.is_empty() {
            attrs.push((key, value));
        } else if value.is_none() && i < bytes.len() && bytes[i] != b'>' {
            // A stray character that is no attribute (`=` alone): step over it.
            i += 1;
        }
    }
    (name, attrs, self_closing, i)
}

/// Where `</name` starts in `input[from..]`, whatever its case.
fn find_end_tag(input: &str, from: usize, name: &str) -> Option<usize> {
    let bytes = input.as_bytes();
    let name = name.as_bytes();
    let mut i = from;
    while i + 2 + name.len() <= bytes.len() {
        if bytes[i] == b'<' && bytes[i + 1] == b'/' && bytes[i + 2..i + 2 + name.len()].eq_ignore_ascii_case(name) {
            let after = bytes.get(i + 2 + name.len()).copied();
            if after.is_none() || after == Some(b'>') || after.is_some_and(|b| b.is_ascii_whitespace()) || after == Some(b'/') {
                return Some(i);
            }
        }
        i += 1;
    }
    None
}

/// Markup as nodes. Never fails: what is not markup is text.
pub fn parse(input: &str) -> Vec<Node> {
    let bytes = input.as_bytes();
    let mut builder = Builder::default();
    let mut i = 0;
    let mut text_start = 0;
    while i < bytes.len() {
        if bytes[i] != b'<' {
            i += 1;
            continue;
        }
        let rest = &input[i..];
        let next = bytes.get(i + 1).copied();
        let markup = rest.starts_with("<!--")
            || next == Some(b'!')
            || next == Some(b'?')
            || next.is_some_and(|b| b.is_ascii_alphabetic())
            || (next == Some(b'/') && bytes.get(i + 2).is_some_and(|b| b.is_ascii_alphabetic()));
        if !markup {
            i += 1;
            continue;
        }
        if text_start < i {
            builder.push(Node::Text(input[text_start..i].to_owned()));
        }
        if rest.starts_with("<!--") {
            let (comment, after) = match rest[4..].find("-->") {
                Some(end) => (&rest[4..4 + end], i + 4 + end + 3),
                None => (&rest[4..], bytes.len()),
            };
            builder.push(Node::Comment(comment.to_owned()));
            i = after;
        } else if next == Some(b'!') || next == Some(b'?') {
            let end = if rest.starts_with("<![CDATA[") { rest.find("]]>").map(|end| end + 2) } else { rest.find('>') };
            let (content, after) = match end {
                Some(end) => (&rest[1..end], i + end + 1),
                None => (&rest[1..], bytes.len()),
            };
            builder.push(Node::Declaration(content.to_owned()));
            i = after;
        } else if next == Some(b'/') {
            let (name, after) = match rest.find('>') {
                Some(end) => (&rest[2..end], i + end + 1),
                None => (&rest[2..], bytes.len()),
            };
            let name = name.split_whitespace().next().unwrap_or("");
            builder.close(name);
            i = after;
        } else {
            let (raw_name, raw_attrs, self_closing, after) = read_tag(input, i);
            let lower = raw_name.to_ascii_lowercase();
            let inside_foreign = builder.foreign();
            let foreign = inside_foreign || lower == "svg" || lower == "math";
            let name = if inside_foreign { raw_name } else { lower.clone() };
            let attrs = raw_attrs.into_iter().map(|(key, value)| (if foreign { key } else { key.to_ascii_lowercase() }, value)).collect();
            let mut element = Element { name, attrs, children: Vec::new(), void: false };
            i = after;
            if !inside_foreign {
                builder.auto_close(&lower);
            }
            if (!inside_foreign && is_void_name(&lower)) || (foreign && self_closing) {
                element.void = true;
                builder.push(Node::Element(element));
            } else if RAW_TEXT.contains(&lower.as_str()) {
                let (content, next_at) = match find_end_tag(input, i, &lower) {
                    Some(end) => (&input[i..end], input[end..].find('>').map(|close| end + close + 1).unwrap_or(bytes.len())),
                    None => (&input[i..], bytes.len()),
                };
                if !content.is_empty() {
                    element.children.push(Node::Text(content.to_owned()));
                }
                builder.push(Node::Element(element));
                i = next_at;
            } else {
                builder.stack.push(element);
            }
        }
        text_start = i;
    }
    if text_start < bytes.len() {
        builder.push(Node::Text(input[text_start..].to_owned()));
    }
    builder.finish()
}

// ---- writing ----

fn write_open(out: &mut String, element: &Element) {
    out.push('<');
    out.push_str(&element.name);
    for (key, value) in &element.attrs {
        out.push(' ');
        out.push_str(key);
        if let Some(value) = value {
            out.push_str("=\"");
            if value.contains('"') {
                out.push_str(&value.replace('"', "&quot;"));
            } else {
                out.push_str(value);
            }
            out.push('"');
        }
    }
    if element.void && !is_void_name(&element.name) {
        out.push_str(" />");
    } else {
        out.push('>');
    }
}

fn write_node(out: &mut String, node: &Node) {
    match node {
        Node::Text(text) => out.push_str(text),
        Node::Comment(comment) => {
            out.push_str("<!--");
            out.push_str(comment);
            out.push_str("-->");
        }
        Node::Declaration(content) => {
            out.push('<');
            out.push_str(content);
            out.push('>');
        }
        Node::Element(element) => write_element(out, element),
    }
}

fn write_element(out: &mut String, element: &Element) {
    write_open(out, element);
    if element.void {
        return;
    }
    for child in &element.children {
        write_node(out, child);
    }
    out.push_str("</");
    out.push_str(&element.name);
    out.push('>');
}

pub fn serialize(nodes: &[Node]) -> String {
    let mut out = String::new();
    for node in nodes {
        write_node(&mut out, node);
    }
    out
}

/// An element with its inside shortened by structure: `depth` levels of child elements are
/// written, at most `most` child elements of each; what is left out is named in a comment. Text
/// is never cut.
pub fn outline(element: &Element, depth: usize, most: usize) -> String {
    let mut out = String::new();
    write_outline(&mut out, element, depth, most);
    out
}

fn write_outline(out: &mut String, element: &Element, depth: usize, most: usize) {
    write_open(out, element);
    if element.void {
        return;
    }
    if !matches!(element.name.as_str(), "script" | "style") {
        let inside = element.element_children();
        let mut shown = 0;
        for child in &element.children {
            match child {
                Node::Text(text) => {
                    let text = collapse(text);
                    if !text.is_empty() {
                        out.push_str(&text);
                    }
                }
                Node::Element(inner) if depth > 0 && shown < most => {
                    write_outline(out, inner, depth - 1, most);
                    shown += 1;
                }
                _ => {}
            }
        }
        if inside > shown {
            let left = inside - shown;
            let what = if shown == 0 { "inside" } else { "more" };
            out.push_str(&format!("<!-- {left} {} {what} -->", if left == 1 { "element" } else { "elements" }));
        }
    }
    out.push_str("</");
    out.push_str(&element.name);
    out.push('>');
}

// ---- the tree ----

fn find_path(nodes: &[Node], matches: &dyn Fn(&Element) -> bool, path: &mut Vec<usize>) -> bool {
    for (at, node) in nodes.iter().enumerate() {
        if let Node::Element(element) = node {
            path.push(at);
            if matches(element) || find_path(&element.children, matches, path) {
                return true;
            }
            path.pop();
        }
    }
    false
}

fn at<'a>(nodes: &'a [Node], path: &[usize]) -> Option<&'a Element> {
    let (first, rest) = path.split_first()?;
    match nodes.get(*first)? {
        Node::Element(element) => {
            if rest.is_empty() {
                Some(element)
            } else {
                at(&element.children, rest)
            }
        }
        _ => None,
    }
}

fn at_mut<'a>(nodes: &'a mut [Node], path: &[usize]) -> Option<&'a mut Element> {
    let (first, rest) = path.split_first()?;
    match nodes.get_mut(*first)? {
        Node::Element(element) => {
            if rest.is_empty() {
                Some(element)
            } else {
                at_mut(&mut element.children, rest)
            }
        }
        _ => None,
    }
}

fn valid_part(id: &str) -> bool {
    !id.is_empty() && id.len() <= 40 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// `p12` -> 12.
fn part_number(id: &str) -> Option<u32> {
    id.strip_prefix('p')?.parse().ok()
}

/// First pass of stamping: keep each valid id the first time it is seen, drop the others.
fn keep_ids(nodes: &mut [Node], seen: &mut HashSet<String>, seq: &mut u32, opaque: bool) {
    for node in nodes {
        let Node::Element(element) = node else { continue };
        let name = element.name.to_ascii_lowercase();
        let unstamped = opaque || UNSTAMPED.contains(&name.as_str());
        match element.part().map(str::to_owned) {
            Some(id) if !unstamped && valid_part(&id) && !seen.contains(&id) => {
                if let Some(number) = part_number(&id) {
                    *seq = (*seq).max(number);
                }
                seen.insert(id);
            }
            Some(_) => element.set_raw(PART_ATTR, None),
            None => {
                // An empty `data-cx` is no id.
                if element.attr(PART_ATTR).is_some() {
                    element.set_raw(PART_ATTR, None);
                }
            }
        }
        keep_ids(&mut element.children, seen, seq, opaque || OPAQUE.contains(&name.as_str()));
    }
}

/// Second pass: every element without an id gets the next one.
fn give_ids(nodes: &mut [Node], seen: &mut HashSet<String>, seq: &mut u32, created: &mut Vec<String>) {
    for node in nodes {
        let Node::Element(element) = node else { continue };
        let name = element.name.to_ascii_lowercase();
        if !UNSTAMPED.contains(&name.as_str()) && element.part().is_none() {
            let id = loop {
                *seq += 1;
                let id = format!("p{}", *seq);
                if !seen.contains(&id) {
                    break id;
                }
            };
            element.set_raw(PART_ATTR, Some(id.clone()));
            seen.insert(id.clone());
            created.push(id);
        }
        if !OPAQUE.contains(&name.as_str()) {
            give_ids(&mut element.children, seen, seq, created);
        }
    }
}

fn clear_ids(nodes: &mut [Node]) {
    for node in nodes {
        if let Node::Element(element) = node {
            element.set_raw(PART_ATTR, None);
            clear_ids(&mut element.children);
        }
    }
}

fn walk<'a>(nodes: &'a [Node], visit: &mut dyn FnMut(&'a Element, Option<&'a Element>), parent: Option<&'a Element>) {
    for node in nodes {
        if let Node::Element(element) = node {
            visit(element, parent);
            walk(&element.children, visit, Some(element));
        }
    }
}

fn strip(nodes: &mut Vec<Node>) {
    nodes.retain(|node| !matches!(node, Node::Element(element) if element.name.eq_ignore_ascii_case("script")));
    for node in nodes.iter_mut() {
        if let Node::Element(element) = node {
            element.attrs.retain(|(key, value)| {
                let key = key.to_ascii_lowercase();
                let script_url = matches!(key.as_str(), "href" | "src" | "action" | "formaction" | "xlink:href")
                    && value.as_deref().is_some_and(|v| decode(v).trim_start().to_ascii_lowercase().starts_with("javascript:"));
                !key.starts_with("on") && !script_url
            });
            strip(&mut element.children);
        }
    }
}

/// A screen's markup.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Document {
    pub nodes: Vec<Node>,
}

impl Document {
    pub fn parse(html: &str) -> Self {
        Self { nodes: parse(html) }
    }

    pub fn to_html(&self) -> String {
        serialize(&self.nodes)
    }

    fn path_where(&self, matches: &dyn Fn(&Element) -> bool) -> Option<Vec<usize>> {
        let mut path = Vec::new();
        find_path(&self.nodes, matches, &mut path).then_some(path)
    }

    fn path(&self, part: &str) -> Result<Vec<usize>, String> {
        self.path_where(&|element| element.part() == Some(part)).ok_or_else(|| format!("no part `{part}` in this screen. Read the screen for its part ids."))
    }

    fn body_path(&self) -> Option<Vec<usize>> {
        self.path_where(&|element| element.name == "body")
    }

    /// Give the screen its root: a fragment is wrapped in a `<body>`; an `<html>` without one
    /// gets one around everything but its `<head>`.
    pub fn ensure_body(&mut self) {
        if self.body_path().is_some() {
            return;
        }
        let mut body = Element::new("body");
        if let Some(Node::Element(html)) = self.nodes.iter_mut().find(|node| matches!(node, Node::Element(element) if element.name == "html")) {
            let mut kept = Vec::new();
            for child in std::mem::take(&mut html.children) {
                match &child {
                    Node::Element(element) if element.name == "head" => kept.push(child),
                    _ => body.children.push(child),
                }
            }
            kept.push(Node::Element(body));
            html.children = kept;
            return;
        }
        let mut kept = Vec::new();
        for node in std::mem::take(&mut self.nodes) {
            match node {
                Node::Declaration(_) => kept.push(node),
                other => body.children.push(other),
            }
        }
        kept.push(Node::Element(body));
        self.nodes = kept;
    }

    pub fn body(&self) -> Option<&Element> {
        at(&self.nodes, &self.body_path()?)
    }

    /// The root part's id (the body's).
    pub fn root_part(&self) -> Option<String> {
        self.body().and_then(Element::part).map(str::to_owned)
    }

    /// The highest number among ids of the form `pN`.
    pub fn highest_part(&self) -> u32 {
        let mut highest = 0;
        walk(&self.nodes, &mut |element, _| highest = highest.max(element.part().and_then(part_number).unwrap_or(0)), None);
        highest
    }

    /// Stamp every element that draws something with a unique part id: an id already there is
    /// kept (the first time it occurs), every other element gets `p<seq + 1>`, `p<seq + 2>`, ...
    /// `seq` is the highest number given so far and is moved on. Answers the ids given now.
    pub fn stamp(&mut self, seq: &mut u32) -> Vec<String> {
        let mut seen = HashSet::new();
        let mut created = Vec::new();
        keep_ids(&mut self.nodes, &mut seen, seq, false);
        give_ids(&mut self.nodes, &mut seen, seq, &mut created);
        created
    }

    /// Every part id, in document order.
    pub fn parts(&self) -> Vec<String> {
        let mut out = Vec::new();
        walk(&self.nodes, &mut |element, _| out.extend(element.part().map(str::to_owned)), None);
        out
    }

    /// Each part's parent part.
    pub fn parents(&self) -> HashMap<String, String> {
        let mut out = HashMap::new();
        walk(
            &self.nodes,
            &mut |element, parent| {
                if let (Some(part), Some(parent)) = (element.part(), parent.and_then(Element::part)) {
                    out.insert(part.to_owned(), parent.to_owned());
                }
            },
            None,
        );
        out
    }

    pub fn element(&self, part: &str) -> Option<&Element> {
        at(&self.nodes, &self.path(part).ok()?)
    }

    fn element_mut(&mut self, part: &str) -> Result<&mut Element, String> {
        let path = self.path(part)?;
        at_mut(&mut self.nodes, &path).ok_or_else(|| format!("no part `{part}` in this screen. Read the screen for its part ids."))
    }

    /// One part as markup.
    pub fn outer_html(&self, part: &str) -> Option<String> {
        let mut out = String::new();
        write_element(&mut out, self.element(part)?);
        Some(out)
    }

    /// Remove every `<script>`, every `on...` attribute and every `javascript:` address.
    pub fn strip_scripts(&mut self) {
        strip(&mut self.nodes);
    }

    /// The `<style>` sheets written in the markup, taken out of it (an imported page's own
    /// styles become the screen's stylesheet).
    pub fn take_styles(&mut self) -> String {
        fn take(nodes: &mut Vec<Node>, out: &mut Vec<String>) {
            let mut kept = Vec::with_capacity(nodes.len());
            for mut node in std::mem::take(nodes) {
                match &mut node {
                    Node::Element(element) if element.name == "style" => {
                        out.push(element.children.iter().filter_map(|child| if let Node::Text(text) = child { Some(text.as_str()) } else { None }).collect());
                    }
                    Node::Element(element) => {
                        take(&mut element.children, out);
                        kept.push(node);
                    }
                    _ => kept.push(node),
                }
            }
            *nodes = kept;
        }
        let mut sheets = Vec::new();
        take(&mut self.nodes, &mut sheets);
        sheets.into_iter().map(|sheet| sheet.trim().to_owned()).filter(|sheet| !sheet.is_empty()).collect::<Vec<_>>().join("\n\n")
    }

    /// The screen as a whole page: its stylesheet inlined, a title, the viewport.
    pub fn page(&self, css: &str, title: &str) -> String {
        // `</style` inside a sheet would end the element; in CSS `<\/style` reads the same.
        let css = css.replace("</style", "<\\/style").replace("</STYLE", "<\\/STYLE");
        let mut style = Element::new("style");
        style.children.push(Node::Text(css));
        let mut doc = self.clone();
        doc.ensure_body();
        if let Some(path) = doc.path_where(&|element| element.name == "html") {
            if let Some(html) = at_mut(&mut doc.nodes, &path) {
                let head = html.children.iter().position(|child| matches!(child, Node::Element(element) if element.name == "head"));
                match head {
                    Some(index) => {
                        if let Node::Element(head) = &mut html.children[index] {
                            head.children.push(Node::Element(style));
                        }
                    }
                    None => {
                        let mut head = Element::new("head");
                        let mut charset = Element::new("meta");
                        charset.void = true;
                        charset.attrs.push(("charset".into(), Some("utf-8".into())));
                        head.children.push(Node::Element(charset));
                        head.children.push(Node::Element(style));
                        html.children.insert(0, Node::Element(head));
                    }
                }
            }
            let has_doctype = doc.nodes.iter().any(|node| matches!(node, Node::Declaration(text) if text.to_ascii_lowercase().starts_with("!doctype")));
            let page = doc.to_html();
            return if has_doctype { page } else { format!("<!doctype html>\n{page}") };
        }
        let mut out = String::from("<!doctype html>\n<html>\n<head>\n<meta charset=\"utf-8\">\n<meta name=\"viewport\" content=\"width=device-width, initial-scale=1\">\n<title>");
        out.push_str(&escape_text(title));
        out.push_str("</title>\n");
        write_element(&mut out, &style);
        out.push_str("\n</head>\n");
        for node in &doc.nodes {
            if !matches!(node, Node::Declaration(_)) {
                write_node(&mut out, node);
            }
        }
        out.push_str("\n</html>\n");
        out
    }

    // ---- operations ----

    fn is_root(&self, part: &str) -> bool {
        self.root_part().as_deref() == Some(part)
    }

    /// Where new children of `into` go: before its child `before`, or last.
    fn insertion(&self, into: &str, before: Option<&str>) -> Result<(Vec<usize>, usize), String> {
        let path = self.path(into)?;
        let target = at(&self.nodes, &path).ok_or_else(|| format!("no part `{into}` in this screen."))?;
        if target.void || RAW_TEXT.contains(&target.name.as_str()) {
            return Err(format!("part `{into}` is a <{}>, which holds no parts. Name its parent as `into`.", target.name));
        }
        let index = match before {
            None => target.children.len(),
            Some(before) => target
                .children
                .iter()
                .position(|child| matches!(child, Node::Element(element) if element.part() == Some(before)))
                .ok_or_else(|| format!("part `{before}` is not a child of `{into}`. Name a direct child of `{into}` as `before`, or leave `before` out."))?,
        };
        Ok((path, index))
    }

    /// Apply one operation. `seq` is the highest part number given so far in this screen and is
    /// moved on by new elements. Answers the part ids the operation made. An error leaves the
    /// document in an unknown state: apply a list to a copy and keep it only when all succeed.
    pub fn apply(&mut self, op: &Op, seq: &mut u32) -> Result<Vec<String>, String> {
        match op {
            Op::Move { part, into, before } => {
                if self.is_root(part) {
                    return Err(format!("part `{part}` is the screen's root and cannot be moved."));
                }
                if before.as_deref() == Some(part.as_str()) {
                    return Err(format!("`before` names the moved part `{part}` itself. Name the sibling it goes before."));
                }
                let from = self.path(part)?;
                let (into_path, _) = self.insertion(into, before.as_deref())?;
                if into_path.starts_with(&from) {
                    return Err(format!("part `{into}` is `{part}` or inside it. Name a part outside `{part}` as `into`."));
                }
                let (last, parents) = from.split_last().ok_or_else(|| format!("no part `{part}` in this screen."))?;
                let node = if parents.is_empty() {
                    self.nodes.remove(*last)
                } else {
                    at_mut(&mut self.nodes, parents).ok_or_else(|| format!("no part `{part}` in this screen."))?.children.remove(*last)
                };
                // Paths moved when the part was taken out: find the place again.
                let (into_path, index) = self.insertion(into, before.as_deref())?;
                at_mut(&mut self.nodes, &into_path).ok_or_else(|| format!("no part `{into}` in this screen."))?.children.insert(index, node);
                Ok(Vec::new())
            }
            Op::SetStyle { part, prop, value } => {
                let prop = prop.trim();
                if !valid_property(prop) {
                    return Err(format!("`{prop}` is not a CSS property name. Use one like `padding` or `background-color`."));
                }
                if !valid_value(value) {
                    return Err(format!("the value of `{prop}` must be one CSS value without `;`, braces or tags."));
                }
                let element = self.element_mut(part)?;
                let mut declarations = element.style();
                set_declaration(&mut declarations, prop, value);
                element.set_style(&declarations);
                Ok(Vec::new())
            }
            Op::SetText { part, text } => {
                let element = self.element_mut(part)?;
                if element.void {
                    return Err(format!("part `{part}` is a <{}>, which holds no text. Use set_attr for its value or alt.", element.name));
                }
                let escaped = escape_text(text);
                if element.element_children() == 0 {
                    element.children = vec![Node::Text(escaped)];
                } else {
                    // Elements inside (an icon beside a label) stay: only the text is replaced.
                    let mut written = false;
                    let mut kept = Vec::with_capacity(element.children.len());
                    for child in std::mem::take(&mut element.children) {
                        match child {
                            Node::Text(old) if !old.trim().is_empty() => {
                                if !written {
                                    kept.push(Node::Text(escaped.clone()));
                                    written = true;
                                }
                            }
                            other => kept.push(other),
                        }
                    }
                    if !written {
                        kept.push(Node::Text(escaped));
                    }
                    element.children = kept;
                }
                Ok(Vec::new())
            }
            Op::SetAttr { part, name, value } => {
                let name = name.trim();
                let valid = name.chars().next().is_some_and(|c| c.is_ascii_alphabetic() || c == '_' || c == ':')
                    && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | ':' | '.'));
                if !valid {
                    return Err(format!("`{name}` is not an attribute name."));
                }
                if name.eq_ignore_ascii_case(PART_ATTR) {
                    return Err(format!("`{PART_ATTR}` is the part's id and stays as it is."));
                }
                let element = self.element_mut(part)?;
                match value {
                    Some(value) => element.set_text_attr(name, value),
                    None => element.set_raw(name, None),
                }
                Ok(Vec::new())
            }
            Op::Insert { into, before, html } => {
                let mut nodes = parse(html);
                clear_ids(&mut nodes);
                let has_content = nodes.iter().any(|node| match node {
                    Node::Element(_) => true,
                    Node::Text(text) => !text.trim().is_empty(),
                    _ => false,
                });
                if !has_content {
                    return Err("`html` is empty. Give the markup to insert.".to_owned());
                }
                let mut seen: HashSet<String> = self.parts().into_iter().collect();
                let mut created = Vec::new();
                give_ids(&mut nodes, &mut seen, seq, &mut created);
                let (path, index) = self.insertion(into, before.as_deref())?;
                let target = at_mut(&mut self.nodes, &path).ok_or_else(|| format!("no part `{into}` in this screen."))?;
                for (offset, node) in nodes.into_iter().enumerate() {
                    target.children.insert(index + offset, node);
                }
                Ok(created)
            }
            Op::Remove { part } => {
                if self.is_root(part) {
                    return Err(format!("part `{part}` is the screen's root and cannot be removed. Delete the screen instead."));
                }
                let path = self.path(part)?;
                let (last, parents) = path.split_last().ok_or_else(|| format!("no part `{part}` in this screen."))?;
                if parents.is_empty() {
                    self.nodes.remove(*last);
                } else {
                    at_mut(&mut self.nodes, parents).ok_or_else(|| format!("no part `{part}` in this screen."))?.children.remove(*last);
                }
                Ok(Vec::new())
            }
            Op::Duplicate { part } => {
                if self.is_root(part) {
                    return Err(format!("part `{part}` is the screen's root and cannot be duplicated."));
                }
                let path = self.path(part)?;
                let (last, parents) = path.split_last().ok_or_else(|| format!("no part `{part}` in this screen."))?;
                let original = at(&self.nodes, &path).ok_or_else(|| format!("no part `{part}` in this screen."))?.clone();
                let mut copy = vec![Node::Element(original)];
                clear_ids(&mut copy);
                let mut seen: HashSet<String> = self.parts().into_iter().collect();
                let mut created = Vec::new();
                give_ids(&mut copy, &mut seen, seq, &mut created);
                let siblings = if parents.is_empty() { &mut self.nodes } else { &mut at_mut(&mut self.nodes, parents).ok_or_else(|| format!("no part `{part}` in this screen."))?.children };
                for (offset, node) in copy.into_iter().enumerate() {
                    siblings.insert(*last + 1 + offset, node);
                }
                Ok(created)
            }
            Op::SetVar { name, value } => {
                let name = name.trim();
                let name = if name.starts_with("--") { name.to_owned() } else { format!("--{}", name.trim_start_matches('-')) };
                if name.len() <= 2 || !valid_property(&name) {
                    return Err(format!("`{name}` is not a custom property name. Use one like `--accent`."));
                }
                if !valid_value(value) {
                    return Err(format!("the value of `{name}` must be one CSS value without `;`, braces or tags."));
                }
                let path = self.body_path().ok_or_else(|| "the screen has no root. Write the screen again.".to_owned())?;
                let root = at_mut(&mut self.nodes, &path).ok_or_else(|| "the screen has no root. Write the screen again.".to_owned())?;
                let mut declarations = root.style();
                set_declaration(&mut declarations, &name, value);
                root.set_style(&declarations);
                Ok(Vec::new())
            }
        }
    }
}

/// The name of an operation, for messages.
pub fn op_name(op: &Op) -> &'static str {
    match op {
        Op::Move { .. } => "move",
        Op::SetStyle { .. } => "set_style",
        Op::SetText { .. } => "set_text",
        Op::SetAttr { .. } => "set_attr",
        Op::Insert { .. } => "insert",
        Op::Remove { .. } => "remove",
        Op::Duplicate { .. } => "duplicate",
        Op::SetVar { .. } => "set_var",
    }
}

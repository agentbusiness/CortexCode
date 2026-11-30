//! `design.capture.run`: a page that is running in a browser tab, as a clean screen of a new mockup.
//!
//! The browser reads the page (`browser.capture`) and answers it exactly as this module takes it:
//!
//! - `nodes`: the visible elements in document order, each with its `id`, its `parent` (absent
//!   for the root), `tag`, `attrs` (a fixed list, with `class` and, where the framework names
//!   one, `data-component`), `box`, and `styles`: only what the redrawn element would not have
//!   anyway, with `padding`, `margin`, `border`, `border-radius`, `gap` and `overflow` as
//!   shorthands. `text` is the element's own text; `flow` gives the order of its text runs and
//!   child elements when the two are mixed. An inline `<svg>` is one node whose `text` is its
//!   markup.
//! - `collapsed`: the ids of elements whose children were folded into their `text` because the
//!   page is larger than a capture holds; `omitted` counts the elements folded away.
//! - `width` is the viewport's width, `height` the whole document's height.
//!
//! Here the list becomes a tree again: nested elements with their styles inline, class names
//! dropped, text and inline elements in their order, inline SVG kept as it is, pictures kept by
//! their address. A style value equal to one of the project's custom properties becomes
//! `var(--name)`. A structure that three or more siblings repeat is registered once as a part
//! of the project's styles. The result says in a plain sentence what was left out.

use crate::color;
use crate::html::{Document, Element, Node, escape_attr, escape_text, is_void_name, parse_style, serialize, write_style};
use crate::service::Core;
use crate::store::origins;
use crate::styles;
use cc_protocol::contracts::design::{CaptureParams, CaptureResult, MockupCreateParams, PART_ATTR, Part, ScreenWriteParams, Token, authors, token_kinds};
use cc_protocol::{RpcError, codes};
use serde_json::{Map, Value, json};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;

/// Elements of the page that are not part of what it shows.
const SKIPPED: &[&str] = &["script", "style", "link", "meta", "noscript", "template", "head", "title", "base"];
/// Attributes a redrawn element keeps. Class names and test ids are the page's own business.
const KEPT_ATTRS: &[&str] = &["id", "href", "src", "alt", "type", "value", "placeholder", "role", "aria-label"];
/// Properties a child takes from its parent: the root's go to the screen's root.
const INHERITED: &[&str] = &[
    "color", "font-family", "font-size", "font-weight", "font-style", "line-height", "letter-spacing", "text-align", "text-transform", "white-space",
    "list-style-type", "border-collapse",
];
/// Properties whose value holds colours.
const COLOURED: &[&str] = &[
    "color", "background-color", "background-image", "border", "border-color", "box-shadow", "outline-color", "fill", "stroke", "text-decoration", "caret-color",
];
/// Lengths too common to mean a token.
const TRIVIAL_PX: f64 = 1.0;

/// One run of an element's content, in order.
enum Run {
    Text(String),
    /// A child element, by its place in the list.
    Child(usize),
}

/// One element as the browser reported it.
struct Captured {
    tag: String,
    attrs: Vec<(String, String)>,
    text: Option<String>,
    styles: Vec<(String, String)>,
    flow: Option<Vec<Run>>,
    children: Vec<usize>,
    /// Its children were folded into `text`.
    collapsed: bool,
    width: f64,
    height: f64,
}

impl Captured {
    fn attr(&self, name: &str) -> Option<&str> {
        self.attrs.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }

    fn style(&self, name: &str) -> Option<&str> {
        self.styles.iter().find(|(key, _)| key == name).map(|(_, value)| value.as_str())
    }
}

fn id_of(value: Option<&Value>) -> Option<String> {
    match value? {
        Value::String(text) if !text.is_empty() => Some(text.clone()),
        Value::Number(number) => Some(number.to_string()),
        _ => None,
    }
}

fn pairs(value: Option<&Value>) -> Vec<(String, String)> {
    let empty = Map::new();
    value
        .and_then(Value::as_object)
        .unwrap_or(&empty)
        .iter()
        .filter_map(|(name, value)| match value {
            Value::String(text) => Some((name.clone(), text.clone())),
            Value::Number(number) => Some((name.clone(), number.to_string())),
            Value::Bool(true) => Some((name.clone(), String::new())),
            _ => None,
        })
        .collect()
}

fn colour_key(colour: color::Rgba) -> String {
    format!("{},{},{},{}", colour[0].round(), colour[1].round(), colour[2].round(), (colour[3] * 100.0).round())
}

/// A font family list without quotes and case, for comparing.
fn family_key(value: &str) -> String {
    value.split(',').map(|name| name.trim().trim_matches(['"', '\'']).to_ascii_lowercase()).collect::<Vec<_>>().join(",")
}

/// `12px` -> 12, `0.75rem` -> 12 at a 16 px root.
fn px_of(value: &str, root_px: f64) -> Option<f64> {
    let value = value.trim();
    if let Some(number) = value.strip_suffix("rem") {
        return number.trim().parse::<f64>().ok().map(|number| number * root_px);
    }
    value.strip_suffix("px").and_then(|number| number.trim().parse::<f64>().ok())
}

/// Which kinds of token a property's lengths may be.
fn length_kinds(property: &str) -> &'static [&'static str] {
    if property.contains("radius") {
        &[token_kinds::RADIUS]
    } else if property.starts_with("padding") || property.starts_with("margin") || property.ends_with("gap") {
        &[token_kinds::SPACE]
    } else if matches!(property, "font-size" | "line-height" | "letter-spacing" | "width" | "height" | "min-width" | "min-height" | "max-width" | "max-height" | "flex-basis") {
        &[token_kinds::SIZE]
    } else {
        &[]
    }
}

/// The project's custom properties by what a computed value looks like.
struct Tokens {
    /// A colour as `r,g,b,a` (rounded) -> the property's name.
    colours: HashMap<String, String>,
    /// A length in pixels with its kind and name.
    lengths: Vec<(f64, String, String)>,
    families: HashMap<String, String>,
    /// Any other value (a shadow), lowercase with single spaces.
    exact: HashMap<String, String>,
    declared: HashMap<String, String>,
    /// Name -> value, for the ones the screen uses.
    used: BTreeMap<String, String>,
}

impl Tokens {
    /// Only custom properties: a value can become `var(--name)` and nothing else.
    fn new(tokens: &[Token], root_px: f64) -> Self {
        let declared: HashMap<String, String> = tokens.iter().filter(|token| token.name.starts_with("--")).map(|token| (token.name.clone(), token.value.clone())).collect();
        // `--surface: var(--grey-1)` means the value `--grey-1` has.
        let resolved = |value: &str| {
            let mut value = value.trim().to_owned();
            for _ in 0..8 {
                let target = value.strip_prefix("var(").and_then(|inner| inner.strip_suffix(')')).map(|inner| inner.split(',').next().unwrap_or("").trim().to_owned());
                match target.and_then(|name| declared.get(&name)) {
                    Some(next) => value = next.trim().to_owned(),
                    None => break,
                }
            }
            value
        };
        let mut out = Self { colours: HashMap::new(), lengths: Vec::new(), families: HashMap::new(), exact: HashMap::new(), declared: HashMap::new(), used: BTreeMap::new() };
        for token in tokens.iter().filter(|token| token.name.starts_with("--")) {
            let value = resolved(&token.value);
            match token.kind.as_str() {
                token_kinds::COLOR => {
                    if let Some(colour) = color::parse(&value).filter(|colour| colour[3] > 0.0) {
                        out.colours.entry(colour_key(colour)).or_insert_with(|| token.name.clone());
                    }
                }
                token_kinds::FONT => {
                    out.families.entry(family_key(&value)).or_insert_with(|| token.name.clone());
                }
                token_kinds::RADIUS | token_kinds::SPACE | token_kinds::SIZE => {
                    if let Some(px) = px_of(&value, root_px).filter(|px| px.abs() > TRIVIAL_PX) {
                        out.lengths.push((px, token.kind.clone(), token.name.clone()));
                    }
                }
                token_kinds::SHADOW => {
                    out.exact.entry(value.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()).or_insert_with(|| token.name.clone());
                }
                _ => {}
            }
        }
        out.declared = declared;
        out
    }

    /// A token is used: it, and every token its value names, goes into the screen's stylesheet.
    fn name(&mut self, name: &str) -> String {
        let mut pending = vec![name.to_owned()];
        while let Some(next) = pending.pop() {
            let Some(value) = self.declared.get(&next).cloned() else { continue };
            if self.used.insert(next, value.clone()).is_none() {
                let mut rest = value.as_str();
                while let Some(at) = rest.find("var(--") {
                    let inner = &rest[at + 4..];
                    let end = inner.find(|ch: char| !(ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')).unwrap_or(inner.len());
                    pending.push(inner[..end].to_owned());
                    rest = &inner[end..];
                }
            }
        }
        format!("var({name})")
    }

    /// Every colour written in `value` that is a token's, as that token.
    fn colours_in(&mut self, value: &str) -> String {
        let bytes = value.as_bytes();
        let mut out = String::with_capacity(value.len());
        let mut at = 0;
        while at < bytes.len() {
            let rest = &value[at..];
            let end = if ["rgb(", "rgba(", "color("].iter().any(|start| rest.starts_with(start)) {
                rest.find(')').map(|close| close + 1)
            } else if rest.starts_with('#') {
                Some(1 + rest[1..].bytes().take_while(u8::is_ascii_hexdigit).count()).filter(|end| matches!(*end, 4 | 5 | 7 | 9))
            } else {
                None
            };
            // A colour starts a word: `#fff` inside `url(#fff)` or an id does not.
            let starts_word = at == 0 || matches!(bytes[at - 1], b' ' | b',' | b'(');
            let token = end.filter(|_| starts_word).and_then(|end| color::parse(&rest[..end]).filter(|colour| colour[3] > 0.0).and_then(|colour| self.colours.get(&colour_key(colour)).cloned()).map(|name| (end, name)));
            match token {
                Some((end, name)) => {
                    out.push_str(&self.name(&name));
                    at += end;
                }
                None => {
                    let step = rest.chars().next().map(char::len_utf8).unwrap_or(1);
                    out.push_str(&rest[..step]);
                    at += step;
                }
            }
        }
        out
    }

    /// The value, with what equals a token of the project written as that token.
    fn substitute(&mut self, property: &str, value: &str) -> String {
        if property == "font-family" {
            return match self.families.get(&family_key(value)).cloned() {
                Some(name) => self.name(&name),
                None => value.to_owned(),
            };
        }
        if property == "box-shadow"
            && let Some(name) = self.exact.get(&value.split_whitespace().collect::<Vec<_>>().join(" ").to_ascii_lowercase()).cloned()
        {
            return self.name(&name);
        }
        let kinds = length_kinds(property);
        if !kinds.is_empty() {
            // Each side of a shorthand on its own (`8px 16px`).
            let sides: Vec<String> = value
                .split_whitespace()
                .map(|side| {
                    let found = px_of(side, 16.0).filter(|_| side.ends_with("px")).and_then(|px| self.lengths.iter().find(|(length, kind, _)| (length - px).abs() < 0.01 && kinds.contains(&kind.as_str())).map(|(_, _, name)| name.clone()));
                    match found {
                        Some(name) => self.name(&name),
                        None => side.to_owned(),
                    }
                })
                .collect();
            return sides.join(" ");
        }
        if COLOURED.contains(&property) || property.ends_with("-color") {
            return self.colours_in(value);
        }
        value.to_owned()
    }
}

/// What the page held that the screen does not show as it was.
#[derive(Default, Clone)]
struct LeftOut {
    collapsed: usize,
    frames: usize,
    canvases: usize,
    media: usize,
    /// Pictures that load from a server on this computer, and that server.
    local_pictures: usize,
    local_origin: Option<String>,
}

/// `http://localhost:5173/a.png` -> `http://localhost:5173` when the host is this computer.
fn local_origin(url: &str) -> Option<String> {
    let (scheme, rest) = url.split_once("://")?;
    if !matches!(scheme, "http" | "https") {
        return None;
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    let authority = authority.rsplit('@').next().unwrap_or(authority);
    let host = if authority.starts_with('[') { authority.split(']').next().map(|host| format!("{host}]")).unwrap_or_default() } else { authority.split(':').next().unwrap_or("").to_owned() };
    let host = host.to_ascii_lowercase();
    let local = matches!(host.as_str(), "localhost" | "127.0.0.1" | "[::1]" | "0.0.0.0") || host.ends_with(".localhost") || host.ends_with(".test") || host.ends_with(".local");
    local.then(|| format!("{scheme}://{authority}"))
}

struct Builder<'a> {
    nodes: &'a [Captured],
    tokens: Tokens,
    left: LeftOut,
    /// A part's markup is written with plain values, so it reads the same on any screen.
    plain: bool,
}

impl Builder<'_> {
    fn declarations(&mut self, node: &Captured) -> Vec<(String, String)> {
        node.styles
            .iter()
            .filter(|(_, value)| !value.trim().is_empty())
            .map(|(property, value)| (property.clone(), if self.plain { value.trim().to_owned() } else { self.tokens.substitute(property, value.trim()) }))
            .collect()
    }

    /// A box that stands where something the screen cannot show stood: the element's own
    /// styles, and its measured size where it had none of its own.
    fn sized(&mut self, name: &str, node: &Captured) -> Element {
        let mut element = Element::new(name);
        let mut declarations = self.declarations(node);
        for (property, side) in [("width", node.width), ("height", node.height)] {
            if side > 0.0 && !declarations.iter().any(|(name, value)| name == property && value != "auto") {
                declarations.retain(|(name, _)| name != property);
                declarations.push((property.to_owned(), format!("{}px", (side * 100.0).round() / 100.0)));
            }
        }
        if !declarations.is_empty() {
            element.set_text_attr("style", &write_style(&declarations));
        }
        if let Some(part) = node.attr(PART_ATTR) {
            element.set_text_attr(PART_ATTR, part);
        }
        element
    }

    /// An inline SVG from its markup, with the element's own styles on its root.
    fn svg(&mut self, node: &Captured, markup: &str) -> Option<Element> {
        fn clean(element: &mut Element) {
            element.attrs.retain(|(key, _)| {
                let key = key.to_ascii_lowercase();
                key != "class" && !(key.starts_with("data-") && key != PART_ATTR)
            });
            for child in &mut element.children {
                if let Node::Element(inner) = child {
                    clean(inner);
                }
            }
        }
        let mut root = crate::html::parse(markup).into_iter().find_map(|parsed| match parsed {
            Node::Element(element) if element.name.eq_ignore_ascii_case("svg") => Some(element),
            _ => None,
        })?;
        clean(&mut root);
        // What the markup's own style says stays; the element's captured styles come on top.
        let mut declarations = root.style();
        for (property, value) in self.declarations(node) {
            match declarations.iter_mut().find(|(name, _)| *name == property) {
                Some(slot) => slot.1 = value,
                None => declarations.push((property, value)),
            }
        }
        root.set_style(&declarations);
        Some(root)
    }

    /// The element at `index` as markup; None for what is not shown. `framed`: the root of a
    /// frame's own document, which becomes a plain box.
    fn build(&mut self, index: usize, framed: bool) -> Option<Node> {
        let nodes = self.nodes;
        let node = &nodes[index];
        let lower = node.tag.to_ascii_lowercase();
        if SKIPPED.contains(&lower.as_str()) {
            return None;
        }
        if lower == "svg"
            && let Some(markup) = node.text.as_deref().filter(|text| text.trim_start().starts_with('<'))
            && let Some(svg) = self.svg(node, markup)
        {
            return Some(Node::Element(svg));
        }
        match lower.as_str() {
            "iframe" | "frame" => {
                let mut element = self.sized("div", node);
                if node.children.is_empty() {
                    // A frame from another site, or one with no document: one empty box.
                    self.left.frames += 1;
                } else {
                    for child in &node.children {
                        element.children.extend(self.build(*child, true));
                    }
                }
                return Some(Node::Element(element));
            }
            "canvas" => {
                self.left.canvases += 1;
                return Some(Node::Element(self.sized("canvas", node)));
            }
            "video" | "audio" | "object" | "embed" => {
                self.left.media += 1;
                return Some(Node::Element(self.sized("div", node)));
            }
            _ => {}
        }
        // A frame's `<html>` and `<body>` are boxes inside the screen's own body.
        let name = if framed || ((lower == "html" || lower == "body") && index != 0 && !self.is_page_body(index)) { "div".to_owned() } else { lower.clone() };
        let mut element = Element::new(&name);
        for (key, value) in &node.attrs {
            let key = key.to_ascii_lowercase();
            if key == "checked" {
                element.attrs.push((key, None));
            } else if key == PART_ATTR || KEPT_ATTRS.contains(&key.as_str()) {
                // A text area's value is its text; a select's is its chosen option.
                if key == "value" && matches!(lower.as_str(), "textarea" | "select") {
                    continue;
                }
                if key == "src" && lower == "img" && !self.plain
                    && let Some(origin) = local_origin(value)
                {
                    self.left.local_pictures += 1;
                    self.left.local_origin.get_or_insert(origin);
                }
                element.attrs.push((key, Some(escape_attr(value))));
            }
        }
        let mut declarations = self.declarations(node);
        // A picture is as large as it was measured, whether or not its file has loaded.
        if lower == "img" {
            for (property, side) in [("width", node.width), ("height", node.height)] {
                if side > 0.0 && !declarations.iter().any(|(name, _)| name == property) {
                    declarations.push((property.to_owned(), format!("{}px", (side * 100.0).round() / 100.0)));
                }
            }
        }
        let own_text = node.text.as_deref().filter(|text| !text.trim().is_empty());
        if node.collapsed {
            self.left.collapsed += 1;
            // Folded text keeps its line breaks, which stand for the blocks it had.
            if own_text.is_some_and(|text| text.contains('\n')) && !declarations.iter().any(|(name, _)| name == "white-space") {
                declarations.push(("white-space".to_owned(), "pre-line".to_owned()));
            }
        }
        if !declarations.is_empty() {
            element.set_text_attr("style", &write_style(&declarations));
        }
        if is_void_name(&name) {
            element.void = true;
            return Some(Node::Element(element));
        }
        match lower.as_str() {
            "textarea" => {
                if let Some(value) = node.attr("value") {
                    element.children.push(Node::Text(escape_text(value)));
                }
            }
            "select" => {
                if let Some(chosen) = own_text {
                    let mut option = Element::new("option");
                    option.children.push(Node::Text(escape_text(chosen)));
                    element.children.push(Node::Element(option));
                }
            }
            _ => {
                let mut placed: HashSet<usize> = HashSet::new();
                match (&node.flow, own_text) {
                    // Text and elements mixed: in the order the page has them.
                    (Some(flow), _) if !node.collapsed => {
                        for run in flow {
                            match run {
                                Run::Text(text) => element.children.push(Node::Text(escape_text(text))),
                                Run::Child(child) if node.children.contains(child) && placed.insert(*child) => element.children.extend(self.build(*child, false)),
                                Run::Child(_) => {}
                            }
                        }
                    }
                    (_, Some(text)) => element.children.push(Node::Text(escape_text(text))),
                    _ => {}
                }
                for child in &node.children {
                    if placed.insert(*child) {
                        element.children.extend(self.build(*child, false));
                    }
                }
            }
        }
        Some(Node::Element(element))
    }

    /// Whether `index` is the page's own `<body>`: a child of the first node, the page's `<html>`.
    fn is_page_body(&self, index: usize) -> bool {
        self.nodes[index].tag.eq_ignore_ascii_case("body") && self.nodes.first().is_some_and(|root| root.tag.eq_ignore_ascii_case("html") && root.children.contains(&index))
    }

    /// A structure's shape: its tag and, two levels down, the tags inside it.
    fn shape(&self, index: usize, depth: usize) -> String {
        let node = &self.nodes[index];
        let mut out = node.tag.to_ascii_lowercase();
        if depth > 0 && !node.children.is_empty() {
            out.push('(');
            for child in &node.children {
                out.push_str(&self.shape(*child, depth - 1));
                out.push(' ');
            }
            out.push(')');
        }
        out
    }

    /// What a repeated structure is called: its component's name, else what its tag or its class
    /// says it is.
    fn part_name(&self, index: usize, parent: usize) -> String {
        let node = &self.nodes[index];
        if let Some(component) = node.attr("data-component").filter(|name| !name.trim().is_empty()) {
            return component.trim().to_owned();
        }
        let by_role = match node.attr("role").unwrap_or("") {
            "listitem" => Some("List item"),
            "row" => Some("Table row"),
            "tab" => Some("Tab"),
            "menuitem" => Some("Menu item"),
            "option" => Some("Option"),
            "article" => Some("Article"),
            "button" => Some("Button"),
            "link" => Some("Link"),
            _ => None,
        };
        let by_tag = match node.tag.to_ascii_lowercase().as_str() {
            "li" => Some("List item"),
            "tr" => Some("Table row"),
            "article" => Some("Article"),
            "section" => Some("Section"),
            "a" => Some("Link"),
            "button" => Some("Button"),
            "label" => Some("Field"),
            "figure" => Some("Figure"),
            "details" => Some("Details"),
            "option" => Some("Option"),
            "dt" | "dd" => Some("Definition"),
            _ => None,
        };
        // `product-card featured` -> `Product card`.
        let by_class = node.attr("class").and_then(|class| class.split_whitespace().find(|word| word.chars().filter(|ch| ch.is_ascii_alphabetic()).count() >= 3 && !word.contains([':', '[', '/']))).map(|word| {
            let mut name = String::new();
            for ch in word.chars() {
                if ch.is_ascii_alphanumeric() {
                    name.push(if name.is_empty() { ch.to_ascii_uppercase() } else { ch });
                } else if !name.is_empty() && !name.ends_with(' ') {
                    name.push(' ');
                }
            }
            name.trim().to_owned()
        });
        if let Some(name) = by_role.or(by_tag) {
            // A list item of a named component is that component's item.
            return match self.nodes[parent].attr("data-component").filter(|name| !name.trim().is_empty()) {
                Some(owner) => format!("{} {}", owner.trim(), name.to_ascii_lowercase()),
                None => name.to_owned(),
            };
        }
        by_class.filter(|name| !name.is_empty()).unwrap_or_else(|| "Repeated block".to_owned())
    }

    /// One part for each structure that three or more siblings repeat: the first of them, as
    /// markup with plain values and without part ids.
    fn repeated(&mut self, source: &str) -> Vec<Part> {
        fn drop_ids(nodes: &mut [Node]) {
            for node in nodes {
                if let Node::Element(element) = node {
                    element.set_raw(PART_ATTR, None);
                    drop_ids(&mut element.children);
                }
            }
        }
        let mut firsts: Vec<(usize, usize)> = Vec::new();
        let mut seen: HashSet<String> = HashSet::new();
        for (parent, node) in self.nodes.iter().enumerate() {
            let mut groups: Vec<(String, Vec<usize>)> = Vec::new();
            for child in &node.children {
                // A structure holds at least one element; a bare text item is not one.
                if self.nodes[*child].children.is_empty() || SKIPPED.contains(&self.nodes[*child].tag.to_ascii_lowercase().as_str()) {
                    continue;
                }
                let shape = self.shape(*child, 2);
                match groups.iter_mut().find(|(known, _)| *known == shape) {
                    Some((_, members)) => members.push(*child),
                    None => groups.push((shape, vec![*child])),
                }
            }
            for (shape, members) in groups {
                if members.len() >= 3 && seen.insert(shape) {
                    firsts.push((members[0], parent));
                }
            }
        }
        let counted = self.left.clone();
        self.plain = true;
        let mut out: Vec<Part> = Vec::new();
        for (index, parent) in firsts {
            let name = self.part_name(index, parent);
            if out.iter().any(|part| part.name == name) {
                continue;
            }
            let Some(node) = self.build(index, false) else { continue };
            let mut nodes = vec![node];
            drop_ids(&mut nodes);
            out.push(Part { name, source: source.to_owned(), html: Some(serialize(&nodes)) });
        }
        self.plain = false;
        self.left = counted;
        out
    }
}

/// The captured page as a screen's HTML and CSS, the parts it repeats, and what was left out.
fn screen_of(page: &Value, project_tokens: &[Token]) -> Result<(String, String, Vec<Part>, LeftOut), RpcError> {
    let listed = page.get("nodes").and_then(Value::as_array).filter(|nodes| !nodes.is_empty()).ok_or_else(|| {
        RpcError::new(codes::UNAVAILABLE, "the page shows no elements yet. Wait until it has loaded, then capture it again.")
    })?;
    let collapsed: HashSet<String> = page.get("collapsed").and_then(Value::as_array).into_iter().flatten().filter_map(|id| id_of(Some(id))).collect();
    let mut ids: HashMap<String, usize> = HashMap::new();
    let mut nodes: Vec<Captured> = Vec::with_capacity(listed.len());
    let mut parents: Vec<Option<String>> = Vec::with_capacity(listed.len());
    for (index, item) in listed.iter().enumerate() {
        let id = id_of(item.get("id"));
        if let Some(id) = &id {
            ids.insert(id.clone(), index);
        }
        parents.push(id_of(item.get("parent")));
        let side = |name: &str| item.get("box").and_then(|rect| rect.get(name)).and_then(Value::as_f64).unwrap_or(0.0);
        nodes.push(Captured {
            tag: item.get("tag").and_then(Value::as_str).filter(|tag| !tag.is_empty()).unwrap_or("div").to_owned(),
            attrs: pairs(item.get("attrs")),
            text: item.get("text").and_then(Value::as_str).map(str::to_owned),
            styles: pairs(item.get("styles")),
            flow: None,
            children: Vec::new(),
            collapsed: id.as_ref().is_some_and(|id| collapsed.contains(id)),
            width: side("w"),
            height: side("h"),
        });
    }
    // `flow` names child elements by id: as places in the list.
    for (index, item) in listed.iter().enumerate() {
        let Some(runs) = item.get("flow").and_then(Value::as_array) else { continue };
        let flow: Vec<Run> = runs
            .iter()
            .filter_map(|run| match run.get("text").and_then(Value::as_str) {
                Some(text) => Some(Run::Text(text.to_owned())),
                None => id_of(run.get("node")).and_then(|id| ids.get(&id).copied()).map(Run::Child),
            })
            .collect();
        nodes[index].flow = Some(flow);
    }
    // The list is in document order, so children are added in order. A parent that comes later
    // in the list or is not in it would make a loop or a hole: such an element stands at the top.
    let mut roots = Vec::new();
    for (index, parent) in parents.iter().enumerate() {
        match parent.as_ref().and_then(|id| ids.get(id)).copied().filter(|at| *at < index) {
            Some(at) => nodes[at].children.push(index),
            None => roots.push(index),
        }
    }

    // The page's root font size turns a token written in rem into pixels.
    let page_root = roots.first().copied().filter(|root| nodes[*root].tag.eq_ignore_ascii_case("html"));
    let root_px = page_root.and_then(|root| nodes[root].style("font-size")).and_then(|size| px_of(size, 16.0)).filter(|px| *px > 0.0).unwrap_or(16.0);
    let mut builder = Builder { nodes: &nodes, tokens: Tokens::new(project_tokens, root_px), left: LeftOut::default(), plain: false };

    // One root: the page's `<body>` with everything the page shows inside it. The page's
    // `<html>` is not kept; what its children inherit from it goes to the body.
    let mut body = Element::new("body");
    let mut inherited: Vec<(String, String)> = Vec::new();
    for root in &roots {
        let root_node = &nodes[*root];
        if page_root == Some(*root) {
            inherited = builder.declarations(root_node).into_iter().filter(|(property, _)| INHERITED.contains(&property.as_str()) || property.starts_with("background")).collect();
            for child in &root_node.children {
                match builder.build(*child, false) {
                    Some(Node::Element(inner)) if inner.name == "body" && builder.is_page_body(*child) => {
                        for (key, value) in &inner.attrs {
                            body.set_raw(key, value.clone());
                        }
                        body.children.extend(inner.children);
                    }
                    Some(other) => body.children.push(other),
                    None => {}
                }
            }
        } else if let Some(node) = builder.build(*root, false) {
            body.children.push(node);
        }
    }
    let mut declarations = parse_style(&crate::html::decode(body.attr("style").unwrap_or("")));
    for (property, value) in inherited.into_iter().rev() {
        if !declarations.iter().any(|(name, _)| *name == property) {
            declarations.insert(0, (property, value));
        }
    }
    body.set_style(&declarations);

    let source = page.get("url").and_then(Value::as_str).unwrap_or("a captured page").to_owned();
    let parts = builder.repeated(&source);
    let mut doc = Document { nodes: vec![Node::Element(body)] };
    doc.strip_scripts();
    let mut css = String::new();
    if !builder.tokens.used.is_empty() {
        css.push_str(":root {\n");
        for (name, value) in &builder.tokens.used {
            css.push_str(&format!("  {name}: {value};\n"));
        }
        css.push_str("}\n");
    }
    Ok((doc.to_html(), css, parts, builder.left))
}

fn count(number: u64, one: &str, many: &str) -> String {
    if number == 1 { format!("1 {one}") } else { format!("{number} {many}") }
}

/// What was left out of the screen, in one plain sentence; None when nothing was.
fn left_out_sentence(omitted: u64, left: &LeftOut) -> Option<String> {
    let mut items = Vec::new();
    if omitted > 0 || left.collapsed > 0 {
        items.push(format!(
            "{} deeper in the page became plain text in {}",
            count(omitted, "element", "elements"),
            count(left.collapsed as u64, "region", "regions")
        ));
    }
    if left.frames > 0 {
        items.push(format!("{} from another site {} an empty box", count(left.frames as u64, "frame", "frames"), if left.frames == 1 { "is" } else { "are each" }));
    }
    if left.canvases > 0 {
        items.push(format!("{} {} empty because a script draws it", count(left.canvases as u64, "canvas", "canvases"), if left.canvases == 1 { "is" } else { "are" }));
    }
    if left.media > 0 {
        items.push(format!("{} {} an empty box", count(left.media as u64, "video or embedded object", "videos and embedded objects"), if left.media == 1 { "is" } else { "are each" }));
    }
    (!items.is_empty()).then(|| format!("Left out of the screen: {}.", items.join("; ")))
}

pub async fn run(core: &Arc<Core>, p: CaptureParams) -> Result<CaptureResult, RpcError> {
    let page = core.frame.call("browser.capture", json!({ "tab_id": p.tab_id })).await.map_err(|error| {
        if crate::frame::absent(&error) {
            RpcError::new(codes::UNAVAILABLE, format!("the page could not be read ({}). Open it in the Browser view, then capture it again.", error.message))
        } else {
            error
        }
    })?;
    // Tokens make the screen speak the project's own names; without them the values stay as read.
    let project_tokens = match styles::tokens(core, &p.project_id).await {
        Ok(tokens) => tokens,
        Err(error) => {
            tracing::info!("design: the page is captured without the project's tokens ({})", error.message);
            Vec::new()
        }
    };
    let (html, css, parts, left) = screen_of(&page, &project_tokens)?;
    let page_title = page.get("title").and_then(Value::as_str).map(str::trim).filter(|title| !title.is_empty()).map(str::to_owned);
    let url = page.get("url").and_then(Value::as_str).unwrap_or_default().to_owned();
    let title = p.title.as_deref().map(str::trim).filter(|title| !title.is_empty()).map(str::to_owned).or_else(|| page_title.clone()).unwrap_or_else(|| "Captured page".to_owned());
    // `width` is the viewport's, `height` the whole document's: the screen shows the page in full.
    let side = |name: &str| page.get(name).and_then(Value::as_f64).filter(|side| *side >= 1.0).map(|side| side.round() as u32);
    let mockup = core.mockup_create(MockupCreateParams { project_id: p.project_id.clone(), session_id: p.session_id.clone(), title }).await?.mockup;
    let written = core
        .screen_write(ScreenWriteParams {
            mockup_id: mockup.id.clone(),
            screen_id: None,
            name: page_title.unwrap_or_else(|| "Page".to_owned()),
            html,
            css: Some(css),
            width: side("width"),
            height: side("height"),
            by: authors::CAPTURE.to_owned(),
            note: Some(if url.is_empty() { "Captured from a page".to_owned() } else { format!("Captured from {url}") }),
        })
        .await?;

    let mut notes = Vec::new();
    notes.extend(left_out_sentence(page.get("omitted").and_then(Value::as_u64).unwrap_or(0), &left));
    if let Some(origin) = left.local_origin.as_deref().filter(|_| left.local_pictures > 0) {
        notes.push(format!(
            "{} from {origin}, a server on this computer: {} only while it runs.",
            if left.local_pictures == 1 { "1 picture loads".to_owned() } else { format!("{} pictures load", left.local_pictures) },
            if left.local_pictures == 1 { "it shows" } else { "they show" }
        ));
    }
    // The screen is stored; parts that could not be registered do not undo it.
    let parts = match styles::register_parts(core, &p.project_id, parts, origins::CAPTURE).await {
        Ok(names) => names,
        Err(error) => {
            tracing::warn!("design: the page is captured, its repeated structures are not registered as parts: {}", error.message);
            Vec::new()
        }
    };
    let mockup = core.store.mockup(&mockup.id).await?.mockup;
    Ok(CaptureResult { mockup, screen: written.screen, parts, notes })
}

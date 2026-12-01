//! Exact edits of elements in markup parsed with tree-sitter-html: HTML pages, and the templates
//! of Vue, Svelte and Astro components (the whole file is parsed as HTML; an Astro file's
//! frontmatter is blanked first, so positions stay the file's).
//!
//! What can be written is what is literal in the source: a text that is all text, an attribute
//! with a plain value, a `class` with a plain list, a `style` with plain declarations. What a
//! template computes (`{{ }}`, `{ }`, `:class`, `class:list`, `v-for`, `{#each}`) is answered
//! with a reason. The node kinds are tree-sitter-html 0.23's: `document`, `element`
//! (`start_tag` ... `end_tag`, or `self_closing_tag`), `script_element`, `style_element`,
//! `attribute` (`attribute_name`, `attribute_value` or `quoted_attribute_value`), `text`,
//! `entity`, `comment`.

use crate::rewrite::{
    Destination, Edit, Refusal, Splice, Step, attribute_insertion, copy_after, html_attribute_value, markup_text, movement, not_found, refuse, removal, set_declaration,
    unsupported,
};
use crate::syntax::{children, named_children, text};
use crate::utility;
use cc_protocol::contracts::lang::reasons;
use tree_sitter::{Language, Node, Parser, Tree};

/// Which template language the markup is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    Html,
    Vue,
    Svelte,
    Astro,
}

impl Flavor {
    /// The flavor of a file by its extension.
    pub fn of(path: &str) -> Option<Flavor> {
        match crate::rewrite::extension(path).as_str() {
            "html" | "htm" => Some(Flavor::Html),
            "vue" => Some(Flavor::Vue),
            "svelte" => Some(Flavor::Svelte),
            "astro" => Some(Flavor::Astro),
            _ => None,
        }
    }

    /// Whether `{` and `}` in text are code (escaped when text is written).
    fn braces(self) -> bool {
        self != Flavor::Html
    }
}

/// Elements without content or end tag.
pub const VOID: &[&str] = &["area", "base", "br", "col", "embed", "hr", "img", "input", "link", "meta", "param", "source", "track", "wbr"];

/// Parse markup of `flavor` with the HTML grammar `language`. An Astro file's frontmatter (the
/// code between its leading `---` lines) is blanked to spaces first, newlines kept.
pub fn parse(language: &Language, source: &str, flavor: Flavor) -> Option<Tree> {
    let mut parser = Parser::new();
    parser.set_language(language).ok()?;
    if flavor == Flavor::Astro
        && let Some(end) = astro_frontmatter_end(source)
    {
        let mut masked = String::with_capacity(source.len());
        for ch in source[..end].chars() {
            if ch == '\n' {
                masked.push('\n');
            } else {
                masked.extend(std::iter::repeat_n(' ', ch.len_utf8()));
            }
        }
        masked.push_str(&source[end..]);
        return parser.parse(&masked, None);
    }
    parser.parse(source, None)
}

/// Where an Astro file's frontmatter ends (after its closing `---` line).
fn astro_frontmatter_end(source: &str) -> Option<usize> {
    let start = source.len() - source.trim_start().len();
    let rest = source[start..].strip_prefix("---")?;
    let close = rest.find("\n---")?;
    let after = start + 3 + close + 4;
    Some(source[after..].find('\n').map(|n| after + n + 1).unwrap_or(source.len()))
}

/// One attribute of a tag.
#[derive(Debug, Clone, Copy)]
pub struct Attribute<'t> {
    pub node: Node<'t>,
    pub name_node: Node<'t>,
    /// `attribute_value` or `quoted_attribute_value`.
    pub value: Option<Node<'t>>,
}

impl<'t> Attribute<'t> {
    pub fn name<'s>(&self, src: &'s str) -> &'s str {
        text(self.name_node, src)
    }

    /// The value's inside (without quotes) as a byte range.
    pub fn value_range(&self) -> Option<(usize, usize)> {
        let value = self.value?;
        if value.kind() == "quoted_attribute_value" {
            return Some((value.start_byte() + 1, value.end_byte().saturating_sub(1).max(value.start_byte() + 1)));
        }
        Some((value.start_byte(), value.end_byte()))
    }

    /// The value's inside as written.
    pub fn value_text<'s>(&self, src: &'s str) -> Option<&'s str> {
        self.value_range().map(|(start, end)| &src[start..end])
    }
}

/// An element: its tag (`start_tag` or `self_closing_tag`), end tag, name and attributes.
#[derive(Debug, Clone)]
pub struct Element<'t> {
    pub node: Node<'t>,
    pub tag: Node<'t>,
    pub end: Option<Node<'t>>,
    pub name: String,
    pub attributes: Vec<Attribute<'t>>,
}

impl<'t> Element<'t> {
    pub fn of(node: Node<'t>, src: &str) -> Option<Element<'t>> {
        if !matches!(node.kind(), "element" | "script_element" | "style_element") {
            return None;
        }
        let parts = children(node);
        let tag = *parts.iter().find(|c| matches!(c.kind(), "start_tag" | "self_closing_tag"))?;
        let end = parts.iter().find(|c| c.kind() == "end_tag").copied();
        let mut name = String::new();
        let mut attributes = Vec::new();
        for part in named_children(tag) {
            match part.kind() {
                "tag_name" => name = text(part, src).to_owned(),
                "attribute" => {
                    let inner = named_children(part);
                    let Some(name_node) = inner.iter().find(|c| c.kind() == "attribute_name").copied() else { continue };
                    let value = inner.iter().find(|c| matches!(c.kind(), "attribute_value" | "quoted_attribute_value")).copied();
                    attributes.push(Attribute { node: part, name_node, value });
                }
                _ => {}
            }
        }
        Some(Element { node, tag, end, name, attributes })
    }

    /// The first attribute named `name` (ASCII case ignored).
    pub fn attribute(&self, src: &str, name: &str) -> Option<Attribute<'t>> {
        self.attributes.iter().find(|a| a.name(src).eq_ignore_ascii_case(name)).copied()
    }

    /// The nodes between the tags.
    pub fn content(&self) -> Vec<Node<'t>> {
        named_children(self.node).into_iter().filter(|c| !matches!(c.kind(), "start_tag" | "end_tag" | "self_closing_tag")).collect()
    }

    /// A component rather than an HTML element: a capitalised name, or a custom element name
    /// with a dash (`my-card`) in a component template.
    pub fn is_component(&self, flavor: Flavor) -> bool {
        self.name.starts_with(|c: char| c.is_ascii_uppercase()) || (flavor != Flavor::Html && self.name.contains('-'))
    }

    /// Where a new attribute goes: after the last attribute, or the name.
    fn insertion(&self, src: &str, attribute: &str) -> Splice {
        let last = self.attributes.last().map(|a| a.node).or_else(|| named_children(self.tag).into_iter().find(|c| c.kind() == "tag_name")).unwrap_or(self.tag);
        attribute_insertion(src, self.tag.start_byte(), last.start_byte(), last.end_byte(), attribute)
    }
}

/// The element whose tag starts at `offset` (the `<`); else the innermost element whose tag
/// holds it.
pub fn element_at(root: Node<'_>, offset: usize) -> Option<Node<'_>> {
    let mut exact = None;
    let mut holding = None;
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.end_byte() < offset || node.start_byte() > offset {
            continue;
        }
        if matches!(node.kind(), "element" | "script_element" | "style_element") {
            if node.start_byte() == offset {
                exact = Some(node);
            }
            // Tags of nested elements never overlap: at most one holds the offset.
            if let Some(tag) = children(node).into_iter().find(|c| matches!(c.kind(), "start_tag" | "self_closing_tag"))
                && tag.start_byte() <= offset
                && offset < tag.end_byte()
            {
                holding = Some(node);
            }
        }
        stack.extend(named_children(node));
    }
    exact.or(holding)
}

/// The attribute name a template binding sets (`:class`, `v-bind:class`, `class:list`,
/// `class:active`, `class={x}` -> `class`), when the attribute is one; None for a plain one.
pub fn bound_name<'s>(flavor: Flavor, attribute: &Attribute, src: &'s str) -> Option<&'s str> {
    let name = attribute.name(src);
    let value = attribute.value_text(src).unwrap_or("");
    match flavor {
        Flavor::Vue => name.strip_prefix(':').or_else(|| name.strip_prefix("v-bind:")).or_else(|| (name == "v-model").then_some("value")),
        Flavor::Svelte => {
            if let Some((directive, rest)) = name.split_once(':') {
                return Some(match directive {
                    "class" => "class",
                    "style" => "style",
                    "bind" => rest,
                    _ => name,
                });
            }
            value.contains('{').then_some(name)
        }
        Flavor::Astro => {
            if name == "class:list" {
                return Some("class");
            }
            if name.contains(':') || value.contains('{') {
                return Some(name);
            }
            None
        }
        Flavor::Html => ["{{", "{%", "<%", "${", "<?"].iter().any(|m| value.contains(m)).then_some(name),
    }
}

/// Whether an attribute spreads properties (`{...props}`, `v-bind="obj"`).
fn spread(flavor: Flavor, attribute: &Attribute, src: &str) -> bool {
    let name = attribute.name(src);
    name.starts_with('{') || (flavor == Flavor::Vue && name == "v-bind")
}

/// Whether the attribute's own value is code (a binding whose name is its own).
fn dynamic(flavor: Flavor, attribute: &Attribute, src: &str) -> bool {
    bound_name(flavor, attribute, src).is_some() || spread(flavor, attribute, src)
}

/// What sets the element's content from code (`v-html`, `set:html`), when something does.
fn content_binding<'s>(element: &Element, src: &'s str) -> Option<&'s str> {
    element.attributes.iter().map(|a| a.name(src)).find(|name| matches!(*name, "v-html" | "v-text" | "set:html" | "set:text" | "{@html"))
}

/// Text that is a template's expression (`{{ x }}`, `{x}`, `{% x %}`).
fn interpolated(flavor: Flavor, value: &str) -> bool {
    match flavor {
        Flavor::Html => ["{{", "{%", "<%", "${"].iter().any(|m| value.contains(m)),
        Flavor::Vue => value.contains("{{"),
        Flavor::Svelte | Flavor::Astro => value.contains('{'),
    }
}

/// The element's text.
pub fn set_text(src: &str, flavor: Flavor, element: &Element, value: &str) -> Step {
    if element.tag.kind() == "self_closing_tag" || VOID.contains(&element.name.to_ascii_lowercase().as_str()) || element.node.kind() != "element" {
        return Err(unsupported(format!("A <{}> holds no text.", element.name)));
    }
    if let Some(binding) = content_binding(element, src) {
        return Err(refuse(reasons::DYNAMIC_TEXT, format!("This text is set in code (`{binding}`).")));
    }
    let content = element.content();
    if let Some(other) = content.iter().find(|c| !matches!(c.kind(), "text" | "entity" | "comment")) {
        let what = if matches!(other.kind(), "element" | "script_element" | "style_element") { "other elements" } else { "more than text" };
        return Err(refuse(reasons::DYNAMIC_TEXT, format!("This element holds {what}; its text is not one piece.")));
    }
    let pieces: Vec<Node> = content.iter().filter(|c| c.kind() != "comment").copied().collect();
    let new_text = markup_text(value, flavor.braces());
    let (Some(first), Some(last)) = (pieces.first(), pieces.last()) else {
        // An empty element: the text goes between its tags.
        let at = element.tag.end_byte();
        return Ok(Edit::of(vec![Splice::insert(at, new_text)]));
    };
    let (start, end) = (first.start_byte(), last.end_byte());
    if content.iter().any(|c| c.kind() == "comment" && c.start_byte() > start && c.end_byte() < end) {
        return Err(unsupported("A comment stands inside this text; Cortex will make the change."));
    }
    let written = &src[start..end];
    if interpolated(flavor, written) {
        return Err(refuse(reasons::DYNAMIC_TEXT, format!("This text comes from code: {}", written.trim())));
    }
    Ok(Edit::of(vec![Splice::new(start, end, new_text)]))
}

/// One attribute; `None` removes it.
pub fn set_attr(src: &str, flavor: Flavor, element: &Element, name: &str, value: Option<&str>) -> Step {
    if let Some(bound) = element.attributes.iter().find(|a| bound_name(flavor, a, src).is_some_and(|b| b.eq_ignore_ascii_case(name))) {
        return Err(unsupported(format!("`{name}` is set in code here (`{}`); Cortex will make the change.", bound.name(src))));
    }
    let existing = element.attributes.iter().rev().find(|a| a.name(src).eq_ignore_ascii_case(name) && !dynamic(flavor, a, src)).copied();
    match (existing, value) {
        (Some(attribute), None) => Ok(Edit::of(vec![removal(src, attribute.node.start_byte(), attribute.node.end_byte())])),
        (Some(attribute), Some(value)) => match attribute.value {
            Some(node) => Ok(Edit::of(vec![Splice::new(node.start_byte(), node.end_byte(), html_attribute_value(text(node, src), value))])),
            None => Ok(Edit::of(vec![Splice::insert(attribute.name_node.end_byte(), format!("={}", html_attribute_value("\"", value)))])),
        },
        (None, None) => Ok(Edit::default().noted(format!("This element has no `{name}`."))),
        (None, Some(value)) => {
            let attribute = if value.is_empty() && is_boolean_attribute(name) { name.to_owned() } else { format!("{name}={}", html_attribute_value("\"", value)) };
            Ok(Edit::of(vec![element.insertion(src, &attribute)]))
        }
    }
}

fn is_boolean_attribute(name: &str) -> bool {
    matches!(name.to_ascii_lowercase().as_str(), "disabled" | "checked" | "hidden" | "required" | "readonly" | "multiple" | "selected" | "autofocus" | "open" | "novalidate" | "inert")
}

/// Classes to add and remove in the element's plain `class` list (`resolve`: utility conflicts).
pub fn set_class(src: &str, flavor: Flavor, element: &Element, add: &[String], remove: &[String], resolve: bool) -> Step {
    let plain = element.attributes.iter().rev().find(|a| a.name(src).eq_ignore_ascii_case("class") && !dynamic(flavor, a, src)).copied();
    let bound = element.attributes.iter().find(|a| bound_name(flavor, a, src).is_some_and(|b| b == "class")).copied();
    match plain {
        Some(attribute) => {
            let list = attribute.value_text(src).unwrap_or("");
            let edited = utility::edit_class_list(list, add, remove, resolve);
            let splice = match (attribute.value, attribute.value_range()) {
                (Some(node), Some((start, end))) if node.kind() == "quoted_attribute_value" => Splice::new(start, end, edited.replace('"', "&quot;")),
                (Some(node), _) => Splice::new(node.start_byte(), node.end_byte(), format!("\"{edited}\"")),
                (None, _) => Splice::insert(attribute.name_node.end_byte(), format!("=\"{edited}\"")),
            };
            let edit = Edit::of(vec![splice]);
            Ok(match bound {
                Some(binding) => edit.noted(format!("This element also gets classes from code (`{}`).", binding.name(src))),
                None => edit,
            })
        }
        None => {
            if let Some(binding) = bound {
                return Err(refuse(reasons::COMPUTED_CLASS, format!("The classes are computed (`{}`); Cortex will make the change.", binding.name(src))));
            }
            if element.is_component(flavor) && flavor != Flavor::Vue {
                return Err(refuse(reasons::STYLE_IN_CODE, format!("`{}` is a component that may not take a class; Cortex will make the change.", element.name)));
            }
            let added: Vec<&str> = add.iter().map(String::as_str).filter(|c| !c.trim().is_empty()).collect();
            if added.is_empty() {
                return Ok(Edit::default());
            }
            Ok(Edit::of(vec![element.insertion(src, &format!("class=\"{}\"", added.join(" ")))]))
        }
    }
}

/// One property in the element's plain `style` attribute (an empty value removes it; a style
/// attribute left empty goes).
pub fn set_inline_style(src: &str, flavor: Flavor, element: &Element, prop: &str, value: &str) -> Step {
    if let Some(binding) = element.attributes.iter().find(|a| bound_name(flavor, a, src).is_some_and(|b| b == "style" || b.eq_ignore_ascii_case(&format!("style:{prop}")))) {
        return Err(refuse(reasons::STYLE_IN_CODE, format!("The style is set in code (`{}`); Cortex will make the change.", binding.name(src))));
    }
    if flavor == Flavor::Svelte && element.attributes.iter().any(|a| a.name(src) == format!("style:{prop}")) {
        return Err(refuse(reasons::STYLE_IN_CODE, format!("`{prop}` is set by a `style:` directive; Cortex will make the change.")));
    }
    let plain = element.attributes.iter().rev().find(|a| a.name(src).eq_ignore_ascii_case("style") && !dynamic(flavor, a, src)).copied();
    match plain {
        Some(attribute) => {
            let Some((start, end)) = attribute.value_range() else {
                if value.is_empty() {
                    return Ok(Edit::default());
                }
                return Ok(Edit::of(vec![Splice::insert(attribute.name_node.end_byte(), format!("=\"{}: {value}\"", crate::rewrite::kebab(prop)))]));
            };
            let list = &src[start..end];
            let splices = set_declaration(list, prop, value);
            let mut edited = crate::rewrite::apply(list, splices).unwrap_or_else(|| list.to_owned());
            if attribute.value.is_some_and(|v| v.kind() == "quoted_attribute_value") && src[start - 1..start].starts_with('"') {
                edited = edited.replace('"', "'");
            }
            if edited.trim().is_empty() {
                return Ok(Edit::of(vec![removal(src, attribute.node.start_byte(), attribute.node.end_byte())]));
            }
            let quoted = attribute.value.is_some_and(|v| v.kind() == "quoted_attribute_value");
            Ok(Edit::of(vec![if quoted { Splice::new(start, end, edited) } else { Splice::new(start, end, format!("\"{edited}\"")) }]))
        }
        None if value.is_empty() => Ok(Edit::default()),
        None => {
            if element.is_component(flavor) && flavor != Flavor::Vue {
                return Err(refuse(reasons::STYLE_IN_CODE, format!("`{}` is a component that may not take a style; Cortex will make the change.", element.name)));
            }
            let declaration = format!("{}: {}", crate::rewrite::kebab(prop), value.replace('"', "'"));
            Ok(Edit::of(vec![element.insertion(src, &format!("style=\"{declaration}\""))]))
        }
    }
}

/// Whether the element is the whole of a component's template (`<template>`'s child in Vue is
/// fine; the `<template>` itself is not an element to edit).
fn template_root(flavor: Flavor, element: &Element) -> bool {
    flavor == Flavor::Vue && element.name == "template" && element.node.parent().is_some_and(|p| p.kind() == "document")
}

/// Whether the element stands inside a template expression (`{cond && <p/>}`, `{items.map(...)}`
/// in Astro or Svelte): more `{` than `}` between its parent's start tag and the element. Taken
/// out or copied alone, the expression around it would break.
fn inside_expression(src: &str, flavor: Flavor, element: &Element) -> bool {
    if !matches!(flavor, Flavor::Svelte | Flavor::Astro) {
        return false;
    }
    let from = element
        .node
        .parent()
        .and_then(|parent| children(parent).into_iter().find(|c| c.kind() == "start_tag"))
        .map(|tag| tag.end_byte())
        .unwrap_or_else(|| if flavor == Flavor::Astro { astro_frontmatter_end(src).unwrap_or(0) } else { 0 });
    let before = &src[from.min(element.node.start_byte())..element.node.start_byte()];
    before.matches('{').count() > before.matches('}').count()
}

/// Take the element away.
pub fn remove(src: &str, flavor: Flavor, element: &Element) -> Step {
    if template_root(flavor, element) {
        return Err(unsupported("This is the component's whole template."));
    }
    if inside_expression(src, flavor, element) {
        return Err(unsupported("This element is part of an expression in the template; Cortex will make the change."));
    }
    Ok(Edit::of(vec![removal(src, element.node.start_byte(), element.node.end_byte())]))
}

/// A copy right after the element.
pub fn duplicate(src: &str, flavor: Flavor, element: &Element) -> Step {
    if template_root(flavor, element) || element.node.kind() != "element" || inside_expression(src, flavor, element) {
        return Err(unsupported("This element cannot be copied in place; Cortex will make the change."));
    }
    Ok(Edit::of(vec![copy_after(src, element.node.start_byte(), element.node.end_byte())]))
}

/// Where a move goes, by a sibling's start or the parent's end.
#[derive(Debug, Clone, Copy)]
pub enum Target {
    Before(usize),
    After(usize),
    End,
}

/// Move the element within its parent.
pub fn move_to(src: &str, flavor: Flavor, root: Node, element: &Element, target: Target) -> Step {
    if inside_expression(src, flavor, element) {
        return Err(unsupported("This element is part of an expression in the template; Cortex will make the change."));
    }
    let parent = element.node.parent().ok_or_else(|| unsupported("This element has no parent to move in."))?;
    let destination = match target {
        Target::Before(offset) | Target::After(offset) => {
            let sibling = element_at(root, offset).ok_or_else(|| not_found("No element starts where the move should go; the file changed since the page was built."))?;
            if sibling.id() == element.node.id() {
                return Ok(Edit::default());
            }
            if sibling.parent().map(|p| p.id()) != Some(parent.id()) {
                return Err(refuse(reasons::CROSSES_COMPONENT, "The move leaves the element's parent; Cortex will make the change."));
            }
            match target {
                Target::Before(_) => Destination::Before(sibling.start_byte(), sibling.end_byte()),
                _ => Destination::After(sibling.start_byte(), sibling.end_byte()),
            }
        }
        Target::End => {
            let end = children(parent).into_iter().find(|c| c.kind() == "end_tag").ok_or_else(|| unsupported("The element's parent has no end to move to."))?;
            Destination::End(end.start_byte(), end.end_byte())
        }
    };
    Ok(Edit::of(movement(src, element.node.start_byte(), element.node.end_byte(), destination)))
}

/// Opening and closing markers of a loop block in template text.
fn loop_markers(flavor: Flavor) -> &'static [(&'static str, &'static str)] {
    match flavor {
        Flavor::Svelte => &[("{#each", "{/each}")],
        Flavor::Html => &[("{% for", "{% endfor"), ("{%- for", "{%- endfor"), ("{{#each", "{{/each"), ("{{#for", "{{/for")],
        Flavor::Vue | Flavor::Astro => &[],
    }
}

/// Whether a `.map(` call is still open at the end of `text` (Astro's `{items.map(i => <li/>)}`).
fn open_map_call(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut opens: Vec<bool> = Vec::new();
    let mut i = 0usize;
    while i < bytes.len() {
        match bytes[i] {
            b'(' => opens.push(i >= 4 && &text[i - 4..i] == ".map"),
            b')' => {
                opens.pop();
            }
            _ => {}
        }
        i += 1;
    }
    opens.iter().any(|map| *map)
}

/// When the element is drawn once per item of a list: a sentence saying which list.
pub fn repeated(src: &str, flavor: Flavor, element: &Element) -> Option<String> {
    if flavor == Flavor::Vue {
        let mut node = Some(element.node);
        while let Some(current) = node {
            if let Some(found) = Element::of(current, src)
                && let Some(attribute) = found.attribute(src, "v-for")
            {
                let list = attribute.value_text(src).unwrap_or("").rsplit([' ']).next().unwrap_or("").to_owned();
                return Some(format!("This element is drawn once per item of `{list}`."));
            }
            node = current.parent();
        }
        return None;
    }
    let before = &src[..element.node.start_byte()];
    for (open, close) in loop_markers(flavor) {
        if before.matches(open).count() > before.matches(close).count() {
            return Some("This element is drawn once per item of a list.".to_owned());
        }
    }
    if flavor == Flavor::Astro && open_map_call(&before[astro_frontmatter_end(src).unwrap_or(0).min(before.len())..]) {
        return Some("This element is drawn once per item of a list (`.map`).".to_owned());
    }
    None
}

/// Every refusal of this module reads the same to the person; used by plugins that add their
/// own steps before these.
pub fn unparsable(path: &str) -> Refusal {
    unsupported(format!("{path} could not be read as markup; Cortex will make the change."))
}

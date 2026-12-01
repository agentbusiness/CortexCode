//! Exact edits of JSX elements (`rewrite` in `.tsx`, `.jsx`, `.js`): tree-sitter-typescript's
//! TSX grammar and tree-sitter-javascript (which reads JSX).
//!
//! An element is found by where its opening tag's `<` stands (a build stamp's or React's source
//! location). Only literal source is written: text that is all text (or one string literal), an
//! attribute with a string, a `className` string, a `style={{...}}` object literal. Everything a
//! component computes is answered with a reason ([`reasons`]), never guessed. Node kinds:
//! `jsx_element` (`open_tag` `jsx_opening_element`, children, `close_tag`),
//! `jsx_self_closing_element`, `jsx_attribute` (name, value: `string`, `jsx_expression`),
//! `jsx_expression` (an attribute spread, or a child `{...}`), `jsx_text`,
//! `html_character_reference`.

use cc_lang_kit::cc_protocol::contracts::lang::{RewriteToken, reasons};
use cc_lang_kit::rewrite::{
    Destination, Edit, Splice, Step, attribute_insertion, camel, copy_after, indent_at, js_string, js_string_inner, jsx_attribute_value, kebab, line_of, markup_text, movement, not_found,
    refuse, removal, unsupported,
};
use cc_lang_kit::syntax::{named_children, squash, text};
use cc_lang_kit::tree_sitter::Node;
use cc_lang_kit::utility::{self, Tailwind};

/// What an edit of this file needs to know beyond the element.
pub struct Context<'a> {
    pub src: &'a str,
    /// The project's utility classes, when it uses them.
    pub tailwind: Option<Tailwind>,
    pub tokens: &'a [RewriteToken],
    /// React names DOM attributes in camel case (`className`, `htmlFor`); Solid and Preact take
    /// the HTML names.
    pub react: bool,
}

impl Context<'_> {
    fn class_attribute(&self) -> &'static str {
        if self.react { "className" } else { "class" }
    }

    /// An attribute's name as the framework writes it (`class` -> `className` in React).
    fn attribute_name(&self, name: &str) -> String {
        if !self.react {
            return name.to_owned();
        }
        let react = match name.to_ascii_lowercase().as_str() {
            "class" => "className",
            "for" => "htmlFor",
            "tabindex" => "tabIndex",
            "readonly" => "readOnly",
            "maxlength" => "maxLength",
            "minlength" => "minLength",
            "colspan" => "colSpan",
            "rowspan" => "rowSpan",
            "autocomplete" => "autoComplete",
            "autofocus" => "autoFocus",
            "contenteditable" => "contentEditable",
            "crossorigin" => "crossOrigin",
            "srcset" => "srcSet",
            "inputmode" => "inputMode",
            "enterkeyhint" => "enterKeyHint",
            "novalidate" => "noValidate",
            "spellcheck" => "spellCheck",
            "accesskey" => "accessKey",
            "datetime" => "dateTime",
            "hreflang" => "hrefLang",
            "enctype" => "encType",
            "formaction" => "formAction",
            "playsinline" => "playsInline",
            "allowfullscreen" => "allowFullScreen",
            "charset" => "charSet",
            "usemap" => "useMap",
            _ => return name.to_owned(),
        };
        react.to_owned()
    }
}

/// One attribute of an opening tag: a named one, or a spread (`{...props}`, no name).
#[derive(Debug, Clone, Copy)]
pub struct Attribute<'t> {
    pub node: Node<'t>,
    pub name: Option<Node<'t>>,
    pub value: Option<Node<'t>>,
}

/// A JSX element: its opening tag (the element itself when self-closing), closing tag, name and
/// attributes.
#[derive(Debug, Clone)]
pub struct Element<'t> {
    pub node: Node<'t>,
    pub open: Node<'t>,
    pub close: Option<Node<'t>>,
    /// As written (`div`, `Button`, `motion.div`); empty for a fragment.
    pub name: String,
    pub attributes: Vec<Attribute<'t>>,
}

fn is_element(node: Node) -> bool {
    matches!(node.kind(), "jsx_element" | "jsx_self_closing_element")
}

impl<'t> Element<'t> {
    pub fn of(node: Node<'t>, src: &str) -> Option<Element<'t>> {
        let (open, close) = match node.kind() {
            "jsx_element" => (node.child_by_field_name("open_tag")?, node.child_by_field_name("close_tag")),
            "jsx_self_closing_element" => (node, None),
            _ => return None,
        };
        let name = open.child_by_field_name("name").map(|n| text(n, src).to_owned()).unwrap_or_default();
        let mut attributes = Vec::new();
        for part in named_children(open) {
            match part.kind() {
                "jsx_attribute" => {
                    let inner: Vec<Node> = named_children(part).into_iter().filter(|c| c.kind() != "comment").collect();
                    attributes.push(Attribute { node: part, name: inner.first().copied(), value: inner.get(1).copied() });
                }
                // In an opening tag, an expression is an attribute spread.
                "jsx_expression" => attributes.push(Attribute { node: part, name: None, value: None }),
                _ => {}
            }
        }
        Some(Element { node, open, close, name, attributes })
    }

    /// The last attribute named `name` (the one that wins).
    fn attribute(&self, src: &str, name: &str) -> Option<Attribute<'t>> {
        self.attributes.iter().rev().find(|a| a.name.is_some_and(|n| text(n, src) == name)).copied()
    }

    /// A component (`Button`, `motion.div`, `ui:Card`) rather than a DOM element.
    pub fn is_component(&self) -> bool {
        self.name.starts_with(|c: char| c.is_ascii_uppercase()) || self.name.contains('.') || self.name.contains(':')
    }

    /// The children between the tags.
    fn content(&self) -> Vec<Node<'t>> {
        let Some(close) = self.close else { return Vec::new() };
        let (open_id, close_id) = (self.open.id(), close.id());
        named_children(self.node).into_iter().filter(|c| c.id() != open_id && c.id() != close_id).collect()
    }

    /// Where a new attribute goes: after the last attribute, else after the name (and type
    /// arguments).
    fn insertion(&self, src: &str, attribute: &str) -> Option<Splice> {
        let last = self.attributes.last().map(|a| a.node).or_else(|| self.open.child_by_field_name("type_arguments")).or_else(|| self.open.child_by_field_name("name"))?;
        Some(attribute_insertion(src, self.open.start_byte(), last.start_byte(), last.end_byte(), attribute))
    }
}

/// The JSX element whose opening `<` stands at `offset`; else the innermost element whose
/// opening tag holds it.
pub fn element_at(root: Node<'_>, offset: usize) -> Option<Node<'_>> {
    let mut exact = None;
    let mut holding = None;
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.end_byte() < offset || node.start_byte() > offset {
            continue;
        }
        if is_element(node) {
            if node.start_byte() == offset {
                exact = Some(node);
            }
            // An element in an attribute (`icon={<Icon/>}`) has its tag inside its owner's: the
            // later start is the inner one.
            let open = if node.kind() == "jsx_element" { node.child_by_field_name("open_tag") } else { Some(node) };
            if let Some(open) = open
                && open.start_byte() <= offset
                && offset < open.end_byte()
                && holding.is_none_or(|h: Node| h.start_byte() <= node.start_byte())
            {
                holding = Some(node);
            }
        }
        stack.extend(named_children(node));
    }
    exact.or(holding)
}

/// The node without the wrappers that do not change a value (parentheses, `as`, `satisfies`,
/// `!`).
fn unwrap(node: Node) -> Node {
    let mut current = node;
    while matches!(current.kind(), "parenthesized_expression" | "as_expression" | "satisfies_expression" | "non_null_expression") {
        match named_children(current).into_iter().find(|c| c.kind() != "comment") {
            Some(inner) => current = inner,
            None => break,
        }
    }
    current
}

/// The only expression inside `{...}` (comments aside); None when it holds nothing.
fn expression_of(node: Node) -> Option<Node> {
    named_children(node).into_iter().find(|c| c.kind() != "comment").map(unwrap)
}

/// The inside of a string literal, or of a template without substitutions, as a byte range.
fn literal_inside(node: Node) -> Option<(usize, usize)> {
    match node.kind() {
        "string" => Some((node.start_byte() + 1, node.end_byte() - 1)),
        "template_string" if !named_children(node).iter().any(|c| c.kind() == "template_substitution") => Some((node.start_byte() + 1, node.end_byte() - 1)),
        _ => None,
    }
}

/// A sentence saying where a text written as an expression comes from.
fn text_source(expression: Node, src: &str) -> String {
    if expression.kind() == "call_expression"
        && let Some(function) = expression.child_by_field_name("function")
    {
        let name = text(function, src);
        let last = name.rsplit('.').next().unwrap_or(name);
        let key = expression
            .child_by_field_name("arguments")
            .and_then(|arguments| named_children(arguments).into_iter().find(|c| c.kind() != "comment"))
            .and_then(|first| literal_inside(first).map(|(s, e)| src[s..e].to_owned()));
        if matches!(last, "t" | "$t" | "translate" | "formatMessage" | "i18n") && let Some(key) = key {
            return format!("This text comes from the translation key \"{key}\".");
        }
    }
    match expression.kind() {
        "identifier" | "member_expression" | "subscript_expression" => format!("This text comes from `{}` in the code.", text(expression, src)),
        _ => format!("This text comes from code: `{}`.", squash(text(expression, src))),
    }
}

/// The element's text: only when its children are text alone (or one string literal).
pub fn set_text(ctx: &Context, element: &Element, value: &str) -> Step {
    let src = ctx.src;
    if element.close.is_none() {
        return Err(unsupported(format!("<{} /> holds no text.", element.name)));
    }
    let mut texts: Vec<Node> = Vec::new();
    let mut literal: Option<Node> = None;
    let mut comments: Vec<Node> = Vec::new();
    for child in element.content() {
        match child.kind() {
            "jsx_text" | "html_character_reference" => texts.push(child),
            "jsx_expression" => match expression_of(child) {
                None => comments.push(child),
                Some(inner) if literal_inside(inner).is_some() && literal.is_none() => literal = Some(inner),
                Some(inner) => return Err(refuse(reasons::DYNAMIC_TEXT, text_source(inner, src))),
            },
            _ => return Err(refuse(reasons::DYNAMIC_TEXT, "This element holds other elements; its text is not one piece.")),
        }
    }
    match (literal, texts.first(), texts.last()) {
        (Some(_), Some(_), _) => Err(refuse(reasons::DYNAMIC_TEXT, "This text is made of several pieces; Cortex will make the change.")),
        (Some(literal), None, _) => {
            let (start, end) = literal_inside(literal).unwrap_or((literal.start_byte(), literal.end_byte()));
            Ok(Edit::of(vec![Splice::new(start, end, js_string_inner(text(literal, src), value))]))
        }
        (None, Some(first), Some(last)) => {
            let (start, end) = (first.start_byte(), last.end_byte());
            if comments.iter().any(|c| c.start_byte() > start && c.end_byte() < end) {
                return Err(unsupported("A comment stands inside this text; Cortex will make the change."));
            }
            Ok(Edit::of(vec![Splice::new(start, end, markup_text(value, true))]))
        }
        _ => Ok(Edit::of(vec![Splice::insert(element.open.end_byte(), markup_text(value, true))])),
    }
}

const BOOLEAN_ATTRIBUTES: &[&str] = &["disabled", "checked", "hidden", "required", "readOnly", "readonly", "multiple", "selected", "autoFocus", "autofocus", "open", "noValidate", "inert"];

/// One attribute; `None` removes it. A value written in code is not replaced.
pub fn set_attr(ctx: &Context, element: &Element, name: &str, value: Option<&str>) -> Step {
    let src = ctx.src;
    let name = ctx.attribute_name(name);
    if name == "style" {
        return Err(unsupported("A style is changed one property at a time."));
    }
    let Some(attribute) = element.attribute(src, &name) else {
        let Some(value) = value else { return Ok(Edit::default().noted(format!("This element has no `{name}`."))) };
        let written = if value.is_empty() && BOOLEAN_ATTRIBUTES.contains(&name.as_str()) { name.clone() } else { format!("{name}={}", jsx_attribute_value("\"", value)) };
        return element.insertion(src, &written).map(|splice| Edit::of(vec![splice])).ok_or_else(|| unsupported("A fragment takes no attributes."));
    };
    let Some(value) = value else {
        return Ok(Edit::of(vec![removal(src, attribute.node.start_byte(), attribute.node.end_byte())]));
    };
    match attribute.value {
        None => {
            let name_end = attribute.name.map(|n| n.end_byte()).unwrap_or(attribute.node.end_byte());
            if value.is_empty() {
                return Ok(Edit::default());
            }
            Ok(Edit::of(vec![Splice::insert(name_end, format!("={}", jsx_attribute_value("\"", value)))]))
        }
        Some(node) if node.kind() == "string" => Ok(Edit::of(vec![Splice::new(node.start_byte(), node.end_byte(), jsx_attribute_value(text(node, src), value))])),
        Some(node) if node.kind() == "jsx_expression" => {
            let Some(inner) = expression_of(node) else { return Err(unsupported(format!("`{name}` has an empty expression."))) };
            if literal_inside(inner).is_some() {
                return Ok(Edit::of(vec![Splice::new(inner.start_byte(), inner.end_byte(), js_string(text(inner, src), value))]));
            }
            let literal = match inner.kind() {
                "number" => value.parse::<f64>().is_ok(),
                "true" | "false" => matches!(value, "true" | "false"),
                _ => false,
            };
            if literal {
                return Ok(Edit::of(vec![Splice::new(inner.start_byte(), inner.end_byte(), value.to_owned())]));
            }
            Err(unsupported(format!("`{name}` is computed in code (`{}`); Cortex will make the change.", squash(text(inner, src)))))
        }
        Some(_) => Err(unsupported(format!("`{name}` holds an element; Cortex will make the change."))),
    }
}

/// Where the class list is written: a literal's inside, or the reason it cannot be edited.
enum ClassList {
    /// The inside of a string literal (`start..end`).
    Literal(usize, usize),
    /// No class attribute.
    Absent,
    /// Computed: a sentence naming how.
    Computed(String),
}

fn class_list<'t>(ctx: &Context, element: &Element<'t>) -> (ClassList, Option<Attribute<'t>>) {
    let src = ctx.src;
    let attribute = element.attribute(src, ctx.class_attribute()).or_else(|| element.attribute(src, if ctx.react { "class" } else { "className" }));
    let Some(attribute) = attribute else { return (ClassList::Absent, None) };
    let list = match attribute.value {
        Some(node) if node.kind() == "string" => ClassList::Literal(node.start_byte() + 1, node.end_byte() - 1),
        Some(node) if node.kind() == "jsx_expression" => match expression_of(node) {
            Some(inner) => match literal_inside(inner) {
                Some((start, end)) => ClassList::Literal(start, end),
                None => {
                    let how = match inner.kind() {
                        "call_expression" => format!("by `{}()`", inner.child_by_field_name("function").map(|f| text(f, src)).unwrap_or("a function")),
                        "template_string" => "by a template with `${}`".to_owned(),
                        _ => format!("by `{}`", squash(text(inner, src))),
                    };
                    ClassList::Computed(format!("The classes are computed {how}; Cortex will make the change."))
                }
            },
            None => ClassList::Computed("The class attribute is empty code.".to_owned()),
        },
        Some(_) => ClassList::Computed("The classes are not a plain list; Cortex will make the change.".to_owned()),
        None => ClassList::Computed("The class attribute has no value.".to_owned()),
    };
    (list, Some(attribute))
}

/// Classes to add and remove; utility conflicts are resolved when the project uses them.
pub fn set_class(ctx: &Context, element: &Element, add: &[String], remove: &[String]) -> Step {
    let src = ctx.src;
    match class_list(ctx, element).0 {
        ClassList::Literal(start, end) => {
            let edited = utility::edit_class_list(&src[start..end], add, remove, ctx.tailwind.is_some());
            Ok(Edit::of(vec![Splice::new(start, end, edited)]))
        }
        ClassList::Computed(note) => Err(refuse(reasons::COMPUTED_CLASS, note)),
        ClassList::Absent => {
            if element.is_component() {
                return Err(refuse(reasons::STYLE_IN_CODE, format!("`{}` is a component that may not take a class; Cortex will make the change.", element.name)));
            }
            let added: Vec<&str> = add.iter().map(|c| c.trim()).filter(|c| !c.is_empty()).collect();
            if added.is_empty() {
                return Ok(Edit::default());
            }
            let attribute = format!("{}=\"{}\"", ctx.class_attribute(), added.join(" "));
            element.insertion(src, &attribute).map(|splice| Edit::of(vec![splice])).ok_or_else(|| unsupported("A fragment takes no class."))
        }
    }
}

/// The key of an object member as a property name (`color`, `"--accent"`, `'font-size'`).
fn member_key(pair: Node, src: &str) -> Option<String> {
    let key = pair.child_by_field_name("key")?;
    match key.kind() {
        "property_identifier" => Some(text(key, src).to_owned()),
        "string" => literal_inside(key).map(|(s, e)| src[s..e].to_owned()),
        _ => None,
    }
}

/// The members of an object literal (comments aside).
fn members(object: Node) -> Vec<Node> {
    named_children(object).into_iter().filter(|c| c.kind() != "comment").collect()
}

/// The splices that set `prop` in a `style={{...}}` object literal (an empty value removes it).
fn style_object(src: &str, object: Node, prop: &str, value: &str) -> Vec<Splice> {
    let wanted = [camel(prop), kebab(prop)];
    let all = members(object);
    let found = all.iter().rev().find(|m| m.kind() == "pair" && member_key(**m, src).is_some_and(|k| wanted.contains(&k))).copied();
    // Quotes as the object's strings have them.
    let like = all.iter().filter_map(|m| m.child_by_field_name("value")).find(|v| v.kind() == "string").map(|v| text(v, src).to_owned()).unwrap_or_else(|| "\"".to_owned());
    match (found, value.is_empty()) {
        (Some(pair), false) => match pair.child_by_field_name("value") {
            Some(old) => vec![Splice::new(old.start_byte(), old.end_byte(), js_string(&like, value))],
            None => Vec::new(),
        },
        (Some(pair), true) => {
            // The member with the comma after it, or before it when it is the last.
            let after = pair.next_sibling().filter(|n| n.kind() == ",");
            let before = pair.prev_sibling().filter(|n| n.kind() == ",");
            match (after, before) {
                (Some(comma), _) => {
                    let rest = &src[comma.end_byte()..];
                    let spaces = rest.len() - rest.trim_start_matches([' ', '\t']).len();
                    let (start, end) = (pair.start_byte(), comma.end_byte());
                    if cc_lang_kit::rewrite::alone_on_lines(src, start, end) {
                        let (from, to) = cc_lang_kit::rewrite::line_block(src, start, end);
                        vec![Splice::delete(from, to)]
                    } else {
                        vec![Splice::delete(start, end + spaces)]
                    }
                }
                (None, Some(comma)) => vec![Splice::delete(comma.start_byte(), pair.end_byte())],
                (None, None) => vec![Splice::delete(pair.start_byte(), pair.end_byte())],
            }
        }
        (None, true) => Vec::new(),
        (None, false) => {
            let key = if prop.starts_with("--") { js_string(&like, prop) } else { camel(prop) };
            let entry = format!("{key}: {}", js_string(&like, value));
            let Some(last) = all.last() else {
                return vec![Splice::new(object.start_byte() + 1, object.end_byte() - 1, format!(" {entry} "))];
            };
            let between = &src[last.end_byte()..object.end_byte() - 1];
            let comma = between.trim_start().starts_with(',').then(|| last.end_byte() + between.find(',').unwrap_or(0) + 1);
            let multiline = line_of(src, last.start_byte()) > line_of(src, object.start_byte());
            let indent = indent_at(src, last.start_byte());
            match (multiline, comma) {
                (true, Some(at)) => vec![Splice::insert(at, format!("\n{indent}{entry},"))],
                (true, None) => vec![Splice::insert(last.end_byte(), format!(",\n{indent}{entry}"))],
                (false, Some(at)) => vec![Splice::insert(at, format!(" {entry},"))],
                (false, None) => vec![Splice::insert(last.end_byte(), format!(", {entry}"))],
            }
        }
    }
}

/// The `style` attribute's object literal, or why the style lives in code.
fn style_attribute<'t>(ctx: &Context, element: &Element<'t>) -> Result<Option<(Attribute<'t>, Node<'t>)>, String> {
    let Some(attribute) = element.attribute(ctx.src, "style") else { return Ok(None) };
    let object = attribute.value.filter(|v| v.kind() == "jsx_expression").and_then(expression_of).filter(|inner| inner.kind() == "object");
    match object {
        Some(object) => Ok(Some((attribute, object))),
        None => Err(format!("The style is set in code (`{}`); Cortex will make the change.", squash(text(attribute.node, ctx.src)))),
    }
}

/// One CSS property: a utility class when the project uses them and the value is a token or a
/// step of their scales, else the `style` object (a token's `var()` when the value is one).
pub fn set_style(ctx: &Context, element: &Element, prop: &str, value: &str) -> Step {
    let src = ctx.src;
    let prop = kebab(prop.trim());
    let value = value.trim();
    let style = style_attribute(ctx, element);
    let (classes, _) = class_list(ctx, element);

    if value.is_empty() {
        let mut splices = Vec::new();
        if ctx.tailwind.is_some()
            && let ClassList::Literal(start, end) = classes
        {
            let set = utility::classes_of_property(&src[start..end], &prop);
            if !set.is_empty() {
                splices.push(Splice::new(start, end, utility::edit_class_list(&src[start..end], &[], &set, true)));
            }
        }
        match style {
            Ok(Some((attribute, object))) => {
                let removed = style_object(src, object, &prop, "");
                if !removed.is_empty() && members(object).len() == 1 {
                    splices.push(removal(src, attribute.node.start_byte(), attribute.node.end_byte()));
                } else {
                    splices.extend(removed);
                }
            }
            Ok(None) => {}
            Err(note) if splices.is_empty() => return Err(refuse(reasons::STYLE_IN_CODE, note)),
            Err(_) => {}
        }
        if splices.is_empty() {
            return Ok(Edit::default().noted(format!("This element does not set `{prop}` here.")));
        }
        return Ok(Edit::of(splices));
    }

    let mut computed_note = None;
    if let Some(tailwind) = ctx.tailwind
        && let Some(class) = utility::class_for(tailwind, &prop, value, ctx.tokens)
    {
        match &classes {
            ClassList::Literal(..) | ClassList::Absent if !(matches!(classes, ClassList::Absent) && element.is_component()) => {
                let mut edit = set_class(ctx, element, &[class], &[])?;
                // An inline value of the property would win over the class.
                if let Ok(Some((attribute, object))) = &style {
                    let removed = style_object(src, *object, &prop, "");
                    if !removed.is_empty() && members(*object).len() == 1 {
                        edit.splices.push(removal(src, attribute.node.start_byte(), attribute.node.end_byte()));
                    } else {
                        edit.splices.extend(removed);
                    }
                }
                return Ok(edit);
            }
            ClassList::Computed(_) => computed_note = Some("The classes are computed, so this is written as an inline style."),
            _ => {}
        }
    }

    let written = utility::var_for(value, ctx.tokens).unwrap_or_else(|| value.to_owned());
    let note = computed_note.unwrap_or("Written as an inline style on this element.");
    match style {
        Err(why) => Err(refuse(reasons::STYLE_IN_CODE, why)),
        Ok(Some((_, object))) => Ok(Edit::of(style_object(src, object, &prop, &written)).noted(note)),
        Ok(None) => {
            if element.is_component() {
                return Err(refuse(reasons::STYLE_IN_CODE, format!("`{}` is a component that may not take a style; Cortex will make the change.", element.name)));
            }
            let key = if prop.starts_with("--") { js_string("\"", &prop) } else { camel(&prop) };
            let attribute = format!("style={{{{ {key}: {} }}}}", js_string("\"", &written));
            element.insertion(src, &attribute).map(|splice| Edit::of(vec![splice]).noted(note)).ok_or_else(|| unsupported("A fragment takes no style."))
        }
    }
}

/// The node with the parentheses around it.
fn outermost(node: Node) -> Node {
    let mut current = node;
    while let Some(parent) = current.parent().filter(|p| p.kind() == "parenthesized_expression") {
        current = parent;
    }
    current
}

/// Take the element away: as a child of an element, as the right of `cond && <X/>` (the whole
/// `{...}` goes), as a branch of a ternary (it becomes `null`).
pub fn remove(ctx: &Context, element: &Element) -> Step {
    let src = ctx.src;
    let outer = outermost(element.node);
    let Some(parent) = outer.parent() else { return Err(unsupported("This element has no parent.")) };
    match parent.kind() {
        "jsx_element" => Ok(Edit::of(vec![removal(src, outer.start_byte(), outer.end_byte())])),
        "binary_expression"
            if parent.child_by_field_name("operator").is_some_and(|o| text(o, src) == "&&") && parent.child_by_field_name("right").is_some_and(|r| r.id() == outer.id()) =>
        {
            let condition = outermost(parent);
            match condition.parent().filter(|p| p.kind() == "jsx_expression") {
                Some(expression) if expression.parent().is_some_and(|p| p.kind() == "jsx_element") => {
                    Ok(Edit::of(vec![removal(src, expression.start_byte(), expression.end_byte())]))
                }
                _ => Err(unsupported("This element is shown under a condition in code; Cortex will make the change.")),
            }
        }
        "ternary_expression" => Ok(Edit::of(vec![Splice::new(outer.start_byte(), outer.end_byte(), "null")])),
        _ => Err(unsupported("This element is what the code around it returns; Cortex will make the change.")),
    }
}

/// A copy right after the element, when it is a child of another element.
pub fn duplicate(ctx: &Context, element: &Element) -> Step {
    if !element.node.parent().is_some_and(|p| p.kind() == "jsx_element") {
        return Err(unsupported("Only an element inside another element can be copied in place; Cortex will make the change."));
    }
    Ok(Edit::of(vec![copy_after(ctx.src, element.node.start_byte(), element.node.end_byte())]))
}

/// Where a move goes.
#[derive(Debug, Clone, Copy)]
pub enum Target {
    Before(usize),
    After(usize),
    End,
}

/// Move the element within its parent element.
pub fn move_to(ctx: &Context, root: Node, element: &Element, target: Target) -> Step {
    let parent = element.node.parent().filter(|p| p.kind() == "jsx_element").ok_or_else(|| unsupported("Only an element inside another element moves; Cortex will make the change."))?;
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
            let close = parent.child_by_field_name("close_tag").ok_or_else(|| unsupported("The parent has no end to move to."))?;
            Destination::End(close.start_byte(), close.end_byte())
        }
    };
    Ok(Edit::of(movement(ctx.src, element.node.start_byte(), element.node.end_byte(), destination)))
}

/// A list the element is drawn once per item of: its name as written, and the lines of its
/// items when the list is written out in this file.
pub struct Repeat {
    pub list: String,
    pub items: Option<Vec<u32>>,
}

/// The lines of an array literal's items.
fn item_lines(array: Node, src: &str) -> Vec<u32> {
    named_children(array).into_iter().filter(|c| c.kind() != "comment").map(|c| line_of(src, c.start_byte())).collect()
}

/// The array literal a name is declared with in the file (`const plans = [...]`).
fn declared_array<'t>(root: Node<'t>, name: &str, src: &str) -> Option<Node<'t>> {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "variable_declarator"
            && node.child_by_field_name("name").is_some_and(|n| text(n, src) == name)
            && let Some(value) = node.child_by_field_name("value").map(unwrap)
            && value.kind() == "array"
        {
            return Some(value);
        }
        stack.extend(named_children(node));
    }
    None
}

/// When the element is drawn by a `.map(` / `.flatMap(` callback or `Array.from(..., fn)`: the
/// list. The walk stops at the first function that is not such a callback (the component).
pub fn repeated(ctx: &Context, root: Node, element: &Element) -> Option<Repeat> {
    let src = ctx.src;
    let mut current = element.node.parent();
    while let Some(node) = current {
        if matches!(node.kind(), "arrow_function" | "function_expression" | "function") {
            let call = node.parent().filter(|p| p.kind() == "arguments").and_then(|a| a.parent()).filter(|c| c.kind() == "call_expression")?;
            let function = call.child_by_field_name("function")?;
            if function.kind() == "member_expression"
                && function.child_by_field_name("property").is_some_and(|p| matches!(text(p, src), "map" | "flatMap"))
            {
                let receiver = unwrap(function.child_by_field_name("object")?);
                let items = match receiver.kind() {
                    "array" => Some(item_lines(receiver, src)),
                    "identifier" => declared_array(root, text(receiver, src), src).map(|array| item_lines(array, src)),
                    _ => None,
                };
                return Some(Repeat { list: squash(text(receiver, src)), items });
            }
            if text(function, src) == "Array.from" {
                return Some(Repeat { list: "Array.from(...)".to_owned(), items: None });
            }
            return None;
        }
        current = node.parent();
    }
    None
}

/// The component the element belongs to: the nearest enclosing function, class or variable with
/// a capitalised name.
pub fn component_of(element: &Element, src: &str) -> Option<String> {
    let mut current = element.node.parent();
    while let Some(node) = current {
        let name = match node.kind() {
            "function_declaration" | "generator_function_declaration" | "class_declaration" | "class" | "variable_declarator" => node.child_by_field_name("name").map(|n| text(n, src)),
            _ => None,
        };
        if let Some(name) = name.filter(|n| n.starts_with(|c: char| c.is_ascii_uppercase())) {
            return Some(name.to_owned());
        }
        current = node.parent();
    }
    None
}

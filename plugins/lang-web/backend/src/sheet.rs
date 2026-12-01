//! Declarations edited in place in stylesheets: the value of the rule that sets a property for an
//! element (a rule whose selector is exactly one of the element's classes or its id), and a
//! custom property's value where it is defined. Only the value's bytes change; the stylesheet's
//! own formatting stays. Stylesheets are the page's `<style>` blocks (parsed over the page's text,
//! so positions are the page's) and the files its `<link rel="stylesheet">` name.

use crate::css::Dialect;
use crate::html;
use crate::paths;
use cc_lang_kit::markup::Element;
use cc_lang_kit::rewrite::{Refusal, declarations, extension, line_of, not_found, unsupported};
use cc_lang_kit::syntax::{children, named_children, text};
use cc_lang_kit::tree_sitter::{Node, Parser, Range, Tree};
use std::path::Path;

/// A stylesheet: the file it is in, its text and its trees (one per `<style>` block of a page,
/// one for a stylesheet file).
pub struct Sheet {
    pub path: String,
    pub text: String,
    pub trees: Vec<Tree>,
}

/// The dialect of a stylesheet file by its extension.
pub fn dialect_of(path: &str) -> Option<Dialect> {
    match extension(path).as_str() {
        "css" => Some(Dialect::Css),
        "scss" => Some(Dialect::Scss),
        "less" => Some(Dialect::Less),
        _ => None,
    }
}

/// A stylesheet file parsed whole.
pub fn file_sheet(path: &str, text: String) -> Option<Sheet> {
    let dialect = dialect_of(path)?;
    let mut parser = Parser::new();
    parser.set_language(&dialect.language()).ok()?;
    let tree = parser.parse(&text, None)?;
    Some(Sheet { path: path.to_owned(), text, trees: vec![tree] })
}

/// The `<style>` blocks of a page, each parsed over the page's text.
pub fn page_sheet(path: &str, page: &str, page_root: Node) -> Sheet {
    let mut trees = Vec::new();
    let mut stack = vec![page_root];
    let mut blocks = Vec::new();
    while let Some(node) = stack.pop() {
        if node.kind() == "style_element" {
            if let Some(raw) = named_children(node).into_iter().find(|c| c.kind() == "raw_text") {
                blocks.push(raw);
            }
            continue;
        }
        stack.extend(named_children(node));
    }
    blocks.sort_by_key(|raw| raw.start_byte());
    for raw in blocks {
        let mut parser = Parser::new();
        if parser.set_language(&Dialect::Css.language()).is_err() {
            continue;
        }
        let range = Range { start_byte: raw.start_byte(), end_byte: raw.end_byte(), start_point: raw.start_position(), end_point: raw.end_position() };
        if parser.set_included_ranges(&[range]).is_err() {
            continue;
        }
        if let Some(tree) = parser.parse(page, None) {
            trees.push(tree);
        }
    }
    Sheet { path: path.to_owned(), text: page.to_owned(), trees }
}

/// The stylesheet files a page links (`<link rel="stylesheet" href>`), in document order, that
/// exist in the project.
pub fn linked(root: &Path, page_path: &str, page: &str, page_root: Node) -> Vec<String> {
    let mut found: Vec<(usize, String)> = Vec::new();
    let mut base: Option<String> = None;
    let mut stack = vec![page_root];
    while let Some(node) = stack.pop() {
        if let Some(element) = Element::of(node, page) {
            let name = element.name.to_ascii_lowercase();
            let attribute = |wanted: &str| element.attribute(page, wanted).and_then(|a| a.value_text(page)).map(html::decode_entities);
            if name == "base" && base.is_none() {
                base = attribute("href");
            }
            if name == "link"
                && attribute("rel").is_some_and(|rel| rel.split_whitespace().any(|word| word.eq_ignore_ascii_case("stylesheet")))
                && let Some(href) = attribute("href")
            {
                found.push((node.start_byte(), href));
            }
        }
        stack.extend(named_children(node));
    }
    found.sort_by_key(|(at, _)| *at);
    let base_dir = base.and_then(|href| {
        let (dir, usable) = paths::base_dir(Some(root), page_path, &href);
        if usable { dir } else { None }
    });
    found.into_iter().filter_map(|(_, href)| paths::resolve(Some(root), page_path, base_dir.as_deref(), &href)).collect()
}

/// A declaration's value as a byte range of the sheet's text (without `!important`).
fn value_range(declaration: Node, src: &str) -> Option<(usize, usize)> {
    let start = declaration.start_byte();
    let found = declarations(text(declaration, src)).into_iter().next()?;
    Some((start + found.value_start, start + found.value_end))
}

/// The lowercased property a declaration sets.
fn property(declaration: Node, src: &str) -> Option<String> {
    named_children(declaration).into_iter().find(|c| c.kind() == "property_name").map(|p| text(p, src).trim().to_ascii_lowercase())
}

/// The rule sets at the top of a sheet (rules inside `@media` and the like apply only at some
/// sizes and are left alone).
fn top_rules(root: Node) -> Vec<Node> {
    named_children(root).into_iter().filter(|c| c.kind() == "rule_set").collect()
}

/// Whether one of a rule's selectors is exactly `key` (`.card` or `#hero`, nothing else).
fn selects(rule: Node, src: &str, key: &str) -> bool {
    let Some(selectors) = named_children(rule).into_iter().find(|c| c.kind() == "selectors") else { return false };
    named_children(selectors).into_iter().any(|selector| {
        let simple = match selector.kind() {
            "class_selector" => named_children(selector).iter().all(|c| c.kind() == "class_name"),
            "id_selector" => named_children(selector).iter().all(|c| c.kind() == "id_name"),
            _ => false,
        };
        simple && text(selector, src).trim() == key
    })
}

/// The last declaration of `prop` in a rule's block.
fn declaration_in<'t>(rule: Node<'t>, src: &str, prop: &str) -> Option<Node<'t>> {
    let block = named_children(rule).into_iter().find(|c| c.kind() == "block")?;
    named_children(block).into_iter().rev().find(|d| d.kind() == "declaration" && property(*d, src).as_deref() == Some(prop))
}

/// Where a style change for an element is written in a stylesheet.
pub struct RuleValue {
    /// Index of the sheet in the list searched.
    pub sheet: usize,
    pub start: usize,
    pub end: usize,
    /// The selector (`.card`, `#hero`).
    pub key: String,
    pub line: u32,
}

/// The value of `prop` in the rule that sets it for the element: among rules whose selector is
/// exactly the element's id or one of its classes and that declare the property, an id rule
/// before a class rule, then the last in cascade order (sheets in order, rules in order).
pub fn rule_value(sheets: &[Sheet], keys: &[String], prop: &str) -> Option<RuleValue> {
    let mut best: Option<(bool, usize, RuleValue)> = None;
    let mut order = 0usize;
    for (index, sheet) in sheets.iter().enumerate() {
        for tree in &sheet.trees {
            for rule in top_rules(tree.root_node()) {
                order += 1;
                let Some(key) = keys.iter().find(|key| selects(rule, &sheet.text, key)) else { continue };
                let Some(declaration) = declaration_in(rule, &sheet.text, prop) else { continue };
                let Some((start, end)) = value_range(declaration, &sheet.text) else { continue };
                let id = key.starts_with('#');
                let better = best.as_ref().is_none_or(|(best_id, best_order, _)| (id, order) > (*best_id, *best_order));
                if better {
                    let found = RuleValue { sheet: index, start, end, key: key.clone(), line: line_of(&sheet.text, declaration.start_byte()) };
                    best = Some((id, order, found));
                }
            }
        }
    }
    best.map(|(_, _, found)| found)
}

/// Selectors that hold the default theme's custom properties.
fn default_scope(selector: &str) -> bool {
    matches!(selector.trim(), ":root" | "html" | ":host" | "*" | "" | "@theme" | "@theme inline")
}

/// The selector or at-rule a declaration stands in (`:root`, `[data-theme="dark"]`, `@theme`).
fn scope_of(declaration: Node, src: &str) -> String {
    let mut current = declaration.parent();
    while let Some(node) = current {
        match node.kind() {
            "rule_set" => return named_children(node).into_iter().find(|c| c.kind() == "selectors").map(|s| text(s, src).trim().to_owned()).unwrap_or_default(),
            "at_rule" => {
                let head: String = children(node).into_iter().take_while(|c| c.kind() != "block").map(|c| text(c, src)).collect::<Vec<_>>().join(" ");
                return head.trim().to_owned();
            }
            _ => current = node.parent(),
        }
    }
    String::new()
}

/// The value of custom property `name` where it is defined in the sheet: the declaration on
/// `line` when given, else the default theme's (`:root`, `html`, `@theme`; the last of them), else
/// the only one.
pub fn var_value(sheet: &Sheet, name: &str, line: Option<u32>) -> Result<(usize, usize), Refusal> {
    let mut found: Vec<(Node, String)> = Vec::new();
    for tree in &sheet.trees {
        let mut stack = vec![tree.root_node()];
        while let Some(node) = stack.pop() {
            if node.kind() == "declaration" {
                if property(node, &sheet.text).as_deref() == Some(name.to_ascii_lowercase().as_str()) {
                    found.push((node, scope_of(node, &sheet.text)));
                }
                continue;
            }
            stack.extend(named_children(node));
        }
    }
    found.sort_by_key(|(node, _)| node.start_byte());
    if found.is_empty() {
        return Err(not_found(format!("`{name}` is not defined in {}.", sheet.path)));
    }
    let chosen = match line {
        Some(line) => found.iter().find(|(node, _)| line_of(&sheet.text, node.start_byte()) == line).ok_or_else(|| not_found(format!("`{name}` is not defined on line {line} of {}.", sheet.path)))?,
        None => match found.iter().rfind(|(_, scope)| default_scope(scope)) {
            Some(default) => default,
            None if found.len() == 1 => &found[0],
            None => {
                let scopes: Vec<&str> = found.iter().map(|(_, scope)| scope.as_str()).collect();
                return Err(unsupported(format!("`{name}` is defined for several themes ({}); say which line to change.", scopes.join(", "))));
            }
        },
    };
    value_range(chosen.0, &sheet.text).ok_or_else(|| unsupported(format!("`{name}` has no value to change.")))
}

//! A token's value changed where it is defined, the value literal alone: Design Tokens (DTCG) or
//! Style Dictionary JSON (`$value` / `value`, by the token's path `color.brand.primary`), and a
//! Tailwind config's theme (`theme.extend` before `theme`, by the token's place
//! `colors.brand.500`; a group's `DEFAULT` stands for the group). The names are the ones the
//! design plugin's token reader gives. A value that is computed (a function of the theme, an
//! imported palette) is answered with a reason, not rewritten.

use cc_lang_kit::rewrite::{Refusal, Splice, js_string_inner, not_found, unsupported};
use cc_lang_kit::syntax::{named_children, text};
use cc_lang_kit::tree_sitter::{Language, Node, Parser};

/// File names and folders of token files (as the design plugin reads them).
pub const TOKEN_FILES: &[&str] = &["*.tokens.json", "*.tokens", "tokens.json", "design-tokens.json", "design.tokens.json", "**/tokens/**/*.json", "**/design-tokens/**/*.json"];
pub const TAILWIND_CONFIGS: &[&str] = &["tailwind.config.js", "tailwind.config.cjs", "tailwind.config.mjs", "tailwind.config.ts", "tailwind.config.cts", "tailwind.config.mts"];

fn parse(language: Language, src: &str) -> Option<cc_lang_kit::tree_sitter::Tree> {
    let mut parser = Parser::new();
    parser.set_language(&language).ok()?;
    parser.parse(src, None)
}

/// A JSON string's inside, unescaped well enough to compare keys.
fn json_key(node: Node, src: &str) -> Option<String> {
    (node.kind() == "string").then(|| {
        let raw = text(node, src);
        raw.get(1..raw.len().saturating_sub(1)).unwrap_or("").replace("\\\"", "\"")
    })
}

/// The value of the member `key` of a JSON object.
fn json_member<'t>(object: Node<'t>, src: &str, key: &str) -> Option<Node<'t>> {
    named_children(object)
        .into_iter()
        .filter(|c| c.kind() == "pair")
        .find(|pair| pair.child_by_field_name("key").and_then(|k| json_key(k, src)).as_deref() == Some(key))
        .and_then(|pair| pair.child_by_field_name("value"))
}

/// The inside of a JSON string for `value`.
fn json_inner(value: &str) -> String {
    let quoted = serde_json::to_string(value).unwrap_or_else(|_| format!("\"{value}\""));
    quoted[1..quoted.len() - 1].to_owned()
}

/// `16px` / `1.5rem` as a number and a unit.
fn number_and_unit(value: &str) -> Option<(String, &'static str)> {
    let value = value.trim();
    for unit in ["px", "rem", "em", "ms", "s", "%"] {
        if let Some(number) = value.strip_suffix(unit)
            && number.trim().parse::<f64>().is_ok()
        {
            return Some((number.trim().to_owned(), unit));
        }
    }
    None
}

/// The splices that set a token in a DTCG / Style Dictionary JSON file, and a note when the
/// token was an alias.
pub fn json(src: &str, name: &str, value: &str) -> Result<(Vec<Splice>, Option<String>), Refusal> {
    let tree = parse(tree_sitter_json::LANGUAGE.into(), src).ok_or_else(|| unsupported("The token file could not be parsed."))?;
    let mut node = named_children(tree.root_node()).into_iter().find(|c| c.kind() == "object").ok_or_else(|| unsupported("The token file holds no object."))?;
    for segment in name.split('.') {
        node = json_member(node, src, segment).filter(|n| n.kind() == "object").ok_or_else(|| not_found(format!("The token `{name}` is not in this file.")))?;
    }
    let held = json_member(node, src, "$value").or_else(|| json_member(node, src, "value")).ok_or_else(|| not_found(format!("`{name}` is a group, not a token.")))?;
    match held.kind() {
        "string" => {
            let inner = (held.start_byte() + 1, held.end_byte() - 1);
            let was = &src[inner.0..inner.1];
            let note = (was.starts_with('{') && was.ends_with('}')).then(|| format!("`{name}` named another token ({was}); it now holds its own value."));
            Ok((vec![Splice::new(inner.0, inner.1, json_inner(value))], note))
        }
        "number" => {
            let number = value.trim();
            if number.parse::<f64>().is_err() {
                return Err(unsupported(format!("`{name}` holds a number; give it a number.")));
            }
            Ok((vec![Splice::new(held.start_byte(), held.end_byte(), number.to_owned())], None))
        }
        "object" => {
            // A dimension `{value, unit}`: the two literals.
            if let (Some(amount), Some(unit)) = (json_member(held, src, "value"), json_member(held, src, "unit"))
                && amount.kind() == "number"
                && unit.kind() == "string"
                && let Some((number, new_unit)) = number_and_unit(value)
            {
                return Ok((
                    vec![Splice::new(amount.start_byte(), amount.end_byte(), number), Splice::new(unit.start_byte() + 1, unit.end_byte() - 1, new_unit.to_owned())],
                    None,
                ));
            }
            Err(unsupported(format!("`{name}` is written as parts (a colour's components, a shadow); Cortex will make the change.")))
        }
        _ => Err(unsupported(format!("`{name}` holds a value of another kind; Cortex will make the change."))),
    }
}

/// A key of a JavaScript object member as written (`brand`, `"brand-dark"`, `500`).
fn js_key(pair: Node, src: &str) -> Option<String> {
    let key = pair.child_by_field_name("key")?;
    match key.kind() {
        "property_identifier" | "number" => Some(text(key, src).to_owned()),
        "string" => {
            let raw = text(key, src);
            Some(raw.get(1..raw.len().saturating_sub(1)).unwrap_or("").to_owned())
        }
        _ => None,
    }
}

/// The value of member `key` of an object literal, with wrappers (`as const`, parentheses) taken
/// off.
fn js_member<'t>(object: Node<'t>, src: &str, key: &str) -> Option<Node<'t>> {
    named_children(object)
        .into_iter()
        .rev()
        .find(|pair| pair.kind() == "pair" && js_key(*pair, src).as_deref() == Some(key))
        .and_then(|pair| pair.child_by_field_name("value"))
        .map(unwrap)
}

fn unwrap(node: Node) -> Node {
    let mut current = node;
    while matches!(current.kind(), "parenthesized_expression" | "as_expression" | "satisfies_expression") {
        match named_children(current).into_iter().next() {
            Some(inner) => current = inner,
            None => break,
        }
    }
    current
}

/// The first `theme: {...}` member of the file.
fn theme<'t>(root: Node<'t>, src: &str) -> Option<Node<'t>> {
    let mut stack = vec![root];
    while let Some(node) = stack.pop() {
        if node.kind() == "pair"
            && js_key(node, src).as_deref() == Some("theme")
            && let Some(value) = node.child_by_field_name("value").map(unwrap)
            && value.kind() == "object"
        {
            return Some(value);
        }
        let mut inner = named_children(node);
        inner.reverse();
        stack.extend(inner);
    }
    None
}

/// The node a path of keys names under `object`; a group's `DEFAULT` when the path ends on a
/// group.
fn walk<'t>(object: Node<'t>, src: &str, path: &[&str]) -> Option<Node<'t>> {
    let mut node = object;
    for segment in path {
        if node.kind() != "object" {
            return None;
        }
        node = js_member(node, src, segment)?;
    }
    if node.kind() == "object" {
        return js_member(node, src, "DEFAULT");
    }
    Some(node)
}

/// The splices that set a token in a Tailwind config's theme.
pub fn tailwind(src: &str, name: &str, value: &str) -> Result<Vec<Splice>, Refusal> {
    let tree = parse(tree_sitter_typescript::LANGUAGE_TYPESCRIPT.into(), src).ok_or_else(|| unsupported("The Tailwind config could not be parsed."))?;
    let theme = theme(tree.root_node(), src).ok_or_else(|| not_found("The Tailwind config has no `theme` object."))?;
    let path: Vec<&str> = name.split('.').collect();
    let extended = js_member(theme, src, "extend").filter(|e| e.kind() == "object").and_then(|extend| walk(extend, src, &path));
    let held = extended.or_else(|| walk(theme, src, &path)).ok_or_else(|| not_found(format!("The token `{name}` is not written in the theme.")))?;
    match held.kind() {
        "string" => Ok(vec![Splice::new(held.start_byte() + 1, held.end_byte() - 1, js_string_inner(text(held, src), value))]),
        "template_string" if !named_children(held).iter().any(|c| c.kind() == "template_substitution") => {
            Ok(vec![Splice::new(held.start_byte() + 1, held.end_byte() - 1, js_string_inner(text(held, src), value))])
        }
        "number" if value.trim().parse::<f64>().is_ok() => Ok(vec![Splice::new(held.start_byte(), held.end_byte(), value.trim().to_owned())]),
        _ => Err(unsupported(format!("`{name}` is computed in the config (`{}`); Cortex will make the change.", text(held, src)))),
    }
}

/// The class suffix a Tailwind token gives (`colors.brand.500` -> `brand-500`).
pub fn utility_suffix(name: &str) -> Option<String> {
    let (_, rest) = name.split_once('.')?;
    let parts: Vec<&str> = rest.split('.').filter(|part| *part != "DEFAULT").collect();
    (!parts.is_empty()).then(|| parts.join("-"))
}

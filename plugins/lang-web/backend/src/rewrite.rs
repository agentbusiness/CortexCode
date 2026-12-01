//! `rewrite`: exact edits of HTML pages, stylesheets and token files.
//!
//! - Elements of `.html` pages ([`cc_lang_kit::markup`]). A style change is written, in order:
//!   in the element's own `style` when it already sets the property (it wins), as a utility
//!   class when the project uses them and the value is a token or on their scales, as the value
//!   of the stylesheet rule that sets the property for the element (a rule whose selector is
//!   exactly the element's id or one of its classes, in a linked stylesheet or the page's
//!   `<style>`; [`crate::sheet`]), else as an inline style, said so.
//! - `set_var`: a custom property's value where it is defined (`.css`, `.scss`, `.less`, a
//!   page's `<style>`); it reaches the whole app.
//! - `set_token`: a token's value in a Design Tokens JSON file or a Tailwind config
//!   ([`crate::tokens`]); it reaches the whole app.

use crate::html;
use crate::sheet::{self, Sheet};
use crate::tokens;
use cc_lang_kit::cc_protocol::RpcError;
use cc_lang_kit::cc_protocol::contracts::lang::{Place, RewriteOp, RewriteParams, RewriteResult, RewriteTarget, path_matches, reaches, reasons};
use cc_lang_kit::markup::{self, Element, Flavor};
use cc_lang_kit::rewrite::{
    self, Edit, MARKUP_FILES, Splice, Step, apply, class_uses, declarations, extension, file_name, kebab, line_of, offset_of, project_files, read_source, refused, unsupported, var_uses,
    written,
};
use cc_lang_kit::tree_sitter::Node;
use cc_lang_kit::utility;
use std::path::Path;

const ELEMENT_OPS: &[&str] = &["set_text", "set_style", "set_attr", "move", "remove", "duplicate", "set_class"];

fn owned(items: &[&str]) -> Vec<String> {
    items.iter().map(|item| (*item).to_owned()).collect()
}

/// What this plugin edits.
pub fn targets() -> Vec<RewriteTarget> {
    let mut page_ops = owned(ELEMENT_OPS);
    page_ops.push("set_var".to_owned());
    let mut token_files = owned(tokens::TOKEN_FILES);
    token_files.extend(owned(tokens::TAILWIND_CONFIGS));
    vec![
        RewriteTarget { files: owned(&["*.html", "*.htm"]), ops: page_ops },
        RewriteTarget { files: owned(&["*.css", "*.scss", "*.less"]), ops: owned(&["set_var"]) },
        RewriteTarget { files: token_files, ops: owned(&["set_token"]) },
    ]
}

fn is_page(path: &str) -> bool {
    matches!(extension(path).as_str(), "html" | "htm")
}

pub fn rewrite(params: RewriteParams) -> Result<RewriteResult, RpcError> {
    let path = params.path.clone();
    let root = Path::new(&params.root).to_path_buf();
    let (_, src) = read_source(&params.root, &path)?;
    match &params.op {
        RewriteOp::SetToken { name, value } => Ok(set_token(&root, &path, &src, name, value)),
        RewriteOp::SetVar { name, value } => Ok(set_var(&root, &path, &src, name, value, params.at.map(|at| at.line))),
        _ if is_page(&path) => {
            let Some(at) = params.at else {
                return Err(RpcError::invalid_params("`at` (the element's line and column) is required for an element change"));
            };
            let Some(offset) = offset_of(&src, at) else {
                return Ok(refused(&path, rewrite::not_found(format!("{path} has no line {} column {}; it changed since the page was built.", at.line, at.col))));
            };
            Ok(page_rewrite(&params, &root, &src, offset))
        }
        _ => Ok(refused(&path, unsupported(format!("{path}: this plugin edits elements of pages, custom properties and tokens only.")))),
    }
}

/// The places where the utility classes of a Tailwind theme value are used: `-<suffix>` ending a
/// class on a line that names a class (`bg-brand-500` for `brand-500`).
fn utility_uses(root: &Path, suffix: &str) -> Vec<Place> {
    let needle = format!("-{suffix}");
    let word = |c: char| c.is_alphanumeric() || matches!(c, '-' | '_' | '/' | '.');
    let mut out = Vec::new();
    for path in project_files(root, &|path| MARKUP_FILES.contains(&extension(path).as_str())) {
        let Ok(text) = std::fs::read_to_string(root.join(&path)) else { continue };
        for (at, _) in text.match_indices(needle.as_str()) {
            if text[at + needle.len()..].chars().next().is_some_and(word) {
                continue;
            }
            let row = rewrite::line_start(&text, at);
            if !text[row..at].contains("class") {
                continue;
            }
            out.push(Place { path: path.clone(), line: line_of(&text, at) });
        }
    }
    out
}

/// The class suffix a Tailwind v4 theme variable gives (`--color-brand` -> `brand`).
fn theme_variable_suffix(name: &str) -> Option<&str> {
    ["--color-", "--spacing-", "--text-", "--radius-", "--shadow-", "--font-weight-", "--font-", "--leading-", "--tracking-"]
        .iter()
        .find_map(|prefix| name.strip_prefix(prefix))
        .filter(|rest| !rest.is_empty())
}

fn set_var(root: &Path, path: &str, src: &str, name: &str, value: &str, line: Option<u32>) -> RewriteResult {
    if !name.starts_with("--") {
        return refused(path, unsupported(format!("`{name}` is not a custom property (they start with `--`).")));
    }
    let sheet: Sheet = if is_page(path) {
        let Some(tree) = markup::parse(&html::language(), src, Flavor::Html) else { return refused(path, markup::unparsable(path)) };
        sheet::page_sheet(path, src, tree.root_node())
    } else {
        match sheet::file_sheet(path, src.to_owned()) {
            Some(sheet) => sheet,
            None => return refused(path, unsupported(format!("{path} is not a stylesheet this plugin edits."))),
        }
    };
    let (start, end) = match sheet::var_value(&sheet, name, line) {
        Ok(range) => range,
        Err(refusal) => return refused(path, refusal),
    };
    let mut places = var_uses(root, name, MARKUP_FILES);
    if let Some(suffix) = theme_variable_suffix(name) {
        places.extend(utility_uses(root, suffix));
    }
    places.sort_by(|a, b| a.path.cmp(&b.path).then(a.line.cmp(&b.line)));
    places.dedup();
    written(path, src, Edit::of(vec![Splice::new(start, end, value.trim().to_owned())]), reaches::TOKEN).with_places(places)
}

fn set_token(root: &Path, path: &str, src: &str, name: &str, value: &str) -> RewriteResult {
    if tokens::TAILWIND_CONFIGS.contains(&file_name(path)) {
        return match tokens::tailwind(src, name, value) {
            Ok(splices) => {
                let places = tokens::utility_suffix(name).map(|suffix| utility_uses(root, &suffix)).unwrap_or_default();
                written(path, src, Edit::of(splices), reaches::TOKEN).with_places(places)
            }
            Err(refusal) => refused(path, refusal),
        };
    }
    if tokens::TOKEN_FILES.iter().any(|glob| path_matches(glob, path)) {
        return match tokens::json(src, name, value) {
            Ok((splices, note)) => {
                let edit = Edit { splices, note };
                written(path, src, edit, reaches::TOKEN)
            }
            Err(refusal) => refused(path, refusal),
        };
    }
    refused(path, unsupported(format!("{path} is not a token file this plugin edits.")))
}

/// A move's target in the page.
fn move_target(src: &str, op: &RewriteOp) -> Result<markup::Target, String> {
    let RewriteOp::Move { before_sibling, after_sibling, into_parent_end } = op else { return Err("not a move".to_owned()) };
    let given = usize::from(before_sibling.is_some()) + usize::from(after_sibling.is_some()) + usize::from(*into_parent_end);
    if given != 1 {
        return Err("A move names exactly one of before_sibling, after_sibling, into_parent_end.".to_owned());
    }
    let past = "The sibling's position is past the end of the file.";
    Ok(match (before_sibling, after_sibling) {
        (Some(at), _) => markup::Target::Before(offset_of(src, *at).ok_or(past)?),
        (_, Some(at)) => markup::Target::After(offset_of(src, *at).ok_or(past)?),
        _ => markup::Target::End,
    })
}

fn page_rewrite(params: &RewriteParams, root: &Path, src: &str, offset: usize) -> RewriteResult {
    let path = params.path.as_str();
    let Some(tree) = markup::parse(&html::language(), src, Flavor::Html) else { return refused(path, markup::unparsable(path)) };
    let Some(node) = markup::element_at(tree.root_node(), offset) else {
        return refused(path, rewrite::not_found("No element starts there; the file changed since the page was built."));
    };
    let Some(element) = Element::of(node, src) else { return refused(path, rewrite::not_found("No element starts there.")) };
    if element.tag.has_error() {
        return refused(path, unsupported("This element's tag could not be read; Cortex will make the change."));
    }
    let tailwind = if matches!(params.op, RewriteOp::SetStyle { .. } | RewriteOp::SetClass { .. }) { utility::detect(root) } else { None };
    let flavor = Flavor::Html;
    let step: Step = match &params.op {
        RewriteOp::SetStyle { prop, value } => return page_style(params, root, src, tree.root_node(), &element, tailwind, prop, value),
        RewriteOp::SetText { text } => markup::set_text(src, flavor, &element, text),
        RewriteOp::SetAttr { name, value } => markup::set_attr(src, flavor, &element, name, value.as_deref()),
        RewriteOp::SetClass { add, remove } => markup::set_class(src, flavor, &element, add, remove, tailwind.is_some()),
        RewriteOp::Remove => markup::remove(src, flavor, &element),
        RewriteOp::Duplicate => markup::duplicate(src, flavor, &element),
        RewriteOp::Move { .. } => match move_target(src, &params.op) {
            Ok(target) => markup::move_to(src, flavor, tree.root_node(), &element, target),
            Err(why) => Err(unsupported(why)),
        },
        RewriteOp::SetVar { .. } | RewriteOp::SetToken { .. } => Err(unsupported("Not an element change.")),
    };
    finish(path, src, &element, step)
}

/// A written element edit of the page: `repeated` when a template loop draws the element.
fn finish(path: &str, src: &str, element: &Element, step: Step) -> RewriteResult {
    let edit = match step {
        Ok(edit) => edit,
        Err(refusal) => return refused(path, refusal),
    };
    if let Some(note) = markup::repeated(src, Flavor::Html, element) {
        let mut result = written(path, src, edit, reaches::LIST);
        if result.content.is_some() {
            result.applied = false;
            result.reason = Some(reasons::REPEATED.to_owned());
            result.note = Some(format!("{note} The change reaches every item."));
        }
        return result;
    }
    written(path, src, edit, reaches::ELEMENT)
}

/// Class names of the element's plain `class` that a selector can name as they are.
fn plain_keys(src: &str, element: &Element) -> Vec<String> {
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '-' || c == '_';
    let mut keys = Vec::new();
    if let Some(id) = element.attribute(src, "id").filter(|a| markup::bound_name(Flavor::Html, a, src).is_none()).and_then(|a| a.value_text(src))
        && !id.is_empty()
        && id.chars().all(plain)
    {
        keys.push(format!("#{id}"));
    }
    if let Some(list) = element.attribute(src, "class").filter(|a| markup::bound_name(Flavor::Html, a, src).is_none()).and_then(|a| a.value_text(src)) {
        keys.extend(list.split_whitespace().filter(|class| class.chars().all(plain)).map(|class| format!(".{class}")));
    }
    keys
}

#[allow(clippy::too_many_arguments)]
fn page_style(params: &RewriteParams, root: &Path, src: &str, page_root: Node, element: &Element, tailwind: Option<utility::Tailwind>, prop: &str, value: &str) -> RewriteResult {
    let path = params.path.as_str();
    let flavor = Flavor::Html;
    let prop = kebab(prop.trim());
    let value = value.trim();
    let inline = element.attribute(src, "style").filter(|a| markup::bound_name(flavor, a, src).is_none()).and_then(|a| a.value_text(src)).unwrap_or("");
    let inline_sets = declarations(inline).iter().any(|d| d.prop == prop);

    if value.is_empty() {
        let mut splices = Vec::new();
        if tailwind.is_some() {
            let list = element.attribute(src, "class").and_then(|a| a.value_text(src)).unwrap_or("");
            let set = utility::classes_of_property(list, &prop);
            if !set.is_empty() {
                match markup::set_class(src, flavor, element, &[], &set, true) {
                    Ok(edit) => splices.extend(edit.splices),
                    Err(refusal) => return refused(path, refusal),
                }
            }
        }
        if inline_sets {
            match markup::set_inline_style(src, flavor, element, &prop, "") {
                Ok(edit) => splices.extend(edit.splices),
                Err(refusal) => return refused(path, refusal),
            }
        }
        let note = splices.is_empty().then(|| format!("This element does not set `{prop}` itself; a stylesheet rule does."));
        return finish(path, src, element, Ok(Edit { splices, note }));
    }

    let wanted = utility::var_for(value, &params.tokens).unwrap_or_else(|| value.to_owned());
    if inline_sets {
        let step = markup::set_inline_style(src, flavor, element, &prop, &wanted).map(|edit| edit.noted("Changed in this element's own style."));
        return finish(path, src, element, step);
    }
    if let Some(tailwind) = tailwind
        && let Some(class) = utility::class_for(tailwind, &prop, value, &params.tokens)
        && let Ok(edit) = markup::set_class(src, flavor, element, &[class], &[], true)
    {
        return finish(path, src, element, Ok(edit));
    }

    // The rule that sets it for this element, in the linked stylesheets and then the page's own.
    let keys = plain_keys(src, element);
    if !keys.is_empty() && markup::repeated(src, flavor, element).is_none() {
        let mut sheets: Vec<Sheet> = sheet::linked(root, path, src, page_root)
            .into_iter()
            .filter_map(|linked| std::fs::read_to_string(root.join(&linked)).ok().and_then(|text| sheet::file_sheet(&linked, text)))
            .collect();
        sheets.push(sheet::page_sheet(path, src, page_root));
        if let Some(found) = sheet::rule_value(&sheets, &keys, &prop) {
            let sheet = &sheets[found.sheet];
            let Some(content) = apply(&sheet.text, vec![Splice::new(found.start, found.end, wanted.clone())]) else {
                return refused(path, unsupported("The change overlaps itself; Cortex will make it."));
            };
            let mut result = RewriteResult::written(&sheet.path, content, reaches::ELEMENT);
            result.note = Some(format!("Changes `{prop}` in the rule `{}` of {} (line {}).", found.key, sheet.path, found.line));
            if let Some(class) = found.key.strip_prefix('.') {
                let uses = class_uses(root, class, &["html", "htm"]);
                if uses.len() > 1 {
                    result.reach = Some(reaches::RULE.to_owned());
                    result.places = uses;
                }
            }
            return result;
        }
    }

    let step = markup::set_inline_style(src, flavor, element, &prop, &wanted).map(|edit| edit.noted("Written as an inline style on this element."));
    finish(path, src, element, step)
}

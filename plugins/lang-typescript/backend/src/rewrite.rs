//! `rewrite`: exact edits of elements in `.tsx`, `.jsx` and `.js` (JSX, [`crate::jsx`]) and in
//! the templates of `.vue`, `.svelte` and `.astro` components (tree-sitter-html,
//! [`cc_lang_kit::markup`]). Tokens are edited where they are defined, by `lang-web`.
//!
//! Every answer says how far the change reaches: an element drawn by a loop is answered with
//! `repeated` and the edit of the shared template (kept once the person agrees); an element of a
//! component used in several places reaches every use.

use crate::jsx::{self, Context, Target};
use cc_lang_kit::cc_protocol::RpcError;
use cc_lang_kit::cc_protocol::contracts::lang::{Place, RewriteOp, RewriteParams, RewriteResult, RewriteTarget, reaches, reasons};
use cc_lang_kit::markup::{self, Flavor};
use cc_lang_kit::rewrite::{self, Edit, Step, extension, offset_of, read_source, refused, stem, tag_uses, unsupported, written};
use cc_lang_kit::syntax::parse;
use cc_lang_kit::tree_sitter::Language;
use cc_lang_kit::utility;
use std::path::Path;

/// Element operations.
const ELEMENT_OPS: &[&str] = &["set_text", "set_style", "set_attr", "move", "remove", "duplicate", "set_class"];

/// What this plugin edits.
pub fn targets() -> Vec<RewriteTarget> {
    let files = ["*.tsx", "*.jsx", "*.js", "*.mjs", "*.cjs", "*.vue", "*.svelte", "*.astro"];
    vec![RewriteTarget { files: files.iter().map(|f| (*f).to_owned()).collect(), ops: ELEMENT_OPS.iter().map(|o| (*o).to_owned()).collect() }]
}

/// Files a component may be used from.
const USES_IN: &[&str] = &["jsx", "tsx", "js", "mjs", "mdx", "vue", "svelte", "astro"];

pub fn rewrite(params: RewriteParams) -> Result<RewriteResult, RpcError> {
    let path = params.path.clone();
    if !ELEMENT_OPS.contains(&params.op.name()) {
        return Ok(refused(&path, unsupported("Tokens are edited where they are defined; send this to the plugin that edits that file.")));
    }
    let Some(at) = params.at else {
        return Err(RpcError::invalid_params("`at` (the element's line and column) is required for an element change"));
    };
    let (_, src) = read_source(&params.root, &path)?;
    let Some(offset) = offset_of(&src, at) else {
        return Ok(refused(&path, rewrite::not_found(format!("{path} has no line {} column {}; it changed since the page was built.", at.line, at.col))));
    };
    let root = Path::new(&params.root);
    match extension(&path).as_str() {
        "tsx" => Ok(jsx_rewrite(&params, root, &src, offset, tree_sitter_typescript::LANGUAGE_TSX.into())),
        "jsx" | "js" | "mjs" | "cjs" => Ok(jsx_rewrite(&params, root, &src, offset, tree_sitter_javascript::LANGUAGE.into())),
        "vue" | "svelte" | "astro" => Ok(template_rewrite(&params, root, &src, offset)),
        "ts" | "mts" | "cts" => Ok(refused(&path, unsupported(format!("{path} holds no markup.")))),
        _ => Ok(refused(&path, unsupported(format!("{path} is not a file this plugin edits.")))),
    }
}

/// React unless the file renders with Solid or Preact (they take `class`).
fn react(src: &str) -> bool {
    !["\"solid-js", "'solid-js", "\"preact", "'preact"].iter().any(|from| src.contains(from))
}

/// Whether the operation needs to know the project's utility classes.
fn styles(op: &RewriteOp) -> bool {
    matches!(op, RewriteOp::SetStyle { .. } | RewriteOp::SetClass { .. })
}

/// A move's target as an offset in the file, or why it has none.
fn move_target(src: &str, op: &RewriteOp) -> Result<Option<(bool, Option<usize>)>, String> {
    let RewriteOp::Move { before_sibling, after_sibling, into_parent_end } = op else { return Ok(None) };
    let given = usize::from(before_sibling.is_some()) + usize::from(after_sibling.is_some()) + usize::from(*into_parent_end);
    if given != 1 {
        return Err("A move names exactly one of before_sibling, after_sibling, into_parent_end.".to_owned());
    }
    let offset = |at: &cc_lang_kit::cc_protocol::contracts::lang::At| offset_of(src, *at);
    Ok(Some(match (before_sibling, after_sibling) {
        (Some(at), _) => (true, Some(offset(at).ok_or("The sibling's position is past the end of the file.")?)),
        (_, Some(at)) => (false, Some(offset(at).ok_or("The sibling's position is past the end of the file.")?)),
        _ => (false, None),
    }))
}

fn jsx_rewrite(params: &RewriteParams, root: &Path, src: &str, offset: usize, language: Language) -> RewriteResult {
    let path = params.path.as_str();
    let Some(tree) = parse(&language, src) else { return refused(path, unsupported(format!("{path} could not be parsed."))) };
    let Some(node) = jsx::element_at(tree.root_node(), offset) else {
        return refused(path, rewrite::not_found("No element starts there; the file changed since the page was built."));
    };
    let Some(element) = jsx::Element::of(node, src) else { return refused(path, rewrite::not_found("No element starts there.")) };
    if element.open.has_error() {
        return refused(path, unsupported("This element's tag could not be read; Cortex will make the change."));
    }
    let tailwind = if styles(&params.op) { utility::detect(root) } else { None };
    let ctx = Context { src, tailwind, tokens: &params.tokens, react: react(src) };
    let step: Step = match &params.op {
        RewriteOp::SetText { text } => jsx::set_text(&ctx, &element, text),
        RewriteOp::SetAttr { name, value } => jsx::set_attr(&ctx, &element, name, value.as_deref()),
        RewriteOp::SetClass { add, remove } => jsx::set_class(&ctx, &element, add, remove),
        RewriteOp::SetStyle { prop, value } => jsx::set_style(&ctx, &element, prop, value),
        RewriteOp::Remove => jsx::remove(&ctx, &element),
        RewriteOp::Duplicate => jsx::duplicate(&ctx, &element),
        RewriteOp::Move { .. } => match move_target(src, &params.op) {
            Err(why) => Err(unsupported(why)),
            Ok(Some((true, Some(at)))) => jsx::move_to(&ctx, tree.root_node(), &element, Target::Before(at)),
            Ok(Some((false, Some(at)))) => jsx::move_to(&ctx, tree.root_node(), &element, Target::After(at)),
            _ => jsx::move_to(&ctx, tree.root_node(), &element, Target::End),
        },
        RewriteOp::SetVar { .. } | RewriteOp::SetToken { .. } => Err(unsupported("Tokens are edited where they are defined.")),
    };
    let edit = match step {
        Ok(edit) => edit,
        Err(refusal) => return refused(path, refusal),
    };
    if let Some(repeat) = jsx::repeated(&ctx, tree.root_node(), &element) {
        let places: Vec<Place> = repeat.items.as_ref().map(|lines| lines.iter().map(|line| Place { path: path.to_owned(), line: *line }).collect()).unwrap_or_default();
        let note = match &repeat.items {
            Some(lines) => format!("This changes all {} items of `{}`.", lines.len(), repeat.list),
            None => format!("This changes every item of `{}`.", repeat.list),
        };
        return as_repeated(path, src, edit, note, places);
    }
    let component = jsx::component_of(&element, src);
    with_reach(path, src, edit, root, component.as_deref(), false)
}

fn template_rewrite(params: &RewriteParams, root: &Path, src: &str, offset: usize) -> RewriteResult {
    let path = params.path.as_str();
    let Some(flavor) = Flavor::of(path) else { return refused(path, unsupported(format!("{path} is not a template this plugin edits."))) };
    let language: Language = tree_sitter_html::LANGUAGE.into();
    let Some(tree) = markup::parse(&language, src, flavor) else { return refused(path, markup::unparsable(path)) };
    let Some(node) = markup::element_at(tree.root_node(), offset) else {
        return refused(path, rewrite::not_found("No element starts there; the file changed since the page was built."));
    };
    let Some(element) = markup::Element::of(node, src) else { return refused(path, rewrite::not_found("No element starts there.")) };
    if element.tag.has_error() {
        return refused(path, unsupported("This element's tag could not be read; Cortex will make the change."));
    }
    let tailwind = if styles(&params.op) { utility::detect(root) } else { None };
    let step: Step = match &params.op {
        RewriteOp::SetText { text } => markup::set_text(src, flavor, &element, text),
        RewriteOp::SetAttr { name, value } => markup::set_attr(src, flavor, &element, name, value.as_deref()),
        RewriteOp::SetClass { add, remove } => markup::set_class(src, flavor, &element, add, remove, tailwind.is_some()),
        RewriteOp::SetStyle { prop, value } => template_style(src, flavor, &element, tailwind, &params.tokens, prop, value),
        RewriteOp::Remove => markup::remove(src, flavor, &element),
        RewriteOp::Duplicate => markup::duplicate(src, flavor, &element),
        RewriteOp::Move { .. } => match move_target(src, &params.op) {
            Err(why) => Err(unsupported(why)),
            Ok(Some((true, Some(at)))) => markup::move_to(src, flavor, tree.root_node(), &element, markup::Target::Before(at)),
            Ok(Some((false, Some(at)))) => markup::move_to(src, flavor, tree.root_node(), &element, markup::Target::After(at)),
            _ => markup::move_to(src, flavor, tree.root_node(), &element, markup::Target::End),
        },
        RewriteOp::SetVar { .. } | RewriteOp::SetToken { .. } => Err(unsupported("Tokens are edited where they are defined.")),
    };
    let edit = match step {
        Ok(edit) => edit,
        Err(refusal) => return refused(path, refusal),
    };
    if let Some(note) = markup::repeated(src, flavor, &element) {
        return as_repeated(path, src, edit, format!("{note} The change reaches every item."), Vec::new());
    }
    // A component file is the component: its uses are `<Stem ...>` elsewhere.
    let name = stem(path);
    let component = name.starts_with(|c: char| c.is_ascii_uppercase()).then_some(name);
    with_reach(path, src, edit, root, component, flavor == Flavor::Vue)
}

/// A style in a template: a utility class when the project uses them and the value is a token
/// or on their scales (an inline value of the property goes, it would win), else the `style`
/// attribute (a token's `var()` when the value is one).
fn template_style(src: &str, flavor: Flavor, element: &markup::Element, tailwind: Option<utility::Tailwind>, tokens: &[cc_lang_kit::cc_protocol::contracts::lang::RewriteToken], prop: &str, value: &str) -> Step {
    let prop = rewrite::kebab(prop.trim());
    let value = value.trim();
    let class_list = element.attribute(src, "class").and_then(|a| a.value_text(src)).unwrap_or("");
    if value.is_empty() {
        let mut splices = Vec::new();
        if tailwind.is_some() {
            let set = utility::classes_of_property(class_list, &prop);
            if !set.is_empty() {
                splices.extend(markup::set_class(src, flavor, element, &[], &set, true)?.splices);
            }
        }
        match markup::set_inline_style(src, flavor, element, &prop, "") {
            Ok(edit) => splices.extend(edit.splices),
            Err(refusal) if splices.is_empty() => return Err(refusal),
            Err(_) => {}
        }
        return Ok(Edit::of(splices));
    }
    if let Some(tailwind) = tailwind
        && let Some(class) = utility::class_for(tailwind, &prop, value, tokens)
        && let Ok(mut edit) = markup::set_class(src, flavor, element, &[class], &[], true)
    {
        if let Ok(cleared) = markup::set_inline_style(src, flavor, element, &prop, "") {
            edit.splices.extend(cleared.splices);
        }
        return Ok(edit);
    }
    let written = utility::var_for(value, tokens).unwrap_or_else(|| value.to_owned());
    Ok(markup::set_inline_style(src, flavor, element, &prop, &written)?.noted("Written as an inline style on this element."))
}

/// An edit of a loop's template: written, but kept only once the person agrees to change every
/// item.
fn as_repeated(path: &str, src: &str, edit: Edit, note: String, places: Vec<Place>) -> RewriteResult {
    let mut result = written(path, src, edit, reaches::LIST);
    if result.content.is_none() {
        return result;
    }
    result.applied = false;
    result.reason = Some(reasons::REPEATED.to_owned());
    result.note = Some(match result.note.take() {
        Some(how) => format!("{note} {how}"),
        None => note,
    });
    result.places = places;
    result
}

/// A written edit with its reach: every use of the component when it is used in more than one
/// place, else this element.
fn with_reach(path: &str, src: &str, edit: Edit, root: &Path, component: Option<&str>, kebab_too: bool) -> RewriteResult {
    let unchanged = edit.splices.is_empty();
    let uses = match component {
        Some(name) if !unchanged => tag_uses(root, name, USES_IN, kebab_too),
        _ => Vec::new(),
    };
    if uses.len() > 1 {
        written(path, src, edit, reaches::COMPONENT).with_places(uses)
    } else {
        written(path, src, edit, reaches::ELEMENT)
    }
}

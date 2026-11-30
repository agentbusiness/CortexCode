//! `design.icons.list` and `design.icons.read`: the icon sets installed in the project, read from
//! its `node_modules`, so a mockup draws with the icons the project already has.
//!
//! | Package | Where its icons are | Set |
//! |---|---|---|
//! | `lucide-static` | `icons/<name>.svg` | `lucide` |
//! | `lucide` | `dist/esm/icons/<name>.js` (each icon as a list of shapes, read by structure) | `lucide` |
//! | `feather-icons` | `dist/icons/<name>.svg` | `feather` |
//! | `@phosphor-icons/core` | `assets/<weight>/<name>[-<weight>].svg` | `phosphor`, `phosphor/<weight>` |
//! | `@material-symbols/svg-<weight>` | `<style>/<name>.svg` | `material-symbols/<style>`, `material-symbols/<weight>/<style>` |
//! | `heroicons` | `<size>/<style>/<name>.svg` | `heroicons/<size>/<style>` |
//! | `@tabler/icons` | `icons/<style>/<name>.svg`, or `icons/<name>.svg` | `tabler`, `tabler/<style>` |
//!
//! An icon is answered as SVG markup that draws and does nothing else: scripts, styles, event
//! attributes, links and every reference outside the drawing itself are taken out.

use crate::html::{Element, Node, decode, parse, serialize};
use crate::service::Core;
use crate::styles;
use crate::tokenfiles::{Js, js_literal};
use cc_protocol::contracts::design::{IconRef, IconSet, IconsListParams, IconsListResult, IconsReadParams, IconsReadResult};
use cc_protocol::RpcError;
use std::path::{Path, PathBuf};

/// An icon file larger than this is not an icon.
const ICON_BYTES: u64 = 512 << 10;

/// One set of icons found in the project.
struct Found {
    set: String,
    dir: PathBuf,
    /// The icons are JavaScript modules (`lucide`), not SVG files.
    script: bool,
    /// What follows an icon's name in its file name (`-bold` in `phosphor/bold`).
    suffix: String,
}

fn dirs_in(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir).into_iter().flatten().flatten().filter(|entry| entry.path().is_dir()).map(|entry| entry.file_name().to_string_lossy().into_owned()).filter(|name| !name.starts_with('.')).collect();
    names.sort();
    names
}

fn has_icons(dir: &Path, ending: &str) -> bool {
    std::fs::read_dir(dir).into_iter().flatten().flatten().any(|entry| entry.file_name().to_string_lossy().ends_with(ending))
}

/// The icon sets under the project's `node_modules`, in a fixed order.
fn sets(root: &Path) -> Vec<Found> {
    let modules = root.join("node_modules");
    let mut out: Vec<Found> = Vec::new();
    let mut add = |set: String, dir: PathBuf, script: bool, suffix: &str| {
        if !out.iter().any(|found| found.set == set) && has_icons(&dir, if script { ".js" } else { ".svg" }) {
            out.push(Found { set, dir, script, suffix: suffix.to_owned() });
        }
    };
    // The static package holds the files as they are; the script package holds the same icons.
    add("lucide".to_owned(), modules.join("lucide-static").join("icons"), false, "");
    add("lucide".to_owned(), modules.join("lucide").join("dist").join("esm").join("icons"), true, "");
    add("feather".to_owned(), modules.join("feather-icons").join("dist").join("icons"), false, "");
    let phosphor = modules.join("@phosphor-icons").join("core").join("assets");
    for weight in dirs_in(&phosphor) {
        if weight == "regular" {
            add("phosphor".to_owned(), phosphor.join(&weight), false, "");
        } else {
            add(format!("phosphor/{weight}"), phosphor.join(&weight), false, &format!("-{weight}"));
        }
    }
    for package in dirs_in(&modules.join("@material-symbols")) {
        let Some(weight) = package.strip_prefix("svg-") else { continue };
        let base = modules.join("@material-symbols").join(&package);
        for style in dirs_in(&base) {
            let set = if weight == "400" { format!("material-symbols/{style}") } else { format!("material-symbols/{weight}/{style}") };
            add(set, base.join(&style), false, "");
        }
    }
    let heroicons = modules.join("heroicons");
    for size in dirs_in(&heroicons) {
        for style in dirs_in(&heroicons.join(&size)) {
            add(format!("heroicons/{size}/{style}"), heroicons.join(&size).join(&style), false, "");
        }
    }
    let tabler = modules.join("@tabler").join("icons").join("icons");
    add("tabler".to_owned(), tabler.join("outline"), false, "");
    add("tabler".to_owned(), tabler.clone(), false, "");
    for style in dirs_in(&tabler) {
        if style != "outline" {
            add(format!("tabler/{style}"), tabler.join(&style), false, "");
        }
    }
    out
}

/// The names of a set's icons, sorted.
fn names(found: &Found) -> Vec<String> {
    let ending = if found.script { ".js" } else { ".svg" };
    let mut names: Vec<String> = std::fs::read_dir(&found.dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|entry| {
            let file = entry.file_name().to_string_lossy().into_owned();
            let name = file.strip_suffix(ending)?;
            let name = if found.suffix.is_empty() { name } else { name.strip_suffix(found.suffix.as_str())? };
            // A script set's folder also holds its index.
            (!name.is_empty() && !(found.script && name == "index")).then(|| name.to_owned())
        })
        .collect();
    names.sort();
    names.dedup();
    names
}

fn valid_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 120 && !name.starts_with('.') && name.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
}

/// Elements that are no part of a drawing: they run, load or link something.
const UNSAFE_ELEMENTS: &[&str] = &["script", "style", "foreignobject", "iframe", "embed", "object", "audio", "video", "a", "image", "animate", "animatemotion", "animatetransform", "set", "handler", "listener"];

/// A value that points outside the drawing: an address, or a `url(...)` that is not `url(#id)`.
fn points_outside(value: &str) -> bool {
    let lower = decode(value).to_ascii_lowercase().replace(char::is_whitespace, "");
    let mut rest = lower.as_str();
    while let Some(at) = rest.find("url(") {
        let inner = rest[at + 4..].trim_start_matches(['"', '\'']);
        if !inner.starts_with('#') {
            return true;
        }
        rest = &rest[at + 4..];
    }
    lower.contains("javascript:") || lower.contains("data:") || lower.contains("://") || lower.starts_with("//") || lower.contains("@import") || lower.contains("expression(")
}

fn sanitise(element: &mut Element) {
    element.attrs.retain(|(key, value)| {
        let key = key.to_ascii_lowercase();
        let value = value.as_deref().unwrap_or("");
        if key.starts_with("on") {
            return false;
        }
        // A reference stays only when it names something inside the drawing.
        if key == "href" || key.ends_with(":href") || key == "src" {
            return decode(value).trim_start().starts_with('#');
        }
        // The SVG namespace itself is an address by name only.
        key == "xmlns" || key.starts_with("xmlns:") || !points_outside(value)
    });
    element.children.retain(|child| match child {
        Node::Element(inner) => !UNSAFE_ELEMENTS.contains(&inner.name.to_ascii_lowercase().as_str()),
        Node::Text(_) => true,
        // Comments and declarations (a doctype can declare entities) are not kept.
        _ => false,
    });
    for child in &mut element.children {
        if let Node::Element(inner) = child {
            sanitise(inner);
        }
    }
}

/// An SVG file's drawing as markup that only draws; None when the text holds no `<svg>`.
pub fn safe_svg(text: &str) -> Option<String> {
    let mut svg = parse(text).into_iter().find_map(|node| match node {
        Node::Element(element) if element.name.eq_ignore_ascii_case("svg") => Some(element),
        _ => None,
    })?;
    sanitise(&mut svg);
    if svg.attr("xmlns").is_none() {
        svg.attrs.insert(0, ("xmlns".to_owned(), Some("http://www.w3.org/2000/svg".to_owned())));
    }
    Some(serialize(&[Node::Element(svg)]))
}

/// An icon of the `lucide` package: its module holds the icon as a list of shapes
/// (`[["path", { d: "..." }], ["circle", { cx: "12", ... }]]`), drawn in Lucide's 24 px frame.
fn lucide_svg(module: &str) -> Option<String> {
    fn shapes(value: &Js, out: &mut String) {
        let Js::Array(items) = value else { return };
        match items.as_slice() {
            // One shape: its tag, its attributes, and for a group the shapes inside.
            [Js::Text(tag), Js::Object(attrs), rest @ ..] if tag.chars().all(|ch| ch.is_ascii_alphabetic()) && !tag.is_empty() => {
                if tag == "svg" {
                    for inner in rest {
                        shapes(inner, out);
                    }
                    return;
                }
                out.push_str(&format!("<{tag}"));
                for (key, value, _) in attrs {
                    if let Js::Text(text) = value
                        && key != "key"
                        && key.chars().all(|ch| ch.is_ascii_alphanumeric() || ch == '-' || ch == '_')
                    {
                        out.push_str(&format!(" {key}=\"{}\"", crate::html::escape_attr(text)));
                    }
                }
                let mut inside = String::new();
                for inner in rest {
                    shapes(inner, &mut inside);
                }
                if inside.is_empty() { out.push_str(" />") } else { out.push_str(&format!(">{inside}</{tag}>")) }
            }
            // A list of shapes.
            _ => {
                for inner in items {
                    shapes(inner, out);
                }
            }
        }
    }
    // The icon's data is the first array literal assigned in the module.
    let assigned = module.find("= [").map(|at| at + 2).or_else(|| module.find("=[").map(|at| at + 1))?;
    let mut inner = String::new();
    shapes(&js_literal(module, assigned), &mut inner);
    if inner.is_empty() {
        return None;
    }
    let svg = format!("<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"24\" height=\"24\" viewBox=\"0 0 24 24\" fill=\"none\" stroke=\"currentColor\" stroke-width=\"2\" stroke-linecap=\"round\" stroke-linejoin=\"round\">{inner}</svg>");
    safe_svg(&svg)
}

async fn project_sets(core: &Core, project_id: &str) -> Result<Vec<Found>, RpcError> {
    let root = styles::project_root(core, project_id).await?;
    Ok(sets(Path::new(&root)))
}

pub async fn list(core: &Core, p: IconsListParams) -> Result<IconsListResult, RpcError> {
    let query = p.query.as_deref().map(str::trim).filter(|query| !query.is_empty()).map(str::to_ascii_lowercase);
    let mut result = IconsListResult::default();
    for found in project_sets(core, &p.project_id).await? {
        let all = names(&found);
        result.sets.push(IconSet { set: found.set.clone(), count: all.len() as u32 });
        result.icons.extend(all.into_iter().filter(|name| query.as_deref().is_none_or(|query| name.contains(query))).map(|name| IconRef { set: found.set.clone(), name }));
    }
    Ok(result)
}

pub async fn read(core: &Core, p: IconsReadParams) -> Result<IconsReadResult, RpcError> {
    let found = project_sets(core, &p.project_id).await?;
    let Some(set) = found.iter().find(|found| found.set == p.set) else {
        let known: Vec<&str> = found.iter().map(|found| found.set.as_str()).collect();
        let known = if known.is_empty() { "the project has no icon set installed. Install one (for example `npm install lucide-static`), then list the icons again".to_owned() } else { format!("the project's sets are {}", known.join(", ")) };
        return Err(RpcError::not_found(format!("no icon set `{}`; {known}.", p.set)));
    };
    if !valid_name(&p.name) {
        return Err(RpcError::invalid_params(format!("`name` is `{}`; an icon's name holds letters, digits, - and _ only. List the set's icons for their names.", p.name)));
    }
    let path = set.dir.join(format!("{}{}{}", p.name, set.suffix, if set.script { ".js" } else { ".svg" }));
    let missing = || RpcError::not_found(format!("the set `{}` has no icon `{}`. List the icons with a query to find its name.", p.set, p.name));
    if std::fs::metadata(&path).map(|meta| !meta.is_file() || meta.len() > ICON_BYTES).unwrap_or(true) {
        return Err(missing());
    }
    let text = std::fs::read_to_string(&path).map_err(|_| missing())?;
    let svg = if set.script { lucide_svg(&text) } else { safe_svg(&text) };
    svg.map(|svg| IconsReadResult { svg }).ok_or_else(|| RpcError::internal(format!("the file of icon `{}` in `{}` holds no drawing. Choose another icon.", p.name, p.set)))
}

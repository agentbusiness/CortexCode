//! `design.import.run`: a design file as a new mockup, or a token file as the project's tokens.
//!
//! - `html`: the page becomes one screen. Its `<style>` sheets and the local stylesheets it links
//!   become the screen's stylesheet; an `assets` folder beside the file becomes the version's
//!   assets; the page's title names the mockup. Scripts stay (a screen runs sandboxed). A page
//!   that is Figma's clipboard (a copy made in Figma, saved as HTML) is read as the Figma
//!   document it carries.
//! - `svg`: the drawing becomes one screen of its own size (also a frame exported from Figma).
//! - `pen`: a pen.dev file; each top-level frame becomes a screen, its variables become tokens
//!   and its components parts of the project (`crate::pen`).
//! - `fig`: a Figma file, read the same way (`crate::fig`).
//! - `tokens`: a Design Tokens (DTCG) or Style Dictionary JSON file; `design-md`: a `DESIGN.md`.
//!   Both set the project's tokens and make no mockup.
//!
//! The result says in plain sentences what of a design file could not be converted.

use crate::fig;
use crate::html::{Document, Element, Node, decode};
use crate::pen::{self, Converted};
use crate::service::Core;
use crate::store::origins;
use crate::styles;
use crate::tokenfiles;
use cc_protocol::contracts::design::{ImportParams, ImportResult, MockupCreateParams, ScreenWriteParams, Token, authors, formats};
use cc_protocol::RpcError;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A page, drawing or token file larger than this is not a design's source.
const FILE_BYTES: u64 = 16 << 20;
/// A design file with its pictures inside may be larger.
const DESIGN_BYTES: u64 = 512 << 20;

fn format_of(path: &Path) -> Option<&'static str> {
    let name = path.file_name()?.to_string_lossy().to_ascii_lowercase();
    if name == "design.md" {
        return Some(formats::DESIGN_MD);
    }
    match path.extension()?.to_string_lossy().to_ascii_lowercase().as_str() {
        "html" | "htm" => Some(formats::HTML),
        "svg" => Some(formats::SVG),
        "pen" => Some(formats::PEN),
        "fig" => Some(formats::FIG),
        "json" | "tokens" => Some(formats::TOKENS),
        "md" => Some(formats::DESIGN_MD),
        _ => None,
    }
}

fn find<'a>(nodes: &'a [Node], name: &str) -> Option<&'a Element> {
    for node in nodes {
        if let Node::Element(element) = node {
            if element.name == name {
                return Some(element);
            }
            if let Some(found) = find(&element.children, name) {
                return Some(found);
            }
        }
    }
    None
}

/// Take the page's links to local stylesheets out of it; their addresses, in order.
fn take_sheet_links(nodes: &mut Vec<Node>, out: &mut Vec<String>) {
    nodes.retain(|node| {
        let Node::Element(element) = node else { return true };
        let is_sheet = element.name == "link" && element.attr("rel").is_some_and(|rel| rel.to_ascii_lowercase().split_whitespace().any(|word| word == "stylesheet"));
        let Some(href) = element.attr("href").map(decode).filter(|_| is_sheet) else { return true };
        let local = !href.contains("://") && !href.starts_with("//") && !href.starts_with("data:");
        if local {
            out.push(href);
        }
        // A sheet on the network stays linked: the screen's policy decides whether it loads.
        !local
    });
    for node in nodes.iter_mut() {
        if let Node::Element(element) = node {
            take_sheet_links(&mut element.children, out);
        }
    }
}

/// A length attribute of an `<svg>` (`width="640"`, `width="640px"`) in pixels.
fn pixels(element: &Element, name: &str) -> Option<u32> {
    let value = element.attr(name)?.trim().trim_end_matches("px").parse::<f64>().ok()?;
    (value >= 1.0).then_some(value.round() as u32)
}

/// The size an `<svg>` draws at: its `width` and `height`, else its `viewBox`.
fn svg_size(svg: &Element) -> (Option<u32>, Option<u32>) {
    let from_box = |at: usize| svg.attr("viewBox").and_then(|view| view.split([' ', ',']).filter(|part| !part.is_empty()).nth(at).and_then(|side| side.parse::<f64>().ok())).filter(|side| *side >= 1.0).map(|side| side.round() as u32);
    (pixels(svg, "width").or_else(|| from_box(2)), pixels(svg, "height").or_else(|| from_box(3)))
}

/// A page or a drawing as one screen of a new mockup.
async fn page(core: &Arc<Core>, p: &ImportParams, path: &Path, text: &str, format: &str) -> Result<ImportResult, RpcError> {
    let folder = path.parent().map(Path::to_path_buf).unwrap_or_default();
    let stem = path.file_stem().map(|stem| stem.to_string_lossy().into_owned()).filter(|stem| !stem.is_empty()).unwrap_or_else(|| "Imported".to_owned());
    let mut doc = Document::parse(text);
    let svg = find(&doc.nodes, "svg").filter(|_| format == formats::SVG);
    // An SVG's `<title>` describes the drawing; a page's names the page.
    let title = if svg.is_some() { stem.clone() } else { find(&doc.nodes, "title").map(Element::text).filter(|title| !title.is_empty()).unwrap_or_else(|| stem.clone()) };
    let (width, height) = svg.map(svg_size).unwrap_or((None, None));
    let mut links = Vec::new();
    take_sheet_links(&mut doc.nodes, &mut links);
    let mut sheets = Vec::new();
    for link in links {
        // The address without its query, relative to the page's folder.
        let relative = link.split(['?', '#']).next().unwrap_or("").trim_start_matches("./").to_owned();
        match std::fs::read_to_string(folder.join(&relative)) {
            Ok(sheet) => sheets.push(sheet),
            Err(error) => tracing::info!("design: the imported page links {relative}, which could not be read ({error})"),
        }
    }
    // An SVG's own `<style>` belongs to the drawing and stays in it.
    if format != formats::SVG {
        let own = doc.take_styles();
        if !own.is_empty() {
            sheets.push(own);
        }
    }
    let css = sheets.join("\n\n");

    let mockup = core.mockup_create(MockupCreateParams { project_id: p.project_id.clone(), session_id: None, title: title.clone() }).await?.mockup;
    let assets = Some(folder.join("assets")).filter(|assets| assets.is_dir());
    let write = ScreenWriteParams {
        mockup_id: mockup.id.clone(),
        screen_id: None,
        name: title,
        html: doc.to_html(),
        css: Some(css),
        width,
        height,
        by: authors::IMPORT.to_owned(),
        note: Some(format!("Imported from {}", path.display())),
    };
    core.screen_write_with(write, assets).await?;
    Ok(ImportResult { mockup: Some(core.store.mockup(&mockup.id).await?.mockup), tokens: 0, parts: 0, notes: Vec::new() })
}

/// What a design file gave, as a new mockup with its screens, and the file's tokens and parts in
/// the project's styles.
async fn design(core: &Arc<Core>, p: &ImportParams, path: &Path, converted: Converted) -> Result<ImportResult, RpcError> {
    let mockup = core.mockup_create(MockupCreateParams { project_id: p.project_id.clone(), session_id: None, title: converted.title.clone() }).await?.mockup;
    let mut assets = converted.assets_dir.clone();
    for screen in converted.screens {
        let write = ScreenWriteParams {
            mockup_id: mockup.id.clone(),
            screen_id: None,
            name: screen.name,
            html: screen.html,
            css: Some(screen.css),
            width: screen.width,
            height: screen.height,
            by: authors::IMPORT.to_owned(),
            note: Some(format!("Imported from {}", path.display())),
        };
        // The first version takes the design's pictures; every later one carries them on.
        core.screen_write_with(write, assets.take()).await?;
    }
    let mut notes = converted.notes;
    // The mockup is stored; styles that could not be written are said, not undone.
    let tokens = match styles::set_tokens(core, &p.project_id, converted.tokens, origins::IMPORT, false).await {
        Ok(count) => count,
        Err(error) => {
            notes.push(format!("The design's variables were not written to the project's tokens: {}", error.message));
            0
        }
    };
    let parts = match styles::register_parts(core, &p.project_id, converted.parts, origins::IMPORT).await {
        Ok(names) => names.len() as u32,
        Err(error) => {
            notes.push(format!("The design's components were not written to the project's parts: {}", error.message));
            0
        }
    };
    Ok(ImportResult { mockup: Some(core.store.mockup(&mockup.id).await?.mockup), tokens, parts, notes })
}

/// A token file as the project's tokens.
async fn tokens(core: &Arc<Core>, p: &ImportParams, path: &Path, read: Vec<Token>, what: &str) -> Result<ImportResult, RpcError> {
    if read.is_empty() {
        return Err(RpcError::invalid_params(format!("{} holds no design tokens that could be read as {what}. Check the file, or give its `format`.", path.display())));
    }
    let count = styles::set_tokens(core, &p.project_id, read, origins::IMPORT, true).await?;
    Ok(ImportResult { mockup: None, tokens: count, parts: 0, notes: Vec::new() })
}

pub async fn run(core: &Arc<Core>, p: ImportParams) -> Result<ImportResult, RpcError> {
    let given = Path::new(p.path.trim());
    let path: PathBuf = if given.is_absolute() { given.to_path_buf() } else { Path::new(&styles::project_root(core, &p.project_id).await?).join(given) };
    let format = match p.format.as_deref().map(str::trim).filter(|format| !format.is_empty()) {
        Some(format) => formats::IMPORT.iter().copied().find(|known| known.eq_ignore_ascii_case(format)).ok_or_else(|| RpcError::invalid_params(format!("`format` is `{format}`; it is one of {}.", formats::IMPORT.join(", "))))?,
        None => format_of(&path).ok_or_else(|| RpcError::invalid_params(format!("the format of {} is not known from its ending. Give `format`: one of {}.", path.display(), formats::IMPORT.join(", "))))?,
    };
    let size = std::fs::metadata(&path).map_err(|error| RpcError::not_found(format!("cannot read {}: {error}. Give the file's path.", path.display())))?.len();
    let most = if format == "fig" { DESIGN_BYTES } else { FILE_BYTES };
    if size > most {
        return Err(RpcError::invalid_params(format!("{} is {} MB; a `{format}` file to import is at most {} MB.", path.display(), size >> 20, most >> 20)));
    }
    let file = path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
    // A design's pictures are gathered in a folder of this run's own, then copied into the
    // mockup's first version.
    let scratch = core.env.data_dir.join(format!("import-{}", uuid::Uuid::new_v4().simple()));

    let outcome = if format == "fig" {
        let bytes = std::fs::read(&path).map_err(|error| RpcError::invalid_params(format!("cannot read {}: {error}.", path.display())))?;
        match fig::convert_file(&path, &bytes, &scratch) {
            Ok(converted) => design(core, &p, &path, converted).await,
            Err(error) => Err(error),
        }
    } else {
        let text = std::fs::read_to_string(&path).map_err(|error| RpcError::invalid_params(format!("cannot read {} as text: {error}.", path.display())))?;
        if format == "pen" {
            match pen::convert(&path, &text, &scratch) {
                Ok(converted) => design(core, &p, &path, converted).await,
                Err(error) => Err(error),
            }
        } else if format == formats::TOKENS {
            tokens(core, &p, &path, tokenfiles::json_tokens(&file, &text), "Design Tokens or Style Dictionary JSON").await
        } else if format == formats::DESIGN_MD {
            tokens(core, &p, &path, tokenfiles::design_md_tokens(&file, &text), "a DESIGN.md").await
        } else if let Some(buffer) = fig::clipboard_buffer(&text).filter(|_| format == formats::HTML) {
            // Figma's clipboard: the page carries the copied frames as a Figma document.
            match fig::convert_clipboard(&path, &buffer) {
                Ok(converted) => design(core, &p, &path, converted).await,
                Err(error) => Err(error),
            }
        } else {
            page(core, &p, &path, &text, format).await
        }
    };
    let _ = std::fs::remove_dir_all(&scratch);
    outcome
}

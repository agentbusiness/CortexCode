//! `design.export.run`: a mockup, or one screen of it, as files.
//!
//! - `html`: each screen as one page with its stylesheet inlined, and the version's assets.
//! - `project`: the same pages and each screen's stylesheet saved into the project's repository
//!   (`design/mockups/<title>/` unless `into` names another folder inside it). The pages and
//!   stylesheets are saved by the tools plugin (`tools.save`), so each is a step of the project's
//!   step log and can be undone; asset files are bytes, which that method does not take: they are
//!   copied and recorded as artifacts. Without the tools plugin everything is written directly
//!   and recorded as artifacts.
//! - `svg`: each screen as an SVG document that holds the screen's markup in a `foreignObject`,
//!   with its stylesheet inside. It draws in a browser; its pictures and fonts are the files of
//!   the `assets` folder written beside it.
//! - `tokens`: the project's design tokens as a Design Tokens (DTCG) JSON file.
//! - `design-md`: a `DESIGN.md` in the Google Stitch format: the project's tokens and parts, and
//!   the mockup's screens.
//! - `png`, `jpeg`, `webp`, `pdf`: each screen drawn by the built-in browser.
//!
//! Without `into`, files go to `<home>/designs/<mockup_id>/exports/` and are recorded as artifacts.

use crate::browser;
use crate::files::{StoredFile, copy_dir, mime_of};
use crate::html::{Document, Element, Node, decode, is_void_name};
use crate::service::Core;
use crate::store::ScreenRecord;
use crate::styles;
use crate::tokenfiles;
use cc_protocol::contracts::design::{ExportParams, ExportResult, StylesReadParams, formats};
use cc_protocol::contracts::now_ms;
use cc_protocol::RpcError;
use serde_json::{Value, json};
use std::path::{Component, Path, PathBuf};
use std::sync::Arc;

/// A name as a file name: lowercase letters and digits, the rest as `-`.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let out = out.trim_end_matches('-').to_owned();
    if out.is_empty() { "screen".to_owned() } else { out }
}

fn failed(what: &str, path: &Path, error: std::io::Error) -> RpcError {
    RpcError::internal(format!("cannot {what} {}: {error}", path.display()))
}

fn write(path: &Path, content: &[u8], written: &mut Vec<PathBuf>) -> Result<(), RpcError> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| failed("create", parent, error))?;
    }
    std::fs::write(path, content).map_err(|error| failed("write", path, error))?;
    written.push(path.to_path_buf());
    Ok(())
}

/// Each screen's file name without its ending: the screen's name, with its id where two share one.
fn file_names(screens: &[&ScreenRecord]) -> Vec<String> {
    let slugs: Vec<String> = screens.iter().map(|screen| slug(&screen.screen.name)).collect();
    slugs.iter().enumerate().map(|(at, name)| if slugs.iter().filter(|other| *other == name).count() > 1 { format!("{name}-{}", screens[at].screen.id) } else { name.clone() }).collect()
}

/// A folder inside the project: `into` relative to the root, never outside it.
fn project_folder(root: &str, into: Option<&str>, title: &str) -> Result<PathBuf, RpcError> {
    let relative = match into.map(str::trim).filter(|into| !into.is_empty()) {
        Some(into) => PathBuf::from(into),
        None => Path::new("design").join("mockups").join(slug(title)),
    };
    let relative = relative.strip_prefix(root).map(Path::to_path_buf).unwrap_or(relative);
    if relative.is_absolute() || relative.components().any(|part| !matches!(part, Component::Normal(_) | Component::CurDir)) {
        return Err(RpcError::invalid_params(format!("`into` is `{}`; it must be a folder inside the project, relative to its root, for example design/mockups.", relative.display())));
    }
    Ok(Path::new(root).join(relative))
}

/// Every file under `dir` (folders inside too).
fn files_under(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let path = entry.path();
        if path.is_dir() {
            files_under(&path, out);
        } else if path.is_file() {
            out.push(path);
        }
    }
}

// ---- svg ----

const XHTML: &str = "http://www.w3.org/1999/xhtml";
const SVG: &str = "http://www.w3.org/2000/svg";

/// Markup text (entities as written) as XML text.
fn xml_text(text: &str) -> String {
    decode(text).replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

fn xml_attr(value: &str) -> String {
    decode(value).replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;")
}

/// A name XML takes: a letter or `_` first, and only the prefixes this document declares.
fn xml_name(name: &str) -> bool {
    let (prefix, local) = match name.split_once(':') {
        Some((prefix, local)) => (Some(prefix), local),
        None => (None, name),
    };
    let plain = |part: &str| part.starts_with(|ch: char| ch.is_ascii_alphabetic() || ch == '_') && part.chars().all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '-' | '_' | '.'));
    plain(local) && prefix.is_none_or(|prefix| matches!(prefix, "xlink" | "xml"))
}

/// One node of a screen as XHTML inside an SVG. Scripts, comments and declarations are left out:
/// a picture runs nothing, and a comment may hold what XML does not take.
fn write_xhtml(out: &mut String, node: &Node, in_svg: bool, namespace: Option<&str>) {
    let element = match node {
        Node::Text(text) => {
            out.push_str(&xml_text(text));
            return;
        }
        Node::Element(element) => element,
        _ => return,
    };
    let lower = element.name.to_ascii_lowercase();
    if lower == "script" || !xml_name(&element.name) {
        return;
    }
    let svg = in_svg || lower == "svg";
    out.push('<');
    out.push_str(&element.name);
    let mut seen: Vec<String> = Vec::new();
    // An `<svg>` inside the markup, and markup inside its `<foreignObject>`, name their own kind.
    let declared = namespace.or(if lower == "svg" && !in_svg { Some(SVG) } else { None });
    if let Some(namespace) = declared.filter(|_| element.attr("xmlns").is_none()) {
        out.push_str(&format!(" xmlns=\"{namespace}\""));
    }
    for (key, value) in &element.attrs {
        let folded = key.to_ascii_lowercase();
        // An event attribute runs a script; a name XML does not take cannot be written.
        if folded.starts_with("on") || (key != "xmlns" && !xml_name(key)) || key.starts_with("xmlns:") || seen.contains(&folded) {
            continue;
        }
        seen.push(folded);
        out.push_str(&format!(" {key}=\"{}\"", xml_attr(value.as_deref().unwrap_or(key))));
    }
    let empty_tag = if svg { element.void || element.children.is_empty() } else { is_void_name(&lower) };
    if empty_tag {
        out.push_str(" />");
        return;
    }
    out.push('>');
    let foreign = svg && lower == "foreignobject";
    for child in &element.children {
        if foreign {
            write_xhtml(out, child, false, Some(XHTML));
        } else {
            write_xhtml(out, child, svg, None);
        }
    }
    out.push_str(&format!("</{}>", element.name));
}

/// A screen as an SVG document: its markup in a `foreignObject`, its stylesheet inside.
fn svg_document(html: &str, css: &str, width: u32, height: u32) -> String {
    let mut doc = Document::parse(html);
    doc.ensure_body();
    // Sheets written in the markup go with the screen's own.
    let inner = doc.take_styles();
    let sheet = [css.trim(), inner.trim()].iter().filter(|sheet| !sheet.is_empty()).copied().collect::<Vec<_>>().join("\n\n");
    let body = doc.body().cloned().unwrap_or_else(|| Element::new("body"));
    let mut out = format!(
        "<svg xmlns=\"{SVG}\" xmlns:xlink=\"http://www.w3.org/1999/xlink\" width=\"{width}\" height=\"{height}\" viewBox=\"0 0 {width} {height}\">\n<foreignObject x=\"0\" y=\"0\" width=\"{width}\" height=\"{height}\">\n<body xmlns=\"{XHTML}\""
    );
    for (key, value) in &body.attrs {
        if key != "xmlns" && xml_name(key) && !key.to_ascii_lowercase().starts_with("on") {
            out.push_str(&format!(" {key}=\"{}\"", xml_attr(value.as_deref().unwrap_or(key))));
        }
    }
    out.push('>');
    if !sheet.is_empty() {
        // In XML a stylesheet is text like any other: `&` and `<` are written as entities.
        out.push_str(&format!("\n<style>{}</style>", sheet.replace('&', "&amp;").replace('<', "&lt;")));
    }
    out.push('\n');
    for child in &body.children {
        write_xhtml(&mut out, child, false, None);
    }
    out.push_str("\n</body>\n</foreignObject>\n</svg>\n");
    out
}

// ---- pictures ----

/// One screen drawn by the browser: the picture's or the PDF's bytes.
async fn drawn(core: &Core, url: &str, session_id: Option<&str>, screen: &ScreenRecord, format: &str) -> Result<Vec<u8>, RpcError> {
    let (width, height) = (screen.screen.width, screen.screen.height);
    let tab_id = browser::open(&core.frame, url, session_id, width, height).await?;
    let answer = if format == formats::PDF {
        let params = json!({ "printBackground": true, "paperWidth": f64::from(width) / 96.0, "paperHeight": f64::from(height) / 96.0, "marginTop": 0, "marginBottom": 0, "marginLeft": 0, "marginRight": 0 });
        core.frame.call("browser.cdp", json!({ "tab_id": tab_id, "method": "Page.printToPDF", "params": params })).await
    } else {
        // The whole page, not only what fits the screen's height.
        let full = core.frame.call("browser.eval", json!({ "tab_id": tab_id, "expression": "Math.max(document.documentElement.scrollHeight, document.body ? document.body.scrollHeight : 0)" })).await;
        let full_height = full.ok().and_then(|answer| answer.get("value").and_then(Value::as_f64)).unwrap_or(0.0).max(f64::from(height));
        let mut params = json!({ "format": format, "fromSurface": true, "captureBeyondViewport": true, "clip": { "x": 0, "y": 0, "width": width, "height": full_height, "scale": 1 } });
        if format != formats::PNG {
            params["quality"] = json!(90);
        }
        core.frame.call("browser.cdp", json!({ "tab_id": tab_id, "method": "Page.captureScreenshot", "params": params })).await
    };
    browser::close(&core.frame, &tab_id).await;
    let answer = answer?;
    answer.get("data").and_then(Value::as_str).and_then(browser::base64_decode).filter(|bytes| !bytes.is_empty()).ok_or_else(|| RpcError::internal(format!("the browser gave no {format} for screen `{}`. Try again, or export as html.", screen.screen.id)))
}

// ---- into the project ----

/// Save one text file into the project through the tools plugin, as a step that can be undone.
/// Answers false when no tools plugin serves the method (the caller then writes the file itself).
async fn save_step(core: &Core, root: &str, path: &Path, content: &str) -> Result<bool, RpcError> {
    let relative = path.strip_prefix(root).unwrap_or(path).to_string_lossy().into_owned();
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).map_err(|error| failed("create", parent, error))?;
    }
    match core.frame.call("tools.save", json!({ "workspace": root, "path": relative, "content": content })).await {
        Ok(_) => Ok(true),
        Err(error) if crate::frame::absent(&error) => Ok(false),
        Err(error) => Err(RpcError::new(&error.code, format!("{relative} could not be saved into the project: {}. Choose another folder with `into`, or export as html.", error.message))),
    }
}

pub async fn run(core: &Arc<Core>, p: ExportParams) -> Result<ExportResult, RpcError> {
    let format = p.format.trim().to_ascii_lowercase();
    if !formats::EXPORT.contains(&format.as_str()) {
        return Err(RpcError::invalid_params(format!("`format` is `{}`; it is one of {}.", p.format, formats::EXPORT.join(", "))));
    }
    let record = core.store.mockup(&p.mockup_id).await?;
    if record.mockup.version == 0 {
        return Err(RpcError::invalid_params(format!("mockup `{}` has no screen yet, so there is nothing to export. Write a screen first.", p.mockup_id)));
    }
    let version = record.mockup.version;
    let all = core.store.screens(&p.mockup_id, false).await?;
    let screens: Vec<&ScreenRecord> = match p.screen_id.as_deref().filter(|id| !id.is_empty()) {
        Some(id) => vec![Core::find_screen(&all, &p.mockup_id, id)?],
        None => all.iter().collect(),
    };
    let names = file_names(&screens);
    let in_project = format == formats::PROJECT;
    let project_root = if in_project { Some(styles::project_root(core, &record.mockup.project_id).await?) } else { None };
    let folder = match &project_root {
        Some(root) => project_folder(root, p.into.as_deref(), &record.mockup.title)?,
        None => match p.into.as_deref().map(str::trim).filter(|into| !into.is_empty()) {
            Some(into) if Path::new(into).is_absolute() => PathBuf::from(into),
            Some(into) => return Err(RpcError::invalid_params(format!("`into` is `{into}`; give the folder's absolute path, or leave `into` out."))),
            None => core.files.mockup_dir(&p.mockup_id).join("exports").join(format!("v{version}-{format}")),
        },
    };
    // Files written here by the plugin itself and to be recorded as artifacts.
    let mut recorded: Vec<PathBuf> = Vec::new();
    let record_all = !in_project && p.into.as_deref().is_none_or(|into| into.trim().is_empty());
    let mut written: Vec<PathBuf> = Vec::new();
    let assets = core.files.version_dir(&p.mockup_id, version).join("assets");

    if let Some(root) = &project_root {
        // The tools plugin saves each page and stylesheet as a step; the first file tells
        // whether it is there.
        let mut through_tools = true;
        for (screen, name) in screens.iter().zip(&names) {
            let (html, css) = core.files.read_screen(&p.mockup_id, version, &screen.screen.id)?.unwrap_or_default();
            let page = Document::parse(&html).page(&css, &screen.screen.name);
            for (path, content) in [(folder.join(format!("{name}.html")), page), (folder.join(format!("{name}.css")), css)] {
                if through_tools {
                    through_tools = save_step(core, root, &path, &content).await?;
                }
                if through_tools {
                    written.push(path);
                } else {
                    write(&path, content.as_bytes(), &mut written)?;
                    recorded.push(path);
                }
            }
        }
        if assets.is_dir() {
            copy_dir(&assets, &folder.join("assets"))?;
            let mut copied = Vec::new();
            files_under(&folder.join("assets"), &mut copied);
            written.extend(copied.iter().cloned());
            recorded.extend(copied);
        }
    } else if format == formats::HTML || format == formats::SVG {
        for (screen, name) in screens.iter().zip(&names) {
            let (html, css) = core.files.read_screen(&p.mockup_id, version, &screen.screen.id)?.unwrap_or_default();
            if format == "svg" {
                let document = svg_document(&html, &css, screen.screen.width, screen.screen.height);
                write(&folder.join(format!("{name}.svg")), document.as_bytes(), &mut written)?;
            } else {
                let page = Document::parse(&html).page(&css, &screen.screen.name);
                write(&folder.join(format!("{name}.html")), page.as_bytes(), &mut written)?;
            }
        }
        if assets.is_dir() {
            copy_dir(&assets, &folder.join("assets"))?;
            files_under(&folder.join("assets"), &mut written);
        }
    } else if format == formats::TOKENS {
        let tokens = styles::tokens(core, &record.mockup.project_id).await?;
        let text = serde_json::to_string_pretty(&tokenfiles::dtcg(&tokens)).map_err(|error| RpcError::internal(error.to_string()))?;
        write(&folder.join("design.tokens.json"), text.as_bytes(), &mut written)?;
    } else if format == formats::DESIGN_MD {
        let look = styles::read(core, StylesReadParams { project_id: record.mockup.project_id.clone(), refresh: false }).await?;
        let listed: Vec<String> = screens.iter().map(|screen| format!("{} (`{}`), {} x {} px", screen.screen.name, screen.screen.id, screen.screen.width, screen.screen.height)).collect();
        let approved = record.mockup.approved_version.map(|n| format!(", approved at version {n}")).unwrap_or_default();
        let overview = format!("The design tokens and parts of the project, and the screens of the mockup \"{}\" (`{}`, version {version}{approved}).", record.mockup.title, record.mockup.id);
        let text = tokenfiles::design_md(&record.mockup.title, &overview, &look.tokens, &look.parts, &listed);
        write(&folder.join("DESIGN.md"), text.as_bytes(), &mut written)?;
    } else {
        let base_url = core.base_url().await?;
        let ending = if format == formats::JPEG { "jpg" } else { format.as_str() };
        for (screen, name) in screens.iter().zip(&names) {
            let url = format!("{base_url}/screen/{}/{version}/{}", p.mockup_id, screen.screen.id);
            let bytes = drawn(core, &url, record.mockup.session_id.as_deref(), screen, &format).await?;
            write(&folder.join(format!("{name}.{ending}")), &bytes, &mut written)?;
        }
    }

    if record_all {
        recorded = written.clone();
    }
    if !recorded.is_empty() {
        let files: Vec<StoredFile> = recorded
            .iter()
            .map(|path| StoredFile {
                path: path.to_string_lossy().into_owned(),
                bytes: std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0),
                mime: mime_of(&path.to_string_lossy()),
            })
            .collect();
        // The files are written; a record that could not be stored does not undo them.
        if let Err(error) = core.store.put_exports(&p.mockup_id, &files, now_ms()).await {
            tracing::warn!("design: the exported files are written, their artifact records are not: {}", error.message);
        }
    }
    Ok(ExportResult { paths: written.iter().map(|path| path.to_string_lossy().into_owned()).collect() })
}

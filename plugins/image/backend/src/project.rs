//! Pictures into a project: where a project keeps its pictures (from its layout), the files a
//! kept picture becomes (WebP at its own size and at the widths phones and laptops ask for), the
//! icon set made from one picture, and writing them as one step that can be undone.
//!
//! - Where: `public/images/` when the project has `public/` (Next, Vite, Astro, Create React
//!   App), `static/images/` with `static/` (SvelteKit, Hugo), `src/assets/images/` with
//!   `src/assets/`, `assets/images/` with `assets/`; else `public/images/` for a project with a
//!   `package.json`, and `images/` beside its pages otherwise.
//! - How it is written: `tools.save.many` with each file's bytes as base64 (every file in one step
//!   of the project's history, recorded as the host's, so `cx undo` takes it back whole). A tools
//!   plugin without that method (an older one: its `tools.save` took text only) cannot write a
//!   picture; then the files are written directly and the result says they are not undoable.

use crate::engine::Pixels;
use crate::frame::{self, Frame};
use crate::pixels;
use base64::Engine as _;
use cc_protocol::contracts::image::SavedFile;
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// The widths a saved picture is also made at (smaller than the picture only).
pub const WIDTHS: [u32; 3] = [640, 1024, 1600];
/// WebP quality for photographs and illustrations.
const QUALITY: f32 = 82.0;

/// A project's root folder (`frame.project.get`).
pub async fn root(frame: &Frame, project_id: &str) -> Result<PathBuf, String> {
    let project = frame.call("frame.project.get", json!({ "id": project_id })).await.map_err(|error| format!("the project could not be found ({})", error.message))?;
    project.get("root").and_then(Value::as_str).filter(|root| !root.is_empty()).map(PathBuf::from).ok_or_else(|| "the project has no folder".to_owned())
}

/// Where the project keeps its pictures, relative to its root, and the URL prefix a page uses
/// for them.
pub fn images_dir(root: &Path) -> (PathBuf, String) {
    if root.join("public").is_dir() {
        return (PathBuf::from("public/images"), "/images".to_owned());
    }
    if root.join("static").is_dir() {
        return (PathBuf::from("static/images"), "/images".to_owned());
    }
    if root.join("src/assets").is_dir() {
        return (PathBuf::from("src/assets/images"), "/src/assets/images".to_owned());
    }
    if root.join("assets").is_dir() {
        return (PathBuf::from("assets/images"), "/assets/images".to_owned());
    }
    if root.join("package.json").is_file() {
        return (PathBuf::from("public/images"), "/images".to_owned());
    }
    (PathBuf::from("images"), "images".to_owned())
}

/// Where the site's root files go (favicon, manifest): the folder served at `/`.
fn site_root(root: &Path) -> PathBuf {
    if root.join("public").is_dir() || (root.join("package.json").is_file() && !root.join("static").is_dir()) {
        PathBuf::from("public")
    } else if root.join("static").is_dir() {
        PathBuf::from("static")
    } else {
        PathBuf::new()
    }
}

/// A file name from words: lowercase letters and digits joined by `-`, at most 48 characters.
pub fn slug(words: &str) -> String {
    let mut out = String::new();
    for c in words.chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    let mut out = out.trim_matches('-').to_owned();
    out.truncate(48);
    let out = out.trim_end_matches('-').to_owned();
    if out.is_empty() { "picture".to_owned() } else { out }
}

/// A name not taken yet in `dir` (`hero`, `hero-2`, ...), for files named `<name><suffix>`.
fn free_name(root: &Path, dir: &Path, name: &str, suffix: &str) -> String {
    let mut candidate = name.to_owned();
    let mut n = 2;
    while root.join(dir).join(format!("{candidate}{suffix}")).exists() {
        candidate = format!("{name}-{n}");
        n += 1;
    }
    candidate
}

/// One file to write: its path relative to the root and its bytes.
pub struct Out {
    pub path: PathBuf,
    pub bytes: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// The files a kept picture becomes, and the `<img>` that uses them.
pub fn picture_files(root: &Path, picture: &Pixels, name_hint: &str, alt: &str) -> Result<(Vec<Out>, String), String> {
    let (dir, url) = images_dir(root);
    let name = free_name(root, &dir, &slug(name_hint), ".webp");
    let mut outs = vec![Out { path: dir.join(format!("{name}.webp")), bytes: pixels::webp(picture, QUALITY), width: picture.width, height: picture.height }];
    for width in WIDTHS.iter().copied().filter(|width| *width < picture.width) {
        let height = ((f64::from(picture.height) * f64::from(width) / f64::from(picture.width)).round() as u32).max(1);
        let smaller = pixels::resize(picture, width, height)?;
        outs.push(Out { path: dir.join(format!("{name}-{width}.webp")), bytes: pixels::webp(&smaller, QUALITY), width, height });
    }
    let mut sources: Vec<String> = outs[1..].iter().map(|out| format!("{url}/{} {}w", file_name(&out.path), out.width)).collect();
    sources.push(format!("{url}/{name}.webp {}w", picture.width));
    let alt_attr = alt.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;");
    let html = format!(
        "<img src=\"{url}/{name}.webp\" srcset=\"{}\" sizes=\"(max-width: 768px) 100vw, {}px\" width=\"{}\" height=\"{}\" alt=\"{alt_attr}\" loading=\"lazy\" decoding=\"async\">",
        sources.join(", "),
        picture.width.min(1600),
        picture.width,
        picture.height
    );
    Ok((outs, html))
}

fn file_name(path: &Path) -> String {
    path.file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default()
}

/// The icon set made from one picture, the `<head>` lines that use it, and where they go.
///
/// The sizes follow today's conventions for the web: a favicon.ico with 16, 32 and 48 pixels; a
/// 180-pixel `apple-touch-icon.png` (iOS draws it on its own ground, so it has none of its own
/// transparency); 192 and 512-pixel icons in a web app manifest, and a 512-pixel maskable one
/// whose subject keeps to the middle 80 percent; a 1200 by 630 social preview (Open Graph and
/// X). A Next.js project with an `app/` folder takes `favicon.ico`, `icon.png`, `apple-icon.png`
/// and `opengraph-image.png` there and writes the head itself.
pub fn icon_files(root: &Path, picture: &Pixels) -> Result<(Vec<Out>, Vec<String>, String), String> {
    let square = pixels::square(picture)?;
    let ground = pixels::edge_colour(picture);
    let flat = |side: u32| -> Result<Pixels, String> { pixels::padded(&square, side, 1.0, ground) };
    let png = |pixels: &Pixels| pixels::png_bytes(pixels);
    let social = pixels::cover(&picture.rgb(), 1200, 630)?;
    let favicon = pixels::ico(&square, &[16, 32, 48])?;
    let next_app = ["app", "src/app"].into_iter().map(PathBuf::from).find(|dir| root.join(dir).is_dir() && root.join("package.json").is_file() && next_project(root));
    if let Some(app) = next_app {
        let icon = pixels::resize(&square, 512, 512)?;
        let apple = flat(180)?;
        let outs = vec![
            Out { path: app.join("favicon.ico"), bytes: favicon, width: 48, height: 48 },
            Out { path: app.join("icon.png"), bytes: png(&icon)?, width: 512, height: 512 },
            Out { path: app.join("apple-icon.png"), bytes: png(&apple)?, width: 180, height: 180 },
            Out { path: app.join("opengraph-image.png"), bytes: png(&social)?, width: 1200, height: 630 },
        ];
        return Ok((outs, Vec::new(), format!("Next.js adds the head lines itself from the files in {}/.", app.display())));
    }
    let site = site_root(root);
    let at = |name: &str| site.join(name);
    let icon192 = pixels::resize(&square, 192, 192)?;
    let icon512 = pixels::resize(&square, 512, 512)?;
    let maskable = pixels::padded(&square, 512, 0.8, ground)?;
    let apple = flat(180)?;
    let manifest = json!({
        "icons": [
            { "src": "/icon-192.png", "sizes": "192x192", "type": "image/png" },
            { "src": "/icon-512.png", "sizes": "512x512", "type": "image/png" },
            { "src": "/icon-512-maskable.png", "sizes": "512x512", "type": "image/png", "purpose": "maskable" },
        ],
    });
    let manifest = serde_json::to_string_pretty(&manifest).map_err(|error| error.to_string())?;
    let outs = vec![
        Out { path: at("favicon.ico"), bytes: favicon, width: 48, height: 48 },
        Out { path: at("apple-touch-icon.png"), bytes: png(&apple)?, width: 180, height: 180 },
        Out { path: at("icon-192.png"), bytes: png(&icon192)?, width: 192, height: 192 },
        Out { path: at("icon-512.png"), bytes: png(&icon512)?, width: 512, height: 512 },
        Out { path: at("icon-512-maskable.png"), bytes: png(&maskable)?, width: 512, height: 512 },
        Out { path: at("manifest.webmanifest"), bytes: manifest.into_bytes(), width: 0, height: 0 },
        Out { path: at("og-image.png"), bytes: png(&social)?, width: 1200, height: 630 },
    ];
    let head = vec![
        "<link rel=\"icon\" href=\"/favicon.ico\" sizes=\"48x48\">".to_owned(),
        "<link rel=\"apple-touch-icon\" href=\"/apple-touch-icon.png\">".to_owned(),
        "<link rel=\"manifest\" href=\"/manifest.webmanifest\">".to_owned(),
        "<meta property=\"og:image\" content=\"/og-image.png\">".to_owned(),
        "<meta property=\"og:image:width\" content=\"1200\">".to_owned(),
        "<meta property=\"og:image:height\" content=\"630\">".to_owned(),
        "<meta name=\"twitter:card\" content=\"summary_large_image\">".to_owned(),
    ];
    let note = "Add these lines to the <head> of every page (the layout or index.html); og:image needs the site's full address once it is online.".to_owned();
    Ok((outs, head, note))
}

/// The project depends on Next.js.
fn next_project(root: &Path) -> bool {
    std::fs::read_to_string(root.join("package.json")).ok().and_then(|text| serde_json::from_str::<Value>(&text).ok()).is_some_and(|manifest| {
        ["dependencies", "devDependencies"].iter().any(|field| manifest.get(field).and_then(|deps| deps.get("next")).is_some())
    })
}

/// Write `outs` into the project as one step that can be undone; false when they had to be
/// written directly (no tools plugin with `tools.save.many`).
pub async fn write(frame: &Frame, root: &Path, outs: &[Out], label: &str) -> Result<bool, String> {
    let files: Vec<Value> = outs
        .iter()
        .map(|out| json!({ "path": out.path.to_string_lossy(), "content": "", "content_base64": base64::engine::general_purpose::STANDARD.encode(&out.bytes) }))
        .collect();
    let params = json!({ "workspace": root.to_string_lossy(), "files": files, "author": "host", "detail": label });
    match frame.call("tools.save.many", params).await {
        Ok(_) => Ok(true),
        Err(error) if frame::absent(&error) => {
            tracing::info!("image: tools.save.many is not served ({}); the files are written directly", error.message);
            for out in outs {
                let target = root.join(&out.path);
                if !target.starts_with(root) {
                    return Err(format!("{} is outside the project", out.path.display()));
                }
                if let Some(parent) = target.parent() {
                    std::fs::create_dir_all(parent).map_err(|error| format!("cannot create {}: {error}", parent.display()))?;
                }
                std::fs::write(&target, &out.bytes).map_err(|error| format!("cannot write {}: {error}", target.display()))?;
            }
            Ok(false)
        }
        Err(error) => Err(format!("the files were not written ({})", error.message)),
    }
}

pub fn saved(outs: &[Out]) -> Vec<SavedFile> {
    outs.iter().map(|out| SavedFile { path: out.path.to_string_lossy().into_owned(), width: out.width, height: out.height, bytes: out.bytes.len() as u64 }).collect()
}

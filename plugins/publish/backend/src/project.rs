//! What the app is, read from structure, never asked: the starter it came from (its `meta.hosts`
//! and build command, through `templates.get`) when the graph says the project was made from one,
//! else the project's own files (a `Dockerfile`, a `Procfile`, `package.json`'s scripts and
//! dependencies, a Python, Go or Rust server). The answer narrows the targets and names the build.

use crate::service::Core;
use cc_protocol::contracts::publish::{AppShape, shapes};
use cc_protocol::contracts::templates::Item;
use cc_protocol::{RpcError, parse_params};
use serde_json::{Value, json};
use std::path::{Path, PathBuf};

/// Packages that make a Node project a server.
const NODE_SERVERS: &[&str] = &[
    "next", "nuxt", "express", "fastify", "hono", "koa", "@hono/node-server", "@remix-run/node", "@react-router/node", "@sveltejs/adapter-node", "@nestjs/core",
    "@astrojs/node", "h3", "elysia",
];
/// Packages whose build is a folder of static files (when no server package is there).
const NODE_STATIC: &[&str] = &["vite", "astro", "react-scripts", "@angular/core", "@sveltejs/adapter-static", "gatsby", "@11ty/eleventy", "vitepress", "@docusaurus/core"];
/// Folders a static build writes, in the order they are looked for.
const OUTPUTS: &[&str] = &["dist", "build", "out", ".output/public", "_site", "public", "."];

/// The app as the host reads it.
#[derive(Debug, Clone, Default)]
pub struct App {
    pub root: PathBuf,
    pub name: String,
    pub shape: AppShape,
    /// `vite`, `astro`, `next`, ... from `package.json`, when it is a Node project.
    pub framework: Option<String>,
    /// The project has a Dockerfile.
    pub dockerfile: bool,
}

impl App {
    pub fn is_static(&self) -> bool {
        self.shape.kind == shapes::STATIC
    }
}

/// `package.json` as a value (empty when absent or broken).
fn package_json(root: &Path) -> Value {
    std::fs::read_to_string(root.join("package.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or(Value::Null)
}

fn has_dependency(package: &Value, name: &str) -> bool {
    ["dependencies", "devDependencies"].iter().any(|field| package.get(field).and_then(|deps| deps.get(name)).is_some())
}

/// The package manager's run line for a script (`npm run build`, `pnpm run build`, ...).
pub fn run_script(root: &Path, script: &str) -> String {
    if root.join("pnpm-lock.yaml").is_file() {
        format!("pnpm run {script}")
    } else if root.join("yarn.lock").is_file() {
        format!("yarn {script}")
    } else if root.join("bun.lockb").is_file() || root.join("bun.lock").is_file() {
        format!("bun run {script}")
    } else {
        format!("npm run {script}")
    }
}

/// The starter the project was made from, when the graph says (`(:Project)-[:STARTED_FROM]->`).
async fn starter(core: &Core, project_id: &str) -> Option<Item> {
    let rows = core
        .graph
        .query(
            // The starter's edge, not the backend's (a project made with a backend has both).
            "MATCH (p:Project)-[r:STARTED_FROM]->(t:Template) WHERE (p.key = $id OR p.id = $id) AND t.kind = 'starter' AND r.ended_ms IS NULL AND t.ended_ms IS NULL RETURN t.key",
            json!({ "id": project_id }),
        )
        .await
        .ok()?;
    let name = rows.first()?.first()?.as_str()?.to_owned();
    let answer = core.frame.call("templates.get", json!({ "name": name })).await.ok()?;
    parse_params::<Item>(answer).ok()
}

/// The folder a static build wrote, relative to the root (`.` for a site with no build).
pub fn output_dir(root: &Path, framework: Option<&str>) -> Option<String> {
    let first: &[&str] = match framework {
        Some("next") => &["out"],
        Some("nuxt") => &[".output/public"],
        Some("react-scripts") => &["build"],
        _ => &[],
    };
    first.iter().chain(OUTPUTS.iter()).find(|dir| root.join(dir).join("index.html").is_file()).map(|dir| (*dir).to_owned())
}

/// What the app is.
pub async fn read(core: &Core, project_id: &str) -> Result<App, RpcError> {
    let project = core.frame.call("frame.project.get", json!({ "id": project_id })).await?;
    let root = project.get("root").and_then(Value::as_str).filter(|root| !root.is_empty()).map(PathBuf::from).ok_or_else(|| RpcError::internal(format!("frame.project.get gave no root for {project_id}")))?;
    let name = project.get("name").and_then(Value::as_str).map(str::to_owned).filter(|name| !name.is_empty()).unwrap_or_else(|| root.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| "app".to_owned()));

    let package = package_json(&root);
    let framework = ["next", "nuxt", "astro", "@sveltejs/kit", "react-scripts", "vite"].iter().find(|name| has_dependency(&package, name)).map(|name| (*name).to_owned());
    let dockerfile = root.join("Dockerfile").is_file();
    let build_script = package.get("scripts").and_then(|scripts| scripts.get("build")).and_then(Value::as_str).is_some();
    let node_server = NODE_SERVERS.iter().any(|name| has_dependency(&package, name));
    let node_static = NODE_STATIC.iter().any(|name| has_dependency(&package, name));
    let other_server = root.join("Procfile").is_file()
        || root.join("go.mod").is_file()
        || std::fs::read_to_string(root.join("Cargo.toml")).is_ok_and(|text| ["axum", "actix-web", "rocket", "warp", "poem"].iter().any(|name| text.contains(name)))
        || ["requirements.txt", "pyproject.toml"].iter().any(|file| std::fs::read_to_string(root.join(file)).is_ok_and(|text| ["flask", "django", "fastapi", "starlette", "litestar"].iter().any(|name| text.to_ascii_lowercase().contains(name))));

    let mut shape = AppShape { kind: shapes::UNKNOWN.to_owned(), from: "files".to_owned(), ..AppShape::default() };
    let template = starter(core, project_id).await;
    if let Some(item) = &template {
        shape.from = "template".to_owned();
        shape.hosts = item.meta.hosts.clone();
        shape.build = item.meta.commands.get("build").cloned();
        let only_static = shape.hosts.iter().all(|host| host == "static");
        let any_static = shape.hosts.iter().any(|host| host == "static");
        shape.kind = if only_static || (any_static && !node_server) { shapes::STATIC } else { shapes::SERVER }.to_owned();
    } else if dockerfile || node_server || other_server {
        shape.kind = shapes::SERVER.to_owned();
    } else if node_static || build_script || root.join("index.html").is_file() {
        shape.kind = shapes::STATIC.to_owned();
    }
    if shape.build.is_none() && build_script {
        shape.build = Some(run_script(&root, "build"));
    }
    if shape.kind == shapes::STATIC {
        shape.output = output_dir(&root, framework.as_deref());
    }
    Ok(App { root, name, shape, framework, dockerfile })
}

/// A short stable name for the site on every host: the project's name as a slug, and 4 hex of
/// its id so two projects of the same name differ (`shop-3fa1`).
pub fn site_name(project_id: &str, name: &str) -> String {
    let mut slug: String = name.trim().to_ascii_lowercase().chars().map(|c| if c.is_ascii_alphanumeric() { c } else { '-' }).collect();
    while slug.contains("--") {
        slug = slug.replace("--", "-");
    }
    let slug: String = slug.trim_matches('-').chars().take(40).collect();
    let slug = slug.trim_end_matches('-');
    let slug = if slug.is_empty() { "app" } else { slug };
    let mut hash: u32 = 0x811c_9dc5;
    for byte in project_id.bytes() {
        hash ^= u32::from(byte);
        hash = hash.wrapping_mul(0x0100_0193);
    }
    format!("{slug}-{:04x}", hash & 0xffff)
}

/// Whether the page uses something a phone allows only on a secure link (camera, microphone,
/// location, offline mode, the clipboard, Web Crypto): a look over the source, not the build.
pub fn needs_secure_context(root: &Path) -> bool {
    const SHAPES: &[&str] = &["getUserMedia", "navigator.geolocation", "serviceWorker", "navigator.clipboard", "crypto.subtle", "DeviceOrientationEvent", "navigator.share"];
    let mut stack = vec![root.join("src"), root.join("app"), root.join("pages"), root.join("public")];
    let mut seen = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            if name.starts_with('.') || name == "node_modules" {
                continue;
            }
            if path.is_dir() {
                stack.push(path);
                continue;
            }
            if !["js", "jsx", "ts", "tsx", "vue", "svelte", "astro", "html", "mjs"].iter().any(|ext| name.ends_with(&format!(".{ext}"))) {
                continue;
            }
            seen += 1;
            if seen > 5000 {
                return false;
            }
            if std::fs::read_to_string(&path).is_ok_and(|text| SHAPES.iter().any(|shape| text.contains(shape))) {
                return true;
            }
        }
    }
    false
}

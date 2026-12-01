//! The installed packs, read from disk: the core pack shipped with the plugin (its `data/packs/core`,
//! the live folder's copy first) and the packs fetched into `<home>/templates/<pack>/<version>/`
//! (the newest version of each). A pack is a folder with `registry.json` (`{name, version, title,
//! licence}`) and one folder per item, `items/<kind>/<name>/item.json` with its files beside it.
//! Bytes stay files; the graph names the packs and items ([`crate::store`]).
//!
//! An item of a fetched pack takes the place of a core item of the same name.

use cc_protocol::PluginEnv;
use cc_protocol::contracts::templates::{Item, Summary, kinds};
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Where the live folder keeps the plugin's packs, relative to the plugin's folder.
pub const LIVE_PACKS: &str = "data/packs";
pub const CORE: &str = "core";
/// Text files an item may carry, read into `content` by `templates.get`.
const TEXT_LIMIT: u64 = 512 * 1024;

#[derive(Debug, Clone, Default, Deserialize)]
struct Registry {
    #[serde(default)]
    name: String,
    #[serde(default)]
    version: String,
    #[serde(default)]
    title: String,
}

#[derive(Debug, Clone)]
pub struct PackInfo {
    pub name: String,
    pub version: String,
    pub title: String,
    /// `core` or `fetched`.
    pub origin: String,
    pub dir: PathBuf,
    pub items: u32,
}

#[derive(Debug, Clone)]
pub struct Loaded {
    pub item: Item,
    /// The item's folder.
    pub dir: PathBuf,
}

#[derive(Debug, Clone, Default)]
pub struct Library {
    pub packs: Vec<PackInfo>,
    pub items: BTreeMap<String, Loaded>,
    /// Items that could not be read, with why (shown by the probe and in the log).
    pub problems: Vec<String>,
}

/// `data/packs` in the package above the executable, or in the plugin folder above the build
/// directory.
fn packaged() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| {
        let exe = std::env::current_exe().ok()?;
        exe.parent()?.ancestors().take(5).map(|dir| dir.join("data").join("packs")).find(|candidate| candidate.is_dir())
    })
    .clone()
}

/// The core pack's folder now: the live copy when it exists, else the packaged one.
pub fn core_dir(env: &PluginEnv) -> Option<PathBuf> {
    packaged().map(|packaged| env.live_or(LIVE_PACKS, packaged).join(CORE)).filter(|dir| dir.is_dir())
}

/// Where fetched packs live.
pub fn fetched_root(env: &PluginEnv) -> PathBuf {
    env.home.join("templates")
}

/// Numeric parts of a version, for ordering (`1.10.0` after `1.9.2`).
pub fn version_key(version: &str) -> Vec<u64> {
    version.split(['.', '-', '+']).map(|part| part.parse::<u64>().unwrap_or(0)).collect()
}

fn read_registry(dir: &Path) -> Registry {
    std::fs::read_to_string(dir.join("registry.json")).ok().and_then(|text| serde_json::from_str(&text).ok()).unwrap_or_default()
}

/// Every `items/<kind>/<name>/item.json` of a pack, in name order.
fn read_items(pack: &str, dir: &Path, problems: &mut Vec<String>) -> Vec<Loaded> {
    let mut out = Vec::new();
    let items = dir.join("items");
    let mut kinds_dirs: Vec<PathBuf> = std::fs::read_dir(&items).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
    kinds_dirs.sort();
    for kind_dir in kinds_dirs {
        let mut item_dirs: Vec<PathBuf> = std::fs::read_dir(&kind_dir).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
        item_dirs.sort();
        for item_dir in item_dirs {
            let path = item_dir.join("item.json");
            let Ok(text) = std::fs::read_to_string(&path) else { continue };
            match serde_json::from_str::<Item>(&text) {
                Ok(mut item) if kinds::ALL.contains(&item.meta.kind.as_str()) && !item.name.is_empty() => {
                    item.pack = pack.to_owned();
                    out.push(Loaded { item, dir: item_dir });
                }
                Ok(item) => problems.push(format!("{}: unknown kind `{}`", path.display(), item.meta.kind)),
                Err(error) => problems.push(format!("{}: {error}", path.display())),
            }
        }
    }
    out
}

/// Read every installed pack.
pub fn load(env: &PluginEnv) -> Library {
    let mut library = Library::default();
    let mut found: Vec<(String, PathBuf)> = Vec::new();
    if let Some(core) = core_dir(env) {
        found.push(("core".to_owned(), core));
    }
    // The newest version folder of each fetched pack.
    let root = fetched_root(env);
    let mut packs: Vec<PathBuf> = std::fs::read_dir(&root).into_iter().flatten().flatten().map(|entry| entry.path()).filter(|path| path.is_dir()).collect();
    packs.sort();
    for pack in packs {
        if pack.file_name().and_then(|name| name.to_str()).is_some_and(|name| name.starts_with('.')) {
            continue;
        }
        let newest = std::fs::read_dir(&pack)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .filter(|path| path.join("registry.json").is_file())
            .max_by_key(|path| version_key(path.file_name().and_then(|name| name.to_str()).unwrap_or("")));
        if let Some(dir) = newest {
            found.push(("fetched".to_owned(), dir));
        }
    }
    for (origin, dir) in found {
        let registry = read_registry(&dir);
        let name = if registry.name.is_empty() { dir.file_name().and_then(|name| name.to_str()).unwrap_or("pack").to_owned() } else { registry.name.clone() };
        let items = read_items(&name, &dir, &mut library.problems);
        library.packs.push(PackInfo { name: name.clone(), version: registry.version.clone(), title: registry.title.clone(), origin, dir: dir.clone(), items: items.len() as u32 });
        for loaded in items {
            library.items.insert(loaded.item.name.clone(), loaded);
        }
    }
    library
}

impl Library {
    pub fn get(&self, name: &str) -> Option<&Loaded> {
        self.items.get(name.trim())
    }

    pub fn of_kind<'a>(&'a self, kind: &'a str) -> impl Iterator<Item = &'a Loaded> + 'a {
        self.items.values().filter(move |loaded| loaded.item.meta.kind == kind)
    }
}

impl Loaded {
    /// The item as a list shows it, with what a swatch draws.
    pub fn summary(&self) -> Summary {
        let item = &self.item;
        let mut swatch = BTreeMap::new();
        match item.meta.kind.as_str() {
            kinds::PALETTE => {
                for name in ["accent", "background", "text", "surface"] {
                    if let Some(value) = item.css_vars.light.get(name) {
                        swatch.insert(name.to_owned(), value.clone());
                    }
                    if let Some(value) = item.css_vars.dark.get(name) {
                        swatch.insert(format!("dark-{name}"), value.clone());
                    }
                }
            }
            kinds::TYPE_PAIR => {
                if let Some(fonts) = &item.font {
                    if let Some(face) = &fonts.heading {
                        swatch.insert("heading".to_owned(), format!("\"{}\", {}", face.family, face.fallback));
                    }
                    if let Some(face) = &fonts.body {
                        swatch.insert("body".to_owned(), format!("\"{}\", {}", face.family, face.fallback));
                    }
                }
                if let Some(weight) = item.css_vars.theme.get("weight-heading") {
                    swatch.insert("weight".to_owned(), weight.clone());
                }
            }
            kinds::SCALE => {
                for name in ["radius-md", "space-4", "shadow-md"] {
                    if let Some(value) = item.css_vars.theme.get(name) {
                        swatch.insert(name.to_owned(), value.clone());
                    }
                }
            }
            _ => {}
        }
        Summary {
            name: item.name.clone(),
            kind: item.meta.kind.clone(),
            title: item.title.clone(),
            summary: item.description.clone(),
            tags: item.meta.tags.clone(),
            preview: !item.meta.preview.is_empty() && self.dir.join(&item.meta.preview).is_file(),
            licence: item.meta.licence.clone(),
            pack: item.pack.clone(),
            swatch,
        }
    }

    /// The item with its text files' `content` filled.
    pub fn whole(&self) -> Item {
        let mut item = self.item.clone();
        for file in &mut item.files {
            let Some(path) = safe_join(&self.dir, &file.path) else { continue };
            let small = std::fs::metadata(&path).map(|meta| meta.len() <= TEXT_LIMIT).unwrap_or(false);
            if small && let Ok(text) = std::fs::read_to_string(&path) {
                file.content = Some(text);
            }
        }
        item
    }

    /// One file of the item by role (a section's markup or style), read.
    pub fn file_by_role(&self, role: &str) -> Option<String> {
        let file = self.item.files.iter().find(|file| file.role == role)?;
        std::fs::read_to_string(safe_join(&self.dir, &file.path)?).ok()
    }

    /// The text the catalog search embeds: title, summary, keywords, mood and tags.
    pub fn search_text(&self) -> String {
        let item = &self.item;
        let mut parts = vec![item.title.clone(), item.description.clone()];
        if !item.meta.keywords.is_empty() {
            parts.push(item.meta.keywords.join(", "));
        }
        if !item.meta.mood.is_empty() {
            parts.push(item.meta.mood.join(", "));
        }
        if !item.meta.tags.is_empty() {
            parts.push(item.meta.tags.join(", "));
        }
        parts.join(". ")
    }

    /// The facets the catalog filters by: the kind, the tags, `host:<h>`, `framework:<f>`.
    pub fn facets(&self) -> Vec<String> {
        let meta = &self.item.meta;
        let mut tags = vec![meta.kind.clone()];
        tags.extend(meta.tags.iter().map(|tag| tag.to_lowercase()));
        tags.extend(meta.hosts.iter().map(|host| format!("host:{}", host.to_lowercase())));
        if !meta.framework.is_empty() {
            tags.push(format!("framework:{}", meta.framework.to_lowercase()));
        }
        tags.sort();
        tags.dedup();
        tags
    }
}

/// `dir/relative` when `relative` stays inside `dir` (no absolute path, no `..`).
pub fn safe_join(dir: &Path, relative: &str) -> Option<PathBuf> {
    let path = Path::new(relative);
    if path.is_absolute() || path.components().any(|part| matches!(part, std::path::Component::ParentDir)) {
        return None;
    }
    Some(dir.join(path))
}

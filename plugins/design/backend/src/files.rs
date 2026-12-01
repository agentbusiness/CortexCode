//! The mockups' bytes: `<home>/designs/<mockup_id>/v<n>/<screen_id>.html`, `<screen_id>.css` and
//! `assets/`. A version directory is written once (built beside its place, then renamed into it)
//! and never changed. The graph holds the records; an `Artifact` node names each file.
//!
//! A project's parts keep their markup beside them: `<home>/designs/styles/<project>/parts/
//! <name>.html`. `styles` is no mockup id (a mockup's id is `m-...`), so the two never meet.

use cc_protocol::RpcError;
use std::path::{Path, PathBuf};

/// One screen's content in a version.
#[derive(Debug, Clone, Default)]
pub struct ScreenContent {
    pub id: String,
    pub html: String,
    pub css: String,
}

/// A file a version holds.
#[derive(Debug, Clone)]
pub struct StoredFile {
    pub path: String,
    pub bytes: u64,
    pub mime: &'static str,
}

/// What writing a version made.
#[derive(Debug, Clone)]
pub struct Written {
    pub sha256: String,
    pub files: Vec<StoredFile>,
}

pub struct Files {
    root: PathBuf,
}

/// An id that is safe as one path segment: letters, digits, `-` and `_`.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 64 && id.chars().all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
}

/// A file name that is safe as one path segment (`logo.png`).
pub fn valid_file_name(name: &str) -> bool {
    !name.is_empty() && name.len() <= 200 && !name.starts_with('.') && name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.' | ' ' | '@' | '+'))
}

pub fn mime_of(name: &str) -> &'static str {
    match name.rsplit('.').next().unwrap_or("").to_ascii_lowercase().as_str() {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "gif" => "image/gif",
        "avif" => "image/avif",
        "ico" => "image/x-icon",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "pdf" => "application/pdf",
        "md" | "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

fn failed(what: &str, path: &Path, error: std::io::Error) -> RpcError {
    RpcError::internal(format!("cannot {what} {}: {error}", path.display()))
}

/// Copy a folder's files (folders inside too).
pub fn copy_dir(from: &Path, to: &Path) -> Result<(), RpcError> {
    std::fs::create_dir_all(to).map_err(|error| failed("create", to, error))?;
    for entry in std::fs::read_dir(from).map_err(|error| failed("read", from, error))? {
        let entry = entry.map_err(|error| failed("read", from, error))?;
        let kind = entry.file_type().map_err(|error| failed("read", &entry.path(), error))?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_dir(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target).map_err(|error| failed("copy", &entry.path(), error))?;
        }
    }
    Ok(())
}

/// Every file under `dir`, as paths relative to it with `/`, sorted.
fn list_files(dir: &Path, prefix: &str, out: &mut Vec<String>) -> Result<(), RpcError> {
    let mut names = Vec::new();
    for entry in std::fs::read_dir(dir).map_err(|error| failed("read", dir, error))? {
        let entry = entry.map_err(|error| failed("read", dir, error))?;
        let kind = entry.file_type().map_err(|error| failed("read", &entry.path(), error))?;
        names.push((entry.file_name().to_string_lossy().into_owned(), kind.is_dir()));
    }
    names.sort();
    for (name, is_dir) in names {
        let relative = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
        if is_dir {
            list_files(&dir.join(&name), &relative, out)?;
        } else {
            out.push(relative);
        }
    }
    Ok(())
}

impl Files {
    /// `home`: CORTEX_HOME.
    pub fn new(home: &Path) -> Self {
        Self { root: home.join("designs") }
    }

    pub fn mockup_dir(&self, mockup_id: &str) -> PathBuf {
        self.root.join(mockup_id)
    }

    pub fn version_dir(&self, mockup_id: &str, n: u32) -> PathBuf {
        self.mockup_dir(mockup_id).join(format!("v{n}"))
    }

    /// A screen's HTML and CSS in a version; None when that version does not hold the screen.
    pub fn read_screen(&self, mockup_id: &str, n: u32, screen_id: &str) -> Result<Option<(String, String)>, RpcError> {
        if !valid_id(mockup_id) || !valid_id(screen_id) {
            return Err(RpcError::invalid_params("a mockup or screen id holds letters, digits, - and _ only"));
        }
        let dir = self.version_dir(mockup_id, n);
        let html_path = dir.join(format!("{screen_id}.html"));
        let html = match std::fs::read_to_string(&html_path) {
            Ok(html) => html,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(error) => return Err(failed("read", &html_path, error)),
        };
        let css_path = dir.join(format!("{screen_id}.css"));
        let css = match std::fs::read_to_string(&css_path) {
            Ok(css) => css,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => String::new(),
            Err(error) => return Err(failed("read", &css_path, error)),
        };
        Ok(Some((html, css)))
    }

    /// The ids of the screens a version holds (its `.html` files), sorted.
    pub fn screens_in(&self, mockup_id: &str, n: u32) -> Vec<String> {
        let mut ids: Vec<String> = std::fs::read_dir(self.version_dir(mockup_id, n))
            .into_iter()
            .flatten()
            .flatten()
            .filter_map(|entry| entry.file_name().to_string_lossy().strip_suffix(".html").map(str::to_owned))
            .collect();
        ids.sort();
        ids
    }

    /// One asset of a version (`assets/<name>`): its path when it exists.
    pub fn asset(&self, mockup_id: &str, n: u32, name: &str) -> Option<PathBuf> {
        if !valid_id(mockup_id) || !valid_file_name(name) {
            return None;
        }
        let path = self.version_dir(mockup_id, n).join("assets").join(name);
        path.is_file().then_some(path)
    }

    /// Write version `n`: every screen's files, and the assets of `assets_from` (a folder) when
    /// given. The directory is built beside its place and renamed into it, so a version is whole
    /// or absent. A directory left by a write whose records were never stored is moved aside.
    pub fn write_version(&self, mockup_id: &str, n: u32, screens: &[ScreenContent], assets_from: Option<&Path>) -> Result<Written, RpcError> {
        if !valid_id(mockup_id) || screens.iter().any(|screen| !valid_id(&screen.id)) {
            return Err(RpcError::invalid_params("a mockup or screen id holds letters, digits, - and _ only"));
        }
        let mockup_dir = self.mockup_dir(mockup_id);
        std::fs::create_dir_all(&mockup_dir).map_err(|error| failed("create", &mockup_dir, error))?;
        let target = self.version_dir(mockup_id, n);
        let unique = uuid::Uuid::new_v4().simple().to_string();
        if target.exists() {
            let aside = mockup_dir.join(format!("v{n}.unrecorded-{unique}"));
            std::fs::rename(&target, &aside).map_err(|error| failed("move aside", &target, error))?;
        }
        let building = mockup_dir.join(format!("v{n}.writing-{unique}"));
        std::fs::create_dir_all(&building).map_err(|error| failed("create", &building, error))?;
        let outcome = (|| {
            for screen in screens {
                let html = building.join(format!("{}.html", screen.id));
                std::fs::write(&html, &screen.html).map_err(|error| failed("write", &html, error))?;
                let css = building.join(format!("{}.css", screen.id));
                std::fs::write(&css, &screen.css).map_err(|error| failed("write", &css, error))?;
            }
            if let Some(assets) = assets_from.filter(|dir| dir.is_dir()) {
                copy_dir(assets, &building.join("assets"))?;
            }
            std::fs::rename(&building, &target).map_err(|error| failed("put in place", &target, error))
        })();
        if let Err(error) = outcome {
            let _ = std::fs::remove_dir_all(&building);
            return Err(error);
        }
        let mut names = Vec::new();
        list_files(&target, "", &mut names)?;
        let mut digest_input = Vec::new();
        let mut files = Vec::with_capacity(names.len());
        for name in &names {
            let path = target.join(name);
            let content = std::fs::read(&path).map_err(|error| failed("read", &path, error))?;
            digest_input.extend_from_slice(name.as_bytes());
            digest_input.push(0);
            digest_input.extend_from_slice(&(content.len() as u64).to_be_bytes());
            digest_input.extend_from_slice(&content);
            files.push(StoredFile { path: path.to_string_lossy().into_owned(), bytes: content.len() as u64, mime: mime_of(name) });
        }
        Ok(Written { sha256: cc_protocol::sha256::hex(&digest_input), files })
    }

    /// Remove every file of a mockup (its project was deleted). A folder that is not there is fine.
    pub fn remove_mockup(&self, mockup_id: &str) -> Result<(), RpcError> {
        if !valid_id(mockup_id) {
            return Err(RpcError::invalid_params("a mockup id holds letters, digits, - and _ only"));
        }
        let dir = self.mockup_dir(mockup_id);
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(failed("remove", &dir, error)),
        }
    }

    /// The folder of a project's styles: `<home>/designs/styles/<project>`.
    pub fn styles_dir(&self, project_id: &str) -> PathBuf {
        self.root.join("styles").join(segment(project_id))
    }

    /// Write a part's markup; the file's path. The same part written again replaces its file.
    pub fn write_part(&self, project_id: &str, name: &str, html: &str) -> Result<String, RpcError> {
        let dir = self.styles_dir(project_id).join("parts");
        std::fs::create_dir_all(&dir).map_err(|error| failed("create", &dir, error))?;
        let path = dir.join(format!("{}.html", segment(name)));
        let building = dir.join(format!(".{}.writing-{}", segment(name), uuid::Uuid::new_v4().simple()));
        std::fs::write(&building, html).map_err(|error| failed("write", &building, error))?;
        if let Err(error) = std::fs::rename(&building, &path) {
            let _ = std::fs::remove_file(&building);
            return Err(failed("put in place", &path, error));
        }
        Ok(path.to_string_lossy().into_owned())
    }

    /// The folder of the crops of a project's comments on its running app:
    /// `<home>/designs/live/<project>`.
    pub fn live_dir(&self, project_id: &str) -> PathBuf {
        self.root.join("live").join(segment(project_id))
    }

    /// Write a crop of an element of a running page; the file's path.
    pub fn write_crop(&self, project_id: &str, name: &str, bytes: &[u8]) -> Result<String, RpcError> {
        let dir = self.live_dir(project_id);
        std::fs::create_dir_all(&dir).map_err(|error| failed("create", &dir, error))?;
        let path = dir.join(format!("{}.jpg", segment(name)));
        std::fs::write(&path, bytes).map_err(|error| failed("write", &path, error))?;
        Ok(path.to_string_lossy().into_owned())
    }

    /// Remove the crops of a project's live comments (the project was deleted).
    pub fn remove_live(&self, project_id: &str) -> Result<(), RpcError> {
        let dir = self.live_dir(project_id);
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(failed("remove", &dir, error)),
        }
    }

    /// Remove a project's part files (the project was deleted).
    pub fn remove_styles(&self, project_id: &str) -> Result<(), RpcError> {
        let dir = self.styles_dir(project_id);
        match std::fs::remove_dir_all(&dir) {
            Ok(()) => Ok(()),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
            Err(error) => Err(failed("remove", &dir, error)),
        }
    }
}

/// Any name as one safe path segment: letters, digits, `-`, `_` and `.` stay, the rest is written
/// as `~` and its code, so two names never share a file.
pub fn segment(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || ch == '-' || ch == '_' || (ch == '.' && !out.is_empty()) {
            out.push(ch);
        } else {
            out.push_str(&format!("~{:x}", ch as u32));
        }
    }
    if out.is_empty() { "~".to_owned() } else { out }
}

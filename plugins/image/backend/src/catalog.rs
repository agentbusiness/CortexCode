//! The models as data: `data/models.toml` (the live folder's copy when it exists, else the
//! package's), read again for every job so an edit there is used at once. Which picture model a
//! machine runs is the first, by `order`, whose `min_memory_bytes` the machine's memory for the
//! graphics processor reaches.

use cc_lang_kit::skills;
use cc_protocol::PluginEnv;
use serde::Deserialize;
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// One pinned file of a Hugging Face repository.
#[derive(Debug, Clone, Deserialize)]
pub struct FileSpec {
    /// The engine option the file's path is given as (`diffusion_model_path`, `llm_path`, ...).
    #[serde(default)]
    pub key: String,
    pub repo: String,
    pub revision: String,
    /// The path in the repository (subfolders included).
    pub name: String,
    pub bytes: u64,
    pub sha256: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub verified: String,
}

impl FileSpec {
    /// `<models>/<org>-<repo>/<revision>` (docs/SHARED-MODELS.md).
    pub fn dir(&self, models: &Path) -> PathBuf {
        cc_shared_models::revision_dir(models, &self.repo, &self.revision)
    }

    pub fn path(&self, models: &Path) -> PathBuf {
        self.dir(models).join(&self.name)
    }

    pub fn url(&self) -> String {
        format!("https://huggingface.co/{}/resolve/{}/{}", self.repo, self.revision, self.name)
    }
}

/// A value of an engine option, typed as the TOML wrote it.
#[derive(Debug, Clone, Deserialize)]
#[serde(untagged)]
pub enum OptValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

#[derive(Debug, Clone, Deserialize)]
pub struct ModelSpec {
    #[serde(skip)]
    pub id: String,
    pub order: u32,
    pub label: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub can_edit: bool,
    #[serde(default)]
    pub references: bool,
    pub min_memory_bytes: u64,
    pub peak_bytes: u64,
    pub staged_peak_bytes: u64,
    #[serde(default = "default_edit_side")]
    pub edit_max_side: u32,
    /// By role (`diffusion`, `text_encoder`, `vae`); each names its engine option in `key`.
    pub files: BTreeMap<String, FileSpec>,
    #[serde(default)]
    pub context: BTreeMap<String, OptValue>,
    #[serde(default)]
    pub sample: BTreeMap<String, OptValue>,
}

fn default_edit_side() -> u32 {
    1024
}

impl ModelSpec {
    pub fn download_bytes(&self, models: &Path) -> u64 {
        self.files.values().filter(|file| !crate::install::present(file, models)).map(|file| file.bytes).sum()
    }
}

#[derive(Debug, Clone, Deserialize)]
pub struct SizeSpec {
    pub width: u32,
    pub height: u32,
    #[serde(default)]
    pub hint: String,
}

#[derive(Debug, Clone, Deserialize)]
pub struct MachineSpec {
    pub reserve_bytes: u64,
}

#[derive(Debug, Clone, Deserialize)]
pub struct HelperSpec {
    pub label: String,
    #[serde(default)]
    pub license: String,
    #[serde(default)]
    pub side: u32,
    #[serde(flatten)]
    pub file: FileSpec,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Helpers {
    pub cutout: HelperSpec,
    pub upscale: HelperSpec,
}

#[derive(Debug, Clone, Deserialize)]
pub struct Catalog {
    pub sizes: BTreeMap<String, SizeSpec>,
    pub machine: MachineSpec,
    models: BTreeMap<String, ModelSpec>,
    pub helpers: Helpers,
}

impl Catalog {
    pub fn parse(text: &str) -> Result<Catalog, String> {
        let mut catalog: Catalog = toml::from_str(text).map_err(|error| format!("models.toml: {error}"))?;
        for (id, model) in &mut catalog.models {
            model.id = id.clone();
        }
        for name in cc_protocol::contracts::image::sizes::ALL {
            if !catalog.sizes.contains_key(*name) {
                return Err(format!("models.toml has no size `{name}`"));
            }
        }
        if catalog.models.is_empty() {
            return Err("models.toml names no picture model".to_owned());
        }
        Ok(catalog)
    }

    /// The models, in the order they are tried.
    pub fn models(&self) -> Vec<&ModelSpec> {
        let mut models: Vec<&ModelSpec> = self.models.values().collect();
        models.sort_by(|a, b| a.order.cmp(&b.order).then_with(|| a.id.cmp(&b.id)));
        models
    }

    /// The model this machine runs: the first whose threshold `memory` reaches; with
    /// `need_edit`, the first of those that changes pictures.
    pub fn choose(&self, memory: u64, need_edit: bool) -> Option<&ModelSpec> {
        self.models().into_iter().find(|model| memory >= model.min_memory_bytes && (!need_edit || model.can_edit))
    }

    pub fn size(&self, name: &str) -> &SizeSpec {
        self.sizes.get(name).or_else(|| self.sizes.get(cc_protocol::contracts::image::sizes::SQUARE)).expect("models.toml was checked to have every size")
    }
}

/// `data/` in the package above the executable (or in the plugin folder above the build folder).
fn packaged_data() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| skills::locate_dir().and_then(|skills| skills.parent().map(Path::to_path_buf))).clone()
}

/// The data folder in use now: the live one when it exists, else the package's.
pub fn data_dir(env: &PluginEnv) -> Option<PathBuf> {
    packaged_data().map(|packaged| env.live_or("data", packaged))
}

/// `models.toml` as it is now.
pub fn load(env: &PluginEnv) -> Result<Catalog, String> {
    let dir = data_dir(env).ok_or_else(|| "the plugin's data folder is missing".to_owned())?;
    let path = dir.join("models.toml");
    let text = std::fs::read_to_string(&path).map_err(|error| format!("cannot read {}: {error}", path.display()))?;
    Catalog::parse(&text)
}

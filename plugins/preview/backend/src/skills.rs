//! The plugin's own data: its skills (`data/skills`, in the skills format of the language and
//! skills plugins, `cc_lang_kit::skills`) and the Vite stamping plugin (`data/stamp`). Both are
//! read from the folder in use at the time: the live one in the plugin's folder of the live folder
//! when it exists, else the packaged one. `preview.skills` lists the skills for the catalog and
//! `preview.skill` serves one (`skill://preview/<name>`), so they leave with the plugin; [`watch`]
//! tells the other plugins when they change.

use cc_lang_kit::skills;
use cc_protocol::contracts::skills::{Description, SkillInfo, SkillParams, SkillResult};
use cc_protocol::{Ctx, PluginEnv, RpcError, codes};
use std::path::PathBuf;
use std::sync::OnceLock;

/// The stamping plugin's folder, relative to the plugin's data root.
const STAMP_DIR: &str = "data/stamp";
/// The stamping plugin's file in it.
pub const STAMP_FILE: &str = "vite-stamp.mjs";

/// `data/skills` in the package above the executable, or in the plugin folder above the build
/// directory.
fn packaged() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(skills::locate_dir).clone()
}

/// The skills folder to read now ([`skills::current_dir`]).
fn dir(env: &PluginEnv) -> Result<PathBuf, RpcError> {
    skills::current_dir(env, packaged().as_deref()).ok_or_else(|| RpcError::new(codes::UNAVAILABLE, "preview: the data/skills directory is missing"))
}

/// The stamping plugin's file now: the live folder's, else the package's. None when neither has it.
pub fn stamp_file(env: &PluginEnv) -> Option<PathBuf> {
    // `data/skills` and `data/stamp` sit side by side in the package.
    let packaged = packaged().and_then(|skills| skills.parent().map(|data| data.join("stamp")))?;
    let file = env.live_or(STAMP_DIR, packaged).join(STAMP_FILE);
    file.is_file().then_some(file)
}

pub fn describe(env: &PluginEnv) -> Result<Description, RpcError> {
    let listed = skills::load(&dir(env)?).map_err(|error| RpcError::new(codes::UNAVAILABLE, error))?;
    Ok(Description {
        id: "preview".into(),
        name: "Preview".into(),
        skills: listed.into_iter().map(|skill| SkillInfo { name: skill.name, summary: skill.summary, codes: skill.codes, applies: skill.applies, done: skill.done, units: skill.units, unit_done: skill.unit_done }).collect(),
    })
}

pub fn skill(env: &PluginEnv, params: SkillParams) -> Result<SkillResult, RpcError> {
    let text = skills::read(&dir(env)?, &params.name)?;
    Ok(SkillResult { name: params.name, text })
}

/// Publish `skills.changed` for `preview` when the skills in use change ([`skills::watch`]).
pub fn watch(ctx: Ctx) {
    skills::watch(ctx, "preview".into(), packaged());
}

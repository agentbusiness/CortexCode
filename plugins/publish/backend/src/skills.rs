//! The plugin's own data: its skills (`data/skills`, in the skills format of the language and
//! skills plugins, `cc_lang_kit::skills`), the hosts it knows (`data/hosts/hosts.toml`) and the
//! gate's Linux binaries (`data/gate/cx-gate-linux-<arch>`, put there by the release script). Each
//! is read from the folder in use at the time: the live one in the plugin's folder of the live
//! folder when it exists, else the packaged one. `publish.skills` lists the skills for the catalog
//! and `publish.skill` serves one (`skill://publish/<name>`).

use cc_lang_kit::skills;
use cc_protocol::contracts::skills::{Description, SkillInfo, SkillParams, SkillResult};
use cc_protocol::{Ctx, PluginEnv, RpcError, codes};
use std::path::PathBuf;
use std::sync::OnceLock;

/// `data/skills` in the package above the executable, or in the plugin folder above the build
/// directory.
fn packaged() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(skills::locate_dir).clone()
}

/// The skills folder to read now ([`skills::current_dir`]).
fn dir(env: &PluginEnv) -> Result<PathBuf, RpcError> {
    skills::current_dir(env, packaged().as_deref()).ok_or_else(|| RpcError::new(codes::UNAVAILABLE, "publish: the data/skills directory is missing"))
}

/// A folder of the plugin's data now (`hosts`, `gate`): the live folder's, else the package's.
pub fn data_dir(env: &PluginEnv, name: &str) -> Option<PathBuf> {
    // `data/skills`, `data/hosts` and `data/gate` sit side by side in the package.
    let packaged = packaged().and_then(|skills| skills.parent().map(|data| data.join(name)))?;
    let dir = env.live_or(&format!("data/{name}"), packaged);
    dir.is_dir().then_some(dir)
}

/// The gate's binary for a Linux machine of `arch` (`amd64`, `arm64`), when the package has it.
pub fn gate_binary(env: &PluginEnv, arch: &str) -> Option<PathBuf> {
    let file = data_dir(env, "gate")?.join(format!("cx-gate-linux-{arch}"));
    file.is_file().then_some(file)
}

pub fn describe(env: &PluginEnv) -> Result<Description, RpcError> {
    let listed = skills::load(&dir(env)?).map_err(|error| RpcError::new(codes::UNAVAILABLE, error))?;
    Ok(Description {
        id: "publish".into(),
        name: "Publish".into(),
        skills: listed.into_iter().map(|skill| SkillInfo { name: skill.name, summary: skill.summary, codes: skill.codes, applies: skill.applies, done: skill.done, units: skill.units, unit_done: skill.unit_done }).collect(),
    })
}

pub fn skill(env: &PluginEnv, params: SkillParams) -> Result<SkillResult, RpcError> {
    let text = skills::read(&dir(env)?, &params.name)?;
    Ok(SkillResult { name: params.name, text })
}

/// Publish `skills.changed` for `publish` when the skills in use change ([`skills::watch`]).
pub fn watch(ctx: Ctx) {
    skills::watch(ctx, "publish".into(), packaged());
}

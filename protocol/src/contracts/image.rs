//! `image@1`: pictures made and changed on this computer (`docs/BUILDER-PLAN.md` section 9).
//!
//! The image plugin runs a picture model beside the language model: it makes pictures from a
//! prompt (`generate`), changes one by an instruction, in a region or by a brushed mask (`edit`),
//! cuts a subject out (`cutout`), makes one larger (`upscale`) or traces it as SVG (`vector`).
//! Each of these is a job: the call answers a [`Job`] at once (or, with `wait`, when it ended),
//! and [`topics::PROGRESS`] follows it with each step and a preview of the picture being made.
//!
//! A picture is a record (`(:Picture)` in the graph, `docs/GRAPH-MODEL.md` "Pictures") whose
//! bytes are a file under `<home>/pictures/`. A change makes a new picture linked to the one it
//! changed (`EDIT_OF`), so every earlier version stays and can be brought back. `save` writes a
//! kept picture into a project (its sizes for phones made by code, with its alternative text);
//! `icons.run` makes the project's favicon, app icons and social preview from one picture.
//!
//! The model is data (`plugins/image/data/models.toml`): which one runs depends on the machine.
//! A machine without a graphics processor the engine can use makes no pictures
//! ([`MachineResult::can_make`] is false and says why in plain words).
//!
//! JSON is snake_case, ids are strings, times are `*_ms` (Unix milliseconds).

use serde::{Deserialize, Serialize};

pub const CONTRACT: &str = "image@1";

/// The stream each finished job is appended to (its kind, state, model, time and pictures).
pub const JOBS_STREAM: &str = "image.jobs";

pub mod methods {
    /// [`super::GenerateParams`] -> [`super::Job`]: make 1 to 4 pictures from a prompt.
    pub const GENERATE_RUN: &str = "image.generate.run";
    /// [`super::EditParams`] -> [`super::Job`]: change a picture by an instruction; with a
    /// `region` or a `mask_path` only there. The result is a new version (`EDIT_OF`).
    pub const EDIT_RUN: &str = "image.edit.run";
    /// [`super::PictureJobParams`] -> [`super::Job`]: the subject on a transparent ground.
    pub const CUTOUT_RUN: &str = "image.cutout.run";
    /// [`super::PictureJobParams`] -> [`super::Job`]: the picture at four times its size.
    pub const UPSCALE_RUN: &str = "image.upscale.run";
    /// [`super::PictureJobParams`] -> [`super::Job`]: the picture traced as SVG (the item's
    /// `path` is the `.svg` file).
    pub const VECTOR_RUN: &str = "image.vector.run";
    /// [`super::JobParams`] -> [`super::Job`]: a job as it is now.
    pub const JOB_GET: &str = "image.job.get";
    /// [`super::JobParams`] -> [`super::Job`]: stop a job at its next step (a download, the
    /// room for the model, any step of the model).
    pub const JOB_STOP: &str = "image.job.stop";
    /// [`super::SaveParams`] -> [`super::SaveResult`]: a picture into a project, at a path the
    /// project's layout says, with its smaller sizes and its alternative text; one step that can
    /// be undone. The picture is kept, and becomes one of the project's style references while
    /// the project has fewer than [`super::MAX_REFERENCES`].
    pub const SAVE: &str = "image.save";
    /// [`super::IconsParams`] -> [`super::IconsResult`]: favicon, app icons and the social
    /// preview image made by code from one picture, written to the project's conventional places;
    /// the HTML head lines to add are listed, not written.
    pub const ICONS_RUN: &str = "image.icons.run";
    /// [`super::ListParams`] -> [`super::ListResult`]: pictures of a project or a session,
    /// newest first.
    pub const LIST: &str = "image.list";
    /// [`super::GetParams`] -> [`super::GetResult`]: one picture with all of its versions.
    pub const GET: &str = "image.get";
    /// [`super::ReadParams`] -> [`super::ReadResult`]: a picture's bytes for a view (base64).
    pub const READ: &str = "image.read";
    /// [`super::GetParams`] -> [`super::Picture`]: bring an earlier version back as the newest
    /// version of its picture (a new picture whose file is a copy of it, `EDIT_OF` the newest).
    pub const VERSION_RESTORE: &str = "image.version.restore";
    /// [`super::ReferenceParams`] -> [`super::Picture`]: make a kept picture one of its project's
    /// style references, or stop it being one.
    pub const REFERENCE_EDIT: &str = "image.reference.edit";
    /// `{}` -> [`super::MachineResult`]: whether this computer makes pictures, with which model,
    /// and why not.
    pub const MACHINE_GET: &str = "image.machine.get";
    /// The plugin's skills (`skills@1` carrier `skills`) and one skill's text.
    pub const SKILLS: &str = "image.skills";
    pub const SKILL: &str = "image.skill";
}

/// Lending the picture model. A computer whose image plugin can make pictures shows a model card
/// with the tag `own::tags::IMAGE` and the family [`pictures::FAMILY`]; a member lends it under the
/// same switch as its language model (`mesh.lend`), the mesh's `Config` declaring
/// [`pictures::LENT`]. Only the job methods below cross computers; a job's input files travel first
/// (`mesh.file.send`), its pictures come back one by one (`image.read`).
pub mod pictures {
    use super::methods;

    /// The family of a picture model on a card: no language-model rule applies to it.
    pub const FAMILY: &str = "image";
    /// The card entry's `plugin`: the image plugin's category.
    pub const PLUGIN: &str = "image";
    /// The image methods a member may call here.
    pub const LENT: &[&str] = &[
        methods::GENERATE_RUN,
        methods::EDIT_RUN,
        methods::CUTOUT_RUN,
        methods::UPSCALE_RUN,
        methods::VECTOR_RUN,
        methods::JOB_GET,
        methods::JOB_STOP,
        methods::READ,
        methods::MACHINE_GET,
    ];
    /// The params of a lent call that name a file on the lender (a string or a list of strings):
    /// each must be a picture key ([`is_key`]) or a file a member sent (`mesh.file.send`).
    pub const FILE_PARAMS: &[&str] = &["path", "mask_path", "references"];

    /// Whether a file param's value is one of this app's picture keys (`pic-…`, `picture:pic-…`),
    /// which the image plugin resolves itself, never a path.
    pub fn is_key(value: &str) -> bool {
        value.starts_with("pic-") || value.starts_with("picture:pic-")
    }
}

pub mod topics {
    /// [`super::Progress`]: each step of a job, at most a few per second; a stage change and the
    /// end are always published.
    pub const PROGRESS: &str = "image.progress";
    /// [`super::Changed`]: a picture was made, changed, kept, saved, referenced or brought back.
    pub const CHANGED: &str = "image.changed";
}

/// Pictures one generate makes at most.
pub const MAX_COUNT: u32 = 4;
/// Kept pictures of a project a prompt carries as style references at most.
pub const MAX_REFERENCES: usize = 3;

/// The named sizes a picture is made in (the person never types a number).
pub mod sizes {
    /// 1:1.
    pub const SQUARE: &str = "square";
    /// About 16:9, a hero or a slide.
    pub const WIDE: &str = "wide";
    /// About 9:16, a phone screen or a poster.
    pub const TALL: &str = "tall";
    /// About 12:5, a page's band.
    pub const BANNER: &str = "banner";
    /// 1:1, one centred subject on a plain ground.
    pub const ICON: &str = "icon";
    pub const ALL: &[&str] = &[SQUARE, WIDE, TALL, BANNER, ICON];
}

/// What a job does.
pub mod kinds {
    pub const GENERATE: &str = "generate";
    pub const EDIT: &str = "edit";
    pub const CUTOUT: &str = "cutout";
    pub const UPSCALE: &str = "upscale";
    pub const VECTOR: &str = "vector";
    /// A version brought back (a picture, not a job).
    pub const RESTORE: &str = "restore";
}

/// A job's states.
pub mod states {
    pub const WAITING: &str = "waiting";
    pub const RUNNING: &str = "running";
    pub const DONE: &str = "done";
    pub const FAILED: &str = "failed";
    pub const STOPPED: &str = "stopped";

    /// Whether a job in `state` has ended.
    pub fn ended(state: &str) -> bool {
        matches!(state, DONE | FAILED | STOPPED)
    }
}

/// The stages a job goes through, in [`Progress::stage`] and [`Job::stage`].
pub mod stages {
    /// Waiting for the job before it (one picture model at a time).
    pub const QUEUED: &str = "queued";
    /// Fetching the model's files on first use (`step` and `of` are megabytes).
    pub const DOWNLOAD: &str = "download";
    /// Making room beside the language model ("Making room: resting the language model").
    pub const ROOM: &str = "room";
    /// Loading the picture model.
    pub const LOAD: &str = "load";
    /// Reading the prompt (the text encoder).
    pub const ENCODE: &str = "encode";
    /// Making the picture, step by step (`step` of `of`).
    pub const DENOISE: &str = "denoise";
    /// Turning it into pixels (the decoder).
    pub const DECODE: &str = "decode";
    /// Writing the files.
    pub const SAVE: &str = "save";
    pub const DONE: &str = "done";
    pub const FAILED: &str = "failed";
    pub const STOPPED: &str = "stopped";
}

/// A region of a picture as fractions of its width and height (0 to 1), from its top left.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct Region {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct GenerateParams {
    /// What the picture shows, in the model's words (the person's words stay first).
    pub prompt: String,
    /// [`sizes`]; `square` when absent.
    #[serde(default)]
    pub size: Option<String>,
    /// 1 to [`MAX_COUNT`]; 1 when absent.
    #[serde(default)]
    pub count: Option<u32>,
    /// Pictures the new ones should look like (absolute paths or picture keys), besides the
    /// project's own style references.
    #[serde(default)]
    pub references: Vec<String>,
    /// The first picture's seed (the next ones take the following numbers); random when absent.
    #[serde(default)]
    pub seed: Option<i64>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    /// Answer when the job has ended instead of at once.
    #[serde(default)]
    pub wait: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct EditParams {
    /// The picture to change: an absolute path or a picture key (`pic-…`, also `picture:pic-…`).
    pub path: String,
    /// What should change, in words.
    pub instruction: String,
    /// Only this part of the picture changes.
    #[serde(default)]
    pub region: Option<Region>,
    /// A black-and-white picture of the same size: only its white part changes (a brush).
    #[serde(default)]
    pub mask_path: Option<String>,
    /// The same mask as PNG bytes in base64 (a brush drawn in the window, which writes no file):
    /// white or opaque where the picture changes.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mask_png: Option<String>,
    /// Pictures the change should take after (paths or keys).
    #[serde(default)]
    pub references: Vec<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub wait: bool,
}

/// `cutout`, `upscale`, `vector`: one picture in, one out.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PictureJobParams {
    /// An absolute path or a picture key.
    pub path: String,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    #[serde(default)]
    pub wait: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct JobParams {
    pub job_id: String,
}

/// One picture of a job.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct JobItem {
    /// 0-based, in the order the pictures are made.
    pub index: u32,
    /// The latest preview while it is being made (a small PNG, overwritten as it improves).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<String>,
    /// The finished picture's file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// The finished picture's key.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub picture: Option<String>,
    #[serde(default)]
    pub width: u32,
    #[serde(default)]
    pub height: u32,
    pub done: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Job {
    pub job_id: String,
    /// [`kinds`].
    pub kind: String,
    /// [`states`].
    pub state: String,
    /// [`stages`].
    pub stage: String,
    /// Progress within the stage (`step` of `of`; both 0 when unknown).
    #[serde(default)]
    pub step: u64,
    #[serde(default)]
    pub of: u64,
    /// What is happening, in plain words ("Making room: resting the language model").
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    pub items: Vec<JobItem>,
    /// The model that makes the pictures (its id in `models.toml`).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// The prompt as the model got it (the person's words, then the project's style line).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub prompt: String,
    /// One picture showing every finished item side by side (count above 1).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sheet_path: Option<String>,
    /// Why it failed, ending with the next step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub started_ms: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<u64>,
}

/// One `image.progress` event.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Progress {
    pub job_id: String,
    /// [`stages`].
    pub stage: String,
    pub step: u64,
    pub of: u64,
    /// The item the step is about.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub index: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_path: Option<String>,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    /// [`states`].
    pub state: String,
}

/// A picture record.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Picture {
    /// `pic-` and 12 hex digits.
    pub key: String,
    /// [`kinds`]: how it was made.
    pub kind: String,
    /// The prompt it was made from, or the instruction that changed it.
    #[serde(default)]
    pub prompt: String,
    /// The model (or the tool: `birefnet-lite`, `real-esrgan-x4`, `vtracer`) that made it.
    #[serde(default)]
    pub model: String,
    #[serde(default)]
    pub seed: i64,
    /// [`sizes`] (empty for a picture not made from a prompt).
    #[serde(default)]
    pub size: String,
    /// Its file under `<home>/pictures/`.
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub made_ms: u64,
    /// Kept by the person (saved into a project).
    #[serde(default)]
    pub kept: bool,
    /// One of its project's style references.
    #[serde(default)]
    pub reference: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alt: Option<String>,
    /// Where it was saved in the project (relative to the project's root), the original first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saved: Vec<String>,
    /// The picture it is a version of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub edit_of: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    /// The content credentials were written into the file.
    #[serde(default)]
    pub credentials: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SaveParams {
    /// The picture: an absolute path under `<home>/pictures/` or a picture key.
    pub path: String,
    pub project_id: String,
    /// What to call the file, in words ("forest hero"); made a slug (`forest-hero`).
    pub name_hint: String,
    /// The picture's alternative text.
    pub alt: String,
}

/// One file written into a project.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SavedFile {
    /// Relative to the project's root.
    pub path: String,
    pub width: u32,
    pub height: u32,
    pub bytes: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct SaveResult {
    pub picture: Picture,
    /// The original first, then the smaller sizes, narrowest first.
    pub files: Vec<SavedFile>,
    /// An `<img>` with `srcset`, `sizes`, `width`, `height` and `alt` the page can use as it is.
    pub html: String,
    /// The files went through the tools plugin as one step that can be undone; false when they
    /// were written directly (an older tools plugin).
    pub undoable: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct IconsParams {
    /// The picture: an absolute path or a picture key.
    pub path: String,
    pub project_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct IconsResult {
    pub files: Vec<SavedFile>,
    /// The lines the page's `<head>` needs, one per line; empty when the project's framework adds
    /// them itself from the files' names.
    pub head: Vec<String>,
    /// Where the lines go, or that none are needed, in one sentence.
    pub note: String,
    pub undoable: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ListParams {
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ListResult {
    pub pictures: Vec<Picture>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct GetParams {
    /// A picture key (`pic-…`).
    pub key: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct GetResult {
    pub picture: Picture,
    /// Every version of it, oldest first (the first made from a prompt, each later one an edit
    /// of the one before); it is among them.
    pub versions: Vec<Picture>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReadParams {
    /// A picture key, or an absolute path under `<home>/pictures/` (a preview or a sheet).
    pub path: String,
    /// `preview` (at most 512 pixels on its longer side, JPEG) or `full` (the file as it is).
    #[serde(default)]
    pub size: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReadResult {
    pub mime: String,
    /// Base64 (standard alphabet).
    pub data: String,
    pub width: u32,
    pub height: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ReferenceParams {
    pub key: String,
    pub reference: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MachineResult {
    /// This computer makes pictures.
    pub can_make: bool,
    /// The model it makes them with (the first in `models.toml` that suits the machine).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub model: String,
    /// That model changes pictures too.
    #[serde(default)]
    pub can_edit: bool,
    /// Its files are on this computer.
    #[serde(default)]
    pub installed: bool,
    /// What the first picture downloads, in bytes (0 when installed).
    #[serde(default)]
    pub download_bytes: u64,
    /// The picture model is in memory now.
    #[serde(default)]
    pub loaded: bool,
    /// The engine's graphics backend (`metal`, `cuda`, `vulkan`), empty when none loads.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub backend: String,
    /// Why it makes no pictures, in plain words, when it does not.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// One `image.changed` event.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Changed {
    pub key: String,
    /// made | edited | kept | saved | reference | restored
    pub kind: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
}

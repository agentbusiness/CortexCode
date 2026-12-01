//! The picture engine behind a trait, so another engine (MLX on a Mac, `docs/BUILDER-PLAN.md`
//! 9.2) can be added beside stable-diffusion.cpp. An engine is owned by one thread
//! ([`crate::worker`]): it is never shared, so it is never loaded twice.

pub mod sdcpp;

use crate::catalog::OptValue;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

/// Pixels, rows top to bottom, channels interleaved (3: RGB, 4: RGBA).
#[derive(Debug, Clone)]
pub struct Pixels {
    pub width: u32,
    pub height: u32,
    pub channels: u32,
    pub data: Vec<u8>,
}

impl Pixels {
    pub fn rgb(&self) -> Pixels {
        if self.channels == 3 {
            return self.clone();
        }
        let mut data = Vec::with_capacity((self.width * self.height * 3) as usize);
        for pixel in self.data.chunks_exact(self.channels as usize) {
            data.extend_from_slice(&pixel[..3]);
        }
        Pixels { width: self.width, height: self.height, channels: 3, data }
    }
}

/// What the engine loads: the model's files (by engine option) and its context options.
#[derive(Debug, Clone, PartialEq)]
pub struct LoadSpec {
    pub model_id: String,
    /// Engine option (`diffusion_model_path`, ...) -> file.
    pub files: BTreeMap<String, PathBuf>,
    pub context: BTreeMap<String, OptionValue>,
    /// One stage in memory at a time: each part is released after its last use in a picture.
    pub staged: bool,
}

/// [`OptValue`] with equality (for "is this what is loaded").
#[derive(Debug, Clone, PartialEq)]
pub enum OptionValue {
    Bool(bool),
    Int(i64),
    Float(f64),
    Text(String),
}

impl From<&OptValue> for OptionValue {
    fn from(value: &OptValue) -> Self {
        match value {
            OptValue::Bool(value) => OptionValue::Bool(*value),
            OptValue::Int(value) => OptionValue::Int(*value),
            OptValue::Float(value) => OptionValue::Float(*value),
            OptValue::Text(value) => OptionValue::Text(value.clone()),
        }
    }
}

/// One picture to make.
#[derive(Debug, Clone)]
pub struct Request {
    pub prompt: String,
    pub width: u32,
    pub height: u32,
    pub seed: i64,
    /// Pictures the new one takes after (a model that takes references).
    pub references: Vec<Pixels>,
    /// The model's sampling options (`sample.steps`, ...).
    pub sample: BTreeMap<String, OptionValue>,
}

/// What an engine reports while it works.
#[derive(Debug, Clone)]
pub enum Event {
    /// A stage began or advanced (`stages` of `image@1`): `step` of `of`.
    Stage { stage: &'static str, step: u64, of: u64 },
    /// A preview of the picture being made.
    Preview(Pixels),
}

#[derive(Debug, Clone)]
pub enum Failure {
    /// The job was stopped.
    Stopped,
    /// The machine has no room for it.
    Memory(String),
    /// Anything else, in plain words.
    Other(String),
}

impl std::fmt::Display for Failure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Failure::Stopped => write!(f, "stopped"),
            Failure::Memory(why) | Failure::Other(why) => write!(f, "{why}"),
        }
    }
}

/// Stops the engine's work from another thread.
pub trait Stopper: Send + Sync {
    fn stop(&self);
}

/// The machine's graphics device, as the engine sees it.
#[derive(Debug, Clone, Default)]
pub struct Device {
    /// discrete | integrated (an integrated device's memory is the machine's).
    pub kind: &'static str,
    pub name: String,
    pub free_bytes: u64,
    pub total_bytes: u64,
}

/// Reads the graphics device (its free memory changes as other programs run).
pub type DeviceReader = Arc<dyn Fn() -> Option<Device> + Send + Sync>;

pub trait Engine: Send {
    /// `stable-diffusion.cpp (metal)`.
    fn name(&self) -> String;
    /// `metal`, `cuda`, `vulkan`.
    fn backend(&self) -> &str;
    /// The graphics device the engine runs on; None when there is none.
    fn device(&self) -> Option<Device>;
    /// The same question, answerable from any thread while the engine's thread is busy.
    fn device_reader(&self) -> DeviceReader;
    /// Make `spec` the loaded model (the files load lazily, at the first picture); a different
    /// model or mode replaces the one loaded.
    fn load(&mut self, spec: &LoadSpec) -> Result<(), Failure>;
    /// What is loaded now.
    fn loaded(&self) -> Option<&LoadSpec>;
    /// Make one picture.
    fn generate(&mut self, request: &Request, events: &mut dyn FnMut(Event)) -> Result<Pixels, Failure>;
    /// The picture at the upscaler's scale (`model` is its weights).
    fn upscale(&mut self, model: &std::path::Path, picture: &Pixels) -> Result<Pixels, Failure>;
    /// Release the model (its memory). The next [`Engine::load`] loads it again.
    fn release(&mut self);
    fn stopper(&self) -> Arc<dyn Stopper>;
}

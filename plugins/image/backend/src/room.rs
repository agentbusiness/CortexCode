//! Room for the picture model beside the language model (`docs/BUILDER-PLAN.md` 9.3).
//!
//! 1. What the machine has: on a machine whose graphics memory is its own memory (a Mac), the
//!    smaller of the graphics working set and three quarters of the memory, less what the
//!    language model holds now (its weights while it is loaded, and the conversations resident in
//!    its pool, as `model.info` and `model.slots` say); on a separate graphics card, what the card
//!    has free now.
//! 2. When the picture model fits whole, it runs whole; when only one stage at a time fits, it
//!    runs staged (the prompt is encoded and the encoder freed, then the picture is made, then it
//!    is decoded in tiles).
//! 3. When neither fits, the language model's idle conversations are put to rest
//!    (`model.hibernate`: each is written to disk and its memory freed) and the job says so
//!    ("Making room: resting the language model"). A conversation comes back by itself on its
//!    next request (the model plugin restores it), so nothing has to wake it.
//! 4. When it still does not fit, the job fails in plain words. The language model's weights are
//!    never pushed out: a tool runs while the model waits for its result, and pushing it out
//!    would cost the next turn a full load.

use crate::catalog::ModelSpec;
use crate::engine::Device;
use crate::frame::Frame;
use cc_protocol::contracts::model::{ModelInfo, SlotsResult, methods as model_methods};
use cc_protocol::parse_params;
use serde_json::json;

/// How the picture model is to run.
#[derive(Debug, Clone, Default)]
pub struct Room {
    /// One stage in memory at a time.
    pub staged: bool,
    /// The conversations put to rest for the job.
    pub rested: Vec<String>,
}

/// The machine's memory.
pub fn physical_memory() -> u64 {
    #[cfg(target_os = "macos")]
    {
        let mut size: u64 = 0;
        let mut len = std::mem::size_of::<u64>();
        // SAFETY: `hw.memsize` is a 64-bit integer; the buffer and its length are valid.
        let status = unsafe { libc::sysctlbyname(c"hw.memsize".as_ptr(), (&mut size as *mut u64).cast(), &mut len, std::ptr::null_mut(), 0) };
        if status == 0 { size } else { 0 }
    }
    #[cfg(not(target_os = "macos"))]
    {
        // SAFETY: plain queries.
        let (pages, page) = unsafe { (libc::sysconf(libc::_SC_PHYS_PAGES), libc::sysconf(libc::_SC_PAGESIZE)) };
        if pages > 0 && page > 0 { (pages as u64) * (page as u64) } else { 0 }
    }
}

/// The memory the picture model may count on when nothing else runs: on a shared-memory machine
/// the smaller of the graphics working set and three quarters of the memory; on a card, its size.
pub fn budget(device: &Device) -> u64 {
    if device.kind == "integrated" {
        let ram = physical_memory().saturating_mul(3) / 4;
        if device.total_bytes == 0 { ram } else { device.total_bytes.min(ram.max(1)) }
    } else {
        device.total_bytes
    }
}

/// What the language model holds now on this machine: (bytes, idle conversations it could rest).
async fn language_model(frame: &Frame) -> (u64, Vec<String>) {
    let slots: SlotsResult = match frame.call(model_methods::SLOTS, json!({})).await.and_then(parse_params) {
        Ok(slots) => slots,
        // No language model here (or not answering): it holds nothing.
        Err(_) => return (0, Vec::new()),
    };
    if !slots.loaded {
        return (0, Vec::new());
    }
    let weights = match frame.call(model_methods::INFO, json!({})).await.and_then(parse_params::<ModelInfo>) {
        Ok(info) => info.file_bytes,
        Err(_) => 0,
    };
    let per_token = slots.metrics.as_ref().map(|metrics| metrics.hibernation.bytes_per_token).filter(|bytes| *bytes > 0.0).unwrap_or(0.0);
    let resident: u64 = slots.slots.iter().filter(|slot| slot.cache_key.is_some()).map(|slot| (f64::from(slot.n_tokens) * per_token) as u64).sum();
    let idle: Vec<String> = slots.slots.iter().filter(|slot| !slot.busy).filter_map(|slot| slot.cache_key.clone()).filter(|key| !key.is_empty()).collect();
    (weights + resident, idle)
}

/// What the picture model can count on now.
async fn available(frame: &Frame, device: &Device, reserve: u64) -> (u64, Vec<String>) {
    let (held, idle) = language_model(frame).await;
    let free = if device.kind == "integrated" { budget(device).saturating_sub(held) } else { device.free_bytes };
    (free.saturating_sub(reserve), idle)
}

/// Decide how `model` runs, resting the language model's idle conversations when that makes the
/// room. `fresh` reads the device again (its free memory after the rest); `say` reports a step.
pub async fn make<F, Fut>(frame: &Frame, device: Device, fresh: F, model: &ModelSpec, reserve: u64, say: &(dyn Fn(&str) + Send + Sync)) -> Result<Room, String>
where
    F: Fn() -> Fut,
    Fut: std::future::Future<Output = Option<Device>>,
{
    let (free, idle) = available(frame, &device, reserve).await;
    if model.peak_bytes <= free {
        return Ok(Room::default());
    }
    if model.staged_peak_bytes <= free {
        return Ok(Room { staged: true, rested: Vec::new() });
    }
    if idle.is_empty() {
        return Err(no_room(model, free));
    }
    say("Making room: resting the language model");
    let mut rested = Vec::new();
    for key in idle {
        match frame.call(model_methods::HIBERNATE, json!({ "cache_key": key })).await {
            Ok(_) => rested.push(key),
            Err(error) => tracing::info!("image: conversation {key} could not be rested: {}", error.message),
        }
    }
    let device = fresh().await.unwrap_or(device);
    let (free, _) = available(frame, &device, reserve).await;
    if model.peak_bytes <= free {
        Ok(Room { staged: false, rested })
    } else if model.staged_peak_bytes <= free {
        Ok(Room { staged: true, rested })
    } else {
        Err(no_room(model, free))
    }
}

fn gib(bytes: u64) -> String {
    format!("{:.1} GB", bytes as f64 / f64::from(1u32 << 30))
}

fn no_room(model: &ModelSpec, free: u64) -> String {
    format!(
        "there is not enough memory for {} beside the language model now ({} free, {} needed). Close other apps that use much memory, or try again when the language model is idle",
        model.label,
        gib(free),
        gib(model.staged_peak_bytes)
    )
}

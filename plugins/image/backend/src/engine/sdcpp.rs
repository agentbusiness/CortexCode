//! stable-diffusion.cpp as an [`Engine`]: the shared library `build.rs` made for each graphics
//! backend (`sd/libccsd-<backend>.<dylib|so>` beside the executable), opened at run time, through
//! its `ccsd_*` C layer (`native/shim.c`, a pass-through over the library's public header at the
//! vendored commit).
//!
//! - Options are typed key-value pairs (`sd_opt_set_*`), so the model's own options come from
//!   `models.toml` and the code names only the keys every model takes (`prompt`, `width`, ...).
//! - A context keeps its parts loaded between pictures; with `run_once` (the staged mode) each
//!   part is released after its last use in a picture: the prompt is encoded and the encoder
//!   freed, then the picture is made, then it is decoded (in tiles: `vae_tiling.enabled`).
//! - Progress comes from the context's generation callback (stage names from the library's
//!   source: `loading`, `preparing`, `sampling`, `vae_encode`, `vae_decode`, `executing`) and
//!   previews from the preview callback (projections of the picture being made, every step).
//! - A stop calls `sd_cancel_generation` from the job's side; the picture call then returns
//!   `SD_STATUS_CANCELLED`.

use super::{Device, DeviceReader, Engine, Event, Failure, LoadSpec, OptionValue, Pixels, Request, Stopper};
use cc_protocol::contracts::image::stages;
use libloading::Library;
use std::collections::BTreeMap;
use std::ffi::{CStr, CString, c_char, c_int, c_void};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicPtr, Ordering};

/// `sd_status_t` values used here (the header's enum).
const SD_STATUS_OK: c_int = 0;
const SD_STATUS_OUT_OF_MEMORY: c_int = 6;
const SD_STATUS_LOAD_FAILED: c_int = 7;
const SD_STATUS_CANCELLED: c_int = 10;
/// `SD_TENSOR_U8`.
const SD_TENSOR_U8: i32 = 1;
/// `ccsd_opt_create` purposes.
const OPT_CONTEXT: c_int = 0;
const OPT_IMAGE: c_int = 1;
const OPT_UPSCALER: c_int = 2;
const OPT_UPSCALE: c_int = 3;
/// `ccsd_cancel` modes.
const CANCEL_ALL: c_int = 0;
const CANCEL_RESET: c_int = 2;
/// `enum sd_log_level_t`: DEBUG, VERBOSE, INFO, WARN, ERROR.
const LOG_WARN: c_int = 3;

/// `sd_generation_progress_t` from the header, field for field.
#[repr(C)]
struct GenerationProgress {
    stage: *const c_char,
    detail: *const c_char,
    unit: *const c_char,
    sample_pass: c_int,
    completed: i64,
    total: i64,
}

type LogCb = unsafe extern "C" fn(c_int, *const c_char, *mut c_void);
type GenerationCb = unsafe extern "C" fn(*const GenerationProgress, *mut c_void);
type PreviewCb = unsafe extern "C" fn(c_int, c_int, *const *const c_void, bool, *mut c_void);

/// The library's functions, valid while `_lib` is loaded.
struct Api {
    _lib: Library,
    backend: unsafe extern "C" fn() -> *const c_char,
    version: unsafe extern "C" fn() -> *const c_char,
    last_error: unsafe extern "C" fn() -> *const c_char,
    physical_cores: unsafe extern "C" fn() -> i32,
    gpu: unsafe extern "C" fn(*mut c_char, usize, *mut u64, *mut u64) -> c_int,
    opt_create: unsafe extern "C" fn(c_int) -> *mut c_void,
    opt_free: unsafe extern "C" fn(*mut c_void),
    opt_set_bool: unsafe extern "C" fn(*mut c_void, *const c_char, bool) -> c_int,
    opt_set_int: unsafe extern "C" fn(*mut c_void, *const c_char, i64) -> c_int,
    opt_set_float: unsafe extern "C" fn(*mut c_void, *const c_char, f64) -> c_int,
    opt_set_string: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_char) -> c_int,
    opt_set_tensor: unsafe extern "C" fn(*mut c_void, *const c_char, *const c_void) -> c_int,
    opt_set_tensors: unsafe extern "C" fn(*mut c_void, *const c_char, *const *const c_void, usize) -> c_int,
    image_create: unsafe extern "C" fn(i64, i64, i64, *const u8, usize) -> *mut c_void,
    tensor_free: unsafe extern "C" fn(*mut c_void),
    tensor_type: unsafe extern "C" fn(*const c_void) -> i32,
    tensor_rank: unsafe extern "C" fn(*const c_void) -> usize,
    tensor_dim: unsafe extern "C" fn(*const c_void, usize) -> i64,
    tensor_bytes: unsafe extern "C" fn(*const c_void) -> usize,
    tensor_data: unsafe extern "C" fn(*const c_void) -> *const c_void,
    ctx_create: unsafe extern "C" fn(*const c_void, *mut *mut c_void) -> c_int,
    ctx_free: unsafe extern "C" fn(*mut c_void),
    generate_image: unsafe extern "C" fn(*mut c_void, *const c_void, *mut *mut c_void) -> c_int,
    cancel: unsafe extern "C" fn(*mut c_void, c_int),
    unload: unsafe extern "C" fn(*mut c_void) -> c_int,
    result_count: unsafe extern "C" fn(*const c_void) -> usize,
    result_image: unsafe extern "C" fn(*const c_void, usize) -> *const c_void,
    result_free: unsafe extern "C" fn(*mut c_void),
    set_log: unsafe extern "C" fn(Option<LogCb>, *mut c_void),
    set_generation_progress: unsafe extern "C" fn(*mut c_void, Option<GenerationCb>, *mut c_void),
    set_preview: unsafe extern "C" fn(Option<PreviewCb>, *const c_char, c_int, bool, bool, *mut c_void) -> c_int,
    upscaler_create: unsafe extern "C" fn(*const c_void, *mut *mut c_void) -> c_int,
    upscaler_free: unsafe extern "C" fn(*mut c_void),
    upscale: unsafe extern "C" fn(*mut c_void, *const c_void, *mut *mut c_void) -> c_int,
}

/// One function of the library, copied out as the pointer type the field declares.
fn function<T: Copy>(lib: &Library, name: &str) -> Result<T, String> {
    let symbol = format!("{name}\0");
    // SAFETY: the symbol is the shim's, with the signature the field declares (native/shim.c).
    unsafe { lib.get::<T>(symbol.as_bytes()) }.map(|found| *found).map_err(|error| format!("the engine library lacks {name}: {error}"))
}

macro_rules! symbol {
    ($lib:expr, $name:literal) => {
        function(&$lib, $name)?
    };
}

impl Api {
    fn open(path: &Path) -> Result<Api, String> {
        // SAFETY: the library is the plugin's own build; its initialisers register ggml's devices.
        let lib = unsafe { Library::new(path) }.map_err(|error| format!("{} did not load: {error}", path.display()))?;
        Ok(Api {
            backend: symbol!(lib, "ccsd_backend"),
            version: symbol!(lib, "ccsd_version"),
            last_error: symbol!(lib, "ccsd_last_error"),
            physical_cores: symbol!(lib, "ccsd_physical_cores"),
            gpu: symbol!(lib, "ccsd_gpu"),
            opt_create: symbol!(lib, "ccsd_opt_create"),
            opt_free: symbol!(lib, "ccsd_opt_free"),
            opt_set_bool: symbol!(lib, "ccsd_opt_set_bool"),
            opt_set_int: symbol!(lib, "ccsd_opt_set_int"),
            opt_set_float: symbol!(lib, "ccsd_opt_set_float"),
            opt_set_string: symbol!(lib, "ccsd_opt_set_string"),
            opt_set_tensor: symbol!(lib, "ccsd_opt_set_tensor"),
            opt_set_tensors: symbol!(lib, "ccsd_opt_set_tensors"),
            image_create: symbol!(lib, "ccsd_image_create"),
            tensor_free: symbol!(lib, "ccsd_tensor_free"),
            tensor_type: symbol!(lib, "ccsd_tensor_type"),
            tensor_rank: symbol!(lib, "ccsd_tensor_rank"),
            tensor_dim: symbol!(lib, "ccsd_tensor_dim"),
            tensor_bytes: symbol!(lib, "ccsd_tensor_bytes"),
            tensor_data: symbol!(lib, "ccsd_tensor_data"),
            ctx_create: symbol!(lib, "ccsd_ctx_create"),
            ctx_free: symbol!(lib, "ccsd_ctx_free"),
            generate_image: symbol!(lib, "ccsd_generate_image"),
            cancel: symbol!(lib, "ccsd_cancel"),
            unload: symbol!(lib, "ccsd_unload"),
            result_count: symbol!(lib, "ccsd_result_count"),
            result_image: symbol!(lib, "ccsd_result_image"),
            result_free: symbol!(lib, "ccsd_result_free"),
            set_log: symbol!(lib, "ccsd_set_log"),
            set_generation_progress: symbol!(lib, "ccsd_set_generation_progress"),
            set_preview: symbol!(lib, "ccsd_set_preview"),
            upscaler_create: symbol!(lib, "ccsd_upscaler_create"),
            upscaler_free: symbol!(lib, "ccsd_upscaler_free"),
            upscale: symbol!(lib, "ccsd_upscale"),
            _lib: lib,
        })
    }

    fn text(&self, pointer: *const c_char) -> String {
        if pointer.is_null() {
            return String::new();
        }
        // SAFETY: the library returns NUL-terminated strings valid until its next call on this thread.
        unsafe { CStr::from_ptr(pointer) }.to_string_lossy().into_owned()
    }

    /// The library's diagnostic for the last failed call on this thread.
    fn error(&self) -> String {
        // SAFETY: a plain getter.
        let text = self.text(unsafe { (self.last_error)() });
        if text.trim().is_empty() { "the engine gave no reason".to_owned() } else { text.trim().to_owned() }
    }

    fn device(&self) -> Option<Device> {
        let mut name = vec![0 as c_char; 256];
        let (mut free, mut total) = (0u64, 0u64);
        // SAFETY: the buffer and both outputs are valid for the call.
        let kind = unsafe { (self.gpu)(name.as_mut_ptr(), name.len(), &mut free, &mut total) };
        let kind = match kind {
            1 => "discrete",
            2 => "integrated",
            _ => return None,
        };
        Some(Device { kind, name: self.text(name.as_ptr()), free_bytes: free, total_bytes: total })
    }
}

/// An option object, freed when dropped.
struct Opt<'a> {
    api: &'a Api,
    raw: *mut c_void,
}

impl<'a> Opt<'a> {
    fn new(api: &'a Api, purpose: c_int) -> Result<Opt<'a>, Failure> {
        // SAFETY: a constructor; null on failure.
        let raw = unsafe { (api.opt_create)(purpose) };
        if raw.is_null() { Err(Failure::Memory("the engine could not make its options".to_owned())) } else { Ok(Opt { api, raw }) }
    }

    fn checked(&self, key: &str, status: c_int) -> Result<(), Failure> {
        if status == SD_STATUS_OK { Ok(()) } else { Err(Failure::Other(format!("the engine refused the option {key}: {}", self.api.error()))) }
    }

    fn set(&self, key: &str, value: &OptionValue) -> Result<(), Failure> {
        let name = cstring(key)?;
        // SAFETY: the object is live, the key a NUL-terminated string; strings are copied.
        let status = unsafe {
            match value {
                OptionValue::Bool(value) => (self.api.opt_set_bool)(self.raw, name.as_ptr(), *value),
                OptionValue::Int(value) => (self.api.opt_set_int)(self.raw, name.as_ptr(), *value),
                OptionValue::Float(value) => (self.api.opt_set_float)(self.raw, name.as_ptr(), *value),
                OptionValue::Text(value) => {
                    let text = cstring(value)?;
                    (self.api.opt_set_string)(self.raw, name.as_ptr(), text.as_ptr())
                }
            }
        };
        self.checked(key, status)
    }

    fn tensor(&self, key: &str, tensor: &Tensor<'_>) -> Result<(), Failure> {
        let name = cstring(key)?;
        // SAFETY: the option retains the tensor; ours is freed when it is dropped.
        let status = unsafe { (self.api.opt_set_tensor)(self.raw, name.as_ptr(), tensor.raw) };
        self.checked(key, status)
    }

    fn tensors(&self, key: &str, tensors: &[Tensor<'_>]) -> Result<(), Failure> {
        let name = cstring(key)?;
        let pointers: Vec<*const c_void> = tensors.iter().map(|tensor| tensor.raw as *const c_void).collect();
        // SAFETY: the array and each tensor are valid for the call; the option retains them.
        let status = unsafe { (self.api.opt_set_tensors)(self.raw, name.as_ptr(), pointers.as_ptr(), pointers.len()) };
        self.checked(key, status)
    }
}

impl Drop for Opt<'_> {
    fn drop(&mut self) {
        // SAFETY: created by opt_create, freed once.
        unsafe { (self.api.opt_free)(self.raw) };
    }
}

/// A picture handed to the engine, freed when dropped.
struct Tensor<'a> {
    api: &'a Api,
    raw: *mut c_void,
}

impl<'a> Tensor<'a> {
    fn image(api: &'a Api, pixels: &Pixels) -> Result<Tensor<'a>, Failure> {
        let size = (pixels.width as usize) * (pixels.height as usize) * (pixels.channels as usize);
        if pixels.data.len() != size {
            return Err(Failure::Other("a picture's pixels do not match its size".to_owned()));
        }
        // SAFETY: the data is `size` bytes; the library copies it.
        let raw = unsafe { (api.image_create)(i64::from(pixels.channels), i64::from(pixels.width), i64::from(pixels.height), pixels.data.as_ptr(), size) };
        if raw.is_null() { Err(Failure::Other(format!("the engine did not take a picture: {}", api.error()))) } else { Ok(Tensor { api, raw }) }
    }
}

impl Drop for Tensor<'_> {
    fn drop(&mut self) {
        // SAFETY: created by image_create, freed once (the options keep their own reference).
        unsafe { (self.api.tensor_free)(self.raw) };
    }
}

fn cstring(text: &str) -> Result<CString, Failure> {
    CString::new(text).map_err(|_| Failure::Other("a text for the engine holds a NUL character".to_owned()))
}

/// A U8 picture tensor of the library (borrowed) as pixels.
fn pixels_of(api: &Api, tensor: *const c_void) -> Option<Pixels> {
    if tensor.is_null() {
        return None;
    }
    // SAFETY: a live tensor handle; its data is `bytes` long and read-only.
    unsafe {
        if (api.tensor_type)(tensor) != SD_TENSOR_U8 || (api.tensor_rank)(tensor) < 3 {
            return None;
        }
        let channels = (api.tensor_dim)(tensor, 0);
        let width = (api.tensor_dim)(tensor, 1);
        let height = (api.tensor_dim)(tensor, 2);
        let bytes = (api.tensor_bytes)(tensor);
        let data = (api.tensor_data)(tensor) as *const u8;
        if data.is_null() || channels <= 0 || width <= 0 || height <= 0 || bytes < (channels * width * height) as usize {
            return None;
        }
        let size = (channels * width * height) as usize;
        Some(Pixels { width: width as u32, height: height as u32, channels: channels as u32, data: std::slice::from_raw_parts(data, size).to_vec() })
    }
}

/// The context pointer, movable to the worker thread.
struct Context(*mut c_void);
// SAFETY: the context is used by the one thread that owns the engine; only `sd_cancel_generation`
// is called from another (through `SdStopper`), which the library allows during a generation.
unsafe impl Send for Context {}

struct SdStopper {
    api: Arc<Api>,
    ctx: AtomicPtr<c_void>,
    stopped: AtomicBool,
}

impl Stopper for SdStopper {
    fn stop(&self) {
        self.stopped.store(true, Ordering::SeqCst);
        let ctx = self.ctx.load(Ordering::SeqCst);
        if !ctx.is_null() {
            // SAFETY: the context is live while its pointer is published here (cleared before it
            // is freed).
            unsafe { (self.api.cancel)(ctx, CANCEL_ALL) };
        }
    }
}

pub struct SdCpp {
    api: Arc<Api>,
    ctx: Context,
    loaded: Option<LoadSpec>,
    stopper: Arc<SdStopper>,
}

/// Where the engine libraries are: `sd/` beside the executable.
fn library_dir() -> Option<PathBuf> {
    std::env::current_exe().ok()?.parent().map(|dir| dir.join("sd"))
}

/// The backends to try, best first.
fn candidates() -> Vec<&'static str> {
    if cfg!(target_os = "macos") { vec!["metal"] } else { vec!["cuda", "vulkan"] }
}

/// The probe's check: every engine library shipped is there, and each that loads on this machine
/// has every function the plugin calls. A library that does not load (its graphics driver is
/// missing) is no fault of the package: this machine then makes no pictures, and says so.
pub fn probe() -> Result<String, String> {
    let dir = library_dir().ok_or_else(|| "the executable's folder is unknown".to_owned())?;
    let extension = if cfg!(target_os = "macos") { "dylib" } else { "so" };
    let mut loaded = Vec::new();
    let mut absent = Vec::new();
    let mut shipped = 0;
    for backend in candidates() {
        let path = dir.join(format!("libccsd-{backend}.{extension}"));
        if !path.is_file() {
            continue;
        }
        shipped += 1;
        // SAFETY: the library is the plugin's own build.
        if unsafe { Library::new(&path) }.is_err() {
            absent.push(backend);
            continue;
        }
        let api = Api::open(&path)?;
        let device = api.device().map(|device| format!("{} ({} MB)", device.name, device.total_bytes >> 20)).unwrap_or_else(|| "no graphics processor".to_owned());
        // SAFETY: a plain getter.
        loaded.push(format!("{backend} {}: {device}", api.text(unsafe { (api.version)() })));
    }
    if shipped == 0 {
        return Err(format!("no engine library in {}", dir.display()));
    }
    if loaded.is_empty() {
        return Ok(format!("no graphics driver here for {}: this machine makes no pictures", absent.join(" or ")));
    }
    Ok(loaded.join("; "))
}

impl SdCpp {
    /// The first engine library that loads and finds a graphics device. Err says why none did,
    /// in plain words.
    pub fn open() -> Result<SdCpp, String> {
        let dir = library_dir().ok_or_else(|| "the engine's folder could not be found".to_owned())?;
        let extension = if cfg!(target_os = "macos") { "dylib" } else { "so" };
        let mut reasons = Vec::new();
        for backend in candidates() {
            let path = dir.join(format!("libccsd-{backend}.{extension}"));
            if !path.is_file() {
                continue;
            }
            match Api::open(&path) {
                Ok(api) => {
                    if api.device().is_none() {
                        reasons.push(format!("{backend} found no graphics processor"));
                        continue;
                    }
                    // SAFETY: the callback is a plain function; no data.
                    unsafe { (api.set_log)(Some(log_line), std::ptr::null_mut()) };
                    let api = Arc::new(api);
                    let stopper = Arc::new(SdStopper { api: api.clone(), ctx: AtomicPtr::new(std::ptr::null_mut()), stopped: AtomicBool::new(false) });
                    return Ok(SdCpp { api, ctx: Context(std::ptr::null_mut()), loaded: None, stopper });
                }
                Err(why) => reasons.push(format!("{backend}: {why}")),
            }
        }
        if reasons.is_empty() {
            Err("this computer has no graphics processor the picture engine can use".to_owned())
        } else {
            tracing::info!("image: no engine library loads: {}", reasons.join("; "));
            Err("this computer has no graphics processor the picture engine can use (its driver did not load)".to_owned())
        }
    }

    pub fn version(&self) -> String {
        // SAFETY: a plain getter.
        self.api.text(unsafe { (self.api.version)() })
    }

    fn free_ctx(&mut self) {
        if self.ctx.0.is_null() {
            return;
        }
        self.stopper.ctx.store(std::ptr::null_mut(), Ordering::SeqCst);
        // SAFETY: the context is ours and no generation runs (this thread owns it).
        unsafe { (self.api.ctx_free)(self.ctx.0) };
        self.ctx = Context(std::ptr::null_mut());
    }

    fn fail(&self, status: c_int, doing: &str) -> Failure {
        match status {
            SD_STATUS_CANCELLED => Failure::Stopped,
            SD_STATUS_OUT_OF_MEMORY => Failure::Memory(format!("there was not enough memory for {doing}")),
            SD_STATUS_LOAD_FAILED => Failure::Other(format!("the model did not load ({})", self.api.error())),
            _ => Failure::Other(format!("{doing} failed ({})", self.api.error())),
        }
    }
}

impl Drop for SdCpp {
    fn drop(&mut self) {
        self.free_ctx();
    }
}

/// The library's log lines: warnings and errors to the plugin's log, the rest dropped.
unsafe extern "C" fn log_line(level: c_int, text: *const c_char, _data: *mut c_void) {
    if level < LOG_WARN || text.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: a NUL-terminated line valid during the call.
        let line = unsafe { CStr::from_ptr(text) }.to_string_lossy();
        tracing::warn!("image engine: {}", line.trim_end());
    }));
}

/// What the callbacks of one picture write to: the job's event sink.
struct Sink<'a> {
    api: &'a Api,
    events: &'a mut dyn FnMut(Event),
}

fn stage_of(name: &str) -> Option<&'static str> {
    match name {
        "loading" => Some(stages::LOAD),
        "preparing" | "executing" | "vae_encode" => Some(stages::ENCODE),
        "sampling" => Some(stages::DENOISE),
        "vae_decode" => Some(stages::DECODE),
        _ => None,
    }
}

unsafe extern "C" fn on_progress(progress: *const GenerationProgress, data: *mut c_void) {
    if progress.is_null() || data.is_null() {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: `data` is the `Sink` of the running picture (registered for its duration);
        // `progress` and its strings are valid during the call.
        let sink = unsafe { &mut *(data as *mut Sink<'_>) };
        let progress = unsafe { &*progress };
        let stage = sink.api.text(progress.stage);
        if let Some(stage) = stage_of(&stage) {
            let (step, of) = (progress.completed.max(0) as u64, progress.total.max(0) as u64);
            (sink.events)(Event::Stage { stage, step, of });
        }
    }));
}

unsafe extern "C" fn on_preview(_step: c_int, frame_count: c_int, frames: *const *const c_void, _noisy: bool, data: *mut c_void) {
    if frames.is_null() || data.is_null() || frame_count < 1 {
        return;
    }
    let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        // SAFETY: as in `on_progress`; the frames are borrowed during the call.
        let sink = unsafe { &mut *(data as *mut Sink<'_>) };
        let first = unsafe { *frames };
        if let Some(pixels) = pixels_of(sink.api, first) {
            (sink.events)(Event::Preview(pixels));
        }
    }));
}

impl Engine for SdCpp {
    fn name(&self) -> String {
        format!("stable-diffusion.cpp {} ({})", self.version(), self.backend())
    }

    fn backend(&self) -> &str {
        // SAFETY: a static string of the library.
        let text = unsafe { (self.api.backend)() };
        if text.is_null() {
            return "unknown";
        }
        // SAFETY: static for the library's lifetime, which `self` holds.
        unsafe { CStr::from_ptr(text) }.to_str().unwrap_or("unknown")
    }

    fn device(&self) -> Option<Device> {
        self.api.device()
    }

    fn device_reader(&self) -> DeviceReader {
        let api = self.api.clone();
        // ggml's device list is read-only once registered; its memory query may run beside a
        // generation on another thread.
        Arc::new(move || api.device())
    }

    fn load(&mut self, spec: &LoadSpec) -> Result<(), Failure> {
        if self.loaded.as_ref() == Some(spec) && !self.ctx.0.is_null() {
            return Ok(());
        }
        self.release();
        let api = self.api.clone();
        let opt = Opt::new(&api, OPT_CONTEXT)?;
        for (key, path) in &spec.files {
            opt.set(key, &OptionValue::Text(path.to_string_lossy().into_owned()))?;
        }
        for (key, value) in &spec.context {
            opt.set(key, value)?;
        }
        opt.set("run_once", &OptionValue::Bool(spec.staged))?;
        // SAFETY: a plain getter.
        let cores = unsafe { (api.physical_cores)() };
        if cores > 0 {
            opt.set("n_threads", &OptionValue::Int(i64::from(cores)))?;
        }
        let mut ctx: *mut c_void = std::ptr::null_mut();
        // SAFETY: the options are live; the context copies what it needs.
        let status = unsafe { (api.ctx_create)(opt.raw, &mut ctx) };
        if status != SD_STATUS_OK || ctx.is_null() {
            return Err(self.fail(status, "loading the picture model"));
        }
        self.ctx = Context(ctx);
        self.stopper.ctx.store(ctx, Ordering::SeqCst);
        self.loaded = Some(spec.clone());
        Ok(())
    }

    fn loaded(&self) -> Option<&LoadSpec> {
        self.loaded.as_ref()
    }

    fn generate(&mut self, request: &Request, events: &mut dyn FnMut(Event)) -> Result<Pixels, Failure> {
        if self.ctx.0.is_null() {
            return Err(Failure::Other("no picture model is loaded".to_owned()));
        }
        // A stop meant for an earlier picture is forgotten: the worker checks the job's own token
        // before each picture.
        self.stopper.stopped.store(false, Ordering::SeqCst);
        let api = self.api.clone();
        // SAFETY: the context is idle; a stale stop request is cleared.
        unsafe { (api.cancel)(self.ctx.0, CANCEL_RESET) };
        let opt = Opt::new(&api, OPT_IMAGE)?;
        opt.set("prompt", &OptionValue::Text(request.prompt.clone()))?;
        opt.set("width", &OptionValue::Int(i64::from(request.width)))?;
        opt.set("height", &OptionValue::Int(i64::from(request.height)))?;
        opt.set("seed", &OptionValue::Int(request.seed))?;
        for (key, value) in &request.sample {
            opt.set(key, value)?;
        }
        let references: Vec<Tensor<'_>> = request.references.iter().map(|picture| Tensor::image(&api, &picture.rgb())).collect::<Result<_, _>>()?;
        if !references.is_empty() {
            opt.tensors("ref_images", &references)?;
        }
        let mut sink = Sink { api: &api, events };
        let data = &mut sink as *mut Sink<'_> as *mut c_void;
        let mode = cstring("proj")?;
        let none = cstring("none")?;
        // SAFETY: the context is idle; `sink` outlives the generation (both are cleared after).
        let mut result: *mut c_void = std::ptr::null_mut();
        let status = unsafe {
            (api.set_generation_progress)(self.ctx.0, Some(on_progress), data);
            let previews = (api.set_preview)(Some(on_preview), mode.as_ptr(), 1, true, false, data);
            if previews != SD_STATUS_OK {
                tracing::debug!("image: previews are off ({})", api.error());
            }
            let status = (api.generate_image)(self.ctx.0, opt.raw, &mut result);
            (api.set_preview)(None, none.as_ptr(), 1, false, false, std::ptr::null_mut());
            (api.set_generation_progress)(self.ctx.0, None, std::ptr::null_mut());
            status
        };
        drop(references);
        if status != SD_STATUS_OK || result.is_null() {
            return Err(if self.stopper.stopped.swap(false, Ordering::SeqCst) { Failure::Stopped } else { self.fail(status, "making the picture") });
        }
        // SAFETY: the result is live until freed below; the image is copied out.
        let picture = unsafe {
            let picture = if (api.result_count)(result) > 0 { pixels_of(&api, (api.result_image)(result, 0)) } else { None };
            (api.result_free)(result);
            picture
        };
        picture.ok_or_else(|| Failure::Other("the engine made no picture".to_owned()))
    }

    fn upscale(&mut self, model: &Path, picture: &Pixels) -> Result<Pixels, Failure> {
        let api = self.api.clone();
        let load = Opt::new(&api, OPT_UPSCALER)?;
        load.set("model_path", &OptionValue::Text(model.to_string_lossy().into_owned()))?;
        let mut upscaler: *mut c_void = std::ptr::null_mut();
        // SAFETY: the options are live; the upscaler is freed below.
        let status = unsafe { (api.upscaler_create)(load.raw, &mut upscaler) };
        if status != SD_STATUS_OK || upscaler.is_null() {
            return Err(self.fail(status, "loading the upscaler"));
        }
        let outcome = (|| {
            let opt = Opt::new(&api, OPT_UPSCALE)?;
            let image = Tensor::image(&api, &picture.rgb())?;
            opt.tensor("image", &image)?;
            let mut result: *mut c_void = std::ptr::null_mut();
            // SAFETY: the upscaler and options are live.
            let status = unsafe { (api.upscale)(upscaler, opt.raw, &mut result) };
            if status != SD_STATUS_OK || result.is_null() {
                return Err(self.fail(status, "making the picture larger"));
            }
            // SAFETY: as in `generate`.
            let larger = unsafe {
                let larger = if (api.result_count)(result) > 0 { pixels_of(&api, (api.result_image)(result, 0)) } else { None };
                (api.result_free)(result);
                larger
            };
            larger.ok_or_else(|| Failure::Other("the upscaler made no picture".to_owned()))
        })();
        // SAFETY: created above, freed once.
        unsafe { (api.upscaler_free)(upscaler) };
        outcome
    }

    fn release(&mut self) {
        if !self.ctx.0.is_null() {
            // SAFETY: the context is idle; its cached parts are released before it is freed.
            let status = unsafe { (self.api.unload)(self.ctx.0) };
            if status != SD_STATUS_OK {
                tracing::debug!("image: unloading the model parts said {}", self.api.error());
            }
        }
        self.free_ctx();
        self.loaded = None;
    }

    fn stopper(&self) -> Arc<dyn Stopper> {
        self.stopper.clone()
    }
}

/// The engine's options as typed values, from the model's TOML tables.
pub fn options(table: &BTreeMap<String, crate::catalog::OptValue>) -> BTreeMap<String, OptionValue> {
    table.iter().map(|(key, value)| (key.clone(), OptionValue::from(value))).collect()
}

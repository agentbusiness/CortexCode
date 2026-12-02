//! The plugin's state and its method dispatch: the jobs (make, change, cut out, enlarge, trace),
//! saving into a project, the icon set, and the picture records.
//!
//! A job runs in its own task: it gets the model's files (first use), makes room beside the
//! language model, hands its pictures to the engine thread ([`crate::worker`]) and turns what comes
//! back into files and records, publishing `image.progress` as it goes. A call with `wait` answers
//! when the job has ended; a stop (`image.job.stop`, or the waiting call being cancelled) ends it at
//! its next step.

use crate::catalog::{self, Catalog, FileSpec, ModelSpec};
use crate::engine::sdcpp::options;
use crate::engine::{Failure, LoadSpec, Pixels, Request};
use crate::frame::Frame;
use crate::graph::Graph;
use crate::jobs::{Cell, Jobs, Reporter};
use crate::pixels::{self, Area};
use crate::store::Store;
use crate::worker::{Batch, Report, Worker};
use crate::{credentials, cutout, install, project, prompting, room, vector};
use base64::Engine as _;
use cc_protocol::contracts::image::{
    Changed, EditParams, GenerateParams, GetParams, GetResult, IconsParams, IconsResult, Job, JobItem, JobParams, ListParams, ListResult, MAX_COUNT, MAX_REFERENCES,
    MachineResult, Picture, PictureJobParams, ReadParams, ReadResult, ReferenceParams, SaveParams, SaveResult, kinds, methods, sizes, stages, states, topics,
};
use cc_protocol::contracts::now_ms;
use cc_protocol::{BoxFuture, PluginEnv, RpcError, codes, parse_params, to_value};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::atomic::Ordering;
use std::sync::{Arc, OnceLock};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

pub const PROVIDES: &[&str] = &[
    methods::GENERATE_RUN,
    methods::EDIT_RUN,
    methods::CUTOUT_RUN,
    methods::UPSCALE_RUN,
    methods::VECTOR_RUN,
    methods::JOB_GET,
    methods::JOB_STOP,
    methods::SAVE,
    methods::ICONS_RUN,
    methods::LIST,
    methods::GET,
    methods::READ,
    methods::VERSION_RESTORE,
    methods::REFERENCE_EDIT,
    methods::MACHINE_GET,
    methods::SKILLS,
    methods::SKILL,
];

/// The methods a command in the model's shells may call (`cx call image...`): making and
/// changing (the `image` tool is the usual way), the jobs, the records, saving a picture into the
/// project and the icon set (the skill `image-assets` names them). Bringing versions back and
/// choosing style references stay with the person.
pub const COMMANDS: &[&str] = &[
    methods::GENERATE_RUN,
    methods::EDIT_RUN,
    methods::CUTOUT_RUN,
    methods::UPSCALE_RUN,
    methods::VECTOR_RUN,
    methods::JOB_GET,
    methods::JOB_STOP,
    methods::SAVE,
    methods::ICONS_RUN,
    methods::LIST,
    methods::GET,
    methods::MACHINE_GET,
];

/// The picture model leaves memory after this long without a job, unless configured.
const IDLE_RELEASE: Duration = Duration::from_secs(300);
/// The side previews and edits of references are scaled to.
const REFERENCE_SIDE: u32 = 1024;
/// How much of a region's size around it an edit sees.
const REGION_MARGIN: f64 = 0.25;

pub struct Core {
    pub env: PluginEnv,
    pub frame: Frame,
    pub store: Store,
    jobs: Jobs,
    worker: OnceLock<Worker>,
    /// `<home>/pictures`.
    pub pictures: PathBuf,
    /// `~/.cortex-models`.
    pub models: PathBuf,
}

pub fn new_id(prefix: &str) -> String {
    let unique = uuid::Uuid::new_v4().simple().to_string();
    format!("{prefix}-{}", &unique[..12])
}

fn random_seed() -> i64 {
    let bytes = uuid::Uuid::new_v4().into_bytes();
    i64::from(u32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]) & 0x7fff_ffff)
}

fn unavailable(message: impl Into<String>) -> RpcError {
    RpcError::new(codes::UNAVAILABLE, message)
}

/// A first letter made capital, for a reason that starts a sentence.
fn sentence(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

impl Core {
    pub fn new(env: PluginEnv, frame: Frame) -> Arc<Self> {
        let graph = Arc::new(Graph::new(frame.clone()));
        Arc::new(Self {
            pictures: env.home.join("pictures"),
            models: cortex_shared_models::root(),
            env,
            frame,
            store: Store::new(graph),
            jobs: Jobs::start(),
            worker: OnceLock::new(),
        })
    }

    /// The engine thread, started on first use (the engine library opens then).
    pub fn worker(&self) -> &Worker {
        self.worker.get_or_init(|| {
            let idle = self.frame.config().get("idle_release_s").and_then(Value::as_u64).filter(|seconds| *seconds > 0).map(Duration::from_secs).unwrap_or(IDLE_RELEASE);
            Worker::start(idle)
        })
    }

    pub fn dispatch(self: &Arc<Self>, method: &str, params: Value, cancel: CancellationToken) -> BoxFuture<'static, Result<Value, RpcError>> {
        let core = self.clone();
        let method = method.to_owned();
        Box::pin(async move { core.serve(&method, params, cancel).await })
    }

    async fn serve(self: &Arc<Self>, method: &str, params: Value, cancel: CancellationToken) -> Result<Value, RpcError> {
        match method {
            methods::GENERATE_RUN => {
                let params: GenerateParams = parse_params(params)?;
                let wait = params.wait;
                let cell = self.generate(params).await?;
                self.answer(cell, wait, cancel).await
            }
            methods::EDIT_RUN => {
                let params: EditParams = parse_params(params)?;
                let wait = params.wait;
                let cell = self.edit(params).await?;
                self.answer(cell, wait, cancel).await
            }
            methods::CUTOUT_RUN | methods::UPSCALE_RUN | methods::VECTOR_RUN => {
                let params: PictureJobParams = parse_params(params)?;
                let wait = params.wait;
                let kind = match method {
                    methods::CUTOUT_RUN => kinds::CUTOUT,
                    methods::UPSCALE_RUN => kinds::UPSCALE,
                    _ => kinds::VECTOR,
                };
                let cell = self.single(kind, params).await?;
                self.answer(cell, wait, cancel).await
            }
            methods::JOB_GET => {
                let params: JobParams = parse_params(params)?;
                to_value(&self.cell(&params.job_id).await?.now())
            }
            methods::JOB_STOP => {
                let params: JobParams = parse_params(params)?;
                let cell = self.cell(&params.job_id).await?;
                self.stop(&cell);
                to_value(&cell.now())
            }
            methods::SAVE => to_value(&self.save(parse_params(params)?).await?),
            methods::ICONS_RUN => to_value(&self.icons(parse_params(params)?).await?),
            methods::LIST => {
                let params: ListParams = if params.is_null() { ListParams::default() } else { parse_params(params)? };
                to_value(&ListResult { pictures: self.store.list(params.project_id.as_deref().filter(|id| !id.trim().is_empty()), params.session_id.as_deref().filter(|id| !id.trim().is_empty())).await? })
            }
            methods::GET => {
                let params: GetParams = parse_params(params)?;
                let key = picture_key(&params.key).unwrap_or(params.key.clone());
                let picture = self.store.get(&key).await?.ok_or_else(|| RpcError::not_found(format!("no picture {key}; list them with image.list")))?;
                to_value(&GetResult { versions: self.store.versions(&key).await?, picture })
            }
            methods::READ => to_value(&self.read(parse_params(params)?).await?),
            methods::VERSION_RESTORE => to_value(&self.restore(parse_params(params)?).await?),
            methods::REFERENCE_EDIT => to_value(&self.reference(parse_params(params)?).await?),
            methods::MACHINE_GET => to_value(&self.machine().await),
            methods::SKILLS => to_value(&crate::skills::describe(&self.env)?),
            methods::SKILL => to_value(&crate::skills::skill(&self.env, parse_params(params)?)?),
            other => Err(RpcError::unknown_method(other)),
        }
    }

    /// The job now, or once it ended (`wait`); a waiting call that is cancelled stops it.
    async fn answer(&self, cell: Arc<Cell>, wait: bool, cancel: CancellationToken) -> Result<Value, RpcError> {
        if !wait {
            return to_value(&cell.now());
        }
        tokio::select! {
            job = cell.ended() => to_value(&job),
            _ = cancel.cancelled() => {
                self.stop(&cell);
                Err(RpcError::cancelled())
            }
        }
    }

    async fn cell(&self, job_id: &str) -> Result<Arc<Cell>, RpcError> {
        self.jobs.get(job_id).await.ok_or_else(|| RpcError::not_found(format!("no job {job_id} (a job is kept a while after it ends)")))
    }

    fn stop(&self, cell: &Cell) {
        cell.cancel.cancel();
        if cell.active.load(Ordering::SeqCst) {
            self.worker().stop_engine();
        }
    }

    fn catalog(&self) -> Result<Catalog, RpcError> {
        catalog::load(&self.env).map_err(|why| unavailable(format!("the picture models are not readable ({why})")))
    }

    // ---- the machine ----

    /// Whether this machine makes pictures, with which model.
    pub async fn machine(&self) -> MachineResult {
        let worker = self.worker();
        let info = match &worker.engine {
            Ok(info) => info.clone(),
            Err(why) => return MachineResult { reason: Some(format!("{}. A computer with a graphics processor can make them.", sentence(why))), ..MachineResult::default() },
        };
        let Some(device) = worker.device().await else {
            return MachineResult { backend: info.backend, reason: Some("This computer has no graphics processor the picture engine can use.".to_owned()), ..MachineResult::default() };
        };
        let catalog = match self.catalog() {
            Ok(catalog) => catalog,
            Err(error) => return MachineResult { backend: info.backend, reason: Some(error.message), ..MachineResult::default() },
        };
        let budget = room::budget(&device);
        let Some(model) = catalog.choose(budget, false) else {
            return MachineResult {
                backend: info.backend,
                reason: Some(format!("This computer's graphics memory ({} GB) is too small for the picture models.", budget >> 30)),
                ..MachineResult::default()
            };
        };
        let download = model.download_bytes(&self.models);
        MachineResult {
            can_make: true,
            model: model.id.clone(),
            can_edit: catalog.choose(budget, true).is_some(),
            installed: download == 0,
            download_bytes: download,
            loaded: worker.loaded(),
            backend: info.backend,
            reason: None,
        }
    }

    /// The model a job uses (`need_edit`: one that changes pictures), or why there is none.
    async fn model_for(&self, catalog: &Catalog, need_edit: bool) -> Result<ModelSpec, RpcError> {
        let worker = self.worker();
        if let Err(why) = &worker.engine {
            return Err(unavailable(format!("No picture: {why}. Describe the picture in words instead.")));
        }
        let device = worker.device().await.ok_or_else(|| unavailable("No picture: this computer has no graphics processor the picture engine can use. Describe the picture in words instead."))?;
        let budget = room::budget(&device);
        match catalog.choose(budget, need_edit) {
            Some(model) => Ok(model.clone()),
            None if need_edit && catalog.choose(budget, false).is_some() => Err(unavailable("No change: the picture model this computer can run makes pictures but does not change them. Make a new picture with the change in its prompt.")),
            None => Err(unavailable("No picture: this computer's graphics memory is too small for the picture models. Describe the picture in words instead.")),
        }
    }

    // ---- pictures by key or path ----

    /// A picture given as a key (`pic-…`, `picture:pic-…`) or a path: its pixels, its record
    /// when it has one, and its file.
    async fn resolve(&self, given: &str) -> Result<(Pixels, Option<Picture>, PathBuf), RpcError> {
        let given = given.trim();
        let (record, path) = match picture_key(given) {
            Some(key) => {
                let picture = self.store.get(&key).await?.ok_or_else(|| RpcError::not_found(format!("no picture {key}; copy its key from the result that made it")))?;
                let path = PathBuf::from(&picture.path);
                (Some(picture), path)
            }
            None => {
                let path = PathBuf::from(given);
                if !path.is_absolute() {
                    return Err(RpcError::invalid_params(format!("{given} is neither a picture key (pic-…) nor an absolute path; give the picture's key or full path")));
                }
                (self.store.by_path(&path.to_string_lossy()).await.ok().flatten(), path)
            }
        };
        if path.extension().is_some_and(|extension| extension == "svg") {
            return Err(RpcError::invalid_params("that picture is a drawing (SVG); change the picture it was traced from instead"));
        }
        let load = path.clone();
        let pixels = tokio::task::spawn_blocking(move || pixels::load(&load)).await.map_err(|error| RpcError::internal(error.to_string()))?.map_err(RpcError::not_found)?;
        Ok((pixels, record, path))
    }

    pub(crate) fn picture_path(&self, key: &str, extension: &str) -> PathBuf {
        self.pictures.join(format!("{key}.{extension}"))
    }

    fn preview_path(&self, job_id: &str, index: u32) -> PathBuf {
        self.pictures.join("previews").join(format!("{job_id}-{index}.png"))
    }

    /// Write a made picture, sign it, record it; its record.
    pub(crate) async fn keep_made(&self, pixels: Pixels, mut picture: Picture, sign_as_change: Option<bool>) -> Result<Picture, String> {
        let path = self.picture_path(&picture.key, "png");
        picture.path = path.to_string_lossy().into_owned();
        picture.width = pixels.width;
        picture.height = pixels.height;
        let model = picture.model.clone();
        let written = path.clone();
        let signed = tokio::task::spawn_blocking(move || -> Result<bool, String> {
            pixels::save_png(&written, &pixels)?;
            Ok(sign_as_change.is_some_and(|changed| credentials::sign(&written, &model, changed)))
        })
        .await
        .map_err(|error| error.to_string())??;
        picture.credentials = signed;
        if let Err(error) = self.store.put(&picture).await {
            tracing::warn!("image: picture {} was made but not recorded: {}", picture.key, error.message);
        }
        self.changed(&picture, if picture.edit_of.is_some() { "edited" } else { "made" });
        Ok(picture)
    }

    fn changed(&self, picture: &Picture, kind: &str) {
        let change = Changed { key: picture.key.clone(), kind: kind.to_owned(), project_id: picture.project_id.clone(), session_id: picture.session_id.clone() };
        if let Ok(value) = to_value(&change) {
            self.frame.publish(topics::CHANGED, value);
        }
    }

    // ---- jobs ----

    pub(crate) fn new_job(&self, kind: &str, count: u32) -> Arc<Cell> {
        let job = Job {
            job_id: new_id("job"),
            kind: kind.to_owned(),
            state: states::WAITING.to_owned(),
            stage: stages::QUEUED.to_owned(),
            items: (0..count).map(|index| JobItem { index, ..JobItem::default() }).collect(),
            started_ms: now_ms(),
            ..Job::default()
        };
        self.jobs.insert(job)
    }

    /// End a job: its state, the history, the registry.
    pub(crate) async fn finish(&self, reporter: &Reporter, outcome: Result<(), String>) {
        reporter.update(None, true, |job| {
            job.ended_ms = Some(now_ms());
            match &outcome {
                Ok(()) => {
                    job.state = states::DONE.to_owned();
                    job.stage = stages::DONE.to_owned();
                    job.note = String::new();
                }
                Err(why) if why == install::STOPPED => {
                    job.state = states::STOPPED.to_owned();
                    job.stage = stages::STOPPED.to_owned();
                    job.note = "Stopped.".to_owned();
                }
                Err(why) => {
                    job.state = states::FAILED.to_owned();
                    job.stage = stages::FAILED.to_owned();
                    job.error = Some(why.clone());
                    job.note = String::new();
                }
            }
        });
        let job = reporter.cell.now();
        self.store.job_ended(&job).await;
        self.jobs.ended(&job.job_id);
    }

    /// The model's files on disk (downloaded on first use, with progress).
    async fn files(&self, reporter: &Reporter, specs: &[FileSpec]) -> Result<Vec<PathBuf>, String> {
        let report = |done: u64, total: u64, note: &str| {
            let note = if note.is_empty() { format!("Getting the picture model ({} of {} MB), once", done >> 20, total >> 20) } else { sentence(note) };
            reporter.update(None, false, |job| {
                job.state = states::RUNNING.to_owned();
                job.stage = stages::DOWNLOAD.to_owned();
                job.step = done >> 20;
                job.of = total >> 20;
                job.note = note;
            });
        };
        let missing: Vec<FileSpec> = specs.iter().filter(|file| !install::present(file, &self.models)).cloned().collect();
        if !missing.is_empty() {
            report(0, missing.iter().map(|file| file.bytes).sum(), "");
        }
        install::ensure(specs, &self.models, &self.store, &report, &reporter.cell.cancel).await.map_err(|why| if why == install::STOPPED { why } else { format!("the picture model could not be fetched: {why}") })
    }

    /// Files, room, then the pictures through the engine thread; each picture made is handed to
    /// `made` as it comes.
    async fn render<F, Fut>(&self, reporter: &Reporter, model: &ModelSpec, requests: Vec<Request>, mut made: F) -> Result<(), String>
    where
        F: FnMut(u32, Pixels) -> Fut,
        Fut: std::future::Future<Output = Result<(), String>>,
    {
        let roles: Vec<(String, FileSpec)> = model.files.values().map(|file| (file.key.clone(), file.clone())).collect();
        let specs: Vec<FileSpec> = roles.iter().map(|(_, file)| file.clone()).collect();
        let paths = self.files(reporter, &specs).await?;
        let worker = self.worker();
        let device = worker.device().await.ok_or_else(|| "this computer has no graphics processor the picture engine can use".to_owned())?;
        let catalog = catalog::load(&self.env)?;
        let say = |note: &str| {
            let note = note.to_owned();
            reporter.update(None, true, |job| {
                job.state = states::RUNNING.to_owned();
                job.stage = stages::ROOM.to_owned();
                job.step = 0;
                job.of = 0;
                job.note = note;
            });
        };
        let space = room::make(&self.frame, device, || worker.device(), model, catalog.machine.reserve_bytes, &say).await?;
        let load = LoadSpec {
            model_id: model.id.clone(),
            files: roles.iter().zip(paths).map(|((key, _), path)| (key.clone(), path)).collect(),
            context: options(&model.context),
            staged: space.staged,
        };
        let (reports, mut receiver) = mpsc::unbounded_channel();
        let (done, outcome) = oneshot::channel();
        let cell = &reporter.cell;
        worker
            .generate(Batch { load, requests, cancel: cell.cancel.clone(), active: cell.active.clone(), reports, done })
            .map_err(|failure| failure.to_string())?;
        let staged_note = if space.staged { "One part of the model in memory at a time" } else { "" };
        let mut stopped_engine = false;
        loop {
            let report = tokio::select! {
                report = receiver.recv() => report,
                _ = cell.cancel.cancelled(), if !stopped_engine => {
                    stopped_engine = true;
                    if cell.active.load(Ordering::SeqCst) {
                        worker.stop_engine();
                    }
                    continue;
                }
            };
            let Some(report) = report else { break };
            match report {
                Report::Started => reporter.update(None, true, |job| {
                    job.state = states::RUNNING.to_owned();
                    job.stage = stages::LOAD.to_owned();
                    job.note = staged_note.to_owned();
                }),
                Report::Stage { index, stage, step, of } => reporter.update(Some(index), false, |job| {
                    job.stage = stage.to_owned();
                    job.step = step;
                    job.of = of;
                }),
                Report::Preview { index, pixels } => {
                    let path = self.preview_path(&cell.now().job_id, index);
                    let written = path.clone();
                    let saved = tokio::task::spawn_blocking(move || pixels::save_preview(&written, &pixels)).await;
                    if matches!(saved, Ok(Ok(()))) {
                        let path = path.to_string_lossy().into_owned();
                        reporter.update(Some(index), false, |job| {
                            if let Some(item) = job.items.iter_mut().find(|item| item.index == index) {
                                item.preview_path = Some(path);
                            }
                        });
                    }
                }
                Report::Made { index, pixels } => {
                    reporter.update(Some(index), true, |job| {
                        job.stage = stages::SAVE.to_owned();
                        job.step = 0;
                        job.of = 0;
                    });
                    made(index, pixels).await?;
                }
            }
        }
        match outcome.await {
            Ok(Ok(())) => Ok(()),
            Ok(Err(Failure::Stopped)) => Err(install::STOPPED.to_owned()),
            Ok(Err(failure)) => Err(failure.to_string()),
            Err(_) => Err("the picture engine stopped while it worked".to_owned()),
        }
    }

    /// Mark item `index` done with its picture.
    pub(crate) fn item_done(reporter: &Reporter, index: u32, picture: &Picture) {
        let (key, path, width, height) = (picture.key.clone(), picture.path.clone(), picture.width, picture.height);
        reporter.update(Some(index), true, |job| {
            if let Some(item) = job.items.iter_mut().find(|item| item.index == index) {
                item.picture = Some(key);
                item.path = Some(path);
                item.width = width;
                item.height = height;
                item.done = true;
            }
        });
    }

    /// The pictures a prompt takes after: those given, then the project's style references, up
    /// to [`MAX_REFERENCES`] of the project's.
    async fn references(&self, given: &[String], project_id: Option<&str>) -> Vec<Pixels> {
        let mut paths: Vec<PathBuf> = Vec::new();
        for item in given {
            match picture_key(item) {
                Some(key) => match self.store.get(&key).await {
                    Ok(Some(picture)) => paths.push(PathBuf::from(picture.path)),
                    _ => tracing::info!("image: reference {key} is not a picture here; left out"),
                },
                None => paths.push(PathBuf::from(item.trim())),
            }
        }
        if let Some(project) = project_id {
            if let Ok(references) = self.store.references(project).await {
                for picture in references.into_iter().take(MAX_REFERENCES) {
                    let path = PathBuf::from(&picture.path);
                    if !paths.contains(&path) {
                        paths.push(path);
                    }
                }
            }
        }
        let mut out = Vec::new();
        for path in paths {
            if !path.is_absolute() || path.extension().is_some_and(|extension| extension == "svg") {
                continue;
            }
            let loaded = tokio::task::spawn_blocking(move || pixels::load(&path).and_then(|pixels| pixels::fit(&pixels, REFERENCE_SIDE))).await;
            match loaded {
                Ok(Ok(pixels)) => out.push(pixels),
                Ok(Err(why)) => tracing::info!("image: a reference was left out: {why}"),
                Err(error) => tracing::info!("image: a reference was left out: {error}"),
            }
        }
        out
    }

    // ---- make ----

    async fn generate(self: &Arc<Self>, params: GenerateParams) -> Result<Arc<Cell>, RpcError> {
        let prompt = params.prompt.trim().to_owned();
        if prompt.is_empty() {
            return Err(RpcError::invalid_params("`prompt` is empty: say what the picture shows."));
        }
        let size = params.size.clone().map(|size| size.trim().to_ascii_lowercase()).filter(|size| !size.is_empty()).unwrap_or_else(|| sizes::SQUARE.to_owned());
        if !sizes::ALL.contains(&size.as_str()) {
            return Err(RpcError::invalid_params(format!("`size` {size} is not one of {}; send one of them.", sizes::ALL.join(", "))));
        }
        let count = params.count.unwrap_or(1).clamp(1, MAX_COUNT);
        // This computer cannot make pictures and a member can: the job runs there (`lend.rs`).
        if let Some(lender) = self.lender_when_needed().await {
            let style = match params.project_id.as_deref().filter(|id| !id.is_empty()) {
                Some(project) => prompting::style_line(&self.frame, project).await,
                None => None,
            };
            let spec_hint = self.catalog().map(|catalog| catalog.size(&size).hint.clone()).unwrap_or_default();
            let mut lent = params.clone();
            lent.prompt = prompting::compose(&params.prompt, &spec_hint, style.as_deref());
            lent.size = Some(size.clone());
            lent.count = Some(count);
            let origin = crate::lend::Origin { kind: kinds::GENERATE, prompt: lent.prompt.clone(), size: size.clone(), project_id: params.project_id.clone().filter(|id| !id.is_empty()), session_id: params.session_id.clone().filter(|id| !id.is_empty()), edit_of: None };
            return self.lend(lender, methods::GENERATE_RUN, to_value(&lent)?, Vec::new(), count, origin).await;
        }
        let catalog = self.catalog()?;
        let model = self.model_for(&catalog, false).await?;
        let cell = self.new_job(kinds::GENERATE, count);
        let core = self.clone();
        let task_cell = cell.clone();
        tokio::spawn(async move {
            let reporter = Reporter::new(task_cell, core.frame.clone());
            let outcome = core.run_generate(&reporter, &catalog, &model, params, size, count).await;
            core.finish(&reporter, outcome).await;
        });
        Ok(cell)
    }

    async fn run_generate(&self, reporter: &Reporter, catalog: &Catalog, model: &ModelSpec, params: GenerateParams, size: String, count: u32) -> Result<(), String> {
        let project_id = params.project_id.clone().filter(|id| !id.is_empty());
        let session_id = params.session_id.clone().filter(|id| !id.is_empty());
        let style = match &project_id {
            Some(project) => prompting::style_line(&self.frame, project).await,
            None => None,
        };
        let spec = catalog.size(&size);
        let prompt = prompting::compose(&params.prompt, &spec.hint, style.as_deref());
        let references = if model.references { self.references(&params.references, project_id.as_deref()).await } else { Vec::new() };
        let first_seed = params.seed.unwrap_or_else(random_seed);
        let sample = options(&model.sample);
        let requests: Vec<Request> = (0..count)
            .map(|index| Request { prompt: prompt.clone(), width: spec.width, height: spec.height, seed: first_seed + i64::from(index), references: references.clone(), sample: sample.clone() })
            .collect();
        reporter.update(None, true, |job| {
            job.model = model.id.clone();
            job.prompt = prompt.clone();
        });
        let mut made: Vec<Pixels> = Vec::new();
        let outcome = self
            .render(reporter, model, requests, |index, pixels| {
                let picture = Picture {
                    key: new_id("pic"),
                    kind: kinds::GENERATE.to_owned(),
                    prompt: prompt.clone(),
                    model: model.id.clone(),
                    seed: first_seed + i64::from(index),
                    size: size.clone(),
                    made_ms: now_ms(),
                    project_id: project_id.clone(),
                    session_id: session_id.clone(),
                    ..Picture::default()
                };
                made.push(pixels.clone());
                async move {
                    let picture = self.keep_made(pixels, picture, Some(false)).await?;
                    Self::item_done(reporter, index, &picture);
                    Ok(())
                }
            })
            .await;
        if made.len() > 1 {
            let job_id = reporter.cell.now().job_id;
            let path = self.pictures.join("sheets").join(format!("{job_id}.png"));
            let written = path.clone();
            let sheet = tokio::task::spawn_blocking(move || pixels::sheet(&made, 512).and_then(|sheet| pixels::save_png(&written, &sheet))).await;
            if matches!(sheet, Ok(Ok(()))) {
                let path = path.to_string_lossy().into_owned();
                reporter.update(None, false, |job| job.sheet_path = Some(path));
            }
        }
        outcome
    }

    // ---- change ----

    async fn edit(self: &Arc<Self>, params: EditParams) -> Result<Arc<Cell>, RpcError> {
        if params.instruction.trim().is_empty() {
            return Err(RpcError::invalid_params("`instruction` is empty: say what should change."));
        }
        if let Some(lender) = self.lender_when_needed().await {
            let (_, record, path) = self.resolve(&params.path).await?;
            let mut inputs = vec![("path", path)];
            if let Some(mask) = params.mask_path.as_deref().map(str::trim).filter(|mask| !mask.is_empty()) {
                inputs.push(("mask_path", PathBuf::from(mask)));
            }
            let origin = crate::lend::Origin {
                kind: kinds::EDIT,
                prompt: params.instruction.clone(),
                size: record.as_ref().map(|picture| picture.size.clone()).unwrap_or_default(),
                project_id: params.project_id.clone().filter(|id| !id.is_empty()).or_else(|| record.as_ref().and_then(|picture| picture.project_id.clone())),
                session_id: params.session_id.clone().filter(|id| !id.is_empty()).or_else(|| record.as_ref().and_then(|picture| picture.session_id.clone())),
                edit_of: record.as_ref().map(|picture| picture.key.clone()),
            };
            return self.lend(lender, methods::EDIT_RUN, to_value(&params)?, inputs, 1, origin).await;
        }
        let catalog = self.catalog()?;
        let model = self.model_for(&catalog, true).await?;
        let (base, record, _) = self.resolve(&params.path).await?;
        // A brush drawn in the window comes as bytes: it is kept as a file beside the pictures.
        let mut params = params;
        if let Some(png) = params.mask_png.take().filter(|png| !png.trim().is_empty()) {
            let bytes = base64::engine::general_purpose::STANDARD.decode(png.trim()).map_err(|_| RpcError::invalid_params("`mask_png` is not base64; send the brushed mask as base64 PNG bytes."))?;
            let path = self.pictures.join("masks").join(format!("{}.png", new_id("mask")));
            std::fs::create_dir_all(self.pictures.join("masks")).map_err(|error| RpcError::internal(error.to_string()))?;
            std::fs::write(&path, bytes).map_err(|error| RpcError::internal(error.to_string()))?;
            params.mask_path = Some(path.to_string_lossy().into_owned());
        }
        let mask = match params.mask_path.as_deref().map(str::trim).filter(|path| !path.is_empty()) {
            Some(path) => {
                let path = PathBuf::from(path);
                let (width, height) = (base.width, base.height);
                let mask = tokio::task::spawn_blocking(move || pixels::mask(&path, width, height)).await.map_err(|error| RpcError::internal(error.to_string()))?.map_err(RpcError::invalid_params)?;
                if pixels::mask_area(&mask).is_none() {
                    return Err(RpcError::invalid_params("the brushed mask is empty: brush over what should change, then send it again."));
                }
                Some(mask)
            }
            None => None,
        };
        let cell = self.new_job(kinds::EDIT, 1);
        let core = self.clone();
        let task_cell = cell.clone();
        tokio::spawn(async move {
            let reporter = Reporter::new(task_cell, core.frame.clone());
            let outcome = core.run_edit(&reporter, &model, params, base, record, mask).await;
            core.finish(&reporter, outcome).await;
        });
        Ok(cell)
    }

    async fn run_edit(&self, reporter: &Reporter, model: &ModelSpec, params: EditParams, base: Pixels, record: Option<Picture>, mask: Option<image::GrayImage>) -> Result<(), String> {
        // The part that changes: a brushed mask's box, a region, or the whole picture.
        let whole = Area { x: 0, y: 0, w: base.width, h: base.height };
        let (target, mask) = match (mask, params.region) {
            (Some(mask), _) => (pixels::mask_area(&mask).unwrap_or(whole), Some(mask)),
            (None, Some(region)) => {
                let area = pixels::area_of(&region, base.width, base.height);
                (area, Some(pixels::box_mask(base.width, base.height, area)))
            }
            (None, None) => (whole, None),
        };
        // What the model sees: the part with some of what surrounds it.
        let seen = if mask.is_some() { pixels::grown(target, REGION_MARGIN, base.width, base.height) } else { whole };
        let crop = pixels::crop(&base, seen.x, seen.y, seen.w, seen.h)?;
        let (width, height) = pixels::model_size(seen.w, seen.h, model.edit_max_side);
        let mut references = vec![pixels::resize(&crop.rgb(), width, height)?];
        let project_id = params.project_id.clone().filter(|id| !id.is_empty()).or_else(|| record.as_ref().and_then(|picture| picture.project_id.clone()));
        if model.references {
            references.extend(self.references(&params.references, None).await);
        }
        let instruction = params.instruction.trim().to_owned();
        let seed = random_seed();
        let request = Request { prompt: instruction.clone(), width, height, seed, references, sample: options(&model.sample) };
        reporter.update(None, true, |job| {
            job.model = model.id.clone();
            job.prompt = instruction.clone();
        });
        let session_id = params.session_id.clone().filter(|id| !id.is_empty()).or_else(|| record.as_ref().and_then(|picture| picture.session_id.clone()));
        self.render(reporter, model, vec![request], |index, pixels| {
            let mask = mask.clone();
            let base = base.clone();
            let picture = Picture {
                key: new_id("pic"),
                kind: kinds::EDIT.to_owned(),
                prompt: instruction.clone(),
                model: model.id.clone(),
                seed,
                size: record.as_ref().map(|picture| picture.size.clone()).unwrap_or_default(),
                made_ms: now_ms(),
                edit_of: record.as_ref().map(|picture| picture.key.clone()),
                project_id: project_id.clone(),
                session_id: session_id.clone(),
                ..Picture::default()
            };
            async move {
                let result = tokio::task::spawn_blocking(move || -> Result<Pixels, String> {
                    match mask {
                        // Pasted back into the region through a soft edge.
                        Some(mask) => {
                            let feather = (f64::from(target.w.min(target.h)) * 0.04).clamp(2.0, 24.0) as f32;
                            pixels::paste(&base, &pixels, seen, &mask, feather)
                        }
                        None => pixels::resize(&pixels, base.width, base.height),
                    }
                })
                .await
                .map_err(|error| error.to_string())??;
                let picture = self.keep_made(result, picture, Some(true)).await?;
                Self::item_done(reporter, index, &picture);
                Ok(())
            }
        })
        .await
    }

    // ---- cut out, enlarge, trace ----

    async fn single(self: &Arc<Self>, kind: &'static str, params: PictureJobParams) -> Result<Arc<Cell>, RpcError> {
        let catalog = self.catalog()?;
        if kind == kinds::UPSCALE {
            // Enlarging runs on the graphics processor through the engine.
            if let Err(why) = &self.worker().engine {
                if let Some(lender) = self.lender_when_needed().await {
                    let (_, record, path) = self.resolve(&params.path).await?;
                    let origin = crate::lend::Origin {
                        kind,
                        prompt: String::new(),
                        size: String::new(),
                        project_id: params.project_id.clone().filter(|id| !id.is_empty()).or_else(|| record.as_ref().and_then(|picture| picture.project_id.clone())),
                        session_id: params.session_id.clone().filter(|id| !id.is_empty()).or_else(|| record.as_ref().and_then(|picture| picture.session_id.clone())),
                        edit_of: record.as_ref().map(|picture| picture.key.clone()),
                    };
                    return self.lend(lender, methods::UPSCALE_RUN, to_value(&params)?, vec![("path", path)], 1, origin).await;
                }
                return Err(unavailable(format!("No larger copy: {why}.")));
            }
        }
        let (source, record, _) = self.resolve(&params.path).await?;
        let cell = self.new_job(kind, 1);
        let core = self.clone();
        let task_cell = cell.clone();
        tokio::spawn(async move {
            let reporter = Reporter::new(task_cell, core.frame.clone());
            let outcome = core.run_single(&reporter, &catalog, kind, params, source, record).await;
            core.finish(&reporter, outcome).await;
        });
        Ok(cell)
    }

    async fn run_single(&self, reporter: &Reporter, catalog: &Catalog, kind: &'static str, params: PictureJobParams, source: Pixels, record: Option<Picture>) -> Result<(), String> {
        let key = new_id("pic");
        let project_id = params.project_id.clone().filter(|id| !id.is_empty()).or_else(|| record.as_ref().and_then(|picture| picture.project_id.clone()));
        let session_id = params.session_id.clone().filter(|id| !id.is_empty()).or_else(|| record.as_ref().and_then(|picture| picture.session_id.clone()));
        let mut picture = Picture {
            key: key.clone(),
            kind: kind.to_owned(),
            size: record.as_ref().map(|picture| picture.size.clone()).unwrap_or_default(),
            made_ms: now_ms(),
            edit_of: record.as_ref().map(|picture| picture.key.clone()),
            project_id,
            session_id,
            ..Picture::default()
        };
        let working = |stage: &'static str| {
            reporter.update(Some(0), true, |job| {
                job.state = states::RUNNING.to_owned();
                job.stage = stage.to_owned();
                job.step = 0;
                job.of = 0;
                job.note = String::new();
            })
        };
        let cancel = reporter.cell.cancel.clone();
        let result: Pixels = match kind {
            kinds::CUTOUT => {
                let helper = catalog.helpers.cutout.clone();
                let path = self.files(reporter, std::slice::from_ref(&helper.file)).await?.remove(0);
                working(stages::DENOISE);
                picture.model = "birefnet-lite".to_owned();
                picture.prompt = "cut out".to_owned();
                let side = helper.side;
                let run = tokio::task::spawn_blocking(move || cutout::run(&path, &source, side));
                tokio::select! {
                    done = run => done.map_err(|error| error.to_string())??,
                    _ = cancel.cancelled() => return Err(install::STOPPED.to_owned()),
                }
            }
            kinds::UPSCALE => {
                let helper = catalog.helpers.upscale.clone();
                let path = self.files(reporter, std::slice::from_ref(&helper.file)).await?.remove(0);
                working(stages::DENOISE);
                picture.model = "real-esrgan-x4".to_owned();
                picture.prompt = "larger".to_owned();
                self.worker().upscale(path, source, cancel.clone(), reporter.cell.active.clone()).await.map_err(|failure| match failure {
                    Failure::Stopped => install::STOPPED.to_owned(),
                    other => other.to_string(),
                })?
            }
            _ => {
                working(stages::DENOISE);
                picture.model = "vtracer".to_owned();
                picture.prompt = "traced".to_owned();
                let (width, height) = (source.width, source.height);
                let run = tokio::task::spawn_blocking(move || vector::run(&source));
                let svg = tokio::select! {
                    done = run => done.map_err(|error| error.to_string())??,
                    _ = cancel.cancelled() => return Err(install::STOPPED.to_owned()),
                };
                working(stages::SAVE);
                let path = self.picture_path(&key, "svg");
                std::fs::create_dir_all(&self.pictures).map_err(|error| error.to_string())?;
                std::fs::write(&path, svg).map_err(|error| format!("cannot write {}: {error}", path.display()))?;
                picture.path = path.to_string_lossy().into_owned();
                picture.width = width;
                picture.height = height;
                if let Err(error) = self.store.put(&picture).await {
                    tracing::warn!("image: picture {key} was made but not recorded: {}", error.message);
                }
                self.changed(&picture, "made");
                Self::item_done(reporter, 0, &picture);
                return Ok(());
            }
        };
        working(stages::SAVE);
        let picture = self.keep_made(result, picture, None).await?;
        Self::item_done(reporter, 0, &picture);
        Ok(())
    }

    // ---- into a project ----

    async fn save(&self, params: SaveParams) -> Result<SaveResult, RpcError> {
        if params.project_id.trim().is_empty() {
            return Err(RpcError::invalid_params("`project_id` is missing: a picture is saved into a project."));
        }
        let (pixels, record, path) = self.resolve(&params.path).await?;
        let root = project::root(&self.frame, &params.project_id).await.map_err(unavailable)?;
        let alt = params.alt.trim().to_owned();
        let name_hint = if params.name_hint.trim().is_empty() { alt.clone() } else { params.name_hint.clone() };
        let build_root = root.clone();
        let build_alt = alt.clone();
        let (outs, html) = tokio::task::spawn_blocking(move || project::picture_files(&build_root, &pixels, &name_hint, &build_alt))
            .await
            .map_err(|error| RpcError::internal(error.to_string()))?
            .map_err(RpcError::internal)?;
        let undoable = self.keep_files(&root, &outs, "save picture").await?;
        let files = project::saved(&outs);
        let mut picture = match record {
            Some(picture) => picture,
            None => Picture { key: new_id("pic"), kind: "file".to_owned(), path: path.to_string_lossy().into_owned(), made_ms: now_ms(), ..Picture::default() },
        };
        picture.kept = true;
        picture.alt = Some(alt).filter(|alt| !alt.is_empty());
        picture.saved = files.iter().map(|file| file.path.clone()).collect();
        if picture.project_id.as_deref().is_none_or(|id| id.trim().is_empty()) {
            picture.project_id = Some(params.project_id.clone());
        }
        // The first pictures a person keeps become the project's style references.
        if !picture.reference && matches!(picture.kind.as_str(), kinds::GENERATE | kinds::EDIT | kinds::RESTORE) {
            let held = self.store.references(&params.project_id).await.map(|list| list.len()).unwrap_or(MAX_REFERENCES);
            picture.reference = held < MAX_REFERENCES;
        }
        self.store.put(&picture).await?;
        self.changed(&picture, "saved");
        Ok(SaveResult { picture, files, html, undoable })
    }

    async fn icons(&self, params: IconsParams) -> Result<IconsResult, RpcError> {
        if params.project_id.trim().is_empty() {
            return Err(RpcError::invalid_params("`project_id` is missing: icons are saved into a project."));
        }
        let (pixels, _, _) = self.resolve(&params.path).await?;
        let root = project::root(&self.frame, &params.project_id).await.map_err(unavailable)?;
        let build_root = root.clone();
        let (outs, head, note) = tokio::task::spawn_blocking(move || project::icon_files(&build_root, &pixels))
            .await
            .map_err(|error| RpcError::internal(error.to_string()))?
            .map_err(RpcError::internal)?;
        let undoable = self.keep_files(&root, &outs, "icons from a picture").await?;
        Ok(IconsResult { files: project::saved(&outs), head, note, undoable })
    }

    /// Pictures saved into a project as one undoable step: `tools.save.many` with the host as the
    /// author. Only a tools plugin that does not know the method (an older one) leaves the
    /// writing to this plugin, and then the step cannot be undone (`false`); any other failure
    /// saves nothing.
    async fn keep_files(&self, root: &Path, outs: &[project::Out], detail: &str) -> Result<bool, RpcError> {
        let files: Vec<Value> = outs
            .iter()
            .map(|out| serde_json::json!({ "path": out.path.to_string_lossy(), "content_base64": base64::engine::general_purpose::STANDARD.encode(&out.bytes) }))
            .collect();
        let params = serde_json::json!({ "workspace": root.to_string_lossy(), "files": files, "author": "host", "detail": detail });
        match self.frame.call("tools.save.many", params).await {
            Ok(_) => Ok(true),
            Err(error) if error.code == codes::UNKNOWN_METHOD => {
                tracing::info!("image: the tools plugin does not save many files at once ({}); the files are written directly", error.message);
                for out in outs {
                    let target = root.join(&out.path);
                    if !target.starts_with(root) || out.path.components().any(|part| matches!(part, std::path::Component::ParentDir)) {
                        return Err(RpcError::invalid_params(format!("{} is outside the project", out.path.display())));
                    }
                    if let Some(parent) = target.parent() {
                        std::fs::create_dir_all(parent).map_err(|error| RpcError::internal(format!("cannot create {}: {error}", parent.display())))?;
                    }
                    std::fs::write(&target, &out.bytes).map_err(|error| RpcError::internal(format!("cannot write {}: {error}", target.display())))?;
                }
                Ok(false)
            }
            Err(error) => {
                let message = format!("The picture was not saved into the project: {}. Save it again when the tools are back.", error.message.trim().trim_end_matches('.'));
                Err(RpcError::new(&error.code, message))
            }
        }
    }

    // ---- records ----

    async fn read(&self, params: ReadParams) -> Result<ReadResult, RpcError> {
        let path = match picture_key(&params.path) {
            Some(key) => PathBuf::from(self.store.get(&key).await?.ok_or_else(|| RpcError::not_found(format!("no picture {key}")))?.path),
            None => PathBuf::from(params.path.trim()),
        };
        // Only this plugin's own files are read out (pictures, previews, sheets).
        let pictures = std::fs::canonicalize(&self.pictures).unwrap_or_else(|_| self.pictures.clone());
        let resolved = std::fs::canonicalize(&path).map_err(|_| RpcError::not_found(format!("{} is not there", path.display())))?;
        if !resolved.starts_with(&pictures) {
            return Err(RpcError::invalid_params("only the pictures this plugin made can be read here"));
        }
        let preview = params.size.as_deref() == Some("preview");
        let extension = resolved.extension().map(|extension| extension.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
        tokio::task::spawn_blocking(move || -> Result<ReadResult, RpcError> {
            if extension == "svg" {
                let bytes = std::fs::read(&resolved).map_err(|error| RpcError::internal(error.to_string()))?;
                return Ok(ReadResult { mime: "image/svg+xml".to_owned(), data: base64::engine::general_purpose::STANDARD.encode(bytes), width: 0, height: 0 });
            }
            if preview {
                let pixels = pixels::load(&resolved).map_err(RpcError::internal)?;
                let (bytes, width, height) = pixels::jpeg(&pixels, 512).map_err(RpcError::internal)?;
                return Ok(ReadResult { mime: "image/jpeg".to_owned(), data: base64::engine::general_purpose::STANDARD.encode(bytes), width, height });
            }
            let bytes = std::fs::read(&resolved).map_err(|error| RpcError::internal(error.to_string()))?;
            let (width, height) = pixels::dimensions(&resolved).unwrap_or((0, 0));
            let mime = match extension.as_str() {
                "jpg" | "jpeg" => "image/jpeg",
                "webp" => "image/webp",
                _ => "image/png",
            };
            Ok(ReadResult { mime: mime.to_owned(), data: base64::engine::general_purpose::STANDARD.encode(bytes), width, height })
        })
        .await
        .map_err(|error| RpcError::internal(error.to_string()))?
    }

    /// Bring an earlier version back as the newest.
    async fn restore(&self, params: GetParams) -> Result<Picture, RpcError> {
        let key = picture_key(&params.key).unwrap_or(params.key.clone());
        let old = self.store.get(&key).await?.ok_or_else(|| RpcError::not_found(format!("no picture {key}")))?;
        let versions = self.store.versions(&key).await?;
        let newest = versions.last().cloned().unwrap_or_else(|| old.clone());
        if newest.key == old.key {
            return Ok(old);
        }
        let new_key = new_id("pic");
        let extension = Path::new(&old.path).extension().map(|extension| extension.to_string_lossy().into_owned()).unwrap_or_else(|| "png".to_owned());
        let path = self.picture_path(&new_key, &extension);
        std::fs::copy(&old.path, &path).map_err(|error| RpcError::internal(format!("the version could not be copied ({error})")))?;
        let picture = Picture {
            key: new_key,
            kind: kinds::RESTORE.to_owned(),
            path: path.to_string_lossy().into_owned(),
            made_ms: now_ms(),
            edit_of: Some(newest.key.clone()),
            kept: false,
            reference: false,
            alt: None,
            saved: Vec::new(),
            ..old.clone()
        };
        self.store.put(&picture).await?;
        self.changed(&picture, "restored");
        Ok(picture)
    }

    async fn reference(&self, params: ReferenceParams) -> Result<Picture, RpcError> {
        let key = picture_key(&params.key).unwrap_or(params.key.clone());
        let mut picture = self.store.get(&key).await?.ok_or_else(|| RpcError::not_found(format!("no picture {key}")))?;
        if picture.project_id.as_deref().is_none_or(|id| id.trim().is_empty()) {
            return Err(RpcError::invalid_params("that picture belongs to no project; save it into one first"));
        }
        picture.reference = params.reference;
        if params.reference {
            picture.kept = true;
        }
        self.store.put(&picture).await?;
        self.changed(&picture, "reference");
        Ok(picture)
    }

    /// A deleted project takes its pictures with it.
    pub async fn project_deleted(&self, project_id: &str) {
        match self.store.retire_project(project_id).await {
            Ok(paths) => {
                for path in paths {
                    let _ = std::fs::remove_file(&path);
                }
            }
            Err(error) => tracing::warn!("image: the pictures of the deleted project {project_id} could not be retired: {}", error.message),
        }
    }
}

/// `pic-…` (also written `picture:pic-…`) as a key; None for anything else.
pub fn picture_key(given: &str) -> Option<String> {
    let given = given.trim().trim_matches(['`', '"', '\'']);
    let key = given.strip_prefix("picture:").unwrap_or(given).trim();
    (key.starts_with("pic-") && key.len() <= 64 && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')).then(|| key.to_owned())
}

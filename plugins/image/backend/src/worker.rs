//! The one thread that owns the picture engine. Jobs reach it through a channel, one at a time and
//! in the order they came, so the picture model is never loaded twice and two jobs never share the
//! graphics processor. While a model is loaded the thread waits for the next job at most the idle
//! time (`idle_release_s`, five minutes by default); when none came, the model is released.
//!
//! A job is stopped from its own side: its token is checked before each picture, and the engine's
//! stopper ends the picture being made at its next step.

use crate::engine::sdcpp::SdCpp;
use crate::engine::{Device, DeviceReader, Engine, Event, Failure, LoadSpec, Pixels, Request, Stopper};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot};
use tokio_util::sync::CancellationToken;

/// What the engine thread reports about one job's pictures.
#[derive(Debug)]
pub enum Report {
    /// The thread took the job (it waited in the queue until now).
    Started,
    /// A stage of picture `index` advanced.
    Stage { index: u32, stage: &'static str, step: u64, of: u64 },
    Preview { index: u32, pixels: Pixels },
    /// Picture `index` is made.
    Made { index: u32, pixels: Pixels },
}

/// The pictures of one job, made one after another with the same model.
pub struct Batch {
    pub load: LoadSpec,
    pub requests: Vec<Request>,
    pub cancel: CancellationToken,
    /// True while the thread works on this job (a stop then reaches the engine).
    pub active: Arc<AtomicBool>,
    pub reports: mpsc::UnboundedSender<Report>,
    pub done: oneshot::Sender<Result<(), Failure>>,
}

enum Msg {
    Generate(Batch),
    Upscale { model: PathBuf, picture: Pixels, cancel: CancellationToken, active: Arc<AtomicBool>, done: oneshot::Sender<Result<Pixels, Failure>> },
}

/// What is known of the engine from the start.
#[derive(Debug, Clone)]
pub struct EngineInfo {
    pub name: String,
    pub backend: String,
}

pub struct Worker {
    sender: Option<Sender<Msg>>,
    /// The engine, or why there is none (in plain words).
    pub engine: Result<EngineInfo, String>,
    stopper: Option<Arc<dyn Stopper>>,
    /// Asked from here, never through the engine's thread: a question must not wait for a job.
    device: Option<DeviceReader>,
    /// A model is in memory (written by the engine's thread).
    loaded: Arc<AtomicBool>,
}

impl Worker {
    /// Open the engine and start its thread; without an engine, every job fails with the reason.
    pub fn start(idle: Duration) -> Worker {
        let engine = match SdCpp::open() {
            Ok(engine) => engine,
            Err(why) => return Worker { sender: None, engine: Err(why), stopper: None, device: None, loaded: Arc::new(AtomicBool::new(false)) },
        };
        let info = EngineInfo { name: engine.name(), backend: engine.backend().to_owned() };
        let stopper = engine.stopper();
        let device = engine.device_reader();
        let loaded = Arc::new(AtomicBool::new(false));
        let (sender, receiver) = channel();
        let flag = loaded.clone();
        let spawned = std::thread::Builder::new().name("image-engine".to_owned()).spawn(move || run(Box::new(engine), receiver, idle, flag));
        match spawned {
            Ok(_) => Worker { sender: Some(sender), engine: Ok(info), stopper: Some(stopper), device: Some(device), loaded },
            Err(error) => Worker { sender: None, engine: Err(format!("the picture engine could not start ({error})")), stopper: None, device: None, loaded },
        }
    }

    fn send(&self, msg: Msg) -> Result<(), Failure> {
        let Some(sender) = &self.sender else {
            return Err(Failure::Other(self.engine.clone().err().unwrap_or_else(|| "the picture engine is not running".to_owned())));
        };
        sender.send(msg).map_err(|_| Failure::Other("the picture engine stopped; restart the app to make pictures again".to_owned()))
    }

    pub fn generate(&self, batch: Batch) -> Result<(), Failure> {
        self.send(Msg::Generate(batch))
    }

    pub async fn upscale(&self, model: PathBuf, picture: Pixels, cancel: CancellationToken, active: Arc<AtomicBool>) -> Result<Pixels, Failure> {
        let (done, wait) = oneshot::channel();
        self.send(Msg::Upscale { model, picture, cancel, active, done })?;
        wait.await.unwrap_or_else(|_| Err(Failure::Other("the picture engine stopped while it worked".to_owned())))
    }

    /// The graphics device as it is now (its free memory changes).
    pub async fn device(&self) -> Option<Device> {
        let reader = self.device.clone()?;
        tokio::task::spawn_blocking(move || reader()).await.ok().flatten()
    }

    /// Whether a picture model is in memory now.
    pub fn loaded(&self) -> bool {
        self.loaded.load(Ordering::SeqCst)
    }

    /// Stop what the engine is making now (the job checks it is the one running).
    pub fn stop_engine(&self) {
        if let Some(stopper) = &self.stopper {
            stopper.stop();
        }
    }
}

fn run(mut engine: Box<dyn Engine>, receiver: Receiver<Msg>, idle: Duration, loaded: Arc<AtomicBool>) {
    loop {
        loaded.store(engine.loaded().is_some(), Ordering::SeqCst);
        let msg = if engine.loaded().is_some() {
            match receiver.recv_timeout(idle) {
                Ok(msg) => msg,
                Err(RecvTimeoutError::Timeout) => {
                    tracing::info!("image: no picture for {} s; the picture model leaves memory", idle.as_secs());
                    engine.release();
                    continue;
                }
                Err(RecvTimeoutError::Disconnected) => return,
            }
        } else {
            match receiver.recv() {
                Ok(msg) => msg,
                Err(_) => return,
            }
        };
        match msg {
            Msg::Generate(batch) => {
                let outcome = generate(engine.as_mut(), &batch);
                batch.active.store(false, Ordering::SeqCst);
                // A staged run keeps nothing worth keeping: its parts were released as it went.
                if batch.load.staged {
                    engine.release();
                }
                let _ = batch.done.send(outcome);
            }
            Msg::Upscale { model, picture, cancel, active, done } => {
                let outcome = if cancel.is_cancelled() {
                    Err(Failure::Stopped)
                } else {
                    active.store(true, Ordering::SeqCst);
                    let outcome = engine.upscale(&model, &picture);
                    active.store(false, Ordering::SeqCst);
                    outcome
                };
                let _ = done.send(outcome);
            }
        }
    }
}

fn generate(engine: &mut dyn Engine, batch: &Batch) -> Result<(), Failure> {
    let _ = batch.reports.send(Report::Started);
    if batch.cancel.is_cancelled() {
        return Err(Failure::Stopped);
    }
    batch.active.store(true, Ordering::SeqCst);
    let _ = batch.reports.send(Report::Stage { index: 0, stage: cc_protocol::contracts::image::stages::LOAD, step: 0, of: 0 });
    engine.load(&batch.load)?;
    for (at, request) in batch.requests.iter().enumerate() {
        let index = at as u32;
        if batch.cancel.is_cancelled() {
            return Err(Failure::Stopped);
        }
        let reports = batch.reports.clone();
        let mut events = |event: Event| {
            let _ = match event {
                Event::Stage { stage, step, of } => reports.send(Report::Stage { index, stage, step, of }),
                Event::Preview(pixels) => reports.send(Report::Preview { index, pixels }),
            };
        };
        let pixels = engine.generate(request, &mut events)?;
        let _ = batch.reports.send(Report::Made { index, pixels });
    }
    Ok(())
}

//! The jobs this process runs, while it runs (a finished job goes to the history stream
//! `image.jobs`; its pictures are records). Each job is a [`watch`] of its state, written by the
//! one task that runs it and read by whoever asks; the list of jobs is kept by one task fed by a
//! channel, so nothing is shared under a lock. Ended jobs are forgotten after the newest
//! [`KEEP_ENDED`].
//!
//! `image.progress` is published as the job goes: every stage change and the end at once, steps and
//! previews at most every [`PROGRESS_EVERY`].

use crate::frame::Frame;
use cc_protocol::contracts::image::{Job, Progress, states, topics};
use cc_protocol::contracts::now_ms;
use cc_protocol::to_value;
use std::collections::{HashMap, VecDeque};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::Duration;
use tokio::sync::{mpsc, oneshot, watch};
use tokio_util::sync::CancellationToken;

const KEEP_ENDED: usize = 64;
const PROGRESS_EVERY: Duration = Duration::from_millis(250);

/// One job: its state, how to stop it, and whether the engine is working on it now.
pub struct Cell {
    pub state: watch::Sender<Job>,
    pub cancel: CancellationToken,
    pub active: Arc<AtomicBool>,
}

impl Cell {
    pub fn now(&self) -> Job {
        self.state.borrow().clone()
    }

    /// The job once it has ended.
    pub async fn ended(&self) -> Job {
        let mut receiver = self.state.subscribe();
        let outcome = receiver.wait_for(|job| states::ended(&job.state)).await.map(|job| job.clone());
        outcome.unwrap_or_else(|_| self.now())
    }
}

enum Msg {
    Insert(String, Arc<Cell>),
    Get(String, oneshot::Sender<Option<Arc<Cell>>>),
    Ended(String),
}

#[derive(Clone)]
pub struct Jobs {
    sender: mpsc::UnboundedSender<Msg>,
}

impl Jobs {
    pub fn start() -> Jobs {
        let (sender, mut receiver) = mpsc::unbounded_channel::<Msg>();
        tokio::spawn(async move {
            let mut cells: HashMap<String, Arc<Cell>> = HashMap::new();
            let mut ended: VecDeque<String> = VecDeque::new();
            while let Some(msg) = receiver.recv().await {
                match msg {
                    Msg::Insert(id, cell) => {
                        cells.insert(id, cell);
                    }
                    Msg::Get(id, reply) => {
                        let _ = reply.send(cells.get(&id).cloned());
                    }
                    Msg::Ended(id) => {
                        ended.push_back(id);
                        while ended.len() > KEEP_ENDED {
                            if let Some(old) = ended.pop_front() {
                                cells.remove(&old);
                            }
                        }
                    }
                }
            }
        });
        Jobs { sender }
    }

    pub fn insert(&self, job: Job) -> Arc<Cell> {
        let id = job.job_id.clone();
        let (state, _) = watch::channel(job);
        let cell = Arc::new(Cell { state, cancel: CancellationToken::new(), active: Arc::new(AtomicBool::new(false)) });
        let _ = self.sender.send(Msg::Insert(id, cell.clone()));
        cell
    }

    pub async fn get(&self, id: &str) -> Option<Arc<Cell>> {
        let (reply, wait) = oneshot::channel();
        self.sender.send(Msg::Get(id.to_owned(), reply)).ok()?;
        wait.await.ok().flatten()
    }

    pub fn ended(&self, id: &str) {
        let _ = self.sender.send(Msg::Ended(id.to_owned()));
    }
}

/// Writes one job's state and publishes its progress, throttled. Shared by reference with the
/// download's and the room's reports (an atomic keeps the last publish time).
pub struct Reporter {
    pub cell: Arc<Cell>,
    frame: Frame,
    last_ms: AtomicU64,
}

impl Reporter {
    pub fn new(cell: Arc<Cell>, frame: Frame) -> Reporter {
        Reporter { cell, frame, last_ms: AtomicU64::new(0) }
    }

    /// Change the job, then publish it (a step or a preview within the same stage only when
    /// [`PROGRESS_EVERY`] has passed, unless `force`).
    pub fn update(&self, index: Option<u32>, force: bool, change: impl FnOnce(&mut Job)) {
        let before = self.cell.state.borrow().stage.clone();
        self.cell.state.send_modify(change);
        let job = self.cell.now();
        let now = now_ms();
        let due = now.saturating_sub(self.last_ms.load(Ordering::Relaxed)) >= PROGRESS_EVERY.as_millis() as u64;
        if !(force || job.stage != before || due) {
            return;
        }
        self.last_ms.store(now, Ordering::Relaxed);
        let preview_path = index.and_then(|index| job.items.iter().find(|item| item.index == index)).and_then(|item| item.preview_path.clone());
        let progress = Progress { job_id: job.job_id.clone(), stage: job.stage.clone(), step: job.step, of: job.of, index, preview_path, note: job.note.clone(), state: job.state.clone() };
        if let Ok(value) = to_value(&progress) {
            self.frame.publish(topics::PROGRESS, value);
        }
    }
}

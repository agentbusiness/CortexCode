//! The one writer of the mockup store. Every change to a mockup (a write, an edit, a restore, an
//! option, an approval, a removal) reads the mockup's current version and makes the next one, so
//! two changes must never build on the same version. They are ordered without a lock: each change
//! is handed over a channel to one task that runs them one after another, in the order they
//! arrived, and the caller is answered over a channel of its own when its change is done.
//!
//! A change must not hand another change to the writer and wait for it: the one task would wait
//! for itself. The queued methods of `Core` therefore only wrap a `*_now` method, and no `*_now`
//! method calls a queued one.

use cc_protocol::RpcError;
use std::future::Future;
use std::pin::Pin;
use tokio::sync::{mpsc, oneshot};

type Work = Pin<Box<dyn Future<Output = ()> + Send>>;
type Job = Box<dyn FnOnce() -> Work + Send>;

pub struct Writer {
    jobs: mpsc::UnboundedSender<Job>,
}

impl Writer {
    /// Start the writer's task. Called inside the runtime.
    pub fn start() -> Self {
        let (jobs, mut queue) = mpsc::unbounded_channel::<Job>();
        tokio::spawn(async move {
            while let Some(job) = queue.recv().await {
                job().await;
            }
        });
        Self { jobs }
    }

    /// Run `work` after every change handed over before it, and answer what it answers.
    pub async fn run<T, F, Fut>(&self, work: F) -> Result<T, RpcError>
    where
        T: Send + 'static,
        F: FnOnce() -> Fut + Send + 'static,
        Fut: Future<Output = Result<T, RpcError>> + Send + 'static,
    {
        let (done, answer) = oneshot::channel::<Result<T, RpcError>>();
        let job: Job = Box::new(move || -> Work {
            Box::pin(async move {
                // The caller may have gone away; the change is made all the same.
                let _ = done.send(work().await);
            })
        });
        self.jobs.send(job).map_err(|_| RpcError::internal("the design store's writer has stopped. Restart the design plugin."))?;
        answer.await.map_err(|_| RpcError::internal("the design store's writer stopped before the change was made. Try again."))?
    }
}

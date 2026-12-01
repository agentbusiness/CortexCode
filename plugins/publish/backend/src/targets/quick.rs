//! A quick link (`quick-link`): a Cloudflare quick tunnel to the running app,
//! `cloudflared tunnel --url http://127.0.0.1:<port>`, for when no share gateway is set up.
//! Cloudflare's terms say quick tunnels are for testing only, and the card says so. The tunnel is
//! a background job of the tools plugin; the deployment keeps the job's id (`job_id`), the link
//! lives while the job runs, Unpublish stops the job, and `publish.list` marks a link whose job
//! ended as taken off line. Anyone with the address sees the app (no access rules: the hosts' data
//! names an invited-people flag only once one is confirmed, `invite_flag`).

use super::{Adapter, Outcome, Run, failure};
use crate::jobs::{Work, read_output, run_job};
use crate::project::App;
use crate::service::Core;
use crate::store::{DeploymentRecord, TargetRecord};
use cc_protocol::contracts::publish::{DnsRecord, Failure, TargetAddParams, needs};
use cc_protocol::contracts::tools::{JobStatus, RunResult};
use cc_protocol::{BoxFuture, RpcError, parse_params};
use serde_json::json;
use std::sync::Arc;
use std::time::Duration;

pub struct QuickLink;

/// How long the tunnel may take to say its address.
const ADDRESS_WAIT: Duration = Duration::from_secs(60);

/// The address cloudflared prints for a quick tunnel.
fn address_in(text: &str) -> Option<String> {
    let pattern = regex::Regex::new(r"https://[a-z0-9-]+\.trycloudflare\.com").ok()?;
    pattern.find(text).map(|found| found.as_str().to_owned())
}

/// Whether a tools job still runs.
pub async fn job_running(core: &Core, job_id: &str) -> bool {
    match core.frame.call("tools.job.status", json!({ "job_id": job_id })).await.and_then(parse_params::<JobStatus>) {
        Ok(status) => status.state == "running",
        Err(error) => crate::frame::absent(&error),
    }
}

async fn stop_job(core: &Core, job_id: &str) {
    if let Err(error) = core.frame.call("tools.job.kill", json!({ "job_id": job_id })).await {
        tracing::debug!("publish: a quick link's job was not stopped: {}", error.message);
    }
}

impl Adapter for QuickLink {
    fn kind(&self) -> &'static str {
        super::QUICK_LINK
    }

    fn prepare<'a>(&'a self, core: &'a Arc<Core>, app: &'a App, target: &'a mut TargetRecord, _add: &'a TargetAddParams) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            target.label = "A quick link, for testing".to_owned();
            match run_job(core, &app.root, "command -v cloudflared", &[], &mut |_: &str| {}).await {
                Ok(_) => {
                    target.ready = true;
                    target.note = None;
                }
                Err(_) => {
                    target.ready = false;
                    target.note = Some("Quick links need Cloudflare's cloudflared on this computer. Install it (brew install cloudflared), then try again.".to_owned());
                }
            }
            Ok(())
        })
    }

    fn steps(&self, _app: &App) -> Vec<(&'static str, &'static str)> {
        vec![("tunnel", "Opening a quick link to the running app")]
    }

    fn publish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            let (host, port) = crate::phone::upstream(&run.core, &run.target.project_id).await.map_err(|error| failure(error, "Run the app, then make the link again."))?;
            let host = if host == "localhost" { "127.0.0.1".to_owned() } else { host };
            let command = format!("exec cloudflared tunnel --no-autoupdate --url http://{host}:{port}");
            work.start("tunnel", Some(format!("cloudflared tunnel --url http://{host}:{port} (a Cloudflare quick tunnel: for testing only)")));
            let params = json!({ "workspace": run.app.root.to_string_lossy(), "command": command, "background": true, "project_id": run.target.project_id });
            let started = run.core.frame.call("tools.run", params).await.and_then(parse_params::<RunResult>).map_err(|error| {
                work.fail_step("tunnel", &error.message);
                failure(format!("The quick link could not start: {}.", error.message.trim_end_matches('.')), "Try again in a moment.")
            })?;
            let Some(job_id) = started.job_id.filter(|job| !job.is_empty()) else {
                work.fail_step("tunnel", "cloudflared ended at once.");
                return Err(failure(format!("cloudflared ended at once: {}", crate::jobs::last_lines(&started.output, 5)), "Check that cloudflared works on this computer, then try again."));
            };
            let begun = std::time::Instant::now();
            let mut seen = String::new();
            let mut consumed: u64 = 0;
            let url = loop {
                tokio::time::sleep(Duration::from_millis(500)).await;
                if let Ok(read) = read_output(&run.core, &job_id, consumed).await {
                    // Whole lines only: a line still being written is read again when it ends.
                    let whole: Vec<&str> = read.data.split_inclusive('\n').filter(|line| line.ends_with('\n')).collect();
                    consumed += whole.len() as u64;
                    for line in &whole {
                        seen.push_str(line);
                    }
                    if let Some(last) = whole.iter().rev().map(|line| crate::jobs::plain(line)).find(|line| !line.trim().is_empty()) {
                        work.line("tunnel", &last);
                    }
                }
                if let Some(url) = address_in(&seen) {
                    break url;
                }
                if !job_running(&run.core, &job_id).await {
                    let tail = crate::jobs::last_lines(&seen, 10);
                    work.fail_step("tunnel", &tail);
                    return Err(failure("cloudflared stopped before it gave an address.", "Read its last lines, then try again."));
                }
                if begun.elapsed() > ADDRESS_WAIT {
                    stop_job(&run.core, &job_id).await;
                    work.fail_step("tunnel", "No address after a minute.");
                    return Err(failure("Cloudflare gave no address within a minute.", "Check the internet connection, then try again."));
                }
            };
            // The link before this one closes: one quick link per project at a time.
            if let Some(old) = run.live.as_ref().and_then(|live| live.job_id.clone()).filter(|old| *old != job_id) {
                stop_job(&run.core, &old).await;
            }
            work.done("tunnel", Some("Open while this computer is on and the app runs. For testing only."));
            Ok(Outcome { url, image: None, job_id: Some(job_id) })
        })
    }

    fn rollback<'a>(&'a self, _run: &'a mut Run, _to: &'a DeploymentRecord, _work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move { Err(failure("A quick link always shows the app as it runs now.", "Make a new link instead.")) })
    }

    fn unpublish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            work.start("stop", Some("Stop the quick tunnel".to_owned()));
            if let Some(job_id) = run.live.as_ref().and_then(|live| live.job_id.clone()) {
                stop_job(&run.core, &job_id).await;
            }
            work.done("stop", None);
            Ok(())
        })
    }

    fn domain<'a>(&'a self, _run: &'a mut Run, _domain: &'a str) -> BoxFuture<'a, Result<Vec<DnsRecord>, RpcError>> {
        Box::pin(async move { Err(RpcError::invalid_params("A quick link keeps Cloudflare's address. Publish on your own server to use your domain.")) })
    }
}

/// What a quick-link target needs when not ready (cloudflared).
pub fn needs_of(target: &TargetRecord) -> Option<&'static str> {
    if target.ready { None } else { Some(needs::CLI) }
}

//! The share gateway (`docs/BUILDER-PLAN.md` 8.5): "Share a link". An address for one person,
//! `https://<site>.<gateway domain>`, with nothing to sign up for. The mesh plugin carries it
//! (`mesh.site.publish`, `mesh.site.unpublish`): a static build's files are kept at the gateway
//! by content (only the files it lacks travel, so it stays up while this computer sleeps); a
//! server app is reached back over the mesh on its running preview's port.
//!
//! Who may see it is checked at the gateway by the publish gate's rules and formats: the password's
//! Argon2 hash, the site's key that signs invitation links, the links taken back. A change of who
//! may see it publishes again (the files the gateway has come back as kept).
//!
//! When no gateway is set up for this app (the mesh plugin's `[config] gateway` is empty), the
//! target is not ready and says so; the card offers a quick link instead (`quick.rs`).

use super::{Adapter, Outcome, Run, failure};
use crate::jobs::Work;
use crate::project::App;
use crate::service::Core;
use crate::store::{DeploymentRecord, TargetRecord};
use cc_protocol::contracts::mesh::{SiteAccess, SiteParams, SitePublishParams, SiteResult};
use cc_protocol::contracts::publish::{DnsRecord, Failure, TargetAddParams, access};
use cc_protocol::{BoxFuture, RpcError, codes, parse_params, to_value};
use serde_json::{Value, json};
use std::sync::Arc;

pub struct Gateway;

/// What the card says when no gateway is set up; it offers the quick link beside it.
pub const NO_GATEWAY: &str = "Sharing links need a gateway. Use a quick link instead?";

/// Whether a share gateway is set up for this app (`mesh.status` `gateway`); None: the mesh does
/// not say (not running, or a mesh from before the flag).
async fn gateway_set_up(core: &Core) -> Option<bool> {
    let status = core.frame.call("mesh.status", json!({})).await.ok()?;
    status.get("gateway").and_then(Value::as_bool)
}

/// Who may see the site, in the gateway's form (never the password itself).
fn site_access(run: &Run) -> SiteAccess {
    SiteAccess {
        mode: run.access_mode.clone(),
        password_hash: if run.access_mode == access::PASSWORD { run.password_hash.clone() } else { None },
        key: Some(run.key.clone()).filter(|key| !key.is_empty()),
        revoked: run.revoked.clone(),
    }
}

/// Put the site on the gateway: a kept build's folder, or the running app's port here.
async fn put(run: &Run, work: &mut Work, step: &str, dir: Option<String>) -> Result<SiteResult, Failure> {
    let port = if dir.is_none() {
        let (_, port) = crate::phone::upstream(&run.core, &run.target.project_id).await.map_err(|error| {
            work.fail_step(step, &error);
            failure(error, "Run the app, then share it again.")
        })?;
        Some(port)
    } else {
        None
    };
    let params = SitePublishParams { gateway: String::new(), site: run.target.site.clone(), dir, port, access: site_access(run) };
    let value = to_value(&params).map_err(|error| failure(error.message, "Try again."))?;
    let answer = run.core.frame.call("mesh.site.publish", value).await;
    let error = match answer.and_then(parse_params::<SiteResult>) {
        Ok(result) => return Ok(result),
        Err(error) => error,
    };
    let unset = error.code == codes::UNAVAILABLE && gateway_set_up(&run.core).await == Some(false);
    match error {
        _ if unset => {
            work.fail_step(step, NO_GATEWAY);
            Err(failure("Sharing links need a gateway, and none is set up for this app.", "Use a quick link for testing, or publish on your own server."))
        }
        error => {
            let text = error.message.trim().trim_end_matches('.').to_owned();
            work.fail_step(step, &text);
            Err(failure(format!("The gateway did not take the site: {text}."), "Check that this computer is online, then share it again."))
        }
    }
}

/// The step's last line: what travelled and what the gateway had already.
fn said(result: &SiteResult) -> String {
    match (result.sent, result.kept) {
        (0, 0) => "The gateway reaches the app on this computer.".to_owned(),
        (sent, 0) => format!("{sent} file{} sent.", if sent == 1 { "" } else { "s" }),
        (0, kept) => format!("Nothing changed: {kept} file{} kept.", if kept == 1 { "" } else { "s" }),
        (sent, kept) => format!("{kept} file{} kept, {sent} sent.", if kept == 1 { "" } else { "s" }),
    }
}

impl Adapter for Gateway {
    fn kind(&self) -> &'static str {
        "gateway"
    }

    /// Asks the mesh to publish nothing (no folder, no port): with a gateway set up it refuses
    /// the empty site and changes nothing; without one it says no gateway is set up.
    fn prepare<'a>(&'a self, core: &'a Arc<Core>, _app: &'a App, target: &'a mut TargetRecord, _add: &'a TargetAddParams) -> BoxFuture<'a, Result<(), RpcError>> {
        Box::pin(async move {
            target.label = "A link to share".to_owned();
            if gateway_set_up(core).await == Some(false) {
                target.ready = false;
                target.note = Some(NO_GATEWAY.to_owned());
                return Ok(());
            }
            let probe = SitePublishParams { gateway: String::new(), site: target.site.clone(), dir: None, port: None, access: SiteAccess { mode: access::ANYONE.to_owned(), ..SiteAccess::default() } };
            match core.frame.call("mesh.site.publish", to_value(&probe)?).await {
                Err(error) if error.code == codes::INVALID_PARAMS => {
                    target.ready = true;
                    target.note = None;
                }
                Err(error) if crate::frame::absent(&error) && error.code != codes::UNAVAILABLE => {
                    target.ready = false;
                    target.note = Some("Sharing links come with the mesh, which is not running in this app.".to_owned());
                }
                Err(error) if error.code == codes::UNAVAILABLE => {
                    target.ready = false;
                    target.note = Some(format!("The gateway does not answer now ({}). Try again in a minute.", error.message.trim().trim_end_matches('.')));
                }
                // Anything else (an answer for an empty site would be a mesh that changed): usable.
                _ => {
                    target.ready = true;
                    target.note = None;
                }
            }
            Ok(())
        })
    }

    fn steps(&self, app: &App) -> Vec<(&'static str, &'static str)> {
        if app.is_static() { vec![("upload", "Sending the site to the gateway")] } else { vec![("upload", "Opening the running app through the gateway")] }
    }

    fn publish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            if run.access_mode == access::MESH {
                return Err(failure("A shared link cannot be kept to your mesh.", "Choose anyone, a password or invited people."));
            }
            let dir = if run.app.is_static() {
                let Some(output) = run.output.clone() else { return Err(failure("There is no built site to send.", "Publish again: the build runs first.")) };
                work.start("upload", Some("Send the files the gateway does not have yet".to_owned()));
                Some(output.to_string_lossy().into_owned())
            } else {
                work.start("upload", Some("The gateway reaches the running app on this computer over the mesh; it answers while this computer is on".to_owned()));
                None
            };
            let result = put(run, work, "upload", dir).await?;
            work.done("upload", Some(said(&result).as_str()));
            Ok(Outcome { url: result.url.trim_end_matches('/').to_owned(), image: None, job_id: None })
        })
    }

    fn rollback<'a>(&'a self, run: &'a mut Run, to: &'a DeploymentRecord, work: &'a mut Work) -> BoxFuture<'a, Result<Outcome, Failure>> {
        Box::pin(async move {
            work.start("upload", Some(format!("Send version {} again (the gateway keeps the files it has)", to.version)));
            let dir = to.build.clone().filter(|dir| std::path::Path::new(dir).is_dir());
            if run.app.is_static() && dir.is_none() {
                work.fail_step("upload", "That version's build is no longer kept on this computer.");
                return Err(failure("That version's build is no longer kept.", "Publish again to make a new version."));
            }
            let result = put(run, work, "upload", dir).await?;
            work.done("upload", Some(said(&result).as_str()));
            work.skip("switch", "The gateway serves it at once.");
            Ok(Outcome { url: result.url.trim_end_matches('/').to_owned(), image: None, job_id: None })
        })
    }

    fn unpublish<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            work.start("stop", Some("Take the site off the gateway".to_owned()));
            let params = SiteParams { gateway: String::new(), site: run.target.site.clone() };
            let value = to_value(&params).map_err(|error| failure(error.message, "Try again."))?;
            match run.core.frame.call("mesh.site.unpublish", value).await {
                Ok(_) => {}
                Err(error) => {
                    let text = error.message.trim().trim_end_matches('.').to_owned();
                    work.fail_step("stop", &text);
                    return Err(failure(format!("The gateway did not take the site off: {text}."), "Check that this computer is online, then try again."));
                }
            }
            work.done("stop", None);
            Ok(())
        })
    }

    /// Who may see it changed: the same version published again with the new rules.
    fn apply_access<'a>(&'a self, run: &'a mut Run, work: &'a mut Work) -> BoxFuture<'a, Result<(), Failure>> {
        Box::pin(async move {
            if run.access_mode == access::MESH {
                return Err(failure("A shared link cannot be kept to your mesh.", "Choose anyone, a password or invited people."));
            }
            let Some(live) = run.live.clone() else { return Err(failure("The site is not live.", "Publish it first.")) };
            work.start("access", Some("Tell the gateway who may see the site".to_owned()));
            let dir = live.build.clone().filter(|dir| std::path::Path::new(dir).is_dir());
            if run.app.is_static() && dir.is_none() {
                work.fail_step("access", "The live version's build is no longer kept on this computer.");
                return Err(failure("The live version's build is no longer kept.", "Publish again, then change who may see it."));
            }
            let result = put(run, work, "access", dir).await?;
            work.done("access", Some(said(&result).as_str()));
            Ok(())
        })
    }

    fn domain<'a>(&'a self, _run: &'a mut Run, _domain: &'a str) -> BoxFuture<'a, Result<Vec<DnsRecord>, RpcError>> {
        Box::pin(async move { Err(RpcError::invalid_params("A shared link keeps the gateway's address. Publish on your own server to use your domain.")) })
    }
}

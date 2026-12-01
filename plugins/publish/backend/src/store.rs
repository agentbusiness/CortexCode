//! The publish records (`docs/GRAPH-MODEL.md`, "Publish"), all in the memory plugin's graph,
//! WORKSPACE layer of the main project:
//!
//! ```text
//! (:Target {key, project_id, kind, label, site, host, user, arch, ready, note, consent,
//!     remote_id, account, repo, added_ms})-[:OF]->(:Project)
//! (:Deployment {key: target key#version, project_id, target_key, kind, site, version, url,
//!     access_mode, status*, image, host, build, job_id, warnings (list), made_ms})-[:OF]->(:Project)
//!     -[:ON]->(:Target)
//! (:Invite {key: uuid, project_id, target_key, name, until_ms, revoked, made_ms})-[:FOR]->(:Deployment)
//! (:Domain {key: target key/name, project_id, target_key, name, verified, records (list),
//!     made_ms})-[:FOR]->(:Deployment)
//! (:NodeSite {key: site, site, version, image, url, access_mode, status*, made_ms})-[:ON]->(:Machine)
//!     a site this computer runs as the person's server node (`targets/node.rs`)
//! stream `publish.events`   {job_id, project_id, target_id, deployment_id, at_ms, kind, step,
//!     state, text} (90 days)
//! ```
//!
//! - `Target`: one place a project goes live. Its key is `<project_id>/<kind>`, or
//!   `<project_id>/server/<host>` for a server. `site` is the site's short name on every host
//!   (`<project slug>-<4 hex>`); `remote_id` the host's own id of it (a Netlify site id, a Render
//!   service id, a panel's application id); `account` the host account (Cloudflare); `repo` the
//!   GitHub repository (`owner/name`); `arch` a server's (`amd64`, `arm64`).
//! - `Deployment`: one publish. `status` is temporal: `publishing`, `live`, `previous`, `failed`,
//!   `unpublished`. `build` names the kept build folder (`<home>/publish/builds/<site>/v<n>`, bytes)
//!   a static roll back uploads again; `image` the image a server keeps for its roll back; `host`
//!   the server it runs on (the Caddyfile is written from every live deployment of a host);
//!   `job_id` the tools plugin's job that keeps a quick link's tunnel open (`quick-link`).
//! - `NodeSite`: kept only on a server node (CortexCode without a window on a server, `node/`):
//!   one site it runs for a member's publish (`publish.node.*`), at its live `version`; `image` the
//!   version's image when it is an app (none: a static folder). `status` is temporal: `live`,
//!   `unpublished`. The node's Caddyfile is written whole from these.
//! - `Invite`: one person's signed link, until `until_ms`; taking it back sets `revoked` (the gate's
//!   list of taken-back links is written again from these).
//! - `Domain`: the person's own domain for the site; `records` the DNS records shown, each
//!   `TYPE<tab>name<tab>value`.
//!
//! Secrets are not records: tokens, a site's key and its password's hash are in the Keychain
//! (`secrets.rs`). A thing that is gone is retired, never deleted; reads skip retired nodes.

use crate::graph::{self, Graph, edge, gref, node};
use cc_protocol::RpcError;
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::publish::{DnsRecord, EVENTS_STREAM};
use serde_json::{Map, Value, json};
use std::sync::Arc;

pub const TARGET: &str = "Target";
pub const DEPLOYMENT: &str = "Deployment";
pub const INVITE: &str = "Invite";
pub const DOMAIN: &str = "Domain";
pub const NODE_SITE: &str = "NodeSite";

/// How long the publish events are kept.
const EVENTS_RETENTION_DAYS: u32 = 90;

#[derive(Debug, Clone, Default)]
pub struct TargetRecord {
    pub key: String,
    pub project_id: String,
    pub kind: String,
    pub label: String,
    pub site: String,
    pub host: Option<String>,
    pub user: Option<String>,
    pub arch: Option<String>,
    pub ready: bool,
    pub note: Option<String>,
    pub consent: Option<String>,
    pub remote_id: Option<String>,
    pub account: Option<String>,
    pub repo: Option<String>,
    pub added_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub struct DeploymentRecord {
    pub key: String,
    pub project_id: String,
    pub target_key: String,
    pub kind: String,
    pub site: String,
    pub version: u32,
    pub url: String,
    pub access_mode: String,
    pub status: String,
    pub image: Option<String>,
    pub host: Option<String>,
    pub build: Option<String>,
    /// The tools job that keeps a quick link open.
    pub job_id: Option<String>,
    pub warnings: Vec<String>,
    pub made_ms: u64,
}

/// A site this computer runs as a server node.
#[derive(Debug, Clone, Default)]
pub struct NodeSiteRecord {
    pub site: String,
    pub version: u32,
    pub image: Option<String>,
    pub url: String,
    pub access_mode: String,
    pub status: String,
    pub made_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub struct InviteRecord {
    pub key: String,
    pub project_id: String,
    pub target_key: String,
    pub deployment_key: String,
    pub name: String,
    pub until_ms: u64,
    pub revoked: bool,
    pub made_ms: u64,
}

#[derive(Debug, Clone, Default)]
pub struct DomainRecord {
    pub key: String,
    pub project_id: String,
    pub target_key: String,
    pub deployment_key: String,
    pub name: String,
    pub verified: bool,
    pub records: Vec<DnsRecord>,
    pub made_ms: u64,
}

pub fn deployment_key(target_key: &str, version: u32) -> String {
    format!("{target_key}#{version}")
}

pub fn domain_key(target_key: &str, name: &str) -> String {
    format!("{target_key}/{name}")
}

fn texts(props: &Map<String, Value>, name: &str) -> Vec<String> {
    props.get(name).and_then(Value::as_array).map(|items| items.iter().filter_map(Value::as_str).map(str::to_owned).collect()).unwrap_or_default()
}

fn target_of(props: &Map<String, Value>) -> TargetRecord {
    TargetRecord {
        key: graph::text(props, "key"),
        project_id: graph::text(props, "project_id"),
        kind: graph::text(props, "kind"),
        label: graph::text(props, "label"),
        site: graph::text(props, "site"),
        host: graph::opt_text(props, "host"),
        user: graph::opt_text(props, "user"),
        arch: graph::opt_text(props, "arch"),
        ready: graph::flag(props, "ready"),
        note: graph::opt_text(props, "note"),
        consent: graph::opt_text(props, "consent"),
        remote_id: graph::opt_text(props, "remote_id"),
        account: graph::opt_text(props, "account"),
        repo: graph::opt_text(props, "repo"),
        added_ms: graph::number(props, "added_ms"),
    }
}

fn deployment_of(props: &Map<String, Value>) -> DeploymentRecord {
    DeploymentRecord {
        key: graph::text(props, "key"),
        project_id: graph::text(props, "project_id"),
        target_key: graph::text(props, "target_key"),
        kind: graph::text(props, "kind"),
        site: graph::text(props, "site"),
        version: graph::number(props, "version") as u32,
        url: graph::text(props, "url"),
        access_mode: graph::opt_text(props, "access_mode").unwrap_or_else(|| "anyone".to_owned()),
        status: graph::text(props, "status"),
        image: graph::opt_text(props, "image"),
        host: graph::opt_text(props, "host"),
        build: graph::opt_text(props, "build"),
        job_id: graph::opt_text(props, "job_id"),
        warnings: texts(props, "warnings"),
        made_ms: graph::number(props, "made_ms"),
    }
}

fn invite_of(props: &Map<String, Value>) -> InviteRecord {
    InviteRecord {
        key: graph::text(props, "key"),
        project_id: graph::text(props, "project_id"),
        target_key: graph::text(props, "target_key"),
        deployment_key: graph::text(props, "deployment_key"),
        name: graph::text(props, "name"),
        until_ms: graph::number(props, "until_ms"),
        revoked: graph::flag(props, "revoked"),
        made_ms: graph::number(props, "made_ms"),
    }
}

fn record_of_line(line: &str) -> Option<DnsRecord> {
    let mut parts = line.splitn(3, '\t');
    Some(DnsRecord { record_type: parts.next()?.to_owned(), name: parts.next()?.to_owned(), value: parts.next()?.to_owned() })
}

fn domain_of(props: &Map<String, Value>) -> DomainRecord {
    DomainRecord {
        key: graph::text(props, "key"),
        project_id: graph::text(props, "project_id"),
        target_key: graph::text(props, "target_key"),
        deployment_key: graph::text(props, "deployment_key"),
        name: graph::text(props, "name"),
        verified: graph::flag(props, "verified"),
        records: texts(props, "records").iter().filter_map(|line| record_of_line(line)).collect(),
        made_ms: graph::number(props, "made_ms"),
    }
}

pub struct Store {
    graph: Arc<Graph>,
}

impl Store {
    pub fn new(graph: Arc<Graph>) -> Self {
        Self { graph }
    }

    /// Every node of `label` that is not retired and whose `field` is `value`.
    async fn nodes(&self, label: &str, field: &str, value: &str, temporal: &[&str]) -> Result<Vec<Map<String, Value>>, RpcError> {
        let extra: String = temporal.iter().map(|name| format!(", n.{name}")).collect();
        let rows = self.graph.query(&format!("MATCH (n:{label}) WHERE n.{field} = $value AND n.ended_ms IS NULL RETURN n{extra}"), json!({ "value": value })).await?;
        Ok(rows.iter().map(|row| graph::row_props(row, temporal)).collect())
    }

    // ---- targets ----

    pub async fn targets(&self, project_id: &str) -> Result<Vec<TargetRecord>, RpcError> {
        let mut targets: Vec<TargetRecord> = self.nodes(TARGET, "project_id", project_id, &[]).await?.iter().map(target_of).filter(|t| !t.key.is_empty()).collect();
        targets.sort_by(|a, b| a.added_ms.cmp(&b.added_ms).then_with(|| a.key.cmp(&b.key)));
        Ok(targets)
    }

    pub async fn target(&self, key: &str) -> Result<Option<TargetRecord>, RpcError> {
        Ok(self.nodes(TARGET, "key", key, &[]).await?.first().map(target_of))
    }

    pub async fn put_target(&self, target: &TargetRecord) -> Result<(), RpcError> {
        let props = json!({
            "project_id": target.project_id,
            "kind": target.kind,
            "label": target.label,
            "site": target.site,
            "host": graph::or_null(&target.host),
            "user": graph::or_null(&target.user),
            "arch": graph::or_null(&target.arch),
            "ready": target.ready,
            "note": graph::or_null(&target.note),
            "consent": graph::or_null(&target.consent),
            "remote_id": graph::or_null(&target.remote_id),
            "account": graph::or_null(&target.account),
            "repo": graph::or_null(&target.repo),
            "added_ms": target.added_ms,
        });
        let edges = vec![edge(gref(TARGET, &target.key), "OF", gref("Project", &target.project_id))];
        self.graph.put(vec![node(TARGET, &target.key, props, json!({}))], edges).await
    }

    pub async fn retire_target(&self, key: &str) -> Result<(), RpcError> {
        self.graph.retire(vec![gref(TARGET, key)], "removed").await
    }

    // ---- deployments ----

    pub async fn deployments(&self, project_id: &str) -> Result<Vec<DeploymentRecord>, RpcError> {
        let mut deployments: Vec<DeploymentRecord> = self.nodes(DEPLOYMENT, "project_id", project_id, &["status"]).await?.iter().map(deployment_of).filter(|d| !d.key.is_empty()).collect();
        deployments.sort_by(|a, b| b.made_ms.cmp(&a.made_ms).then_with(|| b.version.cmp(&a.version)));
        Ok(deployments)
    }

    pub async fn deployments_of(&self, target_key: &str) -> Result<Vec<DeploymentRecord>, RpcError> {
        let mut deployments: Vec<DeploymentRecord> = self.nodes(DEPLOYMENT, "target_key", target_key, &["status"]).await?.iter().map(deployment_of).filter(|d| !d.key.is_empty()).collect();
        deployments.sort_by(|a, b| b.version.cmp(&a.version));
        Ok(deployments)
    }

    pub async fn deployment(&self, key: &str) -> Result<Option<DeploymentRecord>, RpcError> {
        Ok(self.nodes(DEPLOYMENT, "key", key, &["status"]).await?.first().map(deployment_of))
    }

    /// The live deployments on one server (every project's): what its Caddyfile serves.
    pub async fn live_on_host(&self, host: &str) -> Result<Vec<DeploymentRecord>, RpcError> {
        Ok(self.nodes(DEPLOYMENT, "host", host, &["status"]).await?.iter().map(deployment_of).filter(|d| d.status == "live").collect())
    }

    /// Every deployment that was publishing when this plugin last ran.
    pub async fn publishing(&self) -> Result<Vec<DeploymentRecord>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (n:{DEPLOYMENT}) WHERE n.ended_ms IS NULL RETURN n, n.status"), json!({})).await?;
        Ok(rows.iter().map(|row| deployment_of(&graph::row_props(row, &["status"]))).filter(|d| d.status == "publishing").collect())
    }

    pub async fn put_deployment(&self, d: &DeploymentRecord) -> Result<(), RpcError> {
        let props = json!({
            "project_id": d.project_id,
            "target_key": d.target_key,
            "kind": d.kind,
            "site": d.site,
            "version": d.version,
            "url": d.url,
            "access_mode": d.access_mode,
            "image": graph::or_null(&d.image),
            "host": graph::or_null(&d.host),
            "build": graph::or_null(&d.build),
            "job_id": graph::or_null(&d.job_id),
            "warnings": d.warnings,
            "made_ms": d.made_ms,
        });
        let this = gref(DEPLOYMENT, &d.key);
        let edges = vec![edge(this.clone(), "OF", gref("Project", &d.project_id)), edge(this, "ON", gref(TARGET, &d.target_key))];
        self.graph.put(vec![node(DEPLOYMENT, &d.key, props, json!({ "status": d.status }))], edges).await
    }

    /// Only a deployment's status (a temporal value: its history is kept).
    pub async fn set_status(&self, d: &DeploymentRecord, status: &str) -> Result<(), RpcError> {
        let mut changed = d.clone();
        changed.status = status.to_owned();
        self.put_deployment(&changed).await
    }

    // ---- a server node's own sites ----

    /// The sites this computer runs as a node (live and taken off).
    pub async fn node_sites(&self) -> Result<Vec<NodeSiteRecord>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (n:{NODE_SITE}) WHERE n.ended_ms IS NULL RETURN n, n.status"), json!({})).await?;
        Ok(rows
            .iter()
            .map(|row| graph::row_props(row, &["status"]))
            .map(|props| NodeSiteRecord {
                site: graph::text(&props, "site"),
                version: graph::number(&props, "version") as u32,
                image: graph::opt_text(&props, "image"),
                url: graph::text(&props, "url"),
                access_mode: graph::opt_text(&props, "access_mode").unwrap_or_else(|| "anyone".to_owned()),
                status: graph::text(&props, "status"),
                made_ms: graph::number(&props, "made_ms"),
            })
            .filter(|site| !site.site.is_empty())
            .collect())
    }

    pub async fn put_node_site(&self, site: &NodeSiteRecord) -> Result<(), RpcError> {
        let machine = self.graph.machine().await?;
        let props = json!({
            "site": site.site,
            "version": site.version,
            "image": graph::or_null(&site.image),
            "url": site.url,
            "access_mode": site.access_mode,
            "made_ms": site.made_ms,
        });
        let edges = vec![edge(gref(NODE_SITE, &site.site), "ON", machine)];
        self.graph.put(vec![node(NODE_SITE, &site.site, props, json!({ "status": site.status }))], edges).await
    }

    // ---- invitations ----

    pub async fn invites(&self, target_key: &str) -> Result<Vec<InviteRecord>, RpcError> {
        let mut invites: Vec<InviteRecord> = self.nodes(INVITE, "target_key", target_key, &[]).await?.iter().map(invite_of).filter(|i| !i.key.is_empty()).collect();
        invites.sort_by(|a, b| b.made_ms.cmp(&a.made_ms));
        Ok(invites)
    }

    pub async fn invite(&self, key: &str) -> Result<Option<InviteRecord>, RpcError> {
        Ok(self.nodes(INVITE, "key", key, &[]).await?.first().map(invite_of))
    }

    pub async fn put_invite(&self, invite: &InviteRecord) -> Result<(), RpcError> {
        let props = json!({
            "project_id": invite.project_id,
            "target_key": invite.target_key,
            "deployment_key": invite.deployment_key,
            "name": invite.name,
            "until_ms": invite.until_ms,
            "revoked": invite.revoked,
            "made_ms": invite.made_ms,
        });
        let edges = vec![edge(gref(INVITE, &invite.key), "FOR", gref(DEPLOYMENT, &invite.deployment_key))];
        self.graph.put(vec![node(INVITE, &invite.key, props, json!({}))], edges).await
    }

    // ---- domains ----

    pub async fn domains(&self, target_key: &str) -> Result<Vec<DomainRecord>, RpcError> {
        let mut domains: Vec<DomainRecord> = self.nodes(DOMAIN, "target_key", target_key, &[]).await?.iter().map(domain_of).filter(|d| !d.key.is_empty()).collect();
        domains.sort_by(|a, b| a.made_ms.cmp(&b.made_ms));
        Ok(domains)
    }

    pub async fn domain(&self, key: &str) -> Result<Option<DomainRecord>, RpcError> {
        Ok(self.nodes(DOMAIN, "key", key, &[]).await?.first().map(domain_of))
    }

    pub async fn put_domain(&self, domain: &DomainRecord) -> Result<(), RpcError> {
        let records: Vec<String> = domain.records.iter().map(|r| format!("{}\t{}\t{}", r.record_type, r.name, r.value)).collect();
        let props = json!({
            "project_id": domain.project_id,
            "target_key": domain.target_key,
            "deployment_key": domain.deployment_key,
            "name": domain.name,
            "verified": domain.verified,
            "records": records,
            "made_ms": domain.made_ms,
        });
        let edges = vec![edge(gref(DOMAIN, &domain.key), "FOR", gref(DEPLOYMENT, &domain.deployment_key))];
        self.graph.put(vec![node(DOMAIN, &domain.key, props, json!({}))], edges).await
    }

    // ---- a project deleted ----

    /// Retire everything of a deleted project.
    pub async fn retire_project(&self, project_id: &str) -> Result<(), RpcError> {
        let mut refs = Vec::new();
        for label in [TARGET, DEPLOYMENT, INVITE, DOMAIN] {
            let rows = self.graph.query(&format!("MATCH (n:{label}) WHERE n.project_id = $project AND n.ended_ms IS NULL RETURN n.key"), json!({ "project": project_id })).await?;
            refs.extend(rows.iter().filter_map(|row| row.first().and_then(Value::as_str)).map(|key| gref(label, key)));
        }
        self.graph.retire(refs, "project deleted").await
    }

    // ---- the stream ----

    #[allow(clippy::too_many_arguments)]
    pub async fn event(&self, job_id: &str, project_id: &str, target_id: &str, deployment_id: Option<&str>, kind: &str, step: &str, state: &str, text: &str) -> Result<(), RpcError> {
        let record = json!({
            "job_id": job_id,
            "project_id": project_id,
            "target_id": target_id,
            "deployment_id": deployment_id,
            "at_ms": now_ms(),
            "kind": kind,
            "step": step,
            "state": state,
            "text": text,
        });
        self.graph.append(EVENTS_STREAM, vec![record], EVENTS_RETENTION_DAYS).await
    }
}

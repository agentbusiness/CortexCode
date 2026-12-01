//! `publish@1`: the project's app on a phone, on the person's own account, on a server, on a
//! domain (`docs/BUILDER-PLAN.md` section 8).
//!
//! - A **target** is one place a project can go live: the person's own server over SSH, a static
//!   host (Cloudflare, GitHub Pages, Netlify, Vercel), a host's command-line tool (Fly.io, Render,
//!   Railway) or a self-hosted panel (Coolify, Dokploy). The list a project is shown is narrowed by
//!   what the app is: the starter's `meta.hosts` when the project came from one, else what its
//!   files say (a static build, or a server). Later kinds slot in under the same shape:
//!   [`kinds::MESH_NODE`] (a server that is a member of the mesh) and [`kinds::GATEWAY`] (the
//!   share gateway).
//! - A **deployment** is one publish of a project to a target: a version number, the address it
//!   answers on, who may see it, and its state. The one that answers now is `live`; the ones
//!   before it stay as `previous`, and Roll back makes one of them live again.
//! - **Publishing is the person's action.** The model runs the check ([`methods::CHECK_RUN`]) and
//!   fixes what it finds; it never publishes, rolls back or unpublishes.
//! - **Secrets** (provider tokens, the key that signs invitations and cookies, the hash of a
//!   site's password) live in the Keychain (macOS) or the Secret Service (Linux); a token reaches a
//!   host's tool through a lookup its command makes when it runs, never through a file.
//! - **Long work** ([`methods::RUN`], [`methods::ROLLBACK_RUN`], [`methods::UNPUBLISH_RUN`])
//!   answers at once with a [`PublishJob`] whose `steps` are the items, each in plain words with
//!   the command it runs on a remote machine; progress comes as [`topics::CHANGED`] and is read
//!   back with [`methods::JOB_GET`].
//!
//! JSON is snake_case, ids are strings, times are `*_ms` (Unix milliseconds).

use serde::{Deserialize, Serialize};

pub const CONTRACT: &str = "publish@1";

/// The stream of what happened in each publish: one record per step's change and per job's end,
/// `{job_id, project_id, target_id, deployment_id, at_ms, kind, step, state, text}`.
pub const EVENTS_STREAM: &str = "publish.events";

pub mod methods {
    /// [`super::TargetsListParams`] -> [`super::TargetsListResult`]: the targets this project can
    /// use, those added first, then the kinds that fit what the app is.
    pub const TARGETS_LIST: &str = "publish.targets.list";
    /// [`super::TargetAddParams`] -> [`super::TargetAddResult`]: add a target to the project (a
    /// token goes to the Keychain; a server is reached over SSH and looked at once).
    pub const TARGET_ADD: &str = "publish.target.add";
    /// [`super::TargetRemoveParams`] -> `{}`: forget a target (its deployments stay as records).
    pub const TARGET_REMOVE: &str = "publish.target.remove";
    /// [`super::CheckRunParams`] -> [`super::CheckResult`]: the check before publishing, all on
    /// this computer, in plain words; only what is critical blocks.
    pub const CHECK_RUN: &str = "publish.check.run";
    /// [`super::RunParams`] -> [`super::PublishJob`]: check, build, upload, switch, check the live
    /// address. Answers at once; the job goes on.
    pub const RUN: &str = "publish.run";
    /// [`super::JobGetParams`] -> [`super::PublishJob`]: a publish, a roll back or an unpublish as
    /// it goes (jobs of this run of the plugin).
    pub const JOB_GET: &str = "publish.job.get";
    /// [`super::ListParams`] -> [`super::ListResult`]: the project's deployments, newest first.
    pub const LIST: &str = "publish.list";
    /// [`super::DeploymentParams`] -> [`super::PublishJob`]: make an earlier deployment live again.
    pub const ROLLBACK_RUN: &str = "publish.rollback.run";
    /// [`super::DeploymentParams`] -> [`super::PublishJob`]: take the site off line.
    pub const UNPUBLISH_RUN: &str = "publish.unpublish.run";
    /// [`super::AccessSetParams`] -> [`super::AccessSetResult`]: who may see the site; for an
    /// invitation, its link.
    pub const ACCESS_SET: &str = "publish.access.set";
    /// [`super::InviteRevokeParams`] -> `{}`: take an invitation back (its link stops working).
    pub const INVITE_REVOKE: &str = "publish.invite.revoke";
    /// [`super::DomainAddParams`] -> [`super::DomainAddResult`]: the records to add at the domain's
    /// provider.
    pub const DOMAIN_ADD: &str = "publish.domain.add";
    /// [`super::DomainParams`] -> [`super::DomainCheckResult`]: whether the domain points at the
    /// site yet, and whether it answers securely.
    pub const DOMAIN_CHECK_RUN: &str = "publish.domain.check.run";
    /// [`super::DomainSetupParams`] -> [`super::DomainCheckResult`]: add the records for the person
    /// through Cloudflare's interface, when the domain's nameservers are Cloudflare's.
    pub const DOMAIN_SETUP_RUN: &str = "publish.domain.setup.run";
    /// [`super::PhoneParams`] -> [`super::PhoneResult`]: the running preview served on the local
    /// network with a secret path, and its QR code. Call again while the phone panel is open (every
    /// 10 seconds): it stops 30 seconds after the last call.
    pub const PHONE: &str = "publish.phone";
    /// [`super::PhoneParams`] -> `{}`: stop serving the preview on the local network now.
    pub const PHONE_STOP: &str = "publish.phone.stop";
    /// `{}` -> the plugin's own skills, as `skills@1`'s `Description`.
    pub const SKILLS: &str = "publish.skills";
    /// `{name}` -> `{name, text}`: one of the plugin's skills (`skill://publish/<name>`).
    pub const SKILL: &str = "publish.skill";
}

pub mod topics {
    /// [`super::Changed`]: a target, a job, a deployment, a domain or the phone link changed.
    pub const CHANGED: &str = "publish.changed";
}

/// A target's `kind`.
pub mod kinds {
    /// The person's own server over SSH, with Docker and Caddy (the Kamal way).
    pub const SERVER: &str = "server";
    pub const CLOUDFLARE: &str = "cloudflare";
    pub const GITHUB_PAGES: &str = "github-pages";
    pub const NETLIFY: &str = "netlify";
    pub const VERCEL: &str = "vercel";
    pub const FLY: &str = "fly";
    pub const RENDER: &str = "render";
    pub const RAILWAY: &str = "railway";
    pub const COOLIFY: &str = "coolify";
    pub const DOKPLOY: &str = "dokploy";
    /// Later (section 8.3): a server that is a member of the mesh.
    pub const MESH_NODE: &str = "mesh-node";
    /// Later (section 8.5): the share gateway.
    pub const GATEWAY: &str = "gateway";
    /// The kinds served now, in the order a person is shown them.
    pub const ALL: &[&str] = &[SERVER, CLOUDFLARE, GITHUB_PAGES, NETLIFY, VERCEL, FLY, RENDER, RAILWAY, COOLIFY, DOKPLOY];
}

/// What a target still needs before it can be used ([`TargetInfo::needs`]).
pub mod needs {
    /// A token pasted once (kept in the Keychain).
    pub const TOKEN: &str = "token";
    /// A server's address (and a user name when it is not the person's own).
    pub const SERVER: &str = "server";
    /// Nothing: ready.
    pub const NOTHING: &str = "nothing";
    /// A program to install on this computer first (the note names it).
    pub const CLI: &str = "cli";
}

/// What an app is, for the targets that fit it ([`AppShape::kind`], [`TargetInfo::takes`]).
pub mod shapes {
    /// Files a browser loads (a build folder); no server of its own.
    pub const STATIC: &str = "static";
    /// A program that answers requests.
    pub const SERVER: &str = "server";
    /// Not known yet (nothing built, no starter, nothing in the files that says).
    pub const UNKNOWN: &str = "unknown";
}

/// A deployment's `status`.
pub mod status {
    /// Being published (the job runs).
    pub const PUBLISHING: &str = "publishing";
    /// It answers at its address now.
    pub const LIVE: &str = "live";
    /// It was live before; Roll back makes it live again.
    pub const PREVIOUS: &str = "previous";
    /// The publish did not finish; the one live before stays live.
    pub const FAILED: &str = "failed";
    /// Taken off line.
    pub const UNPUBLISHED: &str = "unpublished";
    pub const ALL: &[&str] = &[PUBLISHING, LIVE, PREVIOUS, FAILED, UNPUBLISHED];
}

/// Who may see a site ([`Access::mode`]).
pub mod access {
    pub const ANYONE: &str = "anyone";
    /// One password, checked at our gate, then a signed cookie.
    pub const PASSWORD: &str = "password";
    /// A signed link per person with an end date, exchanged for a cookie.
    pub const INVITED: &str = "invited";
    /// Members of the person's mesh (later: their keys).
    pub const MESH: &str = "mesh";
    pub const ALL: &[&str] = &[ANYONE, PASSWORD, INVITED, MESH];
}

/// A check finding's `severity`.
pub mod severity {
    /// Critical: publishing waits until it is fixed.
    pub const BLOCK: &str = "block";
    /// Worth knowing; publishing goes on.
    pub const WARN: &str = "warn";
}

/// A job's or a step's `state`.
pub mod job_state {
    pub const WAITING: &str = "waiting";
    pub const RUNNING: &str = "running";
    pub const DONE: &str = "done";
    pub const FAILED: &str = "failed";
    /// A step that did not apply (nothing to do).
    pub const SKIPPED: &str = "skipped";
    /// The plugin stopped while it ran: its result is unknown.
    pub const LOST: &str = "lost";
}

// ---- targets ----

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TargetsListParams {
    pub project_id: String,
}

/// One place the project can go live, added or offered.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TargetInfo {
    /// Set once added to the project (`<project_id>/<kind>`, or `<project_id>/server/<host>`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
    /// [`kinds`].
    pub kind: String,
    /// What a person reads (`Cloudflare`, `My server 203.0.113.5`).
    pub label: String,
    /// One line: what it is, in plain words.
    #[serde(default)]
    pub line: String,
    /// Usable now.
    pub ready: bool,
    /// [`needs`]: what it still needs when not ready.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub needs: Option<String>,
    /// What a person should know, in plain words (why it is not ready, what it cannot do).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// A question the person answers yes to before it can be used ("Docker is not on this server.
    /// Install it now?"): [`TargetAddParams::consent`] answers it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub consent: Option<String>,
    /// The page where the person makes the token ("Where do I find this?").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_page: Option<String>,
    /// One line on which token to make.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token_hint: Option<String>,
    /// [`shapes`] it takes.
    #[serde(default)]
    pub takes: Vec<String>,
    /// [`access`] modes it can enforce.
    #[serde(default)]
    pub access: Vec<String>,
    /// It can make an earlier version live again.
    #[serde(default)]
    pub can_rollback: bool,
    /// It can serve the site on the person's own domain.
    #[serde(default)]
    pub can_domain: bool,
}

/// What the app is, as the host read it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AppShape {
    /// [`shapes`].
    pub kind: String,
    /// `template` (the starter's `meta.hosts`) or `files` (what the project's files say).
    pub from: String,
    /// The starter's hosts (`static`, `functions`, `containers`, `workers`), when known.
    #[serde(default)]
    pub hosts: Vec<String>,
    /// The project's own build command, when it has one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub build: Option<String>,
    /// The folder the build writes (relative to the project), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TargetsListResult {
    pub app: AppShape,
    /// Added targets first (newest publish first), then the kinds that fit, in [`kinds::ALL`]'s
    /// order.
    pub targets: Vec<TargetInfo>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TargetAddParams {
    pub project_id: String,
    /// [`kinds`].
    pub kind: String,
    /// A token, pasted (kept in the Keychain; never returned). A kind whose account token is kept
    /// already needs none.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// A server's address (name or IP) for [`kinds::SERVER`]; a panel's address
    /// (`https://panel.example.com`) for [`kinds::COOLIFY`] and [`kinds::DOKPLOY`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// The SSH user for a server (`root` when empty, or the user in `user@host`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
    /// The person said yes to [`TargetInfo::consent`] (install Docker on the server).
    #[serde(default)]
    pub consent: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TargetAddResult {
    pub target: TargetInfo,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct TargetRemoveParams {
    pub target_id: String,
}

// ---- the check ----

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CheckRunParams {
    pub project_id: String,
    /// Check against this target (its kind decides what a static host would serve).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub target_id: Option<String>,
    /// Build first, so the built files are checked too (the publish does; the model's check may
    /// skip it to be quick).
    #[serde(default)]
    pub build: bool,
}

/// One thing the check found.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Finding {
    /// [`severity`].
    pub severity: String,
    /// What it is, in plain words, for a person.
    pub text: String,
    /// Project-relative file, when it is in one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub path: Option<String>,
    /// Line (from 1), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<u32>,
    /// What fixes it, one short step (what "Fix this" sends with `text`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fix: Option<String>,
    /// A stable name of the check (`secret-in-source`, `browser-env`, `served-env`, ...).
    #[serde(default)]
    pub check: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CheckResult {
    /// Blocking first, then warnings.
    pub findings: Vec<Finding>,
    /// A finding blocks publishing.
    pub blocked: bool,
    /// Checks that could not run, in plain words (no network for the advisories, the security
    /// plugin not installed).
    #[serde(default)]
    pub skipped: Vec<String>,
}

// ---- publishing ----

/// Who may see a site.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Access {
    /// [`access`].
    pub mode: String,
    /// For [`access::PASSWORD`]: the new password (only its Argon2 hash is kept, in the Keychain).
    /// Empty keeps the one set before.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub password: Option<String>,
    /// For [`access::INVITED`]: a new invitation.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite: Option<InviteSpec>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct InviteSpec {
    /// Who it is for, as the person names them.
    pub name: String,
    /// When the link stops working; 30 days from now when absent.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub until_ms: Option<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct RunParams {
    pub project_id: String,
    pub target_id: String,
    /// Who may see it; the site's current setting when absent (anyone for a first publish).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<Access>,
}

/// One step of a job, as a person reads it.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct JobStep {
    /// Stable within the job (`build`, `upload`, `switch`).
    pub id: String,
    /// What it does, in plain words ("Building the app").
    pub title: String,
    /// [`job_state`].
    pub state: String,
    /// The command it runs on a remote machine (or here), as a person reads it; no secret values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub detail: Option<String>,
    /// The last line its command printed, while it runs; why it failed, once failed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub line: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub started_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended_ms: Option<u64>,
}

/// What went wrong, and the next step.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Failure {
    pub text: String,
    pub next: String,
    /// The check blocked it: these findings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub findings: Vec<Finding>,
}

/// A publish, a roll back or an unpublish: the shape of `service::Job` (id, state, started,
/// ended, text) with its steps as items.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PublishJob {
    pub id: String,
    /// [`job_state`]: running | done | failed | lost.
    pub state: String,
    pub started: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ended: Option<u64>,
    /// One or two lines a model or a person reads as they are.
    #[serde(default)]
    pub text: String,
    /// `publish` | `rollback` | `unpublish`.
    pub action: String,
    pub project_id: String,
    pub target_id: String,
    /// The deployment it makes or acts on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployment_id: Option<String>,
    pub steps: Vec<JobStep>,
    /// Where it answers, once live.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<Failure>,
    /// After going live: what the live address's answer showed (missing security headers, cookie
    /// flags, cross-origin settings), as warnings.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<Finding>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct JobGetParams {
    pub job_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ListParams {
    pub project_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct InviteInfo {
    pub invite_id: String,
    pub name: String,
    pub until_ms: u64,
    pub revoked: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DnsRecord {
    /// `A`, `AAAA`, `CNAME`, `TXT`.
    #[serde(rename = "type")]
    pub record_type: String,
    /// The name as the provider's form asks it (`@` for the domain itself, `www`).
    pub name: String,
    pub value: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DomainInfo {
    pub domain_id: String,
    pub name: String,
    pub verified: bool,
    #[serde(default)]
    pub records: Vec<DnsRecord>,
}

/// One publish of a project to a target.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Deployment {
    /// `<target_id>#<version>`.
    pub deployment_id: String,
    pub project_id: String,
    pub target_id: String,
    pub target_kind: String,
    pub target_label: String,
    /// 1, 2, 3, ... per target.
    pub version: u32,
    /// Where it answers (or answered).
    #[serde(default)]
    pub url: String,
    /// [`access`].
    pub access_mode: String,
    /// [`status`].
    pub status: String,
    /// The image it runs, on a server.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image: Option<String>,
    pub made_ms: u64,
    /// For the live one: the site's invitations and domains.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub invites: Vec<InviteInfo>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub domains: Vec<DomainInfo>,
    /// After it went live: what its answer showed, in plain words.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub warnings: Vec<String>,
    /// It can be made live again from here (its target can roll back, and what it needs is kept).
    #[serde(default)]
    pub can_rollback: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ListResult {
    /// Newest first.
    pub deployments: Vec<Deployment>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DeploymentParams {
    pub deployment_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AccessSetParams {
    pub deployment_id: String,
    pub access: Access,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AccessSetResult {
    pub access_mode: String,
    /// For a new invitation: the link to send that person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub invite_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct InviteRevokeParams {
    pub invite_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DomainAddParams {
    pub deployment_id: String,
    /// As the person typed it (`shop.example.com`); a scheme or path is dropped.
    pub domain: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DomainAddResult {
    pub domain_id: String,
    pub name: String,
    /// The one or two records to add at the domain's provider.
    pub records: Vec<DnsRecord>,
    pub verified: bool,
    /// The domain's nameservers are Cloudflare's: "Set it up for me" can add the records
    /// ([`methods::DOMAIN_SETUP_RUN`]).
    #[serde(default)]
    pub can_set_up: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DomainParams {
    pub domain_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DomainSetupParams {
    pub domain_id: String,
    /// A Cloudflare token that may edit the zone's DNS, when no Cloudflare token is kept yet.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DomainCheckResult {
    pub domain_id: String,
    /// The domain points at the site.
    pub verified: bool,
    /// It answers over HTTPS with a valid certificate.
    #[serde(default)]
    pub secure: bool,
    /// What a person should know now, in plain words ("Not pointing here yet: changes can take a
    /// few minutes").
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

// ---- on my phone ----

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PhoneParams {
    pub project_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct PhoneResult {
    /// `http://<this computer's address on the network>:<port>/_cx/<secret>`.
    pub url: String,
    /// The QR code of `url`, as an SVG document.
    pub qr_svg: String,
    /// "Some features need a secure link: use Share instead", when the page uses one (camera,
    /// location, offline mode, the clipboard).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secure_note: Option<String>,
}

// ---- events ----

/// What changed (topic [`topics::CHANGED`]).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Changed {
    pub project_id: String,
    /// `targets` | `job` | `deployments` | `domain` | `phone`.
    pub what: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub job_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub deployment_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<String>,
}

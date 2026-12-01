//! What the person shares with the members, and with guests (`docs/BUILDER-PLAN.md` 10.2, 10.3;
//! the rules are `cc_protocol::contracts::service`'s, a standard change of 2026-11-30).
//!
//! - **Shares**: one thing (a scope: `preview:<id>`, `board:<id>`) shared with one member or with
//!   every member, in a role (view, comment, edit), recorded with the moment the person agreed
//!   (`(:Share)`, `crate::store`). A scope with no share keeps the rules from before (`read` and
//!   `send` from any member); a scope shared explicitly is reached by its roles only, which is the
//!   one way `edit` crosses computers. Checked on every call ([`Mesh::check_scoped`]) and every
//!   forward ([`crate::forward`]).
//! - **Guest links**: a random token a person outside the mesh opens through the share gateway
//!   (`crate::gateway`); only its hash is kept (`(:GuestLink)`). View or comment, until a moment;
//!   revoking retires it. A guest reaches `read` and `send` methods of its scope only.
//! - **Following**: this computer hears a member's events of the topics it names (`mesh.follow`):
//!   the member sends only events of services it shares with this computer, and of scopes it may
//!   see ([`Mesh::event_visible`]).
//! - **Presence**: pointers, selections and names, passed to everyone following the scope's
//!   computer and never stored; at most `PRESENCE_PER_SECOND` a second per scope and sender.

use crate::service::{Mesh, lock};
use crate::store::Write;
use cc_protocol::contracts::mesh::{
    FollowParams, GuestInfo, GuestInvite, GuestInviteParams, Presence, PresenceParams, ShareInfo, ShareRevokeParams, ShareSetParams, PRESENCE_PER_SECOND, topics,
};
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::service::{self as svc, Access, Audience, Caller, Role};
use cc_protocol::{RpcError, codes};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::mpsc;
use tokio_util::sync::CancellationToken;

/// Presence larger than this is dropped (a pointer and a selection are far smaller).
const PRESENCE_BYTES: usize = 4096;

#[derive(Debug, Clone)]
pub struct ShareRec {
    pub key: String,
    pub scope: String,
    pub role: Role,
    /// The member's node id; empty: every member.
    pub member: String,
    pub granted_ms: u64,
}

#[derive(Debug, Clone)]
pub struct GuestRec {
    pub key: String,
    pub scope: String,
    pub role: Role,
    pub until_ms: u64,
    pub created_ms: u64,
    /// The read method that serves the scope's page (empty for a site).
    pub page: String,
}

#[derive(Default)]
pub struct Shares {
    list: std::sync::Mutex<Vec<ShareRec>>,
    guests: std::sync::Mutex<Vec<GuestRec>>,
    /// (sender, scope) -> (the second, how many in it).
    presence: std::sync::Mutex<HashMap<(String, String), (u64, u32)>>,
    /// member -> (the topics followed, the stream's stop).
    follows: std::sync::Mutex<HashMap<String, (Vec<String>, CancellationToken)>>,
}

fn share_key(scope: &str, member: &str) -> String {
    format!("{scope}|{}", if member.is_empty() { "*" } else { member })
}

fn refuse(why: impl Into<String>) -> RpcError {
    RpcError::new(codes::CONTRACT_VIOLATION, why)
}

/// The hash a guest link is kept by: SHA-256 of its token, hex.
pub fn token_hash(token: &str) -> String {
    hex::encode(Sha256::digest(token.trim().as_bytes()))
}

/// A new link token: 32 random bytes, base32 in lowercase (a host name label).
pub fn new_token() -> String {
    use rand::Rng;
    let mut bytes = [0u8; 32];
    rand::rng().fill_bytes(&mut bytes);
    data_encoding::BASE32_NOPAD.encode(&bytes).to_lowercase()
}

impl Mesh {
    /// The records read from the store at start.
    pub fn sharing_loaded(&self, sharing: crate::store::Sharing) {
        let mut shares = Vec::new();
        for (key, scope, role, member, granted_ms) in sharing.shares {
            if let Some(role) = Role::parse(&role) {
                shares.push(ShareRec { key, scope, role, member, granted_ms });
            }
        }
        *lock(&self.shares.list) = shares;
        let mut guests = Vec::new();
        for (key, scope, role, until_ms, created_ms, page) in sharing.guests {
            if let Some(role) = Role::parse(&role).filter(|role| role.for_guests()) {
                guests.push(GuestRec { key, scope, role, until_ms, created_ms, page });
            }
        }
        *lock(&self.shares.guests) = guests;
        self.sites_loaded(sharing.sites);
        self.notify("shares");
    }

    // --- shares ----------------------------------------------------------------------------------

    /// Whether the person shared this scope explicitly (with anyone).
    pub fn scope_shared(&self, scope: &str) -> bool {
        lock(&self.shares.list).iter().any(|share| share.scope == scope)
    }

    /// The best role a member has on a scope: its own share or the share to every member.
    pub fn role_of(&self, node: &str, scope: &str) -> Option<Role> {
        lock(&self.shares.list).iter().filter(|share| share.scope == scope && (share.member.is_empty() || share.member == node)).map(|share| share.role).max()
    }

    /// The scopes of one kind shared with a member, with its role on each.
    pub fn scopes_for(&self, node: &str, kind: &str) -> Vec<(String, Role)> {
        let prefix = format!("{kind}:");
        let mut out: Vec<(String, Role)> = Vec::new();
        for share in lock(&self.shares.list).iter().filter(|share| share.scope.starts_with(&prefix) && (share.member.is_empty() || share.member == node)) {
            match out.iter_mut().find(|(scope, _)| *scope == share.scope) {
                Some((_, role)) => *role = (*role).max(share.role),
                None => out.push((share.scope.clone(), share.role)),
            }
        }
        out
    }

    /// The share rules for a call of another computer that names a scope
    /// (`cc_protocol::contracts::service`, "The rules for a shared call"). `Ok(true)`: the
    /// scope's shares decided and let it through; `Ok(false)`: no share names the scope, the
    /// rules from before apply.
    pub fn check_scoped(&self, node: &str, method: &str, access: Access, params: &Value) -> Result<bool, RpcError> {
        let Some(scope) = svc::scope_of(params) else { return Ok(false) };
        if !self.scope_shared(&scope) {
            return Ok(false);
        }
        let name = self.member(node).map(|member| member.name).unwrap_or_else(|| "That computer".to_owned());
        if !self.may_work(node) {
            return Err(refuse(format!("{name} is switched off on this computer; turn it on in Settings > Mesh to let it in")));
        }
        let needed = Role::needed_for(access).ok_or_else(|| refuse(format!("`{method}` runs only on the machine where its work runs")))?;
        let role = self.role_of(node, &scope).ok_or_else(|| refuse(format!("{scope} is not shared with {name}; ask the person here to share it")))?;
        if !role.allows(needed) {
            return Err(refuse(format!("{name} may {} {scope}; `{method}` needs {}. Ask the person here for {} access", role.as_str(), needed.as_str(), needed.as_str())));
        }
        Ok(true)
    }

    pub fn share_set(&self, params: ShareSetParams) -> Result<ShareInfo, RpcError> {
        let scope = params.scope.trim().to_owned();
        if svc::split_scope(&scope).is_none() {
            return Err(RpcError::invalid_params(format!("`{scope}` is not a scope; give `<kind>:<id>`, for example preview:<preview id> or board:<mockup id>")));
        }
        let role = Role::parse(&params.role).ok_or_else(|| RpcError::invalid_params("`role` is view, comment or edit"))?;
        let member = if params.member.trim().is_empty() { String::new() } else { self.resolve_node(&params.member).ok_or_else(|| RpcError::not_found("no such member"))? };
        let key = share_key(&scope, &member);
        let granted_ms = now_ms();
        let record = ShareRec { key: key.clone(), scope: scope.clone(), role, member: member.clone(), granted_ms };
        {
            let mut list = lock(&self.shares.list);
            list.retain(|share| share.key != key);
            list.push(record);
        }
        let to = if member.is_empty() { self.mesh_ref() } else { Some(crate::store::node("Member", &member)) };
        let node = json!({
            "label": "Share",
            "key": key,
            "props": { "scope": scope, "role": role.as_str(), "member": member, "granted_ms": granted_ms, "consent": "person", "revoked_ms": Value::Null },
        });
        let edges: Vec<Value> = to.into_iter().map(|to| json!({ "from": crate::store::node("Share", &key), "rel": "TO", "to": to })).collect();
        self.write(Write::Put(vec![node], edges));
        self.notify("shares");
        Ok(self.share_info(&ShareRec { key, scope, role, member, granted_ms }))
    }

    pub fn share_revoke(&self, params: ShareRevokeParams) -> Result<(), RpcError> {
        let member = if params.member.trim().is_empty() { String::new() } else { self.resolve_node(&params.member).unwrap_or_else(|| params.member.trim().to_owned()) };
        let key = share_key(params.scope.trim(), &member);
        let removed = {
            let mut list = lock(&self.shares.list);
            let before = list.len();
            list.retain(|share| share.key != key);
            before != list.len()
        };
        if !removed {
            return Err(RpcError::not_found("that share is not there; list them with mesh.share.list"));
        }
        self.write(Write::Put(vec![json!({ "label": "Share", "key": key, "props": { "revoked_ms": now_ms() } })], Vec::new()));
        self.write(Write::Retire(vec![crate::store::node("Share", &key)], "revoked"));
        self.notify("shares");
        Ok(())
    }

    pub fn share_list(&self, scope: &str) -> Vec<ShareInfo> {
        lock(&self.shares.list).iter().filter(|share| scope.is_empty() || share.scope == scope).map(|share| self.share_info(share)).collect()
    }

    fn share_info(&self, share: &ShareRec) -> ShareInfo {
        let name = if share.member.is_empty() { "Everyone on your network".to_owned() } else { self.member(&share.member).map(|member| member.name).unwrap_or_else(|| "A computer no longer on your network".to_owned()) };
        ShareInfo { key: share.key.clone(), scope: share.scope.clone(), role: share.role.as_str().to_owned(), member: share.member.clone(), name, granted_ms: share.granted_ms }
    }

    /// The network's node in the graph, for a share to every member.
    fn mesh_ref(&self) -> Option<Value> {
        let log = lock(&self.log);
        log.entries.first().map(|first| crate::store::node("Mesh", &first.hash()))
    }

    // --- guests ----------------------------------------------------------------------------------

    /// A guest link: its token goes into the link once, its hash into the graph and to the
    /// gateway.
    pub async fn guest_invite(self: &Arc<Self>, params: GuestInviteParams) -> Result<GuestInvite, RpcError> {
        let scope = params.scope.trim().to_owned();
        let (kind, _) = svc::split_scope(&scope).ok_or_else(|| RpcError::invalid_params(format!("`{scope}` is not a scope; give `<kind>:<id>`")))?;
        let role = Role::parse(&params.role).filter(|role| role.for_guests()).ok_or_else(|| RpcError::invalid_params("a guest may view or comment; `role` is view or comment"))?;
        if params.until_ms <= now_ms() {
            return Err(RpcError::invalid_params("`until_ms` is past; give when the link stops working"));
        }
        if kind == "site" {
            // A published site has its own access (open, password, key); guest links are for boards.
            return Err(RpcError::invalid_params("a published site keeps its own access; set it with publish.access.set, or invite a guest to a board"));
        }
        let page = params.page.trim().to_owned();
        let fits = svc::access_of(&page) == Some(Access::Read) && page.ends_with(svc::PAGE_READ);
        if !fits {
            return Err(RpcError::invalid_params(format!("`page` names the method that serves the scope's page, ending with `.{}`", svc::PAGE_READ)));
        }
        let token = new_token();
        let key = token_hash(&token);
        let created_ms = now_ms();
        let domain = self.gateway_guest_put(&key, params.until_ms).await?;
        lock(&self.shares.guests).push(GuestRec { key: key.clone(), scope: scope.clone(), role, until_ms: params.until_ms, created_ms, page: page.clone() });
        let node = json!({
            "label": "GuestLink",
            "key": key,
            "props": { "scope": scope, "role": role.as_str(), "until_ms": params.until_ms, "revoked": false, "created_ms": created_ms, "page": page },
        });
        self.write(Write::Put(vec![node], Vec::new()));
        self.notify("guests");
        Ok(GuestInvite { key, link: format!("https://g-{token}.{domain}/"), until_ms: params.until_ms })
    }

    pub async fn guest_revoke(self: &Arc<Self>, key: &str) -> Result<(), RpcError> {
        let removed = {
            let mut guests = lock(&self.shares.guests);
            let before = guests.len();
            guests.retain(|guest| guest.key != key);
            before != guests.len()
        };
        if !removed {
            return Err(RpcError::not_found("that link is not there; list them with mesh.guest.list"));
        }
        self.write(Write::Put(vec![json!({ "label": "GuestLink", "key": key, "props": { "revoked": true } })], Vec::new()));
        self.write(Write::Retire(vec![crate::store::node("GuestLink", key)], "revoked"));
        // The gateway forgets it too; this computer refuses it either way.
        self.gateway_guest_delete(key).await;
        self.notify("guests");
        Ok(())
    }

    pub fn guest_list(&self, scope: &str) -> Vec<GuestInfo> {
        let now = now_ms();
        lock(&self.shares.guests)
            .iter()
            .filter(|guest| guest.until_ms > now && (scope.is_empty() || guest.scope == scope))
            .map(|guest| GuestInfo { key: guest.key.clone(), scope: guest.scope.clone(), role: guest.role.as_str().to_owned(), until_ms: guest.until_ms, created_ms: guest.created_ms })
            .collect()
    }

    /// The link behind a key, while it works.
    pub fn guest(&self, key: &str) -> Option<GuestRec> {
        let now = now_ms();
        lock(&self.shares.guests).iter().find(|guest| guest.key == key && guest.until_ms > now).cloned()
    }

    /// A guest's call (from the gateway): a `read` or `send` method of the link's scope, within
    /// its role, of a service not kept for peers; relayed to this computer's plugin with the guest
    /// as the caller.
    pub async fn guest_call(&self, key: &str, method: &str, mut params: Value) -> Result<Value, RpcError> {
        let guest = self.guest(key).ok_or_else(|| refuse("this link does not work any more; ask for a new one"))?;
        let access = svc::access_of(method).ok_or_else(|| refuse(format!("`{method}` is not shared")))?;
        let needed = Role::needed_for(access).filter(|role| role.for_guests()).ok_or_else(|| refuse("a guest may look and comment only"))?;
        if !guest.role.allows(needed) {
            return Err(refuse(format!("this link lets you {}; it does not let you {}", guest.role.as_str(), needed.as_str())));
        }
        if svc::scope_of(&params).as_deref() != Some(guest.scope.as_str()) {
            return Err(refuse("this link is for one thing only"));
        }
        let service = svc::service_of(method).unwrap_or("");
        let shares = self.local_shares().await;
        let share = shares.iter().find(|share| share.service == service && share.method(method).is_some()).ok_or_else(|| refuse(format!("`{method}` is not shared")))?;
        if share.audience == Audience::Peers {
            return Err(refuse(format!("`{method}` answers only apps that share `{service}` themselves")));
        }
        if !params.is_object() {
            params = json!({});
        }
        let caller = Caller { app: svc::GUEST_APP.to_owned(), node: format!("guest:{}", &key[..key.len().min(12)]), name: "Guest".to_owned(), local: false, session_id: String::new(), by: "person".to_owned() };
        params["caller"] = serde_json::to_value(caller).unwrap_or(Value::Null);
        self.ctx()?.call(method, params).await
    }

    /// A file of a guest's page: the link's page method, for its scope.
    pub async fn guest_page(&self, key: &str, path: &str) -> Result<Value, RpcError> {
        let guest = self.guest(key).ok_or_else(|| refuse("this link does not work any more; ask for a new one"))?;
        let (kind, id) = svc::split_scope(&guest.scope).ok_or_else(|| refuse("this link names nothing"))?;
        let param = svc::scope_param(kind).ok_or_else(|| refuse("this link names nothing that has a page"))?;
        let mut params = json!({ "path": path });
        params[param] = json!(id);
        let page = guest.page.clone();
        self.guest_call(key, &page, params).await
    }

    // --- following and events ----------------------------------------------------------------------

    /// The topic prefixes a member may follow here: the services this computer shares with it
    /// (a `peers` service only when the member shares it too), and presence.
    pub async fn followable(&self, node: &str) -> Vec<String> {
        if !self.may_work(node) {
            return Vec::new();
        }
        let card = lock(&self.cards).get(node).cloned();
        let mut prefixes: Vec<String> = self
            .local_shares()
            .await
            .into_iter()
            .filter(|share| share.audience != Audience::Peers || card.as_ref().is_some_and(|card| card.services.iter().any(|offered| offered.service == share.service)))
            .map(|share| format!("{}.", share.service))
            .collect();
        prefixes.push(format!("{}.", topics::PRESENCE));
        prefixes
    }

    /// Whether a follower may get an event: one addressed to another app is not its; one about a
    /// scope shared explicitly needs a role on it. Presence names its sender in `node`: it goes to
    /// everyone else.
    pub fn event_visible(&self, node: &str, topic: &str, data: &Value) -> bool {
        let named = data.get("node").or_else(|| data.get("owner").and_then(|owner| owner.get("node"))).and_then(Value::as_str).filter(|to| !to.is_empty());
        let presence = topic == topics::PRESENCE;
        if named.is_some_and(|named| if presence { named == node } else { named != node }) {
            return false;
        }
        let scope = data.get("scope").and_then(Value::as_str).map(str::to_owned).or_else(|| svc::scope_of(data));
        match scope {
            Some(scope) => !self.scope_shared(&scope) || self.role_of(node, &scope).is_some(),
            None => true,
        }
    }

    /// Hear a member's events of these prefixes, published here as they come, until unfollowed
    /// or the connection goes (the window follows again when the member is back).
    pub fn follow(self: &Arc<Self>, params: FollowParams) -> Result<(), RpcError> {
        let node = self.resolve_node(&params.member).ok_or_else(|| RpcError::not_found("no such member"))?;
        if self.connection(&node).is_none() {
            let name = self.member(&node).map(|member| member.name).unwrap_or_else(|| "The computer".to_owned());
            return Err(RpcError::new(codes::UNAVAILABLE, format!("{name} is not reachable now")).retryable());
        }
        let mut prefixes: Vec<String> = params.topics.iter().map(|topic| topic.trim().trim_end_matches('.').to_owned() + ".").filter(|prefix| prefix.len() > 1).collect();
        prefixes.sort();
        prefixes.dedup();
        if prefixes.is_empty() {
            return Err(RpcError::invalid_params("name the topics to follow (`design.boards.`, `mesh.presence`)"));
        }
        // Only the services that member shares (its card) and presence: nothing it sends under
        // another topic is published here.
        let presence = format!("{}.", topics::PRESENCE);
        let offered: Vec<String> = lock(&self.cards).get(&node).map(|card| card.services.iter().map(|offered| format!("{}.", offered.service)).collect()).unwrap_or_default();
        prefixes.retain(|prefix| *prefix == presence || offered.iter().any(|service| prefix.starts_with(service.as_str())));
        if prefixes.is_empty() {
            return Err(RpcError::invalid_params("that computer shares none of these; follow a service it shares (mesh.shares) or `mesh.presence`"));
        }
        let stop = CancellationToken::new();
        {
            let mut follows = lock(&self.shares.follows);
            if let Some((known, token)) = follows.get(&node)
                && *known == prefixes
                && !token.is_cancelled()
            {
                return Ok(());
            }
            if let Some((_, old)) = follows.insert(node.clone(), (prefixes.clone(), stop.clone())) {
                old.cancel();
            }
        }
        let mesh = self.clone();
        tokio::spawn(async move {
            let (items_tx, mut items_rx) = mpsc::unbounded_channel::<Value>();
            let ctx = mesh.ctx.get().cloned();
            let from = node.clone();
            let allowed = prefixes.clone();
            let forward = tokio::spawn(async move {
                while let Some(item) = items_rx.recv().await {
                    if let (Some(ctx), Some(topic), Some(data)) = (&ctx, item.get("topic").and_then(Value::as_str), item.get("data")) {
                        if !crate::net::event_matches(&allowed, topic) {
                            continue;
                        }
                        // Marked as heard from the member (`via`), so this computer never sends it
                        // on to its own followers (two members following each other would bounce
                        // it for ever): [`Mesh::event`].
                        let mut data = data.clone();
                        if let Some(fields) = data.as_object_mut() {
                            fields.insert("via".to_owned(), Value::String(from.clone()));
                        }
                        ctx.publish(topic, data);
                    }
                }
            });
            let _ = mesh.call_member(&node, "mesh.events", json!({ "prefixes": prefixes }), Some(items_tx), stop.clone()).await;
            forward.abort();
            // Ended (unfollowed, replaced, or the member went): this follow is over, and a later
            // `mesh.follow` with the same topics starts it again.
            stop.cancel();
            let mut follows = lock(&mesh.shares.follows);
            if follows.get(&node).is_some_and(|(_, token)| token.is_cancelled()) {
                follows.remove(&node);
            }
        });
        Ok(())
    }

    pub fn unfollow(&self, params: FollowParams) {
        let Some(node) = self.resolve_node(&params.member) else { return };
        if let Some((_, stop)) = lock(&self.shares.follows).remove(&node) {
            stop.cancel();
        }
    }

    // --- presence --------------------------------------------------------------------------------

    /// Presence from this computer: to the scope's computer, which passes it on.
    pub async fn presence_send(&self, params: PresenceParams) -> Result<(), RpcError> {
        if params.data.to_string().len() > PRESENCE_BYTES {
            return Err(RpcError::invalid_params("presence is a pointer and a selection; send less"));
        }
        let owner = if params.owner.trim().is_empty() { String::new() } else { self.resolve_node(&params.owner).ok_or_else(|| RpcError::not_found("no such member"))? };
        let me = self.me.hex();
        if owner.is_empty() || owner == me {
            self.presence_publish(&params.scope, &me, &self.name(), params.data);
            return Ok(());
        }
        // A pointer that does not arrive is replaced by the next: nothing waits for it long.
        let sent = tokio::time::timeout(std::time::Duration::from_secs(2), self.call_member(&owner, "mesh.presence.relay", json!({ "scope": params.scope, "data": params.data }), None, CancellationToken::new())).await;
        match sent {
            Ok(Err(error)) if error.code == codes::CONTRACT_VIOLATION => Err(error),
            _ => Ok(()),
        }
    }

    /// Presence of a member, for a scope this computer holds.
    pub fn presence_relayed(&self, node: &str, params: &Value) -> Result<(), RpcError> {
        let scope = params.get("scope").and_then(Value::as_str).unwrap_or_default().to_owned();
        if self.scope_shared(&scope) && self.role_of(node, &scope).is_none() {
            return Err(refuse(format!("{scope} is not shared with that computer")));
        }
        let data = params.get("data").cloned().unwrap_or(Value::Null);
        if data.to_string().len() > PRESENCE_BYTES {
            return Ok(());
        }
        let name = self.member(node).map(|member| member.name).unwrap_or_default();
        self.presence_publish(&scope, node, &name, data);
        Ok(())
    }

    /// Passed to this window and every follower that may see the scope; at most
    /// `PRESENCE_PER_SECOND` per second for one sender and scope.
    pub fn presence_publish(&self, scope: &str, node: &str, name: &str, data: Value) {
        let second = now_ms() / 1000;
        {
            let mut rates = lock(&self.shares.presence);
            if rates.len() > 4096 {
                rates.retain(|_, (at, _)| *at == second);
            }
            let rate = rates.entry((node.to_owned(), scope.to_owned())).or_insert((second, 0));
            if rate.0 != second {
                *rate = (second, 0);
            }
            rate.1 += 1;
            if rate.1 > PRESENCE_PER_SECOND {
                return;
            }
        }
        let presence = Presence { scope: scope.to_owned(), node: node.to_owned(), name: name.to_owned(), data, at_ms: now_ms() };
        let Ok(value) = serde_json::to_value(&presence) else { return };
        if let Some(ctx) = self.ctx.get() {
            ctx.publish(topics::PRESENCE, value.clone());
        }
        self.event(topics::PRESENCE, &value);
    }
}

//! The design records (`docs/GRAPH-MODEL.md`, "Design"), all in the memory plugin's graph:
//!
//! ```text
//! (:Mockup {key: id, title, project_id, session_id, version, approved_version, screen_seq,
//!     created_ms, updated_ms, status*})-[:OF]->(:Project)   -[:FROM]->(:Session)
//! (:Screen {key: mockup/screen, screen_id, mockup_id, name, width, height, option_of, position,
//!     part_seq})-[:IN]->(:Mockup)   -[:OPTION_OF]->(:Screen)
//! (:MockupVersion {key: mockup#n, mockup_id, n, sha256, by, note, created_ms, approved_ms,
//!     screens})-[:OF]->(:Mockup)   -[:HAS_FILE]->(:Artifact {key: path, path, kind, bytes, mime,
//!     created_ms})-[:ON]->(:Machine)
//! (:Mockup)-[:EXPORTED]->(:Artifact)                  a file exported into the home
//! (:DesignComment {key: id, mockup_id, screen_id, part, selector, box_x, box_y, box_w, box_h,
//!     text, version, created_ms, state*})-[:ON]->(:Screen)   -[:AT]->(:MockupVersion)
//! (:DesignNote {key: id, mockup_id, x, y, w, h, text, tone, created_ms})-[:ON]->(:Mockup)
//! (:StyleSet {key: project id, project_id, read_ms, sources})-[:OF]->(:Project)
//! (:Token {key: project#name, project_id, name, kind, value, source, origin, position})
//!     -[:IN]->(:StyleSet)
//! (:Part {key: project#name, project_id, name, source, origin, position, html_path})
//!     -[:IN]->(:StyleSet)   -[:HAS_FILE]->(:Artifact {key: path, path, kind: "part", bytes,
//!     mime, created_ms})-[:ON]->(:Machine)
//! stream `design.edits`      every write, edit, restore, option choice, approval and removal
//!
//! The running app (Live): comments on its pages and hand edits written back to its source
//! (`docs/GRAPH-MODEL.md`, "Live comments and hand edits"):
//! (:DesignComment {key: id, kind: "page", project_id, preview_id, page_key, route, device,
//!     landscape, selector, text_hash, tag, source, tier, box_x, box_y, box_w, box_h, area_x,
//!     area_y, area_w, area_h, text, crop_path, steps, created_ms, state*})-[:ON]->(:Page)
//!     -[:HAS_FILE]->(:Artifact {key: path, path, kind: "live-comment", bytes, mime, created_ms})
//!     -[:ON]->(:Machine)
//! (:Page {key: preview_id#route, project_id, preview_id, route})-[:OF]->(:Preview)
//! stream `design.live.edits` every hand edit kept, undone, redone or handed to the model
//! ```
//!
//! `origin` says who put a token or a part there: `code` (read from the project's files, read
//! again on refresh), `capture` (a structure a captured page repeats) or `import` (a design or
//! token file). `sources` are the files the code read looked at, `read_ms` when.
//!
//! A page comment's `source` is `<file>:<line>:<col>` and `tier` how it was known (`stamped`,
//! `runtime`); `box_*` the element's box and `area_*` a box the person drew; `steps` what the
//! person did to open the state commented on. Its crop is a file under
//! `<home>/designs/live/<project>/`, removed with the project.
//!
//! A thing that is gone is retired, never deleted; reads skip retired nodes.

use crate::files::StoredFile;
use crate::graph::{self, Graph, edge, gref, node};
use cc_protocol::contracts::design::{
    DesignComment, DesignNote, EDITS_STREAM, EditRecord, LIVE_EDITS_STREAM, LiveComment, LiveEditRecord, LiveSource, Mockup, MockupVersion, Part, PartBox, Screen, Token,
    comment_states, note_tones, status,
};
use cc_protocol::contracts::memory::GraphRef;
use cc_protocol::{RpcError, to_value};
use serde_json::{Map, Value, json};
use std::sync::Arc;

pub const MOCKUP: &str = "Mockup";
pub const SCREEN: &str = "Screen";
pub const VERSION: &str = "MockupVersion";
pub const COMMENT: &str = "DesignComment";
pub const NOTE: &str = "DesignNote";
pub const STYLE_SET: &str = "StyleSet";
pub const TOKEN: &str = "Token";
pub const PART: &str = "Part";
pub const PAGE: &str = "Page";
const ARTIFACT: &str = "Artifact";
/// A [`COMMENT`] on a running page carries `kind` = this; a mockup's carries no `kind`.
pub const PAGE_COMMENT: &str = "page";

/// Who put a token or a part into a project's styles.
pub mod origins {
    /// Read from the project's files; read again on refresh.
    pub const CODE: &str = "code";
    /// A structure a captured page repeats.
    pub const CAPTURE: &str = "capture";
    /// A design or token file that was imported.
    pub const IMPORT: &str = "import";
}

/// Nodes and edges one `memory.graph.put` takes at most are 5000; batches stay well under it.
const BATCH: usize = 1200;

/// What is known of a project's styles as a whole.
#[derive(Debug, Clone, Default)]
pub struct StyleSetRecord {
    /// When the project's files were last read for tokens and parts.
    pub read_ms: u64,
    /// The files that read looked at, relative to the project's root.
    pub sources: Vec<String>,
}

#[derive(Debug, Clone)]
pub struct TokenRecord {
    pub token: Token,
    pub origin: String,
    /// Its place in the list.
    pub position: u32,
}

#[derive(Debug, Clone)]
pub struct PartRecord {
    /// `html` is not a property: it is the file `html_path` names.
    pub part: Part,
    pub origin: String,
    pub position: u32,
    pub html_path: Option<String>,
}

pub fn style_key(project_id: &str, name: &str) -> String {
    format!("{project_id}#{name}")
}

/// A mockup with what only the plugin needs.
#[derive(Debug, Clone)]
pub struct MockupRecord {
    pub mockup: Mockup,
    /// The highest screen number given (`s<n>`).
    pub screen_seq: u32,
}

/// A screen with what only the plugin needs.
#[derive(Debug, Clone)]
pub struct ScreenRecord {
    pub screen: Screen,
    /// The highest part number given in this screen (`p<n>`), so an id is never given twice.
    pub part_seq: u32,
    /// Retired: not in the current version.
    pub gone: bool,
}

/// A version with the screens it holds.
#[derive(Debug, Clone)]
pub struct VersionRecord {
    pub version: MockupVersion,
    pub screens: Vec<String>,
}

pub fn screen_key(mockup_id: &str, screen_id: &str) -> String {
    format!("{mockup_id}/{screen_id}")
}

pub fn version_key(mockup_id: &str, n: u32) -> String {
    format!("{mockup_id}#{n}")
}

fn mockup_of(props: &Map<String, Value>) -> MockupRecord {
    let status = graph::opt_text(props, "status").unwrap_or_else(|| status::DRAFT.to_owned());
    MockupRecord {
        mockup: Mockup {
            id: graph::text(props, "key"),
            project_id: graph::text(props, "project_id"),
            session_id: graph::opt_text(props, "session_id"),
            title: graph::text(props, "title"),
            status,
            version: graph::number(props, "version") as u32,
            approved_version: graph::opt_number(props, "approved_version").map(|n| n as u32),
            created_ms: graph::number(props, "created_ms"),
            updated_ms: graph::number(props, "updated_ms"),
        },
        screen_seq: graph::number(props, "screen_seq") as u32,
    }
}

fn screen_of(props: &Map<String, Value>, gone: bool) -> ScreenRecord {
    ScreenRecord {
        screen: Screen {
            id: graph::text(props, "screen_id"),
            mockup_id: graph::text(props, "mockup_id"),
            name: graph::text(props, "name"),
            width: graph::number(props, "width") as u32,
            height: graph::number(props, "height") as u32,
            option_of: graph::opt_text(props, "option_of"),
            order: graph::number(props, "position") as u32,
        },
        part_seq: graph::number(props, "part_seq") as u32,
        gone,
    }
}

fn version_of(props: &Map<String, Value>) -> VersionRecord {
    VersionRecord {
        version: MockupVersion {
            n: graph::number(props, "n") as u32,
            sha256: graph::text(props, "sha256"),
            by: graph::text(props, "by"),
            note: graph::opt_text(props, "note"),
            created_ms: graph::number(props, "created_ms"),
            approved_ms: graph::opt_number(props, "approved_ms"),
        },
        screens: graph::texts(props, "screens"),
    }
}

fn comment_of(props: &Map<String, Value>) -> DesignComment {
    DesignComment {
        id: graph::text(props, "key"),
        mockup_id: graph::text(props, "mockup_id"),
        screen_id: graph::text(props, "screen_id"),
        part: graph::text(props, "part"),
        selector: graph::text(props, "selector"),
        part_box: PartBox { x: graph::float(props, "box_x"), y: graph::float(props, "box_y"), w: graph::float(props, "box_w"), h: graph::float(props, "box_h") },
        text: graph::text(props, "text"),
        state: graph::opt_text(props, "state").unwrap_or_else(|| comment_states::OPEN.to_owned()),
        version: graph::number(props, "version") as u32,
        created_ms: graph::number(props, "created_ms"),
    }
}

/// A running page's key: its preview and its route.
pub fn page_key(preview_id: &str, route: &str) -> String {
    format!("{preview_id}#{route}")
}

/// `file:line:col` (the file may hold colons; the last two fields are the numbers).
fn source_of(text: &str, tier: Option<String>) -> Option<LiveSource> {
    let mut parts = text.rsplitn(3, ':');
    let col = parts.next()?.parse().ok()?;
    let line = parts.next()?.parse().ok()?;
    let file = parts.next().filter(|file| !file.is_empty())?;
    Some(LiveSource { file: file.to_owned(), line, col, tier: tier.unwrap_or_default() })
}

fn live_comment_of(props: &Map<String, Value>) -> LiveComment {
    let area = props.get("area_w").is_some_and(|value| !value.is_null()).then(|| PartBox {
        x: graph::float(props, "area_x"),
        y: graph::float(props, "area_y"),
        w: graph::float(props, "area_w"),
        h: graph::float(props, "area_h"),
    });
    LiveComment {
        id: graph::text(props, "key"),
        project_id: graph::text(props, "project_id"),
        preview_id: graph::text(props, "preview_id"),
        route: graph::text(props, "route"),
        device: graph::opt_text(props, "device"),
        landscape: props.get("landscape").and_then(Value::as_bool).unwrap_or(false),
        selector: graph::text(props, "selector"),
        text_hash: graph::text(props, "text_hash"),
        tag: graph::text(props, "tag"),
        source: graph::opt_text(props, "source").and_then(|text| source_of(&text, graph::opt_text(props, "tier"))),
        part_box: PartBox { x: graph::float(props, "box_x"), y: graph::float(props, "box_y"), w: graph::float(props, "box_w"), h: graph::float(props, "box_h") },
        area,
        text: graph::text(props, "text"),
        state: graph::opt_text(props, "state").unwrap_or_else(|| comment_states::OPEN.to_owned()),
        crop_path: graph::opt_text(props, "crop_path"),
        steps: graph::texts(props, "steps"),
        created_ms: graph::number(props, "created_ms"),
    }
}

fn note_of(props: &Map<String, Value>) -> DesignNote {
    DesignNote {
        id: graph::text(props, "key"),
        mockup_id: graph::text(props, "mockup_id"),
        x: graph::float(props, "x"),
        y: graph::float(props, "y"),
        w: graph::float(props, "w"),
        h: graph::float(props, "h"),
        text: graph::text(props, "text"),
        tone: graph::opt_text(props, "tone").unwrap_or_else(|| note_tones::PLAIN.to_owned()),
        created_ms: graph::number(props, "created_ms"),
    }
}

pub struct Store {
    graph: Arc<Graph>,
}

impl Store {
    pub fn new(graph: Arc<Graph>) -> Self {
        Self { graph }
    }

    /// A mockup that is not retired.
    pub async fn mockup(&self, mockup_id: &str) -> Result<MockupRecord, RpcError> {
        let rows = self.graph.query(&format!("MATCH (m:{MOCKUP}) WHERE m.key = $id AND m.ended_ms IS NULL RETURN m, m.status"), json!({ "id": mockup_id })).await?;
        let row = rows.first().ok_or_else(|| RpcError::not_found(format!("no mockup `{mockup_id}`. List the project's mockups with `cx design mockups`.")))?;
        Ok(mockup_of(&graph::row_props(row, &["status"])))
    }

    /// A project's mockups, newest first.
    pub async fn mockups(&self, project_id: &str) -> Result<Vec<Mockup>, RpcError> {
        let rows = self
            .graph
            .query(&format!("MATCH (m:{MOCKUP}) WHERE m.project_id = $project AND m.ended_ms IS NULL RETURN m, m.status"), json!({ "project": project_id }))
            .await?;
        let mut mockups: Vec<Mockup> = rows.iter().map(|row| mockup_of(&graph::row_props(row, &["status"])).mockup).filter(|mockup| !mockup.id.is_empty()).collect();
        mockups.sort_by(|a, b| b.updated_ms.cmp(&a.updated_ms).then_with(|| a.id.cmp(&b.id)));
        Ok(mockups)
    }

    pub async fn put_mockup(&self, record: &MockupRecord) -> Result<(), RpcError> {
        let mockup = &record.mockup;
        let this = gref(MOCKUP, &mockup.id);
        let props = json!({
            "title": mockup.title,
            "project_id": mockup.project_id,
            "session_id": graph::or_null(&mockup.session_id),
            "version": mockup.version,
            "approved_version": graph::or_null(&mockup.approved_version),
            "screen_seq": record.screen_seq,
            "created_ms": mockup.created_ms,
            "updated_ms": mockup.updated_ms,
        });
        let mut edges = vec![edge(this.clone(), "OF", gref("Project", &mockup.project_id))];
        if let Some(session) = mockup.session_id.as_deref().filter(|session| !session.is_empty()) {
            edges.push(edge(this, "FROM", gref("Session", session)));
        }
        self.graph.put(vec![node(MOCKUP, &mockup.id, props, json!({ "status": mockup.status }))], edges).await
    }

    /// A mockup's screens in board order; with `with_gone`, the retired ones too.
    pub async fn screens(&self, mockup_id: &str, with_gone: bool) -> Result<Vec<ScreenRecord>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (s:{SCREEN}) WHERE s.mockup_id = $mockup RETURN s, s.ended_ms"), json!({ "mockup": mockup_id })).await?;
        let mut screens: Vec<ScreenRecord> = rows
            .iter()
            .map(|row| {
                let props = graph::props_of(row.first().unwrap_or(&Value::Null));
                let gone = row.get(1).is_some_and(|ended| !ended.is_null()) || props.get("ended_ms").is_some_and(|ended| !ended.is_null());
                screen_of(&props, gone)
            })
            .filter(|record| !record.screen.id.is_empty() && (with_gone || !record.gone))
            .collect();
        screens.sort_by(|a, b| a.screen.order.cmp(&b.screen.order).then_with(|| a.screen.id.cmp(&b.screen.id)));
        Ok(screens)
    }

    fn screen_batch(record: &ScreenRecord) -> (cc_protocol::contracts::memory::GraphNode, Vec<cc_protocol::contracts::memory::GraphEdge>) {
        let screen = &record.screen;
        let key = screen_key(&screen.mockup_id, &screen.id);
        let this = gref(SCREEN, &key);
        let props = json!({
            "screen_id": screen.id,
            "mockup_id": screen.mockup_id,
            "name": screen.name,
            "width": screen.width,
            "height": screen.height,
            "option_of": graph::or_null(&screen.option_of),
            "position": screen.order,
            "part_seq": record.part_seq,
        });
        let mut edges = vec![edge(this.clone(), "IN", gref(MOCKUP, &screen.mockup_id))];
        if let Some(original) = &screen.option_of {
            edges.push(edge(this, "OPTION_OF", gref(SCREEN, &screen_key(&screen.mockup_id, original))));
        }
        (node(SCREEN, &key, props, json!({})), edges)
    }

    /// Write screens (a retired one comes back).
    pub async fn put_screens(&self, records: &[ScreenRecord]) -> Result<(), RpcError> {
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        // Originals first: an option's edge names its original.
        let mut ordered: Vec<&ScreenRecord> = records.iter().collect();
        ordered.sort_by_key(|record| record.screen.option_of.is_some());
        for record in ordered {
            let (node, links) = Self::screen_batch(record);
            nodes.push(node);
            edges.extend(links);
        }
        self.graph.put(nodes, edges).await
    }

    pub async fn retire_screens(&self, mockup_id: &str, screen_ids: &[String], reason: &str) -> Result<(), RpcError> {
        self.graph.retire(screen_ids.iter().map(|id| gref(SCREEN, &screen_key(mockup_id, id))).collect(), reason).await
    }

    /// A mockup's versions, oldest first.
    pub async fn versions(&self, mockup_id: &str) -> Result<Vec<VersionRecord>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (v:{VERSION}) WHERE v.mockup_id = $mockup AND v.ended_ms IS NULL RETURN v"), json!({ "mockup": mockup_id })).await?;
        let mut versions: Vec<VersionRecord> = rows.iter().map(|row| version_of(&graph::props_of(row.first().unwrap_or(&Value::Null)))).filter(|record| record.version.n > 0).collect();
        versions.sort_by_key(|record| record.version.n);
        Ok(versions)
    }

    pub async fn version(&self, mockup_id: &str, n: u32) -> Result<VersionRecord, RpcError> {
        let rows = self.graph.query(&format!("MATCH (v:{VERSION}) WHERE v.key = $key AND v.ended_ms IS NULL RETURN v"), json!({ "key": version_key(mockup_id, n) })).await?;
        let row = rows.first().ok_or_else(|| RpcError::not_found(format!("mockup `{mockup_id}` has no version {n}.")))?;
        Ok(version_of(&graph::props_of(row.first().unwrap_or(&Value::Null))))
    }

    /// Write a version's node; with `files`, an `Artifact` node for each file it holds.
    pub async fn put_version(&self, mockup_id: &str, record: &VersionRecord, files: &[StoredFile]) -> Result<(), RpcError> {
        let version = &record.version;
        let key = version_key(mockup_id, version.n);
        let this = gref(VERSION, &key);
        // A list holds scalars of one type; an empty one is left out.
        let screens = if record.screens.is_empty() { Value::Null } else { json!(record.screens) };
        let props = json!({
            "mockup_id": mockup_id,
            "n": version.n,
            "sha256": version.sha256,
            "by": version.by,
            "note": graph::or_null(&version.note),
            "created_ms": version.created_ms,
            "approved_ms": graph::or_null(&version.approved_ms),
            "screens": screens,
        });
        let mut nodes = vec![node(VERSION, &key, props, json!({}))];
        let mut edges = vec![edge(this.clone(), "OF", gref(MOCKUP, mockup_id))];
        if !files.is_empty() {
            let machine = self.graph.machine().await?;
            for file in files {
                let artifact = gref(ARTIFACT, &file.path);
                nodes.push(node(ARTIFACT, &file.path, json!({ "path": file.path, "kind": "mockup", "bytes": file.bytes, "mime": file.mime, "created_ms": version.created_ms }), json!({})));
                edges.push(edge(this.clone(), "HAS_FILE", artifact.clone()));
                edges.push(edge(artifact, "ON", machine.clone()));
            }
        }
        self.graph.put(nodes, edges).await
    }

    /// Files exported from a mockup into the home: an `Artifact` node for each.
    pub async fn put_exports(&self, mockup_id: &str, files: &[StoredFile], created_ms: u64) -> Result<(), RpcError> {
        if files.is_empty() {
            return Ok(());
        }
        let machine = self.graph.machine().await?;
        let mockup = gref(MOCKUP, mockup_id);
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        for file in files {
            let artifact = gref(ARTIFACT, &file.path);
            nodes.push(node(ARTIFACT, &file.path, json!({ "path": file.path, "kind": "mockup-export", "bytes": file.bytes, "mime": file.mime, "created_ms": created_ms }), json!({})));
            edges.push(edge(mockup.clone(), "EXPORTED", artifact.clone()));
            edges.push(edge(artifact, "ON", machine.clone()));
        }
        self.graph.put(nodes, edges).await
    }

    /// A mockup's comments, oldest first.
    pub async fn comments(&self, mockup_id: &str) -> Result<Vec<DesignComment>, RpcError> {
        let rows = self
            .graph
            .query(&format!("MATCH (c:{COMMENT}) WHERE c.mockup_id = $mockup AND c.ended_ms IS NULL RETURN c, c.state"), json!({ "mockup": mockup_id }))
            .await?;
        let mut comments: Vec<DesignComment> = rows.iter().map(|row| comment_of(&graph::row_props(row, &["state"]))).filter(|comment| !comment.id.is_empty()).collect();
        comments.sort_by(|a, b| a.created_ms.cmp(&b.created_ms).then_with(|| a.id.cmp(&b.id)));
        Ok(comments)
    }

    pub async fn comment(&self, comment_id: &str) -> Result<DesignComment, RpcError> {
        // A comment on a running page is not a mockup's (`live_comment`).
        let rows = self.graph.query(&format!("MATCH (c:{COMMENT}) WHERE c.key = $id AND c.ended_ms IS NULL AND c.kind IS NULL RETURN c, c.state"), json!({ "id": comment_id })).await?;
        let row = rows.first().ok_or_else(|| RpcError::not_found(format!("no comment `{comment_id}`. List them with `cx design comments <mockup>`.")))?;
        Ok(comment_of(&graph::row_props(row, &["state"])))
    }

    pub async fn put_comments(&self, comments: &[DesignComment]) -> Result<(), RpcError> {
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        for comment in comments {
            let this = gref(COMMENT, &comment.id);
            let props = json!({
                "mockup_id": comment.mockup_id,
                "screen_id": comment.screen_id,
                "part": comment.part,
                "selector": comment.selector,
                "box_x": comment.part_box.x,
                "box_y": comment.part_box.y,
                "box_w": comment.part_box.w,
                "box_h": comment.part_box.h,
                "text": comment.text,
                "version": comment.version,
                "created_ms": comment.created_ms,
            });
            nodes.push(node(COMMENT, &comment.id, props, json!({ "state": comment.state })));
            edges.push(edge(this.clone(), "ON", gref(SCREEN, &screen_key(&comment.mockup_id, &comment.screen_id))));
            if comment.version > 0 {
                edges.push(edge(this, "AT", gref(VERSION, &version_key(&comment.mockup_id, comment.version))));
            }
        }
        self.graph.put(nodes, edges).await
    }

    pub async fn retire(&self, refs: Vec<GraphRef>, reason: &str) -> Result<(), RpcError> {
        self.graph.retire(refs, reason).await
    }

    /// One more record of the edit history.
    pub async fn append_edit(&self, record: &EditRecord) -> Result<(), RpcError> {
        self.graph.append(EDITS_STREAM, vec![to_value(record)?]).await
    }

    // ---- a deleted mockup ----

    /// Retire a mockup's version nodes. Their files stay (bytes are kept until the project goes).
    pub async fn retire_versions(&self, mockup_id: &str) -> Result<(), RpcError> {
        let refs = self.versions(mockup_id).await?.into_iter().map(|record| gref(VERSION, &version_key(mockup_id, record.version.n))).collect();
        self.graph.retire(refs, "its mockup was deleted").await
    }

    /// Every mockup of a project, the retired ones too (their folders are removed with the project).
    pub async fn mockup_ids(&self, project_id: &str) -> Result<Vec<String>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (m:{MOCKUP}) WHERE m.project_id = $project RETURN m.key"), json!({ "project": project_id })).await?;
        Ok(rows.iter().filter_map(|row| row.first().and_then(Value::as_str)).filter(|id| !id.is_empty()).map(str::to_owned).collect())
    }

    /// Retire the `Artifact` nodes of a mockup's version files and exports (their files were removed).
    pub async fn retire_files(&self, mockup_id: &str) -> Result<(), RpcError> {
        let mut refs = Vec::new();
        for cypher in [
            format!("MATCH (v:{VERSION})-[:HAS_FILE]->(a:{ARTIFACT}) WHERE v.mockup_id = $mockup AND a.ended_ms IS NULL RETURN a.key"),
            format!("MATCH (m:{MOCKUP})-[:EXPORTED]->(a:{ARTIFACT}) WHERE m.key = $mockup AND a.ended_ms IS NULL RETURN a.key"),
        ] {
            let rows = self.graph.query(&cypher, json!({ "mockup": mockup_id })).await?;
            refs.extend(rows.iter().filter_map(|row| row.first().and_then(Value::as_str)).map(|key| gref(ARTIFACT, key)));
        }
        self.graph.retire(refs, "its files were removed with the project").await
    }

    // ---- notes ----

    /// A mockup's notes, oldest first.
    pub async fn notes(&self, mockup_id: &str) -> Result<Vec<DesignNote>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (n:{NOTE}) WHERE n.mockup_id = $mockup AND n.ended_ms IS NULL RETURN n"), json!({ "mockup": mockup_id })).await?;
        let mut notes: Vec<DesignNote> = rows.iter().map(|row| note_of(&graph::props_of(row.first().unwrap_or(&Value::Null)))).filter(|note| !note.id.is_empty()).collect();
        notes.sort_by(|a, b| a.created_ms.cmp(&b.created_ms).then_with(|| a.id.cmp(&b.id)));
        Ok(notes)
    }

    pub async fn note(&self, note_id: &str) -> Result<DesignNote, RpcError> {
        let rows = self.graph.query(&format!("MATCH (n:{NOTE}) WHERE n.key = $id AND n.ended_ms IS NULL RETURN n"), json!({ "id": note_id })).await?;
        let row = rows.first().ok_or_else(|| RpcError::not_found(format!("no note `{note_id}`. Read the mockup for its notes.")))?;
        Ok(note_of(&graph::props_of(row.first().unwrap_or(&Value::Null))))
    }

    pub async fn put_note(&self, note: &DesignNote) -> Result<(), RpcError> {
        let props = json!({ "mockup_id": note.mockup_id, "x": note.x, "y": note.y, "w": note.w, "h": note.h, "text": note.text, "tone": note.tone, "created_ms": note.created_ms });
        self.graph.put(vec![node(NOTE, &note.id, props, json!({}))], vec![edge(gref(NOTE, &note.id), "ON", gref(MOCKUP, &note.mockup_id))]).await
    }

    // ---- a project's styles ----

    /// The project's style set; None while its files were never read.
    pub async fn style_set(&self, project_id: &str) -> Result<Option<StyleSetRecord>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (s:{STYLE_SET}) WHERE s.key = $project AND s.ended_ms IS NULL RETURN s"), json!({ "project": project_id })).await?;
        Ok(rows.first().map(|row| {
            let props = graph::props_of(row.first().unwrap_or(&Value::Null));
            StyleSetRecord { read_ms: graph::number(&props, "read_ms"), sources: graph::texts(&props, "sources") }
        }))
    }

    /// Write the style set's node (it must be there before a token or a part links to it). With
    /// `read`, the time and the files of a read of the project's code; without, both stay.
    pub async fn put_style_set(&self, project_id: &str, read: Option<&StyleSetRecord>) -> Result<(), RpcError> {
        let mut props = json!({ "project_id": project_id });
        if let Some(read) = read {
            props["read_ms"] = json!(read.read_ms);
            // A list holds scalars of one type; an empty one is left out.
            props["sources"] = if read.sources.is_empty() { Value::Null } else { json!(read.sources) };
        }
        self.graph.put(vec![node(STYLE_SET, project_id, props, json!({}))], vec![edge(gref(STYLE_SET, project_id), "OF", gref("Project", project_id))]).await
    }

    /// The project's tokens, in their order.
    pub async fn tokens(&self, project_id: &str) -> Result<Vec<TokenRecord>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (t:{TOKEN}) WHERE t.project_id = $project AND t.ended_ms IS NULL RETURN t"), json!({ "project": project_id })).await?;
        let mut tokens: Vec<TokenRecord> = rows
            .iter()
            .map(|row| {
                let props = graph::props_of(row.first().unwrap_or(&Value::Null));
                TokenRecord {
                    token: Token { name: graph::text(&props, "name"), kind: graph::text(&props, "kind"), value: graph::text(&props, "value"), source: graph::text(&props, "source") },
                    origin: graph::opt_text(&props, "origin").unwrap_or_else(|| origins::CODE.to_owned()),
                    position: graph::number(&props, "position") as u32,
                }
            })
            .filter(|record| !record.token.name.is_empty())
            .collect();
        tokens.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.token.name.cmp(&b.token.name)));
        Ok(tokens)
    }

    pub async fn put_tokens(&self, project_id: &str, tokens: &[TokenRecord]) -> Result<(), RpcError> {
        let set = gref(STYLE_SET, project_id);
        for batch in tokens.chunks(BATCH / 2) {
            let mut nodes = Vec::with_capacity(batch.len());
            let mut edges = Vec::with_capacity(batch.len());
            for record in batch {
                let key = style_key(project_id, &record.token.name);
                let props = json!({
                    "project_id": project_id,
                    "name": record.token.name,
                    "kind": record.token.kind,
                    "value": record.token.value,
                    "source": record.token.source,
                    "origin": record.origin,
                    "position": record.position,
                });
                nodes.push(node(TOKEN, &key, props, json!({})));
                edges.push(edge(gref(TOKEN, &key), "IN", set.clone()));
            }
            self.graph.put(nodes, edges).await?;
        }
        Ok(())
    }

    /// The project's parts, in their order. A part's markup is read from its file by the caller.
    pub async fn parts(&self, project_id: &str) -> Result<Vec<PartRecord>, RpcError> {
        let rows = self.graph.query(&format!("MATCH (p:{PART}) WHERE p.project_id = $project AND p.ended_ms IS NULL RETURN p"), json!({ "project": project_id })).await?;
        let mut parts: Vec<PartRecord> = rows
            .iter()
            .map(|row| {
                let props = graph::props_of(row.first().unwrap_or(&Value::Null));
                PartRecord {
                    part: Part { name: graph::text(&props, "name"), source: graph::text(&props, "source"), html: None },
                    origin: graph::opt_text(&props, "origin").unwrap_or_else(|| origins::CODE.to_owned()),
                    position: graph::number(&props, "position") as u32,
                    html_path: graph::opt_text(&props, "html_path"),
                }
            })
            .filter(|record| !record.part.name.is_empty())
            .collect();
        parts.sort_by(|a, b| a.position.cmp(&b.position).then_with(|| a.part.name.cmp(&b.part.name)));
        Ok(parts)
    }

    /// Write parts; a part with a markup file gets an `Artifact` node naming it.
    pub async fn put_parts(&self, project_id: &str, parts: &[PartRecord], created_ms: u64) -> Result<(), RpcError> {
        if parts.is_empty() {
            return Ok(());
        }
        let set = gref(STYLE_SET, project_id);
        let machine = self.graph.machine().await?;
        for batch in parts.chunks(BATCH / 5) {
            let mut nodes = Vec::new();
            let mut edges = Vec::new();
            for record in batch {
                let key = style_key(project_id, &record.part.name);
                let this = gref(PART, &key);
                let props = json!({
                    "project_id": project_id,
                    "name": record.part.name,
                    "source": record.part.source,
                    "origin": record.origin,
                    "position": record.position,
                    "html_path": graph::or_null(&record.html_path),
                });
                nodes.push(node(PART, &key, props, json!({})));
                edges.push(edge(this.clone(), "IN", set.clone()));
                if let Some(path) = &record.html_path {
                    let bytes = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
                    nodes.push(node(ARTIFACT, path, json!({ "path": path, "kind": "part", "bytes": bytes, "mime": "text/html; charset=utf-8", "created_ms": created_ms }), json!({})));
                    edges.push(edge(this, "HAS_FILE", gref(ARTIFACT, path)));
                    edges.push(edge(gref(ARTIFACT, path), "ON", machine.clone()));
                }
            }
            self.graph.put(nodes, edges).await?;
        }
        Ok(())
    }

    /// Retire tokens and parts by name, and the `Artifact` nodes of the parts' markup files.
    pub async fn retire_styles(&self, project_id: &str, tokens: &[String], parts: &[PartRecord], reason: &str) -> Result<(), RpcError> {
        let mut refs: Vec<GraphRef> = tokens.iter().map(|name| gref(TOKEN, &style_key(project_id, name))).collect();
        for record in parts {
            refs.push(gref(PART, &style_key(project_id, &record.part.name)));
            if let Some(path) = &record.html_path {
                refs.push(gref(ARTIFACT, path));
            }
        }
        for batch in refs.chunks(BATCH) {
            self.graph.retire(batch.to_vec(), reason).await?;
        }
        Ok(())
    }

    /// Retire the `Artifact` nodes of parts' markup files that were removed.
    pub async fn retire_part_files(&self, paths: &[String]) -> Result<(), RpcError> {
        self.graph.retire(paths.iter().map(|path| gref(ARTIFACT, path)).collect(), "its part has no markup any more").await
    }

    // ---- comments on a running page ----

    /// A project's live comments, oldest first.
    pub async fn live_comments(&self, project_id: &str) -> Result<Vec<LiveComment>, RpcError> {
        let rows = self
            .graph
            .query(&format!("MATCH (c:{COMMENT}) WHERE c.project_id = $project AND c.kind = $kind AND c.ended_ms IS NULL RETURN c, c.state"), json!({ "project": project_id, "kind": PAGE_COMMENT }))
            .await?;
        let mut comments: Vec<LiveComment> = rows.iter().map(|row| live_comment_of(&graph::row_props(row, &["state"]))).filter(|comment| !comment.id.is_empty()).collect();
        comments.sort_by(|a, b| a.created_ms.cmp(&b.created_ms).then_with(|| a.id.cmp(&b.id)));
        Ok(comments)
    }

    pub async fn live_comment(&self, comment_id: &str) -> Result<LiveComment, RpcError> {
        let rows = self
            .graph
            .query(&format!("MATCH (c:{COMMENT}) WHERE c.key = $id AND c.kind = $kind AND c.ended_ms IS NULL RETURN c, c.state"), json!({ "id": comment_id, "kind": PAGE_COMMENT }))
            .await?;
        let row = rows.first().ok_or_else(|| RpcError::not_found(format!("no comment `{comment_id}` on the running app. List them with `design.live.comment.list`.")))?;
        Ok(live_comment_of(&graph::row_props(row, &["state"])))
    }

    /// Write live comments with their page (made when it is new) and the file of their crop.
    pub async fn put_live_comments(&self, comments: &[LiveComment]) -> Result<(), RpcError> {
        let mut nodes = Vec::new();
        let mut edges = Vec::new();
        let cropped = comments.iter().any(|comment| comment.crop_path.as_deref().is_some_and(|path| !path.is_empty()));
        let machine = if cropped { Some(self.graph.machine().await?) } else { None };
        let mut pages = std::collections::HashSet::new();
        for comment in comments {
            let page_key = page_key(&comment.preview_id, &comment.route);
            let page = gref(PAGE, &page_key);
            if pages.insert(page_key.clone()) {
                nodes.push(node(PAGE, &page_key, json!({ "project_id": comment.project_id, "preview_id": comment.preview_id, "route": comment.route }), json!({})));
                edges.push(edge(page.clone(), "OF", gref("Preview", &comment.preview_id)));
            }
            let this = gref(COMMENT, &comment.id);
            let source = comment.source.as_ref().filter(|source| !source.file.is_empty());
            let area = comment.area.unwrap_or_default();
            // A list holds scalars of one type; an empty one is left out.
            let steps = if comment.steps.is_empty() { Value::Null } else { json!(comment.steps) };
            let props = json!({
                "kind": PAGE_COMMENT,
                "project_id": comment.project_id,
                "preview_id": comment.preview_id,
                "page_key": page_key,
                "route": comment.route,
                "device": graph::or_null(&comment.device),
                "landscape": comment.landscape,
                "selector": comment.selector,
                "text_hash": comment.text_hash,
                "tag": comment.tag,
                "source": source.map(|source| json!(format!("{}:{}:{}", source.file, source.line, source.col))).unwrap_or(Value::Null),
                "tier": source.map(|source| json!(source.tier)).unwrap_or(Value::Null),
                "box_x": comment.part_box.x,
                "box_y": comment.part_box.y,
                "box_w": comment.part_box.w,
                "box_h": comment.part_box.h,
                "area_x": comment.area.map(|_| json!(area.x)).unwrap_or(Value::Null),
                "area_y": comment.area.map(|_| json!(area.y)).unwrap_or(Value::Null),
                "area_w": comment.area.map(|_| json!(area.w)).unwrap_or(Value::Null),
                "area_h": comment.area.map(|_| json!(area.h)).unwrap_or(Value::Null),
                "text": comment.text,
                "crop_path": graph::or_null(&comment.crop_path),
                "steps": steps,
                "created_ms": comment.created_ms,
            });
            nodes.push(node(COMMENT, &comment.id, props, json!({ "state": comment.state })));
            edges.push(edge(this.clone(), "ON", page));
            if let (Some(path), Some(machine)) = (comment.crop_path.as_deref().filter(|path| !path.is_empty()), machine.as_ref()) {
                let bytes = std::fs::metadata(path).map(|meta| meta.len()).unwrap_or(0);
                nodes.push(node(ARTIFACT, path, json!({ "path": path, "kind": "live-comment", "bytes": bytes, "mime": "image/jpeg", "created_ms": comment.created_ms }), json!({})));
                edges.push(edge(this.clone(), "HAS_FILE", gref(ARTIFACT, path)));
                edges.push(edge(gref(ARTIFACT, path), "ON", machine.clone()));
            }
        }
        self.graph.put(nodes, edges).await
    }

    /// Retire live comments, with the `Artifact` nodes of their crops.
    pub async fn retire_live_comments(&self, comments: &[LiveComment], reason: &str) -> Result<(), RpcError> {
        let mut refs = Vec::new();
        for comment in comments {
            refs.push(gref(COMMENT, &comment.id));
            if let Some(path) = comment.crop_path.as_deref().filter(|path| !path.is_empty()) {
                refs.push(gref(ARTIFACT, path));
            }
        }
        for batch in refs.chunks(BATCH) {
            self.graph.retire(batch.to_vec(), reason).await?;
        }
        Ok(())
    }

    /// Retire a project's pages of its running app (`(:Page)-[:OF]->(:Preview)`), once their
    /// comments are retired.
    pub async fn retire_pages(&self, project_id: &str, reason: &str) -> Result<(), RpcError> {
        let rows = self.graph.query(&format!("MATCH (p:{PAGE}) WHERE p.project_id = $project AND p.ended_ms IS NULL RETURN p.key"), json!({ "project": project_id })).await?;
        let refs: Vec<GraphRef> = rows.iter().filter_map(|row| row.first().and_then(Value::as_str)).map(|key| gref(PAGE, key)).collect();
        for batch in refs.chunks(BATCH) {
            self.graph.retire(batch.to_vec(), reason).await?;
        }
        Ok(())
    }

    /// One more record of the hand edits on running pages.
    pub async fn append_live_edit(&self, record: &LiveEditRecord) -> Result<(), RpcError> {
        self.graph.append(LIVE_EDITS_STREAM, vec![to_value(record)?]).await
    }

    /// The project is gone: its style set, tokens and parts are retired.
    pub async fn retire_style_set(&self, project_id: &str) -> Result<(), RpcError> {
        let tokens: Vec<String> = self.tokens(project_id).await?.into_iter().map(|record| record.token.name).collect();
        let parts = self.parts(project_id).await?;
        self.retire_styles(project_id, &tokens, &parts, "its project was deleted").await?;
        self.graph.retire(vec![gref(STYLE_SET, project_id)], "its project was deleted").await
    }
}

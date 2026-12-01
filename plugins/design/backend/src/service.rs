//! The plugin's state and its method dispatch; mockups, screens, versions, options and approval.
//!
//! Every change to a mockup's screens makes a new version: the files of every screen it holds are
//! written to a new directory (`files`), the version and the records it changes go to the graph
//! (`store`), the edit goes to the history stream, and `design.changed` is published. Changes to
//! the store run one after another, in the order they arrive, on the one writer task (`writer`), so
//! two edits never build on the same version: each queued method hands its `*_now` method to it.

use crate::files::{Files, ScreenContent};
use crate::frame::Frame;
use crate::graph::{Graph, gref};
use crate::html::{Document, Node, op_name};
use crate::store::{self, MockupRecord, ScreenRecord, Store, VersionRecord};
use crate::writer::Writer;
use cc_protocol::contracts::design::{
    ApproveResult, AssetReadParams, AssetReadResult, Changed, DEFAULT_HEIGHT, DEFAULT_WIDTH, DesignNote, EditRecord, Mockup, MockupCreateParams, MockupGetResult,
    MockupListParams, MockupListResult, MockupParams, MockupResult, MockupVersion, NoteCreateParams, NoteEditParams, NoteParams, NoteResult, Op, OptionCreateParams,
    OutlineNode, OutlineResult, Screen, ScreenEditParams, ScreenEditResult, ScreenParams, ScreenReadParams, ScreenReadResult, ScreenWriteParams, ScreenWriteResult,
    ScreensEditParams, ScreensEditResult, ScreensResult, ServerResult, VersionRestoreParams, VersionResult, authors, boards, change_kinds, comment_states, methods, note_tones, shared, status, topics,
};
use cc_protocol::contracts::now_ms;
use cc_protocol::{BoxFuture, PluginEnv, RpcError, parse_params, to_value};
use serde_json::{Value, json};
use std::collections::HashSet;
use std::path::PathBuf;
use std::sync::Arc;

/// The methods a command in the model's shells may call (`cx design ...`, `cx call design...`):
/// reading, writing and checking mockups. Sending comments to a session, approving and deleting
/// stay with the person.
pub const COMMANDS: &[&str] = &[
    methods::MOCKUP_CREATE,
    methods::MOCKUP_LIST,
    methods::MOCKUP_GET,
    methods::SCREEN_READ,
    methods::SCREEN_WRITE,
    methods::SCREEN_EDIT,
    methods::SCREENS_EDIT,
    methods::COMMENT_LIST,
    methods::COMMENT_EDIT,
    methods::OPTION_CREATE,
    methods::STYLES_READ,
    methods::CAPTURE_RUN,
    methods::COMPARE_RUN,
    methods::EXPORT_RUN,
    methods::IMPORT_RUN,
    methods::ICONS_LIST,
    methods::ICONS_READ,
    methods::OUTLINE,
    methods::SERVE_RESOLVE,
    methods::SERVER,
    methods::LIVE_COMMENT_LIST,
];

pub const PROVIDES: &[&str] = &[
    methods::MOCKUP_CREATE,
    methods::MOCKUP_LIST,
    methods::MOCKUP_GET,
    methods::MOCKUP_DELETE,
    methods::SCREEN_READ,
    methods::SCREEN_WRITE,
    methods::SCREEN_EDIT,
    methods::SCREENS_EDIT,
    methods::SCREEN_DELETE,
    methods::VERSION_RESTORE,
    methods::COMMENT_CREATE,
    methods::COMMENT_LIST,
    methods::COMMENT_EDIT,
    methods::COMMENT_DELETE,
    methods::COMMENT_SEND,
    methods::OPTION_CREATE,
    methods::OPTION_USE,
    methods::APPROVE,
    methods::STYLES_READ,
    methods::CAPTURE_RUN,
    methods::COMPARE_RUN,
    methods::EXPORT_RUN,
    methods::IMPORT_RUN,
    methods::ICONS_LIST,
    methods::ICONS_READ,
    methods::NOTE_CREATE,
    methods::NOTE_EDIT,
    methods::NOTE_DELETE,
    methods::OUTLINE,
    methods::SERVE_RESOLVE,
    methods::SERVER,
    methods::SHARES,
    methods::SKILLS,
    methods::SKILL,
    methods::LIVE_COMMENT_CREATE,
    methods::LIVE_COMMENT_LIST,
    methods::LIVE_COMMENT_EDIT,
    methods::LIVE_COMMENT_DELETE,
    methods::LIVE_COMMENT_SEND,
    methods::LIVE_EDIT,
    methods::LIVE_KEEP,
    methods::LIVE_UNDO,
    methods::LIVE_REDO,
    methods::LIVE_HANDOFF,
    methods::LIVE_CROP_READ,
    shared::LIST,
    shared::GET,
    shared::SCREEN_READ,
    shared::COMMENT_LIST,
    shared::CREATE,
    shared::SCREEN_CREATE,
    shared::COMMENT_CREATE,
    shared::SCREEN_EDIT,
    shared::COMMENT_EDIT,
    shared::COMPARE_RUN,
    shared::EXPORT_RUN,
    boards::LIST,
    boards::GET,
    boards::SCREEN_READ,
    boards::ASSET_READ,
    boards::COMMENT_LIST,
    boards::COMMENT_SEND,
    crate::share::PAGE_READ,
    crate::share::LIVE_COMMENT_SEND,
];

/// What one new version is made for.
pub struct Commit<'a> {
    /// write | edit | delete | restore | option | use
    pub kind: &'a str,
    pub by: &'a str,
    pub note: Option<String>,
    pub screen_id: Option<String>,
    pub ops: Vec<Op>,
    /// The version whose assets the new one takes; the current version's when absent.
    pub assets_version: Option<u32>,
    /// A folder whose files become the new version's assets instead (an import's own).
    pub assets_dir: Option<PathBuf>,
}

pub struct Core {
    pub env: PluginEnv,
    pub frame: Frame,
    pub store: Store,
    pub files: Files,
    /// Changes to the store run one after another, on its one task.
    writer: Writer,
    base_url: tokio::sync::OnceCell<String>,
    /// Every `design.changed` as JSON text, for the page server's `/events`.
    pub events: tokio::sync::broadcast::Sender<String>,
}

pub fn new_id(prefix: &str) -> String {
    let unique = uuid::Uuid::new_v4().simple().to_string();
    format!("{prefix}-{}", &unique[..12])
}

fn positive(value: Option<u32>) -> Option<u32> {
    value.filter(|value| *value > 0)
}

impl Core {
    pub fn new(env: PluginEnv, frame: Frame) -> Arc<Self> {
        let graph = Arc::new(Graph::new(frame.clone()));
        let (events, _) = tokio::sync::broadcast::channel(256);
        Arc::new(Self {
            files: Files::new(&env.home),
            env,
            frame,
            store: Store::new(graph),
            writer: Writer::start(),
            base_url: tokio::sync::OnceCell::new(),
            events,
        })
    }

    /// Where the pages are served; the server starts with the first call.
    pub async fn base_url(self: &Arc<Self>) -> Result<String, RpcError> {
        self.base_url.get_or_try_init(|| crate::server::start(self.clone())).await.cloned()
    }

    /// Publish `design.changed` to the frame and to the page server's listeners.
    pub fn changed(&self, mockup_id: &str, screen_id: Option<&str>, version: Option<u32>, kind: &str) {
        let change = Changed { mockup_id: mockup_id.to_owned(), screen_id: screen_id.map(str::to_owned), version, kind: kind.to_owned() };
        if let Ok(value) = to_value(&change) {
            // No listener on `/events` is no error.
            let _ = self.events.send(value.to_string());
            // The same change for members who follow this board (`mesh.follow` takes only the
            // shared service's topics, and passes an event on by its `scope`).
            let mut shared = value.clone();
            shared["scope"] = Value::String(format!("board:{mockup_id}"));
            self.frame.publish(crate::remote::BOARDS_CHANGED, shared);
            self.frame.publish(topics::CHANGED, value);
        }
    }

    /// Serve one method: a contract method, or the shared service's name for one. The future is
    /// boxed: the page server calls this, and this starts the page server, so neither's type may
    /// hold the other's.
    pub fn dispatch(self: &Arc<Self>, method: &str, params: Value) -> BoxFuture<'static, Result<Value, RpcError>> {
        let core = self.clone();
        let method = method.to_owned();
        Box::pin(async move { core.serve(&method, params).await })
    }

    async fn serve(self: &Arc<Self>, method: &str, params: Value) -> Result<Value, RpcError> {
        let method = match method {
            shared::LIST => methods::MOCKUP_LIST,
            shared::GET => methods::MOCKUP_GET,
            shared::SCREEN_READ => methods::SCREEN_READ,
            shared::COMMENT_LIST => methods::COMMENT_LIST,
            shared::CREATE => methods::MOCKUP_CREATE,
            shared::SCREEN_CREATE => methods::SCREEN_WRITE,
            shared::COMMENT_CREATE => methods::COMMENT_CREATE,
            shared::SCREEN_EDIT => methods::SCREEN_EDIT,
            shared::COMMENT_EDIT => methods::COMMENT_EDIT,
            shared::COMPARE_RUN => methods::COMPARE_RUN,
            shared::EXPORT_RUN => methods::EXPORT_RUN,
            boards::SCREEN_READ => methods::SCREEN_READ,
            boards::COMMENT_LIST => methods::COMMENT_LIST,
            other => other,
        };
        match method {
            // What another computer's board and a guest's browser ask (`remote.rs`).
            boards::LIST => self.boards_list(params).await,
            boards::COMMENT_SEND => to_value(&self.comment_from(params).await?),
            crate::share::PAGE_READ => to_value(&self.page_read(params).await?),
            crate::share::LIVE_COMMENT_SEND => self.live_comment_receive(params).await,
            methods::MOCKUP_CREATE => to_value(&self.mockup_create(parse_params(params)?).await?),
            methods::MOCKUP_LIST => {
                let p: MockupListParams = parse_params(params)?;
                to_value(&MockupListResult { mockups: self.store.mockups(&p.project_id).await? })
            }
            methods::MOCKUP_GET => to_value(&self.mockup_get(parse_params(params)?).await?),
            methods::MOCKUP_DELETE => self.mockup_delete(parse_params(params)?).await,
            methods::SCREEN_READ => to_value(&self.screen_read(parse_params(params)?).await?),
            methods::SCREEN_WRITE => to_value(&self.screen_write(parse_params(params)?).await?),
            methods::SCREEN_EDIT => to_value(&self.screen_edit(parse_params(params)?).await?),
            methods::SCREENS_EDIT => to_value(&self.screens_edit(parse_params(params)?).await?),
            methods::SCREEN_DELETE => self.screen_delete(parse_params(params)?).await,
            methods::VERSION_RESTORE => to_value(&self.version_restore(parse_params(params)?).await?),
            methods::COMMENT_CREATE => to_value(&self.comment_create(parse_params(params)?).await?),
            methods::COMMENT_LIST => to_value(&self.comment_list(parse_params(params)?).await?),
            methods::COMMENT_EDIT => to_value(&self.comment_edit(parse_params(params)?).await?),
            methods::COMMENT_DELETE => self.comment_delete(parse_params(params)?).await,
            methods::COMMENT_SEND => to_value(&self.comment_send(parse_params(params)?).await?),
            methods::OPTION_CREATE => to_value(&self.option_create(parse_params(params)?).await?),
            methods::OPTION_USE => to_value(&self.option_use(parse_params(params)?).await?),
            methods::APPROVE => to_value(&self.approve(parse_params(params)?).await?),
            methods::STYLES_READ => to_value(&crate::styles::read(self, parse_params(params)?).await?),
            methods::CAPTURE_RUN => to_value(&crate::capture::run(self, parse_params(params)?).await?),
            methods::COMPARE_RUN => to_value(&crate::compare::run(self, parse_params(params)?).await?),
            methods::EXPORT_RUN => to_value(&crate::export::run(self, parse_params(params)?).await?),
            methods::IMPORT_RUN => to_value(&crate::import::run(self, parse_params(params)?).await?),
            methods::ICONS_LIST => to_value(&crate::icons::list(self, parse_params(params)?).await?),
            methods::ICONS_READ => to_value(&crate::icons::read(self, parse_params(params)?).await?),
            methods::NOTE_CREATE => to_value(&self.note_create(parse_params(params)?).await?),
            methods::NOTE_EDIT => to_value(&self.note_edit(parse_params(params)?).await?),
            methods::NOTE_DELETE => self.note_delete(parse_params(params)?).await,
            methods::OUTLINE => to_value(&self.outline(parse_params(params)?).await?),
            methods::SERVE_RESOLVE => to_value(&crate::serve::resolve(self, parse_params(params)?).await?),
            // What another computer's design plugin reads: no address of this computer's pages.
            boards::GET => {
                let mut mockup = self.mockup_get(parse_params(params)?).await?;
                mockup.base_url = String::new();
                to_value(&mockup)
            }
            boards::ASSET_READ => to_value(&self.asset_read(parse_params(params)?).await?),
            methods::SERVER => to_value(&ServerResult { base_url: self.base_url().await? }),
            methods::SHARES => to_value(&crate::share::shares()),
            methods::SKILLS => to_value(&crate::skills::describe(&self.env)?),
            methods::SKILL => to_value(&crate::skills::skill(&self.env, parse_params(params)?)?),
            methods::LIVE_COMMENT_CREATE => to_value(&self.live_comment_create(parse_params(params)?).await?),
            methods::LIVE_COMMENT_LIST => to_value(&self.live_comment_list(parse_params(params)?).await?),
            methods::LIVE_COMMENT_EDIT => to_value(&self.live_comment_edit(parse_params(params)?).await?),
            methods::LIVE_COMMENT_DELETE => self.live_comment_delete(parse_params(params)?).await,
            methods::LIVE_COMMENT_SEND => to_value(&self.live_comment_send(parse_params(params)?).await?),
            methods::LIVE_EDIT => to_value(&self.live_edit(parse_params(params)?).await?),
            methods::LIVE_KEEP => to_value(&self.live_keep(parse_params(params)?).await?),
            methods::LIVE_UNDO => to_value(&self.live_undo(parse_params(params)?).await?),
            methods::LIVE_REDO => to_value(&self.live_redo(parse_params(params)?).await?),
            methods::LIVE_HANDOFF => to_value(&self.live_handoff(parse_params(params)?).await?),
            methods::LIVE_CROP_READ => to_value(&self.live_crop_read(parse_params(params)?).await?),
            other => Err(RpcError::unknown_method(other)),
        }
    }

    // ---- shared steps ----

    /// A live screen of a mockup.
    pub fn find_screen<'a>(screens: &'a [ScreenRecord], mockup_id: &str, screen_id: &str) -> Result<&'a ScreenRecord, RpcError> {
        screens.iter().find(|record| !record.gone && record.screen.id == screen_id).ok_or_else(|| {
            let known: Vec<&str> = screens.iter().filter(|record| !record.gone).map(|record| record.screen.id.as_str()).collect();
            let known = if known.is_empty() { "it has no screen yet".to_owned() } else { format!("its screens are {}", known.join(", ")) };
            RpcError::not_found(format!("mockup `{mockup_id}` has no screen `{screen_id}`; {known}."))
        })
    }

    /// The content the current version holds of every live screen but those in `except`.
    fn carried(&self, record: &MockupRecord, screens: &[ScreenRecord], except: &[&str]) -> Result<Vec<ScreenContent>, RpcError> {
        let mut out = Vec::new();
        if record.mockup.version == 0 {
            return Ok(out);
        }
        for screen in screens.iter().filter(|screen| !screen.gone && !except.contains(&screen.screen.id.as_str())) {
            if let Some((html, css)) = self.files.read_screen(&record.mockup.id, record.mockup.version, &screen.screen.id)? {
                out.push(ScreenContent { id: screen.screen.id.clone(), html, css });
            }
        }
        Ok(out)
    }

    /// Make the mockup's next version from `contents` (every screen it holds): files, the version
    /// node with its files, the mockup, the history. A new version is a draft again.
    pub async fn commit(&self, record: &mut MockupRecord, contents: &[ScreenContent], commit: Commit<'_>) -> Result<MockupVersion, RpcError> {
        let now = now_ms();
        let mockup_id = record.mockup.id.clone();
        let n = record.mockup.version + 1;
        let assets_version = commit.assets_version.or((record.mockup.version > 0).then_some(record.mockup.version));
        let assets = commit.assets_dir.clone().or_else(|| assets_version.map(|version| self.files.version_dir(&mockup_id, version).join("assets")));
        let written = self.files.write_version(&mockup_id, n, contents, assets.as_deref())?;
        let version = MockupVersion { n, sha256: written.sha256, by: commit.by.to_owned(), note: commit.note.clone(), created_ms: now, approved_ms: None };
        let mut screens: Vec<String> = contents.iter().map(|content| content.id.clone()).collect();
        screens.sort();
        self.store.put_version(&mockup_id, &VersionRecord { version: version.clone(), screens }, &written.files).await?;
        record.mockup.version = n;
        record.mockup.updated_ms = now;
        record.mockup.status = status::DRAFT.to_owned();
        self.store.put_mockup(record).await?;
        let edit = EditRecord {
            mockup_id,
            screen_id: commit.screen_id,
            version: n,
            kind: commit.kind.to_owned(),
            by: commit.by.to_owned(),
            note: commit.note,
            ops: commit.ops,
            ts_ms: now,
        };
        // The version is stored; a history that could not be appended to does not undo it.
        if let Err(error) = self.store.append_edit(&edit).await {
            tracing::warn!("design: version {n} is stored, its history record is not: {}", error.message);
        }
        Ok(version)
    }

    /// After a screen changed: a comment whose part is gone becomes `orphaned`; one whose part is
    /// back becomes `open` again.
    async fn settle_comments(&self, mockup_id: &str, screen_id: &str, doc: &Document) -> Result<(), RpcError> {
        let parts: HashSet<String> = doc.parts().into_iter().collect();
        let mut moved = Vec::new();
        for mut comment in self.store.comments(mockup_id).await?.into_iter().filter(|comment| comment.screen_id == screen_id) {
            let present = parts.contains(&comment.part);
            if !present && (comment.state == comment_states::OPEN || comment.state == comment_states::SENT) {
                comment.state = comment_states::ORPHANED.to_owned();
                moved.push(comment);
            } else if present && comment.state == comment_states::ORPHANED {
                comment.state = comment_states::OPEN.to_owned();
                moved.push(comment);
            }
        }
        if !moved.is_empty() {
            self.store.put_comments(&moved).await?;
            self.changed(mockup_id, Some(screen_id), None, change_kinds::COMMENT);
        }
        Ok(())
    }

    /// Retire the comments on screens that are gone.
    async fn retire_comments(&self, mockup_id: &str, screen_ids: &[String]) -> Result<(), RpcError> {
        let refs = self.store.comments(mockup_id).await?.into_iter().filter(|comment| screen_ids.contains(&comment.screen_id)).map(|comment| gref(store::COMMENT, &comment.id)).collect();
        self.store.retire(refs, "its screen is gone").await
    }

    /// A screen of a version as stored: its record, HTML and CSS.
    pub async fn stored_screen(&self, mockup_id: &str, screen_id: &str, version: Option<u32>) -> Result<(MockupRecord, ScreenRecord, u32, String, String), RpcError> {
        let record = self.store.mockup(mockup_id).await?;
        let n = version.unwrap_or(record.mockup.version);
        if record.mockup.version == 0 {
            return Err(RpcError::not_found(format!("mockup `{mockup_id}` has no screen yet. Write one with the mockup tool.")));
        }
        if n == 0 || n > record.mockup.version {
            return Err(RpcError::not_found(format!("mockup `{mockup_id}` has versions 1 to {}; there is no version {n}.", record.mockup.version)));
        }
        let screens = self.store.screens(mockup_id, true).await?;
        let screen = screens
            .iter()
            .find(|candidate| candidate.screen.id == screen_id)
            .cloned()
            .ok_or_else(|| RpcError::not_found(format!("mockup `{mockup_id}` has no screen `{screen_id}`. See its screens with `cx design mockups`.")))?;
        let (html, css) = self
            .files
            .read_screen(mockup_id, n, screen_id)?
            .ok_or_else(|| RpcError::not_found(format!("version {n} of mockup `{mockup_id}` does not hold screen `{screen_id}`.")))?;
        Ok((record, screen, n, html, css))
    }

    /// One screen as a whole page (the page server's screen route).
    pub async fn screen_page(&self, mockup_id: &str, screen_id: &str, version: Option<u32>) -> Result<String, RpcError> {
        let (_, screen, _, html, css) = self.stored_screen(mockup_id, screen_id, version).await?;
        Ok(Document::parse(&html).page(&css, &screen.screen.name))
    }

    // ---- mockups ----

    pub async fn mockup_create(&self, p: MockupCreateParams) -> Result<MockupResult, RpcError> {
        let title = p.title.trim();
        if title.is_empty() {
            return Err(RpcError::invalid_params("`title` is empty. Give the mockup a short title."));
        }
        if p.project_id.trim().is_empty() {
            return Err(RpcError::invalid_params("`project_id` is empty. A mockup belongs to a project."));
        }
        let now = now_ms();
        let record = MockupRecord {
            mockup: Mockup {
                id: new_id("m"),
                project_id: p.project_id.trim().to_owned(),
                session_id: p.session_id.filter(|session| !session.trim().is_empty()),
                title: title.to_owned(),
                status: status::DRAFT.to_owned(),
                version: 0,
                approved_version: None,
                created_ms: now,
                updated_ms: now,
            },
            screen_seq: 0,
        };
        self.store.put_mockup(&record).await?;
        self.changed(&record.mockup.id, None, None, change_kinds::MOCKUP);
        Ok(MockupResult { mockup: record.mockup })
    }

    pub async fn mockup_get(self: &Arc<Self>, p: MockupParams) -> Result<MockupGetResult, RpcError> {
        let record = self.store.mockup(&p.mockup_id).await?;
        let screens = self.store.screens(&p.mockup_id, false).await?.into_iter().map(|screen| screen.screen).collect();
        let versions = self.store.versions(&p.mockup_id).await?.into_iter().map(|version| version.version).collect();
        let comments = self.store.comments(&p.mockup_id).await?;
        let notes = self.store.notes(&p.mockup_id).await?;
        Ok(MockupGetResult { mockup: record.mockup, screens, versions, comments, notes, base_url: self.base_url().await? })
    }

    pub async fn mockup_delete(self: &Arc<Self>, p: MockupParams) -> Result<Value, RpcError> {
        let core = self.clone();
        self.writer.run(move || async move { core.mockup_delete_now(p).await }).await
    }

    /// Retire the mockup with its screens, comments, notes and versions. The version files stay
    /// as bytes until the project is deleted.
    async fn mockup_delete_now(&self, p: MockupParams) -> Result<Value, RpcError> {
        let record = self.store.mockup(&p.mockup_id).await?;
        let screens: Vec<String> = self.store.screens(&p.mockup_id, false).await?.into_iter().map(|screen| screen.screen.id).collect();
        self.retire_comments(&p.mockup_id, &screens).await?;
        self.store.retire_screens(&p.mockup_id, &screens, "its mockup was deleted").await?;
        let notes = self.store.notes(&p.mockup_id).await?.into_iter().map(|note| gref(store::NOTE, &note.id)).collect();
        self.store.retire(notes, "its mockup was deleted").await?;
        self.store.retire_versions(&p.mockup_id).await?;
        self.store.retire(vec![gref(store::MOCKUP, &record.mockup.id)], "deleted").await?;
        self.changed(&p.mockup_id, None, None, change_kinds::DELETED);
        Ok(json!({}))
    }

    /// The project is gone (`project.deleted`): its mockups are retired with their screens,
    /// comments, notes and versions, and its styles too; then the bytes go: every folder of its
    /// mockups under `<home>/designs` (those of mockups deleted earlier as well) and the folder of
    /// its parts' markup, with the `Artifact` nodes that named the files.
    pub async fn project_deleted(self: &Arc<Self>, project_id: &str) {
        let known = match self.store.mockup_ids(project_id).await {
            Ok(ids) => ids,
            Err(error) => {
                tracing::warn!("design: the mockups of the deleted project {project_id} could not be read: {}", error.message);
                return;
            }
        };
        match self.store.mockups(project_id).await {
            Ok(mockups) => {
                for mockup in mockups {
                    if let Err(error) = self.mockup_delete(MockupParams { mockup_id: mockup.id.clone() }).await {
                        tracing::warn!("design: mockup {} of the deleted project could not be retired: {}", mockup.id, error.message);
                    }
                }
            }
            Err(error) => tracing::warn!("design: the mockups of the deleted project {project_id} could not be listed: {}", error.message),
        }
        for mockup_id in &known {
            if let Err(error) = self.files.remove_mockup(mockup_id) {
                tracing::warn!("design: the files of mockup {mockup_id} could not be removed: {}", error.message);
                continue;
            }
            if let Err(error) = self.store.retire_files(mockup_id).await {
                tracing::warn!("design: the file records of mockup {mockup_id} could not be retired: {}", error.message);
            }
        }
        if let Err(error) = self.store.retire_style_set(project_id).await {
            tracing::warn!("design: the styles of the deleted project {project_id} could not be retired: {}", error.message);
        }
        if let Err(error) = self.files.remove_styles(project_id) {
            tracing::warn!("design: the part files of the deleted project {project_id} could not be removed: {}", error.message);
        }
        self.live_project_deleted(project_id).await;
    }

    // ---- screens ----

    pub async fn screen_read(&self, p: ScreenReadParams) -> Result<ScreenReadResult, RpcError> {
        let (_, screen, _, html, css) = self.stored_screen(&p.mockup_id, &p.screen_id, p.version).await?;
        Ok(ScreenReadResult { screen: screen.screen, html, css })
    }

    pub async fn screen_write(self: &Arc<Self>, p: ScreenWriteParams) -> Result<ScreenWriteResult, RpcError> {
        self.screen_write_with(p, None).await
    }

    /// [`Core::screen_write`], with a folder whose files become the version's assets (the
    /// `assets` folder beside an imported page).
    pub async fn screen_write_with(self: &Arc<Self>, p: ScreenWriteParams, assets_dir: Option<PathBuf>) -> Result<ScreenWriteResult, RpcError> {
        let core = self.clone();
        self.writer.run(move || async move { core.screen_write_now(p, assets_dir).await }).await
    }

    async fn screen_write_now(&self, p: ScreenWriteParams, assets_dir: Option<PathBuf>) -> Result<ScreenWriteResult, RpcError> {
        if !authors::ALL.contains(&p.by.as_str()) {
            return Err(RpcError::invalid_params(format!("`by` is `{}`; it is one of {}.", p.by, authors::ALL.join(", "))));
        }
        let mut doc = Document::parse(&p.html);
        doc.ensure_body();
        let empty = doc.body().is_none_or(|body| {
            body.children.iter().all(|child| match child {
                Node::Element(_) => false,
                Node::Text(text) => text.trim().is_empty(),
                _ => true,
            })
        });
        if empty {
            return Err(RpcError::invalid_params("`html` has no content. Write the screen's markup."));
        }
        let mut record = self.store.mockup(&p.mockup_id).await?;
        let screens = self.store.screens(&p.mockup_id, false).await?;
        let existing = match p.screen_id.as_deref().filter(|id| !id.is_empty()) {
            Some(id) => Some(Self::find_screen(&screens, &p.mockup_id, id)?.clone()),
            None => None,
        };
        let name = p.name.trim();
        let mut target = match existing {
            Some(mut screen) => {
                if !name.is_empty() {
                    screen.screen.name = name.to_owned();
                }
                screen.screen.width = positive(p.width).unwrap_or(screen.screen.width);
                screen.screen.height = positive(p.height).unwrap_or(screen.screen.height);
                screen
            }
            None => {
                record.screen_seq += 1;
                ScreenRecord {
                    screen: Screen {
                        id: format!("s{}", record.screen_seq),
                        mockup_id: p.mockup_id.clone(),
                        name: if name.is_empty() { format!("Screen {}", record.screen_seq) } else { name.to_owned() },
                        width: positive(p.width).unwrap_or(DEFAULT_WIDTH),
                        height: positive(p.height).unwrap_or(DEFAULT_HEIGHT),
                        option_of: None,
                        order: screens.iter().map(|screen| screen.screen.order + 1).max().unwrap_or(0),
                    },
                    part_seq: 0,
                    gone: false,
                }
            }
        };
        // A screen written again keeps its stylesheet unless a new one comes with it.
        let css = match p.css {
            Some(css) => css,
            None if record.mockup.version > 0 => self.files.read_screen(&p.mockup_id, record.mockup.version, &target.screen.id)?.map(|(_, css)| css).unwrap_or_default(),
            None => String::new(),
        };
        let mut seq = target.part_seq;
        doc.stamp(&mut seq);
        target.part_seq = seq;
        let mut contents = self.carried(&record, &screens, &[target.screen.id.as_str()])?;
        contents.push(ScreenContent { id: target.screen.id.clone(), html: doc.to_html(), css });
        let commit = Commit { kind: "write", by: &p.by, note: p.note, screen_id: Some(target.screen.id.clone()), ops: Vec::new(), assets_version: None, assets_dir };
        let version = self.commit(&mut record, &contents, commit).await?;
        self.store.put_screens(std::slice::from_ref(&target)).await?;
        self.settle_comments(&p.mockup_id, &target.screen.id, &doc).await?;
        self.changed(&p.mockup_id, Some(&target.screen.id), Some(version.n), change_kinds::SCREEN);
        Ok(ScreenWriteResult { screen: target.screen, version })
    }

    pub async fn screen_edit(self: &Arc<Self>, p: ScreenEditParams) -> Result<ScreenEditResult, RpcError> {
        let core = self.clone();
        self.writer.run(move || async move { core.screen_edit_now(p).await }).await
    }

    async fn screen_edit_now(&self, p: ScreenEditParams) -> Result<ScreenEditResult, RpcError> {
        if !authors::ALL.contains(&p.by.as_str()) {
            return Err(RpcError::invalid_params(format!("`by` is `{}`; it is one of {}.", p.by, authors::ALL.join(", "))));
        }
        if p.ops.is_empty() {
            return Err(RpcError::invalid_params("`ops` is empty. Give at least one operation."));
        }
        let mut record = self.store.mockup(&p.mockup_id).await?;
        let screens = self.store.screens(&p.mockup_id, false).await?;
        let mut target = Self::find_screen(&screens, &p.mockup_id, &p.screen_id)?.clone();
        let (html, css) = self
            .files
            .read_screen(&p.mockup_id, record.mockup.version, &p.screen_id)?
            .ok_or_else(|| RpcError::not_found(format!("screen `{}` has no content yet. Write it with the mockup tool.", p.screen_id)))?;
        // All or none: the operations run on the parsed copy, which is kept only when all succeed.
        let mut doc = Document::parse(&html);
        doc.ensure_body();
        let mut seq = target.part_seq.max(doc.highest_part());
        let mut made: HashSet<String> = HashSet::new();
        for (index, op) in p.ops.iter().enumerate() {
            match doc.apply(op, &mut seq) {
                Ok(created) => made.extend(created),
                Err(reason) => return Err(RpcError::invalid_params(format!("operation {} ({}): {reason} Nothing was changed.", index + 1, op_name(op)))),
            }
        }
        doc.stamp(&mut seq);
        target.part_seq = seq;
        // What the edit made and is still there, in document order.
        let created: Vec<String> = doc.parts().into_iter().filter(|part| made.contains(part)).collect();
        let html = doc.to_html();
        let mut contents = self.carried(&record, &screens, &[p.screen_id.as_str()])?;
        contents.push(ScreenContent { id: p.screen_id.clone(), html: html.clone(), css });
        let commit = Commit { kind: "edit", by: &p.by, note: p.note, screen_id: Some(p.screen_id.clone()), ops: p.ops, assets_version: None, assets_dir: None };
        let version = self.commit(&mut record, &contents, commit).await?;
        self.store.put_screens(std::slice::from_ref(&target)).await?;
        self.settle_comments(&p.mockup_id, &p.screen_id, &doc).await?;
        self.changed(&p.mockup_id, Some(&p.screen_id), Some(version.n), change_kinds::SCREEN);
        Ok(ScreenEditResult { version, html, created })
    }

    pub async fn screens_edit(self: &Arc<Self>, p: ScreensEditParams) -> Result<ScreensEditResult, RpcError> {
        let core = self.clone();
        self.writer.run(move || async move { core.screens_edit_now(p).await }).await
    }

    /// The same operations on every screen of the mockup, all or none, as one version.
    async fn screens_edit_now(&self, p: ScreensEditParams) -> Result<ScreensEditResult, RpcError> {
        if !authors::ALL.contains(&p.by.as_str()) {
            return Err(RpcError::invalid_params(format!("`by` is `{}`; it is one of {}.", p.by, authors::ALL.join(", "))));
        }
        if p.ops.is_empty() {
            return Err(RpcError::invalid_params("`ops` is empty. Give at least one operation."));
        }
        let mut record = self.store.mockup(&p.mockup_id).await?;
        if record.mockup.version == 0 {
            return Err(RpcError::invalid_params(format!("mockup `{}` has no screen yet. Write one with the mockup tool.", p.mockup_id)));
        }
        let screens = self.store.screens(&p.mockup_id, false).await?;
        let mut contents = Vec::new();
        let mut targets = Vec::new();
        let mut docs = Vec::new();
        for screen in &screens {
            let Some((html, css)) = self.files.read_screen(&p.mockup_id, record.mockup.version, &screen.screen.id)? else { continue };
            let mut target = screen.clone();
            let mut doc = Document::parse(&html);
            doc.ensure_body();
            let mut seq = target.part_seq.max(doc.highest_part());
            for (index, op) in p.ops.iter().enumerate() {
                if let Err(reason) = doc.apply(op, &mut seq) {
                    return Err(RpcError::invalid_params(format!("screen {}, operation {} ({}): {reason} Nothing was changed.", screen.screen.id, index + 1, op_name(op))));
                }
            }
            doc.stamp(&mut seq);
            target.part_seq = seq;
            contents.push(ScreenContent { id: screen.screen.id.clone(), html: doc.to_html(), css });
            targets.push(target);
            docs.push(doc);
        }
        if targets.is_empty() {
            return Err(RpcError::not_found(format!("mockup `{}` has no screen with content. Write one with the mockup tool.", p.mockup_id)));
        }
        let commit = Commit { kind: "edit", by: &p.by, note: p.note, screen_id: None, ops: p.ops, assets_version: None, assets_dir: None };
        let version = self.commit(&mut record, &contents, commit).await?;
        self.store.put_screens(&targets).await?;
        for (target, doc) in targets.iter().zip(&docs) {
            self.settle_comments(&p.mockup_id, &target.screen.id, doc).await?;
            self.changed(&p.mockup_id, Some(&target.screen.id), Some(version.n), change_kinds::SCREEN);
        }
        Ok(ScreensEditResult { version, screens: targets.into_iter().map(|target| target.screen.id).collect() })
    }

    pub async fn screen_delete(self: &Arc<Self>, p: ScreenParams) -> Result<Value, RpcError> {
        let core = self.clone();
        self.writer.run(move || async move { core.screen_delete_now(p).await }).await
    }

    async fn screen_delete_now(&self, p: ScreenParams) -> Result<Value, RpcError> {
        let mut record = self.store.mockup(&p.mockup_id).await?;
        let screens = self.store.screens(&p.mockup_id, false).await?;
        Self::find_screen(&screens, &p.mockup_id, &p.screen_id)?;
        let contents = self.carried(&record, &screens, &[p.screen_id.as_str()])?;
        let commit = Commit { kind: "delete", by: authors::USER, note: None, screen_id: Some(p.screen_id.clone()), ops: Vec::new(), assets_version: None, assets_dir: None };
        let version = self.commit(&mut record, &contents, commit).await?;
        let gone = vec![p.screen_id.clone()];
        self.retire_comments(&p.mockup_id, &gone).await?;
        self.store.retire_screens(&p.mockup_id, &gone, "deleted").await?;
        // Its options stay, as screens of their own.
        let freed: Vec<ScreenRecord> = screens
            .iter()
            .filter(|screen| screen.screen.option_of.as_deref() == Some(p.screen_id.as_str()))
            .cloned()
            .map(|mut screen| {
                screen.screen.option_of = None;
                screen
            })
            .collect();
        if !freed.is_empty() {
            self.store.put_screens(&freed).await?;
        }
        self.changed(&p.mockup_id, Some(&p.screen_id), Some(version.n), change_kinds::DELETED);
        Ok(json!({}))
    }

    // ---- versions ----

    pub async fn version_restore(self: &Arc<Self>, p: VersionRestoreParams) -> Result<VersionResult, RpcError> {
        let core = self.clone();
        self.writer.run(move || async move { core.version_restore_now(p).await }).await
    }

    async fn version_restore_now(&self, p: VersionRestoreParams) -> Result<VersionResult, RpcError> {
        let mut record = self.store.mockup(&p.mockup_id).await?;
        if p.n == 0 || p.n > record.mockup.version {
            return Err(RpcError::not_found(format!("mockup `{}` has versions 1 to {}; there is no version {}.", p.mockup_id, record.mockup.version, p.n)));
        }
        let old = self.store.version(&p.mockup_id, p.n).await?;
        let ids = if old.screens.is_empty() { self.files.screens_in(&p.mockup_id, p.n) } else { old.screens };
        let mut contents = Vec::new();
        for id in &ids {
            if let Some((html, css)) = self.files.read_screen(&p.mockup_id, p.n, id)? {
                contents.push(ScreenContent { id: id.clone(), html, css });
            }
        }
        let all = self.store.screens(&p.mockup_id, true).await?;
        let commit = Commit { kind: "restore", by: authors::USER, note: Some(format!("Restored version {}", p.n)), screen_id: None, ops: Vec::new(), assets_version: Some(p.n), assets_dir: None };
        let version = self.commit(&mut record, &contents, commit).await?;
        // The screens of that version are back; the ones made since are gone.
        let back: Vec<ScreenRecord> = all
            .iter()
            .filter(|screen| ids.contains(&screen.screen.id))
            .cloned()
            .map(|mut screen| {
                screen.gone = false;
                screen
            })
            .collect();
        self.store.put_screens(&back).await?;
        let dropped: Vec<String> = all.iter().filter(|screen| !screen.gone && !ids.contains(&screen.screen.id)).map(|screen| screen.screen.id.clone()).collect();
        self.retire_comments(&p.mockup_id, &dropped).await?;
        self.store.retire_screens(&p.mockup_id, &dropped, "not in the restored version").await?;
        for content in &contents {
            self.settle_comments(&p.mockup_id, &content.id, &Document::parse(&content.html)).await?;
        }
        self.changed(&p.mockup_id, None, Some(version.n), change_kinds::MOCKUP);
        Ok(VersionResult { version })
    }

    // ---- options ----

    pub async fn option_create(self: &Arc<Self>, p: OptionCreateParams) -> Result<ScreensResult, RpcError> {
        let core = self.clone();
        self.writer.run(move || async move { core.option_create_now(p).await }).await
    }

    async fn option_create_now(&self, p: OptionCreateParams) -> Result<ScreensResult, RpcError> {
        let names: Vec<String> = p.names.iter().map(|name| name.trim().to_owned()).filter(|name| !name.is_empty()).collect();
        if names.is_empty() {
            return Err(RpcError::invalid_params("`names` is empty. Give one name per option."));
        }
        let mut record = self.store.mockup(&p.mockup_id).await?;
        let screens = self.store.screens(&p.mockup_id, false).await?;
        let original = Self::find_screen(&screens, &p.mockup_id, &p.screen_id)?.clone();
        // An option of an option is one more option of the same screen.
        let root = original.screen.option_of.clone().unwrap_or_else(|| original.screen.id.clone());
        let (html, css) = self
            .files
            .read_screen(&p.mockup_id, record.mockup.version, &p.screen_id)?
            .ok_or_else(|| RpcError::not_found(format!("screen `{}` has no content yet. Write it with the mockup tool.", p.screen_id)))?;
        let mut contents = self.carried(&record, &screens, &[])?;
        let last = screens.iter().map(|screen| screen.screen.order).max().unwrap_or(0);
        let mut made = Vec::with_capacity(names.len());
        for (index, name) in names.into_iter().enumerate() {
            record.screen_seq += 1;
            let screen = Screen {
                id: format!("s{}", record.screen_seq),
                mockup_id: p.mockup_id.clone(),
                name,
                width: original.screen.width,
                height: original.screen.height,
                option_of: Some(root.clone()),
                order: last + 1 + index as u32,
            };
            contents.push(ScreenContent { id: screen.id.clone(), html: html.clone(), css: css.clone() });
            made.push(ScreenRecord { screen, part_seq: original.part_seq, gone: false });
        }
        let note = format!("{} options of {}", made.len(), original.screen.name);
        let commit = Commit { kind: "option", by: authors::MODEL, note: Some(note), screen_id: Some(root), ops: Vec::new(), assets_version: None, assets_dir: None };
        let version = self.commit(&mut record, &contents, commit).await?;
        self.store.put_screens(&made).await?;
        self.changed(&p.mockup_id, None, Some(version.n), change_kinds::MOCKUP);
        Ok(ScreensResult { screens: made.into_iter().map(|record| record.screen).collect() })
    }

    pub async fn option_use(self: &Arc<Self>, p: ScreenParams) -> Result<MockupResult, RpcError> {
        let core = self.clone();
        self.writer.run(move || async move { core.option_use_now(p).await }).await
    }

    async fn option_use_now(&self, p: ScreenParams) -> Result<MockupResult, RpcError> {
        let mut record = self.store.mockup(&p.mockup_id).await?;
        let screens = self.store.screens(&p.mockup_id, false).await?;
        let mut chosen = Self::find_screen(&screens, &p.mockup_id, &p.screen_id)?.clone();
        let Some(root) = chosen.screen.option_of.clone() else {
            return Err(RpcError::invalid_params(format!("screen `{}` is not an option. Options are made with `design.option.create`.", p.screen_id)));
        };
        let dropped: Vec<String> = screens
            .iter()
            .filter(|screen| screen.screen.id != chosen.screen.id && (screen.screen.id == root || screen.screen.option_of.as_deref() == Some(root.as_str())))
            .map(|screen| screen.screen.id.clone())
            .collect();
        let except: Vec<&str> = dropped.iter().map(String::as_str).collect();
        let contents = self.carried(&record, &screens, &except)?;
        // The chosen option takes the place and the name of the screen it replaces.
        chosen.screen.option_of = None;
        if let Some(original) = screens.iter().find(|screen| screen.screen.id == root) {
            chosen.screen.order = original.screen.order;
            chosen.screen.name = original.screen.name.clone();
        }
        let commit = Commit { kind: "use", by: authors::USER, note: None, screen_id: Some(chosen.screen.id.clone()), ops: Vec::new(), assets_version: None, assets_dir: None };
        let version = self.commit(&mut record, &contents, commit).await?;
        self.store.put_screens(std::slice::from_ref(&chosen)).await?;
        self.retire_comments(&p.mockup_id, &dropped).await?;
        self.store.retire_screens(&p.mockup_id, &dropped, "another option was chosen").await?;
        self.changed(&p.mockup_id, Some(&chosen.screen.id), Some(version.n), change_kinds::MOCKUP);
        Ok(MockupResult { mockup: record.mockup })
    }

    // ---- approval ----

    pub async fn approve(self: &Arc<Self>, p: MockupParams) -> Result<ApproveResult, RpcError> {
        let core = self.clone();
        self.writer.run(move || async move { core.approve_now(p).await }).await
    }

    async fn approve_now(&self, p: MockupParams) -> Result<ApproveResult, RpcError> {
        let mut record = self.store.mockup(&p.mockup_id).await?;
        if record.mockup.version == 0 {
            return Err(RpcError::invalid_params(format!("mockup `{}` has no screen yet, so there is nothing to approve. Write a screen first.", p.mockup_id)));
        }
        let now = now_ms();
        let n = record.mockup.version;
        let mut current = self.store.version(&p.mockup_id, n).await?;
        current.version.approved_ms = Some(now);
        self.store.put_version(&p.mockup_id, &current, &[]).await?;
        record.mockup.status = status::APPROVED.to_owned();
        record.mockup.approved_version = Some(n);
        record.mockup.updated_ms = now;
        self.store.put_mockup(&record).await?;
        let edit = EditRecord { mockup_id: p.mockup_id.clone(), screen_id: None, version: n, kind: "approve".to_owned(), by: authors::USER.to_owned(), note: None, ops: Vec::new(), ts_ms: now };
        if let Err(error) = self.store.append_edit(&edit).await {
            tracing::warn!("design: version {n} is approved, its history record is not stored: {}", error.message);
        }
        self.changed(&p.mockup_id, None, Some(n), change_kinds::APPROVED);
        Ok(ApproveResult { mockup: record.mockup, version: current.version })
    }

    // ---- notes ----

    fn tone(tone: Option<&str>) -> Result<String, RpcError> {
        match tone.map(str::trim).filter(|tone| !tone.is_empty()) {
            None => Ok(note_tones::PLAIN.to_owned()),
            Some(tone) if note_tones::ALL.contains(&tone) => Ok(tone.to_owned()),
            Some(tone) => Err(RpcError::invalid_params(format!("`tone` is `{tone}`; it is one of {}.", note_tones::ALL.join(", ")))),
        }
    }

    /// A note's box: whole numbers are kept as they are, a size is never below zero.
    fn side(value: f64, least: f64) -> f64 {
        if value.is_finite() { value.max(least) } else { least }
    }

    pub async fn note_create(&self, p: NoteCreateParams) -> Result<NoteResult, RpcError> {
        let record = self.store.mockup(&p.mockup_id).await?;
        let note = DesignNote {
            id: new_id("n"),
            mockup_id: record.mockup.id,
            x: Self::side(p.x, f64::MIN),
            y: Self::side(p.y, f64::MIN),
            w: Self::side(p.w, 0.0),
            h: Self::side(p.h, 0.0),
            text: p.text,
            tone: Self::tone(p.tone.as_deref())?,
            created_ms: now_ms(),
        };
        self.store.put_note(&note).await?;
        self.changed(&note.mockup_id, None, None, change_kinds::MOCKUP);
        Ok(NoteResult { note })
    }

    pub async fn note_edit(&self, p: NoteEditParams) -> Result<NoteResult, RpcError> {
        let mut note = self.store.note(&p.note_id).await?;
        if let Some(x) = p.x {
            note.x = Self::side(x, f64::MIN);
        }
        if let Some(y) = p.y {
            note.y = Self::side(y, f64::MIN);
        }
        if let Some(w) = p.w {
            note.w = Self::side(w, 0.0);
        }
        if let Some(h) = p.h {
            note.h = Self::side(h, 0.0);
        }
        if let Some(text) = p.text {
            note.text = text;
        }
        if p.tone.is_some() {
            note.tone = Self::tone(p.tone.as_deref())?;
        }
        self.store.put_note(&note).await?;
        self.changed(&note.mockup_id, None, None, change_kinds::MOCKUP);
        Ok(NoteResult { note })
    }

    pub async fn note_delete(&self, p: NoteParams) -> Result<Value, RpcError> {
        let note = self.store.note(&p.note_id).await?;
        self.store.retire(vec![gref(store::NOTE, &note.id)], "deleted").await?;
        self.changed(&note.mockup_id, None, None, change_kinds::MOCKUP);
        Ok(json!({}))
    }

    // ---- the outline ----

    /// A screen's parts as an outline: each with the part it stands in, its tag and what a
    /// person calls it.
    pub async fn outline(&self, p: ScreenParams) -> Result<OutlineResult, RpcError> {
        let (_, _, _, html, _) = self.stored_screen(&p.mockup_id, &p.screen_id, None).await?;
        let doc = Document::parse(&html);
        let parents = doc.parents();
        let nodes = doc
            .parts()
            .into_iter()
            .filter_map(|part| {
                let element = doc.element(&part)?;
                Some(OutlineNode { parent: parents.get(&part).cloned(), tag: element.name.to_ascii_lowercase(), name: crate::html::label(element), part })
            })
            .collect();
        Ok(OutlineResult { nodes })
    }

    // ---- assets, for another computer's board ----

    pub async fn asset_read(&self, p: AssetReadParams) -> Result<AssetReadResult, RpcError> {
        let record = self.store.mockup(&p.mockup_id).await?;
        let version = p.version.unwrap_or(record.mockup.version);
        let path = self
            .files
            .asset(&p.mockup_id, version, &p.name)
            .ok_or_else(|| RpcError::not_found(format!("version {version} of mockup `{}` has no asset `{}`. Read the screen for the files it names.", p.mockup_id, p.name)))?;
        let bytes = std::fs::read(&path).map_err(|error| RpcError::internal(format!("cannot read {}: {error}", path.display())))?;
        Ok(AssetReadResult { mime: crate::files::mime_of(&p.name).to_owned(), data: crate::browser::base64_encode(&bytes), name: p.name })
    }
}

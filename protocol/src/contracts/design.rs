//! `design@1`: mockups a person designs by chat, by comments and by hand, approves, and gets built
//! exactly as seen (`docs/DESIGN-MODULE-PLAN.md`).
//!
//! - A **mockup** belongs to a project and holds **screens**. A screen is real HTML and CSS.
//! - Every element of a stored screen carries `data-cx="<part id>"` (`p1`, `p2`, ...): stamped by the
//!   design plugin on write, kept across edits, unique per screen. Comments, edits and the build
//!   check address parts by this id; a built page that implements a screen keeps the same values.
//! - Every write or edit makes a new **version** of the mockup: a directory
//!   `<home>/designs/<mockup_id>/v<n>/` holding `<screen_id>.html`, `<screen_id>.css` and
//!   `assets/`, written once and never changed. The graph holds the records (mockups, screens,
//!   versions, comments); stream [`EDITS_STREAM`] holds every edit in order.
//! - The plugin serves the mockups over HTTP on `127.0.0.1` ([`methods::SERVER`]): the board, one
//!   screen as a page, the compare page and present mode.
//!
//! - The project's own look is its **styles**: design tokens and reusable parts, read from its
//!   code and kept as records ([`methods::STYLES_READ`]).
//!
//! JSON is snake_case, ids are strings, times are `*_ms` (Unix milliseconds).

use serde::{Deserialize, Serialize};

pub const CONTRACT: &str = "design@1";

/// The stream every edit of a mockup is appended to, in order (history and undo): one
/// [`EditRecord`] per write, edit, restore, option choice, approval and removal.
pub const EDITS_STREAM: &str = "design.edits";

/// A screen's size when a write names none.
pub const DEFAULT_WIDTH: u32 = 1280;
pub const DEFAULT_HEIGHT: u32 = 800;

/// The attribute that carries a part's id on every element of a stored screen.
pub const PART_ATTR: &str = "data-cx";

pub mod methods {
    /// [`super::MockupCreateParams`] -> [`super::MockupResult`]: a new, empty draft mockup.
    pub const MOCKUP_CREATE: &str = "design.mockup.create";
    /// [`super::MockupListParams`] -> [`super::MockupListResult`], newest first.
    pub const MOCKUP_LIST: &str = "design.mockup.list";
    /// [`super::MockupParams`] -> [`super::MockupGetResult`]: the mockup with its screens, versions
    /// and comments, and where its pages are served.
    pub const MOCKUP_GET: &str = "design.mockup.get";
    /// [`super::MockupParams`] -> `{}`: retires the mockup with its screens and comments (the
    /// version files stay).
    pub const MOCKUP_DELETE: &str = "design.mockup.delete";
    /// [`super::ScreenReadParams`] -> [`super::ScreenReadResult`]: a screen's HTML and CSS, of the
    /// current version or of the one named.
    pub const SCREEN_READ: &str = "design.screen.read";
    /// [`super::ScreenWriteParams`] -> [`super::ScreenWriteResult`]: write a whole screen (a new one
    /// without `screen_id`). Every element is stamped with its part id; a new version results.
    pub const SCREEN_WRITE: &str = "design.screen.write";
    /// [`super::ScreenEditParams`] -> [`super::ScreenEditResult`]: apply [`super::Op`]s to a screen,
    /// all or none; a new version results.
    pub const SCREEN_EDIT: &str = "design.screen.edit";
    /// [`super::ScreensEditParams`] -> [`super::ScreensEditResult`]: apply the same [`super::Op`]s
    /// to every screen of the mockup (a whole-mockup restyle, in practice `set_var`), all or
    /// none, as one new version.
    pub const SCREENS_EDIT: &str = "design.screens.edit";
    /// [`super::ScreenParams`] -> `{}`: retires the screen (a new version without it results).
    pub const SCREEN_DELETE: &str = "design.screen.delete";
    /// [`super::VersionRestoreParams`] -> [`super::VersionResult`]: a new version with the content
    /// of version `n`.
    pub const VERSION_RESTORE: &str = "design.version.restore";
    /// [`super::CommentCreateParams`] -> [`super::CommentResult`]: pin a comment to a part.
    pub const COMMENT_CREATE: &str = "design.comment.create";
    /// [`super::CommentListParams`] -> [`super::CommentListResult`], oldest first.
    pub const COMMENT_LIST: &str = "design.comment.list";
    /// [`super::CommentEditParams`] -> [`super::CommentResult`]: change a comment's text or state.
    pub const COMMENT_EDIT: &str = "design.comment.edit";
    /// [`super::CommentParams`] -> `{}`: retires the comment.
    pub const COMMENT_DELETE: &str = "design.comment.delete";
    /// [`super::CommentSendParams`] -> [`super::CommentSendResult`]: the mockup's open comments as
    /// one message to the session (each with its part's id and markup, and a picture of the part
    /// when the browser can take one); the comments become `sent`.
    pub const COMMENT_SEND: &str = "design.comment.send";
    /// [`super::OptionCreateParams`] -> [`super::ScreensResult`]: one copy of the screen per name,
    /// each an option of it, for the model or the person to fill.
    pub const OPTION_CREATE: &str = "design.option.create";
    /// [`super::ScreenParams`] -> [`super::MockupResult`]: keep this option; its sibling options
    /// and the screen it is an option of are retired, and it takes that screen's place.
    pub const OPTION_USE: &str = "design.option.use";
    /// [`super::MockupParams`] -> [`super::ApproveResult`]: freeze the current version as the
    /// approved one.
    pub const APPROVE: &str = "design.approve";
    /// [`super::StylesReadParams`] -> [`super::StylesReadResult`]: the project's design tokens and
    /// reusable parts. Read from its code (custom properties, token files, the Tailwind theme,
    /// `DESIGN.md`, components of the code graph) and kept as records; answered from the records
    /// while no source file is newer, read again with `refresh`.
    pub const STYLES_READ: &str = "design.styles.read";
    /// [`super::CaptureParams`] -> [`super::CaptureResult`]: a browser tab's page as a clean screen
    /// of a new mockup.
    pub const CAPTURE_RUN: &str = "design.capture.run";
    /// [`super::CompareParams`] -> [`super::CompareResult`]: the built page at `url` against a
    /// screen, part by part.
    pub const COMPARE_RUN: &str = "design.compare.run";
    /// [`super::ExportParams`] -> [`super::ExportResult`]: a mockup or one screen as files.
    pub const EXPORT_RUN: &str = "design.export.run";
    /// [`super::ImportParams`] -> [`super::ImportResult`]: a design file as a new mockup (`pen`,
    /// `fig`, `html`, `svg`), or a token file as the project's tokens (`tokens`, `design-md`).
    pub const IMPORT_RUN: &str = "design.import.run";
    /// [`super::IconsListParams`] -> [`super::IconsListResult`]: the icon sets installed in the
    /// project (`node_modules`), and the icons whose name holds `query`.
    pub const ICONS_LIST: &str = "design.icons.list";
    /// [`super::IconsReadParams`] -> [`super::IconsReadResult`]: one icon as SVG markup without
    /// scripts, event attributes or references outside itself.
    pub const ICONS_READ: &str = "design.icons.read";
    /// [`super::NoteCreateParams`] -> [`super::NoteResult`]: a note on the mockup's board.
    pub const NOTE_CREATE: &str = "design.note.create";
    /// [`super::NoteEditParams`] -> [`super::NoteResult`]: move, resize or rewrite a note.
    pub const NOTE_EDIT: &str = "design.note.edit";
    /// [`super::NoteParams`] -> `{}`: retires the note.
    pub const NOTE_DELETE: &str = "design.note.delete";
    /// [`super::ScreenParams`] -> [`super::OutlineResult`]: a screen's parts as an outline (the
    /// board's layers), in document order.
    pub const OUTLINE: &str = "design.outline";
    /// [`super::ServeResolveParams`] -> [`super::ServeResolveResult`]: how the project is served
    /// for a look, as its language plugins declare it (`lang@1` `servers`): the command and the
    /// address it answers on. Nothing is started.
    pub const SERVE_RESOLVE: &str = "design.serve.resolve";
    /// `{}` -> [`super::ServerResult`]: where the plugin serves its pages.
    pub const SERVER: &str = "design.server";
    /// `{}` -> [`super::super::service::ShareList`]: the service [`super::SERVICE`].
    pub const SHARES: &str = "design.shares";
    /// `{}` -> the plugin's own skills, as `skills@1`'s `Description` (the skill catalog).
    pub const SKILLS: &str = "design.skills";
    /// `{name}` -> `{name, text}`: one of the plugin's skills (`skill://design/<name>`).
    pub const SKILL: &str = "design.skill";

    // ---- the running app (Live): comments and hand edits written back to the source ----

    /// [`super::LiveCommentCreateParams`] -> [`super::LiveCommentResult`]: a comment pinned to an
    /// element of a running page (a preview's route at a device size), with a crop of it.
    pub const LIVE_COMMENT_CREATE: &str = "design.live.comment.create";
    /// [`super::LiveCommentListParams`] -> [`super::LiveCommentListResult`]: a project's comments
    /// on its running app, oldest first (their pins' numbers are their places in this order,
    /// resolved ones left out).
    pub const LIVE_COMMENT_LIST: &str = "design.live.comment.list";
    /// [`super::CommentEditParams`] -> [`super::LiveCommentResult`]: change a live comment's text or
    /// state.
    pub const LIVE_COMMENT_EDIT: &str = "design.live.comment.edit";
    /// [`super::CommentParams`] -> `{}`: retires the live comment.
    pub const LIVE_COMMENT_DELETE: &str = "design.live.comment.delete";
    /// [`super::LiveCommentSendParams`] -> [`super::CommentSendResult`]: the open live comments as
    /// one message to the session, numbered like their pins, each with its source place, the
    /// element's source lines and its crop; they become `sent`.
    pub const LIVE_COMMENT_SEND: &str = "design.live.comment.send";
    /// [`super::LiveEditParams`] -> [`super::LiveEditResult`]: one hand edit of an element of the
    /// running page as an exact change to its source (`lang@1` `rewrite` of the plugin that edits
    /// the file), with the project's tokens. Nothing is saved: the answer carries the new text and
    /// how far it reaches, for the person to keep.
    pub const LIVE_EDIT: &str = "design.live.edit";
    /// [`super::LiveKeepParams`] -> [`super::LiveKeepResult`]: save a kept hand edit
    /// (`tools.save.many`, author `host`): one undoable step.
    pub const LIVE_KEEP: &str = "design.live.keep";
    /// [`super::LiveUndoParams`] -> [`super::LiveUndoResult`]: put a kept hand edit's step back
    /// (`tools.undo`).
    pub const LIVE_UNDO: &str = "design.live.undo";
    /// [`super::LiveRedoParams`] -> [`super::LiveUndoResult`]: the step undone last again
    /// (`tools.redo`).
    pub const LIVE_REDO: &str = "design.live.redo";
    /// [`super::LiveHandoffParams`] -> [`super::LiveHandoffResult`]: one element and the change the
    /// person wants, as one small step for the model (its source lines, the intended change in
    /// words and values, a crop).
    pub const LIVE_HANDOFF: &str = "design.live.handoff";
    /// [`super::CommentParams`] -> [`super::AssetReadResult`]: a live comment's crop as base64
    /// (the rail shows it beside a comment that lost its place).
    pub const LIVE_CROP_READ: &str = "design.live.crop.read";
}

/// The stream every kept hand edit of a running page is appended to, one [`LiveEditRecord`] each.
pub const LIVE_EDITS_STREAM: &str = "design.live.edits";

/// The attribute a stamped development build puts on every element: `<file>:<line>:<col>`
/// (`preview@1`'s `SOURCE_ATTR`; read again here so this contract needs no other).
pub const SOURCE_ATTR: &str = "data-cx-src";

pub mod topics {
    /// [`super::Changed`]: a mockup, a screen or a comment changed.
    pub const CHANGED: &str = "design.changed";
    /// `{project_id, preview_id}`: a comment on the running app was made, changed, sent or
    /// deleted.
    pub const LIVE_CHANGED: &str = "design.live.changed";
    /// [`super::Changed`] with `scope: "board:<mockup id>"`: every `design.changed` again, the
    /// topic members follow (`mesh.follow {topics: ["design.boards."]}`).
    pub const BOARDS_CHANGED: &str = "design.boards.changed";
}

/// The shared service ([`super::service`]): a member of the mesh opens a mockup and comments on it.
pub const SERVICE: &str = "design.mockups";

/// The shared service's methods: the service's name, then the words of the method they stand for.
pub mod shared {
    /// As [`super::methods::MOCKUP_LIST`].
    pub const LIST: &str = "design.mockups.list";
    /// As [`super::methods::MOCKUP_GET`].
    pub const GET: &str = "design.mockups.get";
    /// As [`super::methods::SCREEN_READ`].
    pub const SCREEN_READ: &str = "design.mockups.screen.read";
    /// As [`super::methods::COMMENT_LIST`].
    pub const COMMENT_LIST: &str = "design.mockups.comment.list";
    /// As [`super::methods::MOCKUP_CREATE`].
    pub const CREATE: &str = "design.mockups.create";
    /// As [`super::methods::SCREEN_WRITE`].
    pub const SCREEN_CREATE: &str = "design.mockups.screen.create";
    /// As [`super::methods::COMMENT_CREATE`].
    pub const COMMENT_CREATE: &str = "design.mockups.comment.create";
    /// As [`super::methods::SCREEN_EDIT`].
    pub const SCREEN_EDIT: &str = "design.mockups.screen.edit";
    /// As [`super::methods::COMMENT_EDIT`].
    pub const COMMENT_EDIT: &str = "design.mockups.comment.edit";
    /// As [`super::methods::COMPARE_RUN`].
    pub const COMPARE_RUN: &str = "design.mockups.compare.run";
    /// As [`super::methods::EXPORT_RUN`].
    pub const EXPORT_RUN: &str = "design.mockups.export.run";
}

/// The second shared service: what another computer's design plugin needs to show a mockup on
/// its own board and to comment on it, and a guest's browser to load the board. For apps' own
/// code ([`super::service::Audience::Apps`]), never a model tool.
pub const BOARDS_SERVICE: &str = "design.boards";

/// The methods of [`BOARDS_SERVICE`].
pub mod boards {
    /// As [`super::methods::MOCKUP_LIST`].
    pub const LIST: &str = "design.boards.list";
    /// As [`super::methods::MOCKUP_GET`], without `base_url` (the pages are served on the
    /// provider's own computer only).
    pub const GET: &str = "design.boards.get";
    /// As [`super::methods::SCREEN_READ`].
    pub const SCREEN_READ: &str = "design.boards.screen.read";
    /// [`super::AssetReadParams`] -> [`super::AssetReadResult`]: one file of a version's assets.
    pub const ASSET_READ: &str = "design.boards.asset.read";
    /// As [`super::methods::COMMENT_LIST`].
    pub const COMMENT_LIST: &str = "design.boards.comment.list";
    /// [`super::CommentCreateParams`] -> [`super::CommentResult`]: a comment of the calling
    /// member's own, pinned to a part (`send`: the one change a member on another computer may
    /// make).
    pub const COMMENT_SEND: &str = "design.boards.comment.send";
    /// `{mockup_id, path}` -> `service::PageFile`: one file of the board's
    /// read-only page for a guest's browser (`service::PAGE_READ`).
    pub const PAGE_READ: &str = "design.boards.page.read";
    /// `{preview_id, comments}` -> `{sent, kept}`: comments on a running app of the provider's
    /// computer, made on another computer's view of it; kept there and sent to its conversation.
    pub const LIVE_COMMENT_SEND: &str = "design.boards.live.comment.send";
}

/// A note's `tone` (its colour on the board, by name).
pub mod note_tones {
    pub const PLAIN: &str = "plain";
    pub const ACCENT: &str = "accent";
    pub const WARN: &str = "warn";
    pub const GOOD: &str = "good";
    pub const ALL: &[&str] = &[PLAIN, ACCENT, WARN, GOOD];
}

/// A mockup's `status`.
pub mod status {
    pub const DRAFT: &str = "draft";
    pub const APPROVED: &str = "approved";
}

/// Who made a version (`by`).
pub mod authors {
    pub const MODEL: &str = "model";
    pub const USER: &str = "user";
    pub const CAPTURE: &str = "capture";
    pub const IMPORT: &str = "import";
    pub const ALL: &[&str] = &[MODEL, USER, CAPTURE, IMPORT];
}

/// A comment's `state`.
pub mod comment_states {
    /// Written, not yet sent to the model.
    pub const OPEN: &str = "open";
    /// Sent to the session with [`super::methods::COMMENT_SEND`].
    pub const SENT: &str = "sent";
    pub const RESOLVED: &str = "resolved";
    /// Its part is no longer in the screen.
    pub const ORPHANED: &str = "orphaned";
    pub const ALL: &[&str] = &[OPEN, SENT, RESOLVED, ORPHANED];
}

/// A [`Changed`] event's `kind`.
pub mod change_kinds {
    pub const MOCKUP: &str = "mockup";
    pub const SCREEN: &str = "screen";
    pub const COMMENT: &str = "comment";
    pub const APPROVED: &str = "approved";
    pub const DELETED: &str = "deleted";
}

/// A [`Token`]'s `kind`.
pub mod token_kinds {
    pub const COLOR: &str = "color";
    pub const SIZE: &str = "size";
    pub const SPACE: &str = "space";
    pub const FONT: &str = "font";
    pub const RADIUS: &str = "radius";
    pub const SHADOW: &str = "shadow";
    pub const OTHER: &str = "other";
}

/// The formats of [`methods::EXPORT_RUN`] and [`methods::IMPORT_RUN`].
pub mod formats {
    pub const HTML: &str = "html";
    pub const PNG: &str = "png";
    pub const JPEG: &str = "jpeg";
    pub const WEBP: &str = "webp";
    pub const PDF: &str = "pdf";
    pub const SVG: &str = "svg";
    pub const TOKENS: &str = "tokens";
    pub const DESIGN_MD: &str = "design-md";
    /// Export only: copy the mockup into the project's repository.
    pub const PROJECT: &str = "project";
    /// Import only.
    pub const PEN: &str = "pen";
    pub const FIG: &str = "fig";
    pub const EXPORT: &[&str] = &[HTML, PNG, JPEG, WEBP, PDF, SVG, TOKENS, DESIGN_MD, PROJECT];
    pub const IMPORT: &[&str] = &[PEN, FIG, HTML, SVG, TOKENS, DESIGN_MD];
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Mockup {
    pub id: String,
    pub project_id: String,
    /// The session it was made in, when one made it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    pub title: String,
    /// draft | approved ([`status`]).
    pub status: String,
    /// The current version; 0 while nothing was written.
    pub version: u32,
    /// The version the person approved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_version: Option<u32>,
    pub created_ms: u64,
    pub updated_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Screen {
    /// Unique within its mockup (`s1`, `s2`, ...).
    pub id: String,
    pub mockup_id: String,
    pub name: String,
    /// CSS pixels.
    pub width: u32,
    pub height: u32,
    /// The screen this one is an option of.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub option_of: Option<String>,
    /// Its place on the board, from 0.
    pub order: u32,
}

/// One version of a mockup (the wire's `Version`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MockupVersion {
    pub n: u32,
    /// SHA-256 (hex) of the version's files: each file's name and content, in name order.
    pub sha256: String,
    /// model | user | capture | import ([`authors`]).
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    pub created_ms: u64,
    /// When the person approved this version.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approved_ms: Option<u64>,
}

/// A box in CSS pixels, relative to the screen's root (the wire's `Box`).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize, PartialEq)]
pub struct PartBox {
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
}

/// A comment pinned to a part of a screen (the wire's `Comment`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DesignComment {
    pub id: String,
    pub mockup_id: String,
    pub screen_id: String,
    /// The part's id (its `data-cx`).
    pub part: String,
    /// The part's selector path, for when the id is gone.
    #[serde(default)]
    pub selector: String,
    /// The part's box when the comment was written.
    #[serde(rename = "box", default)]
    pub part_box: PartBox,
    pub text: String,
    /// open | sent | resolved | orphaned ([`comment_states`]).
    pub state: String,
    /// The mockup's version the comment was written on.
    pub version: u32,
    pub created_ms: u64,
}

/// A design token of the project.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Token {
    /// As the project names it: a custom property (`--accent`), or a token file's or theme's
    /// path (`color.brand.primary`, `colors.brand.500`).
    pub name: String,
    /// color | size | space | font | radius | shadow | other ([`token_kinds`]).
    pub kind: String,
    pub value: String,
    /// Where it is declared (`src/theme.css:12`).
    #[serde(default)]
    pub source: String,
}

/// A reusable piece of the project's interface.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Part {
    pub name: String,
    /// Where it is declared (`src/ui/Button.tsx:12`), or the page or file it was taken from.
    #[serde(default)]
    pub source: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub html: Option<String>,
}

/// One change to a screen. Parts are named by their id (`data-cx`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Op {
    /// Reorder or reparent: `part` becomes a child of `into`, before its child `before` (last
    /// when absent).
    Move {
        part: String,
        into: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
    },
    /// One property of the part's inline style; an empty value removes it.
    SetStyle {
        part: String,
        prop: String,
        #[serde(default)]
        value: String,
    },
    SetText {
        part: String,
        text: String,
    },
    /// One attribute; `null` removes it. The part id itself cannot be changed.
    SetAttr {
        part: String,
        name: String,
        #[serde(default)]
        value: Option<String>,
    },
    /// New markup as children of `into`, before its child `before` (last when absent); its
    /// elements are stamped with new part ids.
    Insert {
        into: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        before: Option<String>,
        html: String,
    },
    Remove {
        part: String,
    },
    /// A copy right after the part, with new part ids.
    Duplicate {
        part: String,
    },
    /// A custom property on the screen's root (`--accent`); an empty value removes it.
    SetVar {
        name: String,
        #[serde(default)]
        value: String,
    },
}

/// One way the built page differs from the screen.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Difference {
    pub part: String,
    /// presence | x | y | width | height | text | overflow | overlap, or a CSS property.
    pub property: String,
    pub expected: String,
    pub actual: String,
    /// One plain sentence ("The Export button sits 8 px lower than approved.").
    pub text: String,
    /// Where the part is in the project's source, when found: `src/Export.tsx:41:7` when the built
    /// page carries [`SOURCE_ATTR`] (the element's exact place), else `src/Export.tsx:41` (the
    /// line that writes its `data-cx`, or its component's).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<String>,
    /// The page width it shows at, when the comparison ran at more than one width.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub width: Option<u32>,
}

/// A note on a mockup's board: a box of text beside the screens.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct DesignNote {
    pub id: String,
    pub mockup_id: String,
    /// Its place and size on the board, in board pixels.
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
    #[serde(default)]
    pub text: String,
    /// plain | accent | warn | good ([`note_tones`]).
    #[serde(default)]
    pub tone: String,
    pub created_ms: u64,
}

/// One part of a screen in [`OutlineResult`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct OutlineNode {
    /// The part's id (its `data-cx`).
    pub part: String,
    /// The part it stands in; absent for the screen's root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
    pub tag: String,
    /// What a person calls it: its label or its own text, else its tag.
    pub name: String,
}

/// [`topics::CHANGED`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct Changed {
    pub mockup_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<u32>,
    /// mockup | screen | comment | approved | deleted ([`change_kinds`]).
    pub kind: String,
}

/// One record of [`EDITS_STREAM`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct EditRecord {
    pub mockup_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screen_id: Option<String>,
    /// The version the edit made.
    pub version: u32,
    /// write | edit | delete | restore | option | use | approve
    pub kind: String,
    pub by: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
    /// The operations of an `edit`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub ops: Vec<Op>,
    pub ts_ms: u64,
}

// ---- params and results ----

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MockupCreateParams {
    pub project_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    pub title: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MockupResult {
    pub mockup: Mockup,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MockupListParams {
    pub project_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MockupListResult {
    pub mockups: Vec<Mockup>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MockupParams {
    pub mockup_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct MockupGetResult {
    pub mockup: Mockup,
    /// In board order.
    pub screens: Vec<Screen>,
    /// Oldest first.
    pub versions: Vec<MockupVersion>,
    /// Oldest first.
    pub comments: Vec<DesignComment>,
    /// The notes on its board, oldest first.
    #[serde(default)]
    pub notes: Vec<DesignNote>,
    /// `http://127.0.0.1:<port>/<key>`: see [`ServerResult`]. Empty in an answer to another
    /// computer ([`boards::GET`]).
    #[serde(default)]
    pub base_url: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ScreenParams {
    pub mockup_id: String,
    pub screen_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ScreenReadParams {
    pub mockup_id: String,
    pub screen_id: String,
    /// The current version when absent.
    #[serde(default)]
    pub version: Option<u32>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ScreenReadResult {
    pub screen: Screen,
    pub html: String,
    pub css: String,
}

fn default_by() -> String {
    authors::MODEL.to_owned()
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ScreenWriteParams {
    pub mockup_id: String,
    /// The screen to replace; a new screen when absent.
    #[serde(default)]
    pub screen_id: Option<String>,
    /// The screen's name; an existing screen keeps its name when empty.
    #[serde(default)]
    pub name: String,
    /// A whole document or the body's content.
    pub html: String,
    /// The screen's stylesheet; an existing screen keeps its own when absent.
    #[serde(default)]
    pub css: Option<String>,
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    /// model | user | capture | import.
    #[serde(default = "default_by")]
    pub by: String,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ScreenWriteResult {
    pub screen: Screen,
    pub version: MockupVersion,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ScreenEditParams {
    pub mockup_id: String,
    pub screen_id: String,
    pub ops: Vec<Op>,
    #[serde(default = "default_by")]
    pub by: String,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ScreenEditResult {
    pub version: MockupVersion,
    /// The screen's HTML after the edit.
    pub html: String,
    /// The part ids the edit made (inserted and duplicated elements), in document order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub created: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ScreensEditParams {
    pub mockup_id: String,
    /// Applied to each screen in turn; an operation that fails on any screen changes nothing.
    pub ops: Vec<Op>,
    #[serde(default = "default_by")]
    pub by: String,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ScreensEditResult {
    /// The one version every screen's change is in.
    pub version: MockupVersion,
    /// The screens changed, in board order.
    pub screens: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct VersionRestoreParams {
    pub mockup_id: String,
    pub n: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct VersionResult {
    pub version: MockupVersion,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CommentCreateParams {
    pub mockup_id: String,
    pub screen_id: String,
    pub part: String,
    #[serde(default)]
    pub selector: String,
    #[serde(rename = "box", default)]
    pub part_box: PartBox,
    pub text: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CommentResult {
    pub comment: DesignComment,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CommentListParams {
    pub mockup_id: String,
    /// Only comments in this state.
    #[serde(default)]
    pub state: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CommentListResult {
    pub comments: Vec<DesignComment>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CommentEditParams {
    pub comment_id: String,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub state: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CommentParams {
    pub comment_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CommentSendParams {
    pub mockup_id: String,
    pub session_id: String,
    /// ask | auto: the mode the session's composer is in, for the turn the comments start
    /// (`auto` when absent). A steer into a running turn keeps that turn's mode.
    #[serde(default)]
    pub mode: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CommentSendResult {
    /// Comments sent (0: none was open, nothing was sent).
    pub sent: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct OptionCreateParams {
    pub mockup_id: String,
    pub screen_id: String,
    /// One option per name.
    pub names: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ScreensResult {
    pub screens: Vec<Screen>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ApproveResult {
    pub mockup: Mockup,
    pub version: MockupVersion,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StylesReadParams {
    pub project_id: String,
    /// Read the code again instead of answering from what was read before.
    #[serde(default)]
    pub refresh: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct StylesReadResult {
    pub tokens: Vec<Token>,
    pub parts: Vec<Part>,
    /// When the project's look was mixed from the template library (`templates.apply_style`):
    /// the moods its items name ("calm", "playful"), and their tags, each once, in item order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub mood: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub template_tags: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CaptureParams {
    pub project_id: String,
    pub tab_id: String,
    #[serde(default)]
    pub session_id: Option<String>,
    /// The mockup's title; the page's title when absent.
    #[serde(default)]
    pub title: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CaptureResult {
    pub mockup: Mockup,
    pub screen: Screen,
    /// The parts registered in the project's styles from structures the page repeats.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<String>,
    /// Plain sentences: what of the page was left out, and which pictures load from the
    /// project's own server.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CompareParams {
    pub mockup_id: String,
    pub screen_id: String,
    /// The approved version when absent, else the current one.
    #[serde(default)]
    pub version: Option<u32>,
    /// The built page.
    pub url: String,
    /// The session whose browser tabs the comparison opens.
    #[serde(default)]
    pub session_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct CompareResult {
    /// No difference was found.
    pub pass: bool,
    /// Parts present in both with no difference.
    pub matched: u32,
    /// The most visible first.
    pub differences: Vec<Difference>,
    /// Pictures of the screen and of the built page, when the browser took them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reference_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub built_path: Option<String>,
    /// The page widths compared, the screen's own first.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub widths: Vec<u32>,
    /// Plain sentences about the comparison itself: a state compared only for presence and
    /// text, fonts that had not loaded.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ExportParams {
    pub mockup_id: String,
    /// Every screen when absent.
    #[serde(default)]
    pub screen_id: Option<String>,
    /// html | png | jpeg | webp | pdf | svg | tokens | design-md | project ([`formats`]).
    pub format: String,
    /// The folder to write into. `project`: a folder inside the repository (relative to its root).
    #[serde(default)]
    pub into: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ExportResult {
    /// Absolute paths of the files written.
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ImportParams {
    pub project_id: String,
    /// An absolute path, or one relative to the project's root.
    pub path: String,
    /// pen | fig | html | svg | tokens | design-md ([`formats`]); from the file's ending when absent.
    #[serde(default)]
    pub format: Option<String>,
}

/// What an import made. A design file makes a mockup; a token file sets the project's tokens.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ImportResult {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mockup: Option<Mockup>,
    /// Tokens and parts written to the project's styles.
    #[serde(default)]
    pub tokens: u32,
    #[serde(default)]
    pub parts: u32,
    /// Plain sentences: what of the file could not be converted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub notes: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct IconsListParams {
    pub project_id: String,
    /// Only icons whose name holds this text; every set's count stays whole.
    #[serde(default)]
    pub query: Option<String>,
}

/// An icon set installed in the project.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct IconSet {
    /// `lucide`, `feather`, `phosphor`, `material-symbols`, `heroicons`, `tabler`; a set with
    /// styles names each (`heroicons/24/outline`, `tabler/filled`, `phosphor/bold`).
    pub set: String,
    pub count: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct IconRef {
    pub set: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct IconsListResult {
    pub sets: Vec<IconSet>,
    /// By set, then name.
    pub icons: Vec<IconRef>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct IconsReadParams {
    pub project_id: String,
    pub set: String,
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct IconsReadResult {
    pub svg: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NoteCreateParams {
    pub mockup_id: String,
    #[serde(default)]
    pub x: f64,
    #[serde(default)]
    pub y: f64,
    #[serde(default)]
    pub w: f64,
    #[serde(default)]
    pub h: f64,
    #[serde(default)]
    pub text: String,
    /// plain when absent ([`note_tones`]).
    #[serde(default)]
    pub tone: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NoteEditParams {
    pub note_id: String,
    #[serde(default)]
    pub x: Option<f64>,
    #[serde(default)]
    pub y: Option<f64>,
    #[serde(default)]
    pub w: Option<f64>,
    #[serde(default)]
    pub h: Option<f64>,
    #[serde(default)]
    pub text: Option<String>,
    #[serde(default)]
    pub tone: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NoteParams {
    pub note_id: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct NoteResult {
    pub note: DesignNote,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct OutlineResult {
    /// In document order: a part comes after the part it stands in.
    pub nodes: Vec<OutlineNode>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ServeResolveParams {
    pub project_id: String,
}

/// How to serve the project for a look; every field absent when no language plugin offers a way.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ServeResolveResult {
    /// The command's words, run at the project's root.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<Vec<String>>,
    /// The address the served project answers on.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// The server's name, as its language plugin calls it (`vite`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    /// Text in the command's output that says the address answers.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ready: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AssetReadParams {
    pub mockup_id: String,
    /// The current version when absent.
    #[serde(default)]
    pub version: Option<u32>,
    /// The file's name in the version's `assets` folder.
    pub name: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct AssetReadResult {
    pub name: String,
    pub mime: String,
    /// The file's bytes as standard base64.
    pub data: String,
}

// ---- the running app (Live) ----

/// Where an element of a running page comes from in the project's source (the browser's pick).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveSource {
    /// Relative to the project's root when the page says so; else as the page names it.
    pub file: String,
    /// From 1; 0 when only the file is known.
    #[serde(default)]
    pub line: u32,
    #[serde(default)]
    pub col: u32,
    /// `stamped` ([`SOURCE_ATTR`]) or `runtime` (the framework's development data).
    #[serde(default)]
    pub tier: String,
}

/// A comment pinned to an element of a running page: one comment model with the mockup's
/// ([`DesignComment`], the same record), anchored to a page instead of a screen. It is found again
/// after a reload by its source place, then its selector, then the hash of its text.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveComment {
    pub id: String,
    pub project_id: String,
    pub preview_id: String,
    /// The page's path (and a hash route), as the person saw it: `/settings`, `/#/reports`.
    pub route: String,
    /// The device the page was laid out as (`browser.devices` key); none: Fit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub device: Option<String>,
    #[serde(default)]
    pub landscape: bool,
    /// The element's selector, for when its source place is not on the page.
    #[serde(default)]
    pub selector: String,
    /// FNV-1a (32 bits, 8 hex digits) of the element's text with white space collapsed.
    #[serde(default)]
    pub text_hash: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source: Option<LiveSource>,
    /// The element's box when the comment was written (page CSS pixels).
    #[serde(rename = "box", default)]
    pub part_box: PartBox,
    /// A box the person drew ("this whole area"); the element is then the one holding it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub area: Option<PartBox>,
    pub text: String,
    /// open | sent | resolved ([`comment_states`]).
    pub state: String,
    /// A picture of the element (a file under `<home>/designs/live/`), when the browser took one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub crop_path: Option<String>,
    /// What the person did to bring the page into the state commented on ("click <selector>"),
    /// in order, when the comment was pinned after opening something.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub steps: Vec<String>,
    pub created_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveCommentCreateParams {
    pub project_id: String,
    pub preview_id: String,
    /// The tab showing the page: the crop is taken from it.
    #[serde(default)]
    pub tab_id: Option<String>,
    pub route: String,
    #[serde(default)]
    pub device: Option<String>,
    #[serde(default)]
    pub landscape: bool,
    #[serde(default)]
    pub selector: String,
    #[serde(default)]
    pub text_hash: String,
    #[serde(default)]
    pub tag: String,
    #[serde(default)]
    pub source: Option<LiveSource>,
    #[serde(rename = "box", default)]
    pub part_box: PartBox,
    #[serde(default)]
    pub area: Option<PartBox>,
    pub text: String,
    #[serde(default)]
    pub steps: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveCommentResult {
    pub comment: LiveComment,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveCommentListParams {
    pub project_id: String,
    /// Only this preview's.
    #[serde(default)]
    pub preview_id: Option<String>,
    /// Only this route's.
    #[serde(default)]
    pub route: Option<String>,
    /// Only comments in this state.
    #[serde(default)]
    pub state: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveCommentListResult {
    /// Oldest first.
    pub comments: Vec<LiveComment>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveCommentSendParams {
    pub project_id: String,
    /// Only this preview's open comments.
    #[serde(default)]
    pub preview_id: Option<String>,
    pub session_id: String,
    /// ask | auto, as [`CommentSendParams::mode`].
    #[serde(default)]
    pub mode: Option<String>,
}

/// A place a change reaches (`lang@1`'s `Place`).
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LivePlace {
    pub path: String,
    #[serde(default)]
    pub line: u32,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveEditParams {
    pub project_id: String,
    /// The preview the page is: its folder is the one edited (an agent's copy of the tree runs
    /// in its own); the project's root when absent.
    #[serde(default)]
    pub preview_id: Option<String>,
    /// The element (element operations), or the file a token is defined in (`set_var`,
    /// `set_token`, line 0 allowed).
    pub source: LiveSource,
    /// One `lang@1` `RewriteOp`: `{op: "set_style", prop, value}`, `{op: "set_text", text}`,
    /// `{op: "move", before_sibling?|after_sibling?|into_parent_end?}`, `{op: "remove"}`,
    /// `{op: "duplicate"}`, `{op: "set_class", add, remove}`, `{op: "set_var", name, value}`,
    /// `{op: "set_token", name, value}`, `{op: "set_attr", name, value}`.
    pub op: serde_json::Value,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveEditResult {
    /// The edit is what was asked and may be kept as it is.
    pub applied: bool,
    /// The file `content` is for, relative to the root (may be a stylesheet or a token file).
    #[serde(default)]
    pub path: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub content: Option<String>,
    /// SHA-256 (hex) of `path` as it was read; [`methods::LIVE_KEEP`] refuses a file that changed
    /// since. Empty for a file that did not exist.
    #[serde(default)]
    pub before_sha256: String,
    /// element | component | list | rule | token (`lang@1` reaches).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub places: Vec<LivePlace>,
    /// `lang@1` reasons: dynamic_text, repeated (with `content`, kept only when the person agrees
    /// to change every item), computed_class, style_in_code, crosses_component, not_found,
    /// unsupported; `no_writer` when no language plugin edits the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    /// One plain sentence for the person.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// One file of a kept hand edit.
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveFile {
    pub path: String,
    pub content: String,
    /// [`LiveEditResult::before_sha256`].
    #[serde(default)]
    pub before_sha256: String,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveKeepParams {
    pub project_id: String,
    #[serde(default)]
    pub preview_id: Option<String>,
    pub files: Vec<LiveFile>,
    /// The step's name in the timeline, in a few words ("Space inside the Export button").
    #[serde(default)]
    pub detail: String,
    /// What the edit was, for the history: the route, the operation's name and how far it reached.
    #[serde(default)]
    pub route: Option<String>,
    #[serde(default)]
    pub op: Option<String>,
    #[serde(default)]
    pub reach: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveKeepResult {
    /// The step the files were saved as (`design.live.undo {step}` puts them back); absent when
    /// nothing changed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u64>,
    pub paths: Vec<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveUndoParams {
    pub project_id: String,
    #[serde(default)]
    pub preview_id: Option<String>,
    pub step: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveRedoParams {
    pub project_id: String,
    #[serde(default)]
    pub preview_id: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveUndoResult {
    /// The files put back.
    pub restored: Vec<String>,
    /// A later step of another hand that touched the same files, when the undo was refused for it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked_by: Vec<u64>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveHandoffParams {
    pub project_id: String,
    #[serde(default)]
    pub preview_id: Option<String>,
    pub session_id: String,
    /// ask | auto, as [`CommentSendParams::mode`].
    #[serde(default)]
    pub mode: Option<String>,
    /// The tab showing the page: the crop is taken from it.
    #[serde(default)]
    pub tab_id: Option<String>,
    #[serde(default)]
    pub route: String,
    /// The device's label as the person reads it ("iPhone"), when not Fit.
    #[serde(default)]
    pub device: Option<String>,
    #[serde(default)]
    pub selector: String,
    #[serde(default)]
    pub tag: String,
    /// The element's text.
    #[serde(default)]
    pub text: String,
    #[serde(default)]
    pub source: Option<LiveSource>,
    #[serde(rename = "box", default)]
    pub part_box: PartBox,
    /// The change in words ("Space inside: Roomy"), or the person's own words.
    pub intent: String,
    /// The values the change means, as CSS property -> value (`padding` -> `24px`).
    #[serde(default)]
    pub values: std::collections::BTreeMap<String, String>,
    /// The element's computed values of those properties now.
    #[serde(default)]
    pub computed: std::collections::BTreeMap<String, String>,
    /// Why the host did not write it (`lang@1` reason), and its sentence.
    #[serde(default)]
    pub reason: Option<String>,
    #[serde(default)]
    pub note: Option<String>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveHandoffResult {
    /// The step went to the session (a steer when a run is going, else a turn).
    pub sent: bool,
}

/// One record of [`LIVE_EDITS_STREAM`].
#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct LiveEditRecord {
    pub project_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub preview_id: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub route: Option<String>,
    pub paths: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub op: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reach: Option<String>,
    #[serde(default)]
    pub detail: String,
    /// The tools plugin's step.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub step: Option<u64>,
    /// `kept` (saved by the host), `undone`, `redone`, `handed` (given to the model).
    pub kind: String,
    pub ts_ms: u64,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize, PartialEq)]
pub struct ServerResult {
    /// `http://127.0.0.1:<port>/<key>`. Under it: `/board/<mockup_id>`, `/board/assets/<file>`,
    /// `/screen/<mockup_id>/<version or "latest">/<screen_id>`,
    /// `/compare/<mockup_id>/<screen_id>?url=<built url>`, `/present/<mockup_id>`, `POST /call`
    /// (`{method, params}` -> `{ok: true, result}` or `{ok: false, error}`) and `/events`
    /// (server-sent events: each [`Changed`] as `data: <json>`).
    pub base_url: String,
}

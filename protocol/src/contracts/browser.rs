//! `browser@1`: the built-in Chromium browser (Electron `WebContentsView` driven through CDP).
//!
//! Served by the Electron shell, which connects to the frame over WebSocket and says hello as the
//! `browser` category. The profile (cookies, storage, tokens) persists across restarts.

use serde::{Deserialize, Serialize};
use serde_json::Value;

pub mod methods {
    /// Open a tab (shown in the right pane, unless [`OpenParams::background`] or
    /// [`OpenParams::owner`]) and navigate.
    pub const OPEN: &str = "browser.open";
    pub const NAVIGATE: &str = "browser.navigate";
    pub const TABS: &str = "browser.tabs";
    pub const CLOSE: &str = "browser.close";
    /// Readable page state: URL, title, accessibility tree as indented text, with element refs.
    pub const SNAPSHOT: &str = "browser.snapshot";
    /// PNG screenshot written to a file; returns the path.
    pub const SCREENSHOT: &str = "browser.screenshot";
    /// [`super::ViewParams`] -> [`super::ViewResult`]: fresh, bounded pixels of a command's own
    /// tab (or a visible element), with a graph-linked artifact. No input file path is accepted.
    pub const VIEW: &str = "browser.view";
    /// Console messages since the tab opened (or since `since_ms`).
    pub const CONSOLE: &str = "browser.console";
    /// Network requests with status and timing.
    pub const NETWORK: &str = "browser.network";
    /// Evaluate JavaScript in the page; returns the JSON-serialized result.
    pub const EVAL: &str = "browser.eval";
    /// Click an element by ref (from a snapshot) or CSS selector.
    pub const CLICK: &str = "browser.click";
    /// Type text into an element by ref or selector.
    pub const TYPE: &str = "browser.type";
    pub const PRESS: &str = "browser.press";
    /// Performance metrics (CDP Performance.getMetrics).
    pub const METRICS: &str = "browser.metrics";
    /// Raw CDP command on a tab.
    pub const CDP: &str = "browser.cdp";
    /// Show a tab in the browser pane ([`TabParams`] -> [`Tab`]).
    pub const SELECT: &str = "browser.select";
    /// History and reload of a tab ([`TabParams`] -> [`Tab`], after the navigation settles).
    pub const BACK: &str = "browser.back";
    pub const FORWARD: &str = "browser.forward";
    pub const RELOAD: &str = "browser.reload";
    /// [`super::TabParams`] -> [`super::CaptureResult`]: the page's visible elements in document
    /// order, each with its box and the styles needed to draw it again.
    pub const CAPTURE: &str = "browser.capture";
    /// [`super::PickParams`] -> `{}`: turn the element picker in a page on or off. A click while
    /// it is on publishes [`super::topics::PICKED`].
    pub const PICK: &str = "browser.pick";
    /// [`super::MeasureParams`] -> [`super::MeasureResult`]: every element that carries an
    /// attribute (`data-cx`), with its box, text and comparison styles, and what overflows or
    /// overlaps.
    pub const MEASURE: &str = "browser.measure";
    /// [`super::EmulateParams`] -> [`super::EmulateResult`]: lay a tab out as a device (size,
    /// pixel density, touch, user agent), or as itself again with `device: null`. A shown tab is
    /// drawn at the device's size, scaled down where it shows when it does not fit.
    pub const EMULATE: &str = "browser.emulate";
    /// `{}` -> [`super::DevicesResult`]: the devices [`EMULATE`] knows (shipped data,
    /// `plugins/browser/data/devices.toml`), in their order.
    pub const DEVICES: &str = "browser.devices";
}

pub mod topics {
    /// [`super::TabsResult`] whenever a tab opens, closes, navigates, loads or is shown, and when
    /// picking starts or ends in one ([`super::Tab::picking`]).
    pub const TABS: &str = "browser.tabs";
    /// [`super::Picked`]: the person clicked an element (or drew a box, or ended a Shift
    /// selection with Enter) while [`super::methods::PICK`] was on. Picking is off again when this
    /// arrives.
    pub const PICKED: &str = "browser.picked";
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct OpenParams {
    pub url: String,
    #[serde(default)]
    pub session_id: Option<String>,
    /// A background tab: never the Browser view's tab nor listed by `browser.tabs` (unless it has
    /// an [`Self::owner`]), addressed by its `tab_id` only (for plugins that read pages, e.g.
    /// research's web search; a view may still show it by id). Close it when done.
    #[serde(default)]
    pub background: bool,
    /// Page size in CSS pixels, at device scale factor 1, for a background tab (a shown tab is as
    /// large as the browser pane, and these are refused for it). One given alone takes the other
    /// from the default 1280 by 800. Set before the page loads.
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    /// Who keeps the tab (`preview:<id>`): an owned tab is never the Browser view's tab, is left
    /// out of its tab strip, and after a failed load tries again quietly until its server answers.
    #[serde(default)]
    pub owner: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Tab {
    pub tab_id: String,
    pub url: String,
    pub title: String,
    pub loading: bool,
    /// The session that opened the tab, when one did.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Why the last navigation failed (the tab then shows Chromium's error page).
    #[serde(default)]
    pub load_error: Option<String>,
    /// The element picker is on in this tab ([`methods::PICK`]).
    #[serde(default)]
    pub picking: bool,
    /// Who keeps the tab ([`OpenParams::owner`]).
    #[serde(default)]
    pub owner: Option<String>,
    /// The device the tab is laid out as ([`methods::EMULATE`]); none: the size it is shown at.
    #[serde(default)]
    pub device: Option<String>,
    /// The device is turned on its side.
    #[serde(default)]
    pub landscape: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TabParams {
    pub tab_id: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NavigateParams {
    pub tab_id: String,
    pub url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TabsResult {
    pub tabs: Vec<Tab>,
    /// The tab shown in the browser pane.
    #[serde(default)]
    pub active: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SnapshotResult {
    pub url: String,
    pub title: String,
    /// Indented accessibility tree; interactive nodes carry `[ref=N]`.
    pub tree: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ScreenshotResult {
    pub path: String,
    pub width: u32,
    pub height: u32,
}

/// A visual read for a command session. The frame stamps `_command_session`; the browser
/// refuses tabs owned by another session, including unowned tabs. An empty target means viewport.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ViewParams {
    pub tab_id: String,
    /// `ref=N` from the latest snapshot, or a CSS selector. Only its visible portion is captured.
    #[serde(default)]
    pub target: Option<String>,
}

/// Document CSS coordinates of the visible area captured. These are evidence of that capture,
/// not lasting click coordinates: a later page state needs a fresh snapshot.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ViewClip {
    pub x: f64,
    pub y: f64,
    pub width: f64,
    pub height: f64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ViewResult {
    pub path: String,
    pub url: String,
    pub title: String,
    pub width: u32,
    pub height: u32,
    pub captured_ms: u64,
    pub clip: ViewClip,
    #[serde(default)]
    pub target: Option<String>,
    /// JPEG, at most 1536 pixels on either side and 2 MiB before base64 encoding. Bytes stay in
    /// the artifact file and this transient response, never in a graph property or journal note.
    pub image: ViewImage,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ViewImage {
    pub mime_type: String,
    pub data: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct LogParams {
    pub tab_id: String,
    #[serde(default)]
    pub since_ms: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConsoleMessage {
    pub level: String,
    pub text: String,
    pub ts_ms: u64,
    #[serde(default)]
    pub source: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ConsoleResult {
    pub messages: Vec<ConsoleMessage>,
    /// Older entries omitted by the bounded live history.
    #[serde(default)]
    pub omitted: u64,
    /// Page-controlled fields clipped to the per-field retention limit.
    #[serde(default)]
    pub clipped: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NetworkEntry {
    pub url: String,
    pub method: String,
    #[serde(default)]
    pub status: Option<u32>,
    #[serde(default)]
    pub mime: Option<String>,
    #[serde(default)]
    pub duration_ms: Option<f64>,
    #[serde(default)]
    pub failed: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct NetworkResult {
    pub entries: Vec<NetworkEntry>,
    /// Older entries omitted by the bounded live history.
    #[serde(default)]
    pub omitted: u64,
    /// Page-controlled fields clipped to the per-field retention limit.
    #[serde(default)]
    pub clipped: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EvalParams {
    pub tab_id: String,
    pub expression: String,
}

/// Result of `browser.eval`: the value (JSON-serialized by the page) and its JavaScript type.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EvalResult {
    #[serde(default)]
    pub value: Value,
    /// `typeof` of the result (`number`, `string`, `object`, `undefined`, ...).
    #[serde(rename = "type", default)]
    pub kind: String,
}

/// Result of `browser.click`, `browser.type` and `browser.press`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct ActionResult {
    pub ok: bool,
}

/// Result of `browser.metrics`: CDP `Performance.getMetrics` as name -> value.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MetricsResult {
    pub metrics: std::collections::BTreeMap<String, f64>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct TargetParams {
    pub tab_id: String,
    /// `ref=N` from a snapshot, or a CSS selector.
    pub target: String,
    #[serde(default)]
    pub text: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PressParams {
    pub tab_id: String,
    pub key: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CdpParams {
    pub tab_id: String,
    pub method: String,
    #[serde(default)]
    pub params: Value,
}

/// A rectangle in CSS pixels, relative to the top left corner of the page's root element (so it
/// does not change when the page scrolls).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PageBox {
    pub x: f64,
    pub y: f64,
    pub w: f64,
    pub h: f64,
}

/// Result of `browser.capture`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CaptureResult {
    pub url: String,
    pub title: String,
    /// Width of the viewport the page was laid out in.
    pub width: u32,
    /// Height of the whole document.
    pub height: u32,
    /// Visible elements in document order; a node's parent comes before it.
    pub nodes: Vec<CaptureNode>,
    /// Elements left out because the page has more than the capture returns. The page is cut by
    /// depth: everything down to one depth is in `nodes`.
    #[serde(default)]
    pub omitted: u32,
    /// Ids of the nodes whose descendants were left out; their `text` is the rendered text of
    /// everything inside them.
    #[serde(default)]
    pub collapsed: Vec<u32>,
}

/// One visible element. Not drawn, so not here: `display: none`, hidden elements, empty boxes
/// with nothing visible inside, `script`, `style`, `noscript`, `template`, closed shadow roots.
/// Open shadow roots and frames of the same origin are walked; a frame of another origin is one
/// node without children.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct CaptureNode {
    pub id: u32,
    #[serde(default)]
    pub parent: Option<u32>,
    pub tag: String,
    /// Of the element's attributes only `id`, `class`, `href`, `src` (both absolute), `alt`,
    /// `type`, `value` (what a field shows now; never a password), `placeholder`, `role`,
    /// `aria-label`, `data-cx` and the test ids (`data-testid`, `data-test-id`, `data-test`,
    /// `data-qa`, `data-cy`). Added by the capture: `checked` on a ticked box, and
    /// `data-component` (the React or Vue component whose top element this is).
    #[serde(default)]
    pub attrs: std::collections::BTreeMap<String, String>,
    /// The text directly inside the element. For an inline `svg`, its whole markup.
    #[serde(default)]
    pub text: Option<String>,
    #[serde(rename = "box")]
    pub rect: PageBox,
    /// Computed styles from a fixed list, as CSS property -> value. A value the element would
    /// have anyway is left out: its tag's built-in value, or what it inherits from its parent node.
    #[serde(default)]
    pub styles: std::collections::BTreeMap<String, String>,
    /// Only when text and child elements are mixed: both in their order.
    #[serde(default)]
    pub flow: Vec<CaptureRun>,
}

/// One piece of an element's mixed content.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(untagged)]
pub enum CaptureRun {
    Text { text: String },
    /// A child node, by id.
    Node { node: u32 },
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PickParams {
    pub tab_id: String,
    pub on: bool,
    /// The session the pick is for, when the caller is the app (a command's own session is used
    /// for a command). Without it the pick carries the session that opened the tab.
    #[serde(default)]
    pub session_id: Option<String>,
    /// Hold the page still while picking: its CSS animations and transitions pause, and run
    /// again when picking ends.
    #[serde(default)]
    pub hold: bool,
    /// `point` (the default: click an element; a drag draws a box anyway) or `box` (drag a box
    /// over an area).
    #[serde(default)]
    pub mode: Option<String>,
}

/// Where an element comes from in the project's source. `line` and `col` count from 1; 0 when
/// only the file is known.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SourcePlace {
    /// Relative to the project when the page says so (a stamp, a dev server's path), else as the
    /// page names it (an absolute path).
    pub file: String,
    pub line: u32,
    pub col: u32,
    /// `stamped` (a `data-cx-src` attribute the dev server put on the element or one above it)
    /// or `runtime` (the framework's development data, through the page's source maps).
    pub tier: String,
}

/// One element of a pick.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct PickedElement {
    pub selector: String,
    #[serde(rename = "box")]
    pub rect: PageBox,
    pub tag: String,
    pub text: String,
    #[serde(default)]
    pub component: Option<String>,
    #[serde(default)]
    pub source: Option<SourcePlace>,
}

/// Topic `browser.picked`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Picked {
    pub tab_id: String,
    /// A CSS selector that matches only this element: its id, a test id or its `data-cx`, else
    /// the path of child steps from the nearest element above that has one.
    pub selector: String,
    #[serde(rename = "box")]
    pub rect: PageBox,
    pub tag: String,
    /// The element's rendered text; for a container of more than 40 elements only the text
    /// directly in it.
    pub text: String,
    /// The nearest React or Vue component around the element, when the page has one.
    #[serde(default)]
    pub component: Option<String>,
    #[serde(default)]
    pub session_id: Option<String>,
    /// Where the element comes from in the source, when the page can say.
    #[serde(default)]
    pub source: Option<SourcePlace>,
    /// Every element picked, the one above first: more than one when the person added elements
    /// with Shift, or drew a box (then the elements the box covers, largest first).
    #[serde(default)]
    pub elements: Vec<PickedElement>,
    /// The box the person drew; the element above is then the smallest one holding all it covers.
    #[serde(default)]
    pub area: Option<PageBox>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EmulateParams {
    pub tab_id: String,
    /// A key of [`DevicesResult::devices`]; none: the tab is laid out at the size it is shown at.
    #[serde(default)]
    pub device: Option<String>,
    /// The device turned on its side (width and height swapped).
    #[serde(default)]
    pub landscape: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct EmulateResult {
    pub tab_id: String,
    #[serde(default)]
    pub device: Option<Device>,
    #[serde(default)]
    pub landscape: bool,
    /// The page's size in CSS pixels as laid out now (0 when the tab follows where it is shown).
    pub width: u32,
    pub height: u32,
}

/// One device, as shipped in `devices.toml`. Numbers and user agents are data; `verified` names
/// where they were checked, empty until someone has.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct Device {
    pub key: String,
    pub label: String,
    /// `phone` | `tablet` | `laptop` | `desktop`.
    pub group: String,
    /// CSS pixels, upright.
    pub width: u32,
    pub height: u32,
    pub dpr: f64,
    pub touch: bool,
    pub mobile: bool,
    pub user_agent: String,
    /// The device the Design view's bar button of its group stands for (Phone, Tablet, Desktop).
    #[serde(default)]
    pub bar: bool,
    #[serde(default)]
    pub verified: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct DevicesResult {
    pub devices: Vec<Device>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MeasureParams {
    pub tab_id: String,
    /// The attribute that marks a part. Left out: `data-cx`.
    #[serde(default)]
    pub attr: Option<String>,
}

/// Result of `browser.measure`, taken after the page's fonts loaded and two animation frames passed.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MeasureResult {
    /// Width of the viewport the page was laid out in.
    pub width: u32,
    /// Height of the whole document.
    pub height: u32,
    /// Every element that carries the attribute, in document order.
    pub parts: Vec<MeasuredPart>,
    /// Parts whose content does not fit their box (boxes made to scroll aside), or that reach
    /// past the left or right edge of the viewport.
    #[serde(default)]
    pub overflow: Vec<String>,
    /// Pairs of parts under the same part whose boxes share more than 1 px each way, neither
    /// positioned `absolute` or `fixed`.
    #[serde(default)]
    pub overlap: Vec<(String, String)>,
    /// False when the page's fonts had not finished loading after five seconds; text boxes may
    /// then be those of a fallback font.
    #[serde(default = "yes")]
    pub fonts_ready: bool,
}

fn yes() -> bool {
    true
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct MeasuredPart {
    /// The attribute's value.
    pub part: String,
    /// The nearest part above this one.
    #[serde(default)]
    pub parent: Option<String>,
    /// Rounded to half a pixel. All zero for a part that is not drawn (`display: none`).
    #[serde(rename = "box")]
    pub rect: PageBox,
    /// The part's text with white space collapsed (a field's value for an input), when no part
    /// is inside it.
    #[serde(default)]
    pub text: Option<String>,
    /// Computed values of `color`, `background-color`, `font-size`, `font-weight`, `font-family`,
    /// `line-height`, `letter-spacing`, `text-align`, `border-radius`, `border-top-width`,
    /// `border-color`, `padding-*`, `margin-*`, `gap`, `opacity`, `display`, `flex-direction`,
    /// `justify-content` and `align-items`.
    pub styles: std::collections::BTreeMap<String, String>,
}

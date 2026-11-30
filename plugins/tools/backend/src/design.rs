//! The tools a model designs and looks with: `mockup` (write or change one screen of a mockup),
//! `look` (see a page, a part of it or a mockup screen as a picture) and `form` (ask the person
//! with a small form). Their specs are in [`crate::schemas`].
//!
//! - `mockup` saves through the design plugin (`design.mockup.create`, `design.screen.write`), by
//!   method name: this plugin knows the wire shape only, so another design plugin can serve it.
//! - `look` asks the browser for fresh pixels (`browser.view`). The browser saves them as an
//!   artifact file and records it; the result names that file as an attachment
//!   ([`ToolOutcome::attachments`]), and the chat flow shows it to a model that takes images. A
//!   mockup screen is opened from the design plugin's page server (`design.server`) in a
//!   background tab of the session, viewed and closed.
//! - `form` shows nothing itself: it checks the form, repairs what is clearly meant and hands it
//!   to the chat flow in `display.ui`, which writes the `ui` entry, waits for the person and gives
//!   the answers back as the call's result.
//!
//! A call whose meaning is clear from its shape is carried out (a screen named
//! `screen:<mockup>/<screen>` where an id was asked, a field kind `select` for `choice`); a failure
//! ends with its next step.

use crate::core::Core;
use crate::host::Host;
use crate::repair::json::{JsonProblem, parse_lenient};
use crate::util;
use cc_protocol::contracts::chatflow::{Attachment, attachment_kinds, form_fields, ui_formats};
use cc_protocol::contracts::model::ToolCall;
use cc_protocol::contracts::tools::{ExecContext, ToolOutcome, display_keys};
use cc_protocol::{RpcError, codes};
use serde_json::{Map, Value, json};
use std::path::{Path, PathBuf};
use std::time::Instant;
use tokio_util::sync::CancellationToken;

pub const MOCKUP: &str = "mockup";
pub const LOOK: &str = "look";
pub const FORM: &str = "form";
/// The tools this module runs.
pub const NAMES: &[&str] = &[MOCKUP, LOOK, FORM];

/// A picture larger than this is not hashed (the browser keeps a view under 2 MiB).
const PICTURE_BYTES: u64 = 20 * 1024 * 1024;

/// What one of the tools did, before it becomes a [`ToolOutcome`].
struct Done {
    ok: bool,
    output: String,
    display: Value,
    attachments: Vec<Value>,
    error_kind: Option<String>,
}

impl Done {
    fn ok(output: String, display: Value) -> Done {
        Done { ok: true, output, display, attachments: Vec::new(), error_kind: None }
    }

    fn fail(kind: &str, output: String) -> Done {
        Done { ok: false, output, display: Value::Null, attachments: Vec::new(), error_kind: Some(kind.to_owned()) }
    }
}

/// The arguments each tool takes, for the message of a call that could not be read.
fn takes(tool: &str) -> &'static str {
    match tool {
        MOCKUP => "intent, name, html, css?, mockup_id?, screen?, title?",
        LOOK => "intent, target",
        _ => "intent, title, fields [{name, label, kind, options?, default?}], submit?",
    }
}

/// The call's arguments as an object, read tolerantly (the slips a model makes in JSON).
fn arguments(raw: &str) -> Result<Map<String, Value>, String> {
    if raw.trim().is_empty() {
        return Ok(Map::new());
    }
    match parse_lenient(raw) {
        Ok((Value::Object(map), _)) => Ok(map),
        Ok(_) => Err("the arguments must be one object".to_owned()),
        Err(JsonProblem::Truncated { detail, .. }) => Err(format!("the arguments were cut off ({detail})")),
        Err(JsonProblem::Invalid { detail, .. }) => Err(format!("the arguments are not readable ({detail})")),
        Err(JsonProblem::Multiple) => Err("the arguments hold more than one call".to_owned()),
    }
}

/// A non-empty text argument, trimmed.
fn text(args: &Map<String, Value>, key: &str) -> Option<String> {
    args.get(key).and_then(Value::as_str).map(str::trim).filter(|text| !text.is_empty()).map(str::to_owned)
}

/// The first of `keys` that holds a non-empty text.
fn first_text(args: &Map<String, Value>, keys: &[&str]) -> Option<String> {
    keys.iter().find_map(|key| text(args, key))
}

/// One call to another plugin, given up when the tool call is cancelled.
async fn ask(host: &dyn Host, method: &str, params: Value, cancel: &CancellationToken) -> Result<Value, RpcError> {
    tokio::select! {
        answer = host.call(method, params) => answer,
        _ = cancel.cancelled() => Err(RpcError::cancelled()),
    }
}

/// Nothing serves the method: its plugin is not installed, disabled or not running (the frame's
/// own refusal names the category in `data`; a plugin's `unavailable` of its own does not).
fn unserved(error: &RpcError) -> bool {
    error.code == codes::UNKNOWN_METHOD || (error.code == codes::UNAVAILABLE && error.data.as_ref().is_some_and(|data| data.get("category").is_some()))
}

/// An error's message as a clause: trimmed, without its closing full stop.
fn clause(error: &RpcError) -> String {
    error.message.trim().trim_end_matches('.').to_owned()
}

/// A design or browser id as it may stand in a URL path and a target: letters, digits, `.`, `_`, `-`.
fn plain_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= 128 && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

/// `screen:<mockup_id>/<screen_id>` (the prefix may be left out) as its two ids.
fn split_screen(raw: &str) -> Option<(String, String)> {
    let raw = raw.trim().trim_matches(['`', '"', '\'']);
    let rest = raw.strip_prefix("screen:").unwrap_or(raw).trim();
    let (mockup_id, screen_id) = rest.split_once('/')?;
    (plain_id(mockup_id) && plain_id(screen_id)).then(|| (mockup_id.to_owned(), screen_id.to_owned()))
}

/// Run `call` when it is one of this module's tools; None for any other tool.
pub async fn execute(core: &Core, host: &dyn Host, context: &ExecContext, call: &ToolCall, started: Instant, cancel: &CancellationToken) -> Option<ToolOutcome> {
    let name = call.name.trim().to_ascii_lowercase();
    let tool = *NAMES.iter().find(|known| **known == name)?;
    let mut args = match arguments(&call.arguments) {
        Ok(args) => args,
        Err(why) => {
            let output = format!("Tool call not executed: {why}.\n`{tool}` takes: {}.\nSend the complete call again.", takes(tool));
            return Some(outcome(tool, Value::String(call.arguments.clone()), String::new(), started, Done::fail("call_bad_json", output)));
        }
    };
    let intent = first_text(&args, &["intent", "i"]).unwrap_or_default();
    let done = match tool {
        MOCKUP => mockup(host, context, &mut args, &intent, cancel).await,
        LOOK => look(core, host, context, &mut args, cancel).await,
        _ => form(&mut args, &intent),
    };
    Some(outcome(tool, Value::Object(args), intent, started, done))
}

fn outcome(tool: &str, args: Value, intent: String, started: Instant, done: Done) -> ToolOutcome {
    ToolOutcome {
        ok: done.ok,
        output: done.output,
        display: done.display,
        tool: tool.to_owned(),
        args,
        intent,
        changed_files: Vec::new(),
        artifact: None,
        needs_approval: false,
        duration_ms: started.elapsed().as_millis() as u64,
        error_kind: done.error_kind,
        attachments: done.attachments,
    }
}

// ---------------------------------------------------------------------------------------------
// mockup

/// HTML or CSS the model wrapped in a markdown fence: the text inside it.
fn unfenced(text: &str) -> String {
    let trimmed = text.trim();
    let Some(rest) = trimmed.strip_prefix("```") else { return text.to_owned() };
    let Some(body) = rest.strip_suffix("```") else { return text.to_owned() };
    // The fence's first line names the language (```html).
    match body.split_once('\n') {
        Some((language, inner)) if language.trim().chars().all(|c| c.is_ascii_alphanumeric()) => inner.trim_end().to_owned(),
        _ => body.trim().to_owned(),
    }
}

/// How a failed call to the design plugin reads to the model.
fn design_failure(error: &RpcError) -> Done {
    if unserved(error) {
        return Done::fail("unavailable", "The screen was not saved: mockups are not available here (no design plugin is running). Describe the screen in words in your answer.".to_owned());
    }
    match error.code.as_str() {
        codes::CANCELLED => Done::fail("cancelled", "The call was stopped before the screen was saved. Send it again when the work goes on.".to_owned()),
        codes::NOT_FOUND => Done::fail(
            "not_found",
            format!("The screen was not saved: {}. Copy `mockup_id` and `screen` from an earlier result, or leave both out to start a new mockup.", clause(error)),
        ),
        _ => Done::fail("design_error", format!("The screen was not saved: {}. Change what it names and send the call again.", clause(error))),
    }
}

async fn mockup(host: &dyn Host, context: &ExecContext, args: &mut Map<String, Value>, intent: &str, cancel: &CancellationToken) -> Done {
    let mut repairs: Vec<String> = Vec::new();
    // A screen named the way `look` names it (`screen:<mockup>/<screen>`) carries both ids.
    if let Some((mockup_id, screen_id)) = text(args, "screen").as_deref().and_then(split_screen) {
        args.insert("mockup_id".to_owned(), json!(mockup_id));
        args.insert("screen".to_owned(), json!(screen_id));
        repairs.push("`screen` named as screen:<mockup>/<screen> was split into mockup_id and screen".to_owned());
    } else if let Some((mockup_id, screen_id)) = text(args, "mockup_id").as_deref().and_then(split_screen) {
        args.insert("mockup_id".to_owned(), json!(mockup_id));
        if text(args, "screen").is_none() {
            args.insert("screen".to_owned(), json!(screen_id));
        }
        repairs.push("`mockup_id` named as screen:<mockup>/<screen> was split into mockup_id and screen".to_owned());
    }
    if let Some(id) = text(args, "mockup_id").and_then(|id| id.strip_prefix("mockup:").map(str::to_owned)) {
        args.insert("mockup_id".to_owned(), json!(id.trim()));
    }
    // The page under the name another tool uses for a file's text.
    if text(args, "html").is_none()
        && let Some(page) = first_text(args, &["content", "page", "markup"])
    {
        for key in ["content", "page", "markup"] {
            args.remove(key);
        }
        args.insert("html".to_owned(), json!(page));
        repairs.push("the page was taken from another argument as `html`".to_owned());
    }
    let Some(html) = text(args, "html").map(|html| unfenced(&html)) else {
        return Done::fail("bad_argument", "No screen was saved: `html` is missing. Send the call again with the screen's whole HTML in `html`.".to_owned());
    };
    let css = text(args, "css").map(|css| unfenced(&css));
    let screen = text(args, "screen");
    let given_mockup = text(args, "mockup_id");
    if screen.is_some() && given_mockup.is_none() {
        return Done::fail(
            "bad_argument",
            "No screen was saved: `screen` names a screen to change, and `mockup_id` must say which mockup it is in. Copy both from the result that saved it, or leave `screen` out to add a new screen.".to_owned(),
        );
    }
    // A change of a screen keeps its name when none is given.
    let mut name = text(args, "name");
    if name.is_none()
        && let (Some(mockup_id), Some(screen_id)) = (&given_mockup, &screen)
    {
        match ask(host, "design.screen.read", json!({"mockup_id": mockup_id, "screen_id": screen_id}), cancel).await {
            Ok(read) => name = read.pointer("/screen/name").and_then(Value::as_str).map(str::to_owned).filter(|name| !name.trim().is_empty()),
            Err(error) => return design_failure(&error),
        }
    }
    let Some(name) = name.or_else(|| text(args, "title")) else {
        return Done::fail("bad_argument", "No screen was saved: `name` is missing. Send the call again with the screen's name in `name`, in the person's words.".to_owned());
    };
    args.insert("name".to_owned(), json!(name));
    let mut title = text(args, "title");
    let mut created = false;
    let mockup_id = match given_mockup {
        Some(id) => id,
        None => {
            if context.project_id.is_empty() {
                return Done::fail("unavailable", "No screen was saved: this session has no project to keep a mockup in. Describe the screen in words in your answer.".to_owned());
            }
            let new_title = title.clone().unwrap_or_else(|| name.clone());
            let made = ask(host, "design.mockup.create", json!({"project_id": context.project_id, "session_id": context.session_id, "title": new_title}), cancel).await;
            match made {
                Ok(made) => match made.pointer("/mockup/id").and_then(Value::as_str).filter(|id| !id.is_empty()) {
                    Some(id) => {
                        created = true;
                        title = Some(made.pointer("/mockup/title").and_then(Value::as_str).filter(|title| !title.is_empty()).unwrap_or(&new_title).to_owned());
                        args.insert("mockup_id".to_owned(), json!(id));
                        id.to_owned()
                    }
                    None => return Done::fail("design_error", "The screen was not saved: the new mockup came back without an id. Send the call again.".to_owned()),
                },
                Err(error) => return design_failure(&error),
            }
        }
    };
    let mut params = json!({"mockup_id": mockup_id, "name": name, "html": html, "by": "model"});
    if let Some(screen) = &screen {
        params["screen_id"] = json!(screen);
    }
    if let Some(css) = &css {
        params["css"] = json!(css);
    }
    if !intent.is_empty() {
        params["note"] = json!(intent);
    }
    let wrote = match ask(host, "design.screen.write", params, cancel).await {
        Ok(wrote) => wrote,
        Err(error) => return design_failure(&error),
    };
    let Some(screen_id) = wrote.pointer("/screen/id").and_then(Value::as_str).filter(|id| !id.is_empty()).map(str::to_owned) else {
        return Done::fail("design_error", "The screen was not saved: the design plugin answered without the screen's id. Send the call again.".to_owned());
    };
    let version = wrote.pointer("/version/n").and_then(Value::as_u64).unwrap_or(0);
    let saved_name = wrote.pointer("/screen/name").and_then(Value::as_str).filter(|saved| !saved.is_empty()).unwrap_or(&name).to_owned();
    args.insert("screen".to_owned(), json!(screen_id));
    let target = format!("screen:{mockup_id}/{screen_id}");
    let output = if screen.is_some() {
        format!("Changed \"{saved_name}\": {target} is now version {version}. Next: look {target} to see it.")
    } else {
        format!("Saved \"{saved_name}\" as {target} (version {version}); another screen of this mockup takes mockup_id {mockup_id}. Next: look {target} to see it.")
    };
    let mut display = json!({});
    display[display_keys::MOCKUP] = json!({
        "mockup_id": mockup_id,
        "title": title.unwrap_or_default(),
        "screen_id": screen_id,
        "name": saved_name,
        "version": version,
        "created": created,
        "changed": screen.is_some(),
    });
    if !repairs.is_empty() {
        display["repairs"] = json!(repairs);
    }
    Done::ok(output, display)
}

// ---------------------------------------------------------------------------------------------
// look

/// What `look` is pointed at.
#[derive(Debug, PartialEq)]
enum Target {
    /// A tab of the session, whole (its viewport) or one part of it (`ref=N` or a CSS selector).
    Tab { tab_id: String, part: Option<String> },
    /// A mockup screen, as it is now.
    Screen { mockup_id: String, screen_id: String },
    /// A page served on this computer (the app being built), by its address.
    Local(String),
}

const TARGET_FORMS: &str = "`target` is tab:<id> (a whole page), tab:<id> <selector or ref=N> (one part of it) or screen:<mockup_id>/<screen_id>";

/// Whether `url` (http or https) names this computer: localhost, a `.localhost` name or a loopback
/// address. Only such a page is opened by its address; any other is opened by the model's own
/// browser command, under that command's rules (an offline project has no network).
fn loopback(url: &str) -> bool {
    let Some(rest) = url.strip_prefix("http://").or_else(|| url.strip_prefix("https://")) else { return false };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return false;
    }
    let host = match authority.strip_prefix('[') {
        Some(bracketed) => bracketed.split(']').next().unwrap_or(""),
        None => authority.rsplit_once(':').map_or(authority, |(host, port)| if port.chars().all(|c| c.is_ascii_digit()) { host } else { authority }),
    };
    let host = host.to_ascii_lowercase();
    host == "localhost" || host.ends_with(".localhost") || host == "::1" || host == "127.0.0.1" || (host.starts_with("127.") && host.split('.').count() == 4 && host.split('.').all(|part| part.parse::<u8>().is_ok()))
}

fn parse_target(raw: &str) -> Result<Target, String> {
    let raw = raw.trim().trim_matches(['`', '"', '\'']).trim();
    if raw.is_empty() {
        return Err(format!("`target` is missing. {TARGET_FORMS}. Send the call again with one of them."));
    }
    if raw.starts_with("screen:") {
        return match split_screen(raw) {
            Some((mockup_id, screen_id)) => Ok(Target::Screen { mockup_id, screen_id }),
            None => Err("a screen is named screen:<mockup_id>/<screen_id>. Copy it from the mockup result and look again.".to_owned()),
        };
    }
    if raw.starts_with("http://") || raw.starts_with("https://") {
        let url = raw.split_whitespace().next().unwrap_or(raw);
        return if loopback(url) {
            Ok(Target::Local(url.to_owned()))
        } else {
            Err(format!("a web page is opened first. Run `cx browser open {url}`, then look tab:<id> with the id it prints."))
        };
    }
    let rest = raw.strip_prefix("tab:").or_else(|| raw.strip_prefix("tab ")).map(str::trim);
    if let Some(rest) = rest {
        let (tab_id, part) = match rest.split_once(char::is_whitespace) {
            Some((tab_id, part)) => (tab_id.trim(), Some(part.trim()).filter(|part| !part.is_empty())),
            None => (rest, None),
        };
        return if plain_id(tab_id) {
            Ok(Target::Tab { tab_id: tab_id.to_owned(), part: part.map(str::to_owned) })
        } else {
            Err("the tab id is missing. Run `cx browser open <url>` to open the page, then look tab:<id> with the id it prints.".to_owned())
        };
    }
    // Without a prefix: two ids with a slash are a screen, one id is a tab.
    if let Some((mockup_id, screen_id)) = split_screen(raw) {
        return Ok(Target::Screen { mockup_id, screen_id });
    }
    if plain_id(raw) {
        return Ok(Target::Tab { tab_id: raw.to_owned(), part: None });
    }
    Err(format!("{TARGET_FORMS}. Send the call again with one of them."))
}

/// The picture the browser saved for a view, as the attachment the chat flow journals. The file
/// must be one the browser keeps (inside the home's `artifacts` folder).
fn picture(core: &Core, view: &Value) -> Result<Attachment, String> {
    let path = view.get("path").and_then(Value::as_str).unwrap_or("");
    let file = PathBuf::from(path);
    let artifacts = util::canonical_lenient(&core.home.join("artifacts"));
    let resolved = std::fs::canonicalize(&file).map_err(|_| "the browser saved no picture".to_owned())?;
    if !file.is_absolute() || !resolved.starts_with(&artifacts) {
        return Err("the browser's picture is not among the app's artifacts".to_owned());
    }
    let metadata = std::fs::metadata(&resolved).map_err(|_| "the browser saved no picture".to_owned())?;
    if !metadata.is_file() || metadata.len() == 0 {
        return Err("the browser saved an empty picture".to_owned());
    }
    let sha256 = if metadata.len() <= PICTURE_BYTES { std::fs::read(&resolved).ok().map(|bytes| util::content_hash(&bytes)) } else { None };
    let side = |name: &str| view.get(name).and_then(Value::as_u64).and_then(|side| u32::try_from(side).ok()).filter(|side| *side > 0);
    let mime = view.pointer("/image/mime_type").and_then(Value::as_str).filter(|mime| mime.starts_with("image/")).unwrap_or("image/jpeg");
    Ok(Attachment {
        kind: attachment_kinds::IMAGE.to_owned(),
        path: resolved.to_string_lossy().into_owned(),
        name: Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_else(|| "picture.jpg".to_owned()),
        mime: mime.to_owned(),
        bytes: metadata.len(),
        sha256,
        stored: false,
        width: side("width"),
        height: side("height"),
        ..Attachment::default()
    })
}

/// How a failed look reads to the model: what the browser said (its messages end with their own
/// next step), or the step when it said none.
fn look_failure(error: &RpcError) -> Done {
    if unserved(error) {
        return Done::fail("unavailable", "No picture: the browser is not running here. Check the page as text instead: read its files, or run its tests.".to_owned());
    }
    let message = error.message.trim();
    match error.code.as_str() {
        codes::CANCELLED => Done::fail("cancelled", "No picture: the call was stopped. Look again when the work goes on.".to_owned()),
        codes::NOT_FOUND if message.starts_with("no browser tab") => Done::fail(
            "not_found",
            format!("No picture: {message} among this session's tabs. Run `cx browser open <url>` to open the page, then look tab:<id> with the id it prints."),
        ),
        // The browser's own refusals name their step (scroll it into view, take a fresh snapshot).
        codes::NOT_FOUND | codes::UNAVAILABLE | codes::INVALID_PARAMS => Done::fail(error.code.as_str(), format!("No picture: {message}")),
        _ => Done::fail("browser_error", format!("No picture: {}. Look again; if it fails the same way, check the page as text.", clause(error))),
    }
}

/// Fresh pixels of a tab of `session_id` (or of one part of it), and what the browser said of them.
async fn view(core: &Core, host: &dyn Host, session_id: &str, tab_id: &str, part: Option<&str>, cancel: &CancellationToken) -> Result<(Attachment, Value), Done> {
    // The browser shows a session only its own tabs: the session is named as a command's is.
    let mut params = json!({"tab_id": tab_id, "_command_session": session_id});
    if let Some(part) = part {
        params["target"] = json!(part);
    }
    let mut seen = ask(host, "browser.view", params, cancel).await.map_err(|error| look_failure(&error))?;
    let attachment = picture(core, &seen).map_err(|why| Done::fail("browser_error", format!("No picture: {why}. Look again; if it fails the same way, check the page as text.")))?;
    // The pixels stay in the file: the copy in the answer is dropped here.
    if let Some(object) = seen.as_object_mut() {
        object.remove("image");
    }
    Ok((attachment, seen))
}

/// The page size of a look's background tab when nothing says another (CSS pixels).
const LOOK_SIZE: (u32, u32) = (1280, 800);

/// Open `url` in a background tab of the session, view it and close the tab again. The tab is
/// opened at `size` (width, height): a background tab is never shown, so without a size of its
/// own it takes the Browser pane's, which is nothing while that pane was never opened (the
/// browser then answers "no visible viewport").
async fn view_page(core: &Core, host: &dyn Host, session_id: &str, url: &str, size: (u32, u32), cancel: &CancellationToken) -> Result<(Attachment, Value), Done> {
    let open = json!({"url": url, "session_id": session_id, "background": true, "width": size.0, "height": size.1});
    let opened = ask(host, "browser.open", open, cancel).await.map_err(|error| look_failure(&error))?;
    let Some(tab_id) = opened.get("tab_id").and_then(Value::as_str).filter(|id| !id.is_empty()).map(str::to_owned) else {
        return Err(Done::fail("browser_error", "No picture: the browser opened no tab for it. Look again.".to_owned()));
    };
    let result = match opened.get("load_error").and_then(Value::as_str).filter(|why| !why.is_empty()) {
        Some(why) => Err(Done::fail("load_error", format!("No picture: the page did not load ({why}). Check that it is being served, then look again."))),
        None => view(core, host, session_id, &tab_id, None, cancel).await,
    };
    // The tab was only for this look. Closed whatever happened, also after a stop.
    if let Err(error) = host.call("browser.close", json!({"tab_id": tab_id})).await {
        tracing::debug!(error = %error.message, tab = %tab_id, "the background tab of a look could not be closed");
    }
    result
}

fn size_words(attachment: &Attachment) -> String {
    match (attachment.width, attachment.height) {
        (Some(width), Some(height)) => format!(", {width}×{height} px"),
        _ => String::new(),
    }
}

async fn look(core: &Core, host: &dyn Host, context: &ExecContext, args: &mut Map<String, Value>, cancel: &CancellationToken) -> Done {
    // The target under another name the model knows for it.
    let raw = first_text(args, &["target", "tab_id", "tab", "screen", "url", "path"]).unwrap_or_default();
    let target = match parse_target(&raw) {
        Ok(target) => target,
        Err(why) => return Done::fail("bad_argument", format!("No picture: {why}")),
    };
    let field = |seen: &Value, name: &str| seen.get(name).and_then(Value::as_str).unwrap_or("").trim().to_owned();
    let (attachment, seen, shows, named) = match &target {
        Target::Tab { tab_id, part } => match view(core, host, &context.session_id, tab_id, part.as_deref(), cancel).await {
            Ok((attachment, seen)) => {
                let (title, url) = (field(&seen, "title"), field(&seen, "url"));
                let page = if title.is_empty() { url.clone() } else { format!("\"{title}\" ({url})") };
                let shows = match part {
                    Some(part) => format!("the part {part} of the page {page}, as far as it is in view"),
                    None => format!("the page {page} as it is in view"),
                };
                let named = match part {
                    Some(part) => format!("tab:{tab_id} {part}"),
                    None => format!("tab:{tab_id}"),
                };
                (attachment, seen, shows, named)
            }
            Err(done) => return done,
        },
        Target::Local(url) => match view_page(core, host, &context.session_id, url, LOOK_SIZE, cancel).await {
            Ok((attachment, seen)) => {
                let title = field(&seen, "title");
                let shows = if title.is_empty() { format!("the page {url} as it opens") } else { format!("the page \"{title}\" ({url}) as it opens") };
                (attachment, seen, shows, url.clone())
            }
            Err(done) => return done,
        },
        Target::Screen { mockup_id, screen_id } => {
            let base = match ask(host, "design.server", json!({}), cancel).await {
                Ok(server) => server.get("base_url").and_then(Value::as_str).unwrap_or("").trim_end_matches('/').to_owned(),
                Err(error) if unserved(&error) => {
                    return Done::fail("unavailable", "No picture: mockups are not available here (no design plugin is running). Go on without the picture.".to_owned());
                }
                Err(error) => return Done::fail("design_error", format!("No picture: {}. Look again.", clause(&error))),
            };
            if base.is_empty() {
                return Done::fail("design_error", "No picture: the design plugin gave no address for its screens. Look again.".to_owned());
            }
            let url = format!("{base}/screen/{mockup_id}/latest/{screen_id}");
            // The screen at its own size (a phone screen is not looked at 1280 wide).
            let size = match ask(host, "design.mockup.get", json!({"mockup_id": mockup_id}), cancel).await {
                Ok(mockup) => mockup
                    .get("screens")
                    .and_then(Value::as_array)
                    .and_then(|screens| screens.iter().find(|screen| screen.get("id").and_then(Value::as_str) == Some(screen_id.as_str())))
                    .and_then(|screen| {
                        let side = |name: &str| screen.get(name).and_then(Value::as_u64).filter(|pixels| (1..=8192).contains(pixels)).map(|pixels| pixels as u32);
                        side("width").zip(side("height"))
                    })
                    .unwrap_or(LOOK_SIZE),
                Err(_) => LOOK_SIZE,
            };
            match view_page(core, host, &context.session_id, &url, size, cancel).await {
                Ok((attachment, seen)) => {
                    let title = field(&seen, "title");
                    let shows = if title.is_empty() { format!("mockup screen {mockup_id}/{screen_id} as it is now") } else { format!("mockup screen {mockup_id}/{screen_id} (\"{title}\") as it is now") };
                    (attachment, seen, shows, format!("screen:{mockup_id}/{screen_id}"))
                }
                Err(done) if done.error_kind.as_deref() == Some("load_error") => {
                    return Done::fail("not_found", format!("No picture: screen:{mockup_id}/{screen_id} did not open. Copy the screen's name from the mockup result that saved it, then look again."));
                }
                Err(done) => return done,
            }
        }
    };
    args.insert("target".to_owned(), json!(named));
    let output = format!("The picture shows {shows}{}.", size_words(&attachment));
    let mut display = json!({});
    display[display_keys::LOOK] = json!({
        "target": named,
        "url": seen.get("url").cloned().unwrap_or(Value::Null),
        "title": seen.get("title").cloned().unwrap_or(Value::Null),
        "width": attachment.width,
        "height": attachment.height,
        "path": attachment.path,
    });
    if let Some(clip) = seen.get("clip").filter(|clip| clip.is_object()) {
        display[display_keys::LOOK]["clip"] = clip.clone();
    }
    let mut done = Done::ok(output, display);
    done.attachments = vec![json!(attachment)];
    done
}

// ---------------------------------------------------------------------------------------------
// form

/// A name for a field's answer line: lower case, words joined by `_`.
fn slug(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars() {
        if c.is_alphanumeric() {
            out.extend(c.to_lowercase());
        } else if !out.ends_with('_') && !out.is_empty() {
            out.push('_');
        }
    }
    out.trim_end_matches('_').to_owned()
}

/// A scalar as the text a person reads.
fn scalar_text(value: &Value) -> Option<String> {
    match value {
        Value::String(text) => Some(text.trim().to_owned()).filter(|text| !text.is_empty()),
        Value::Number(number) => Some(number.to_string()),
        Value::Bool(flag) => Some(if *flag { "yes" } else { "no" }.to_owned()),
        _ => None,
    }
}

/// A field's options as texts, once each: plain values, or objects naming their text.
fn options_of(value: Option<&Value>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    let items: Vec<Value> = match value {
        Some(Value::Array(items)) => items.clone(),
        // One line of options: "PDF, CSV, JSON".
        Some(Value::String(line)) => line.split([',', '|', '\n']).map(|part| json!(part.trim())).collect(),
        _ => Vec::new(),
    };
    for item in &items {
        let option = match item {
            Value::Object(map) => ["label", "title", "name", "text", "value"].iter().find_map(|key| map.get(*key).and_then(scalar_text)),
            other => scalar_text(other),
        };
        if let Some(option) = option
            && !out.contains(&option)
        {
            out.push(option);
        }
    }
    out
}

/// A yes or no the model wrote in any of its usual forms.
fn truth(value: &Value) -> Option<bool> {
    match value {
        Value::Bool(flag) => Some(*flag),
        Value::Number(number) => number.as_i64().map(|n| n != 0),
        Value::String(text) => match text.trim().to_ascii_lowercase().as_str() {
            "true" | "yes" | "on" | "1" | "y" => Some(true),
            "false" | "no" | "off" | "0" | "n" => Some(false),
            _ => None,
        },
        _ => None,
    }
}

/// The fixed kind a field's kind word means; None when it is none of them.
fn kind_of(word: &str) -> Option<&'static str> {
    match word.trim().to_ascii_lowercase().replace(['-', ' '], "_").as_str() {
        "text" | "string" | "str" | "input" | "textarea" | "line" | "free" | "free_text" | "number" | "integer" => Some(form_fields::TEXT),
        "choice" | "select" | "radio" | "dropdown" | "enum" | "single" | "single_choice" | "one" | "one_of" | "option" => Some(form_fields::CHOICE),
        "multi" | "multiselect" | "multi_select" | "multiple" | "multi_choice" | "multiple_choice" | "checkboxes" | "checklist" | "many" | "any_of" => Some(form_fields::MULTI),
        "toggle" | "bool" | "boolean" | "checkbox" | "switch" | "yes_no" | "yesno" | "flag" => Some(form_fields::TOGGLE),
        _ => None,
    }
}

/// One field as the form shows it, from what the model wrote for it: `{name, label, kind,
/// options?, default?}` with a kind of the fixed set. None when it names nothing to ask.
fn field_of(raw: &Value, position: usize, taken: &mut Vec<String>, repairs: &mut Vec<String>) -> Option<Value> {
    let map = match raw {
        Value::Object(map) => map.clone(),
        // A bare question is a free answer.
        Value::String(question) if !question.trim().is_empty() => {
            let mut map = Map::new();
            map.insert("label".to_owned(), json!(question.trim()));
            map
        }
        _ => return None,
    };
    let label = first_text(&map, &["label", "title", "question", "prompt", "text", "description"]);
    let name = first_text(&map, &["name", "id", "key", "field"]).map(|name| slug(&name)).filter(|name| !name.is_empty());
    let (name, label) = match (name, label) {
        (Some(name), Some(label)) => (name, label),
        (Some(name), None) => {
            let label = name.replace('_', " ");
            (name, label)
        }
        (None, Some(label)) => {
            let name = Some(slug(&label)).filter(|name| !name.is_empty()).unwrap_or_else(|| format!("field_{position}"));
            (name, label)
        }
        (None, None) => return None,
    };
    // Two fields of one name would give two answers under it.
    let mut unique = name.clone();
    let mut copy = 2;
    while taken.contains(&unique) {
        unique = format!("{name}_{copy}");
        copy += 1;
    }
    taken.push(unique.clone());
    let options = options_of(["options", "choices", "values", "enum", "items"].iter().find_map(|key| map.get(*key)));
    let default = map.get("default").or_else(|| map.get("value")).filter(|value| !value.is_null());
    let word = first_text(&map, &["kind", "type"]).unwrap_or_default();
    let mut kind = match kind_of(&word) {
        Some(kind) => kind,
        // No kind, or one outside the set: what the field holds says which it is.
        None if !options.is_empty() => form_fields::CHOICE,
        None if default.is_some_and(Value::is_boolean) => form_fields::TOGGLE,
        None => form_fields::TEXT,
    };
    // A choice with nothing to choose from is a free answer.
    if matches!(kind, form_fields::CHOICE | form_fields::MULTI) && options.is_empty() {
        kind = form_fields::TEXT;
    }
    if kind != word.trim() {
        repairs.push(format!("field `{unique}` is shown as {kind}"));
    }
    let mut field = Map::new();
    field.insert("name".to_owned(), json!(unique));
    field.insert("label".to_owned(), json!(label));
    field.insert("kind".to_owned(), json!(kind));
    let choosable = matches!(kind, form_fields::CHOICE | form_fields::MULTI);
    if choosable {
        field.insert("options".to_owned(), json!(options));
    }
    let option_named = |value: &Value| scalar_text(value).and_then(|text| options.iter().find(|option| option.eq_ignore_ascii_case(&text)).cloned());
    let default = match (kind, default) {
        (_, None) => None,
        (form_fields::TOGGLE, Some(value)) => truth(value).map(Value::Bool),
        (form_fields::CHOICE, Some(value)) => option_named(value).map(Value::String),
        (form_fields::MULTI, Some(Value::Array(values))) => Some(json!(values.iter().filter_map(option_named).collect::<Vec<_>>())).filter(|chosen| chosen.as_array().is_some_and(|chosen| !chosen.is_empty())),
        (form_fields::MULTI, Some(value)) => option_named(value).map(|option| json!([option])),
        (_, Some(value)) => scalar_text(value).map(Value::String),
    };
    if let Some(default) = default {
        field.insert("default".to_owned(), default);
    }
    Some(Value::Object(field))
}

/// The fields the model wrote, as a list: a list, a list written as text, one field alone, or an
/// object of `name: field`.
fn raw_fields(args: &Map<String, Value>) -> Vec<Value> {
    let given = ["fields", "questions", "inputs", "items"].iter().find_map(|key| args.get(*key)).cloned().unwrap_or(Value::Null);
    let given = match given {
        Value::String(text) => parse_lenient(&text).map(|(value, _)| value).unwrap_or(Value::String(text)),
        other => other,
    };
    match given {
        Value::Array(items) => items,
        Value::Object(map) if ["name", "label", "kind", "type", "question"].iter().any(|key| map.contains_key(*key)) => vec![Value::Object(map)],
        Value::Object(map) => map
            .into_iter()
            .map(|(name, spec)| match spec {
                Value::Object(mut spec) => {
                    spec.entry("name".to_owned()).or_insert(json!(name));
                    Value::Object(spec)
                }
                Value::Array(options) => json!({"name": name, "options": options}),
                Value::String(label) => json!({"name": name, "label": label}),
                Value::Bool(flag) => json!({"name": name, "kind": form_fields::TOGGLE, "default": flag}),
                _ => json!({"name": name}),
            })
            .collect(),
        Value::String(question) if !question.trim().is_empty() => vec![json!(question)],
        _ => Vec::new(),
    }
}

/// `form`: the form as the conversation shows it, in `display.ui`. The chat flow shows it, waits
/// for the person and puts the answers in the place of this output.
fn form(args: &mut Map<String, Value>, intent: &str) -> Done {
    let mut repairs: Vec<String> = Vec::new();
    let mut taken: Vec<String> = Vec::new();
    let fields: Vec<Value> = raw_fields(args).iter().enumerate().filter_map(|(index, raw)| field_of(raw, index + 1, &mut taken, &mut repairs)).collect();
    if fields.is_empty() {
        return Done::fail(
            "bad_argument",
            "No form was shown: `fields` is missing or names nothing to ask. Send the call again with at least one field {name, label, kind}; for one free answer, ask in your reply instead.".to_owned(),
        );
    }
    let title = text(args, "title").or_else(|| Some(intent.to_owned()).filter(|intent| !intent.is_empty())).unwrap_or_else(|| "A question for you".to_owned());
    let submit = first_text(args, &["submit", "button"]).unwrap_or_else(|| "Send".to_owned());
    for key in ["questions", "inputs", "items", "button"] {
        args.remove(key);
    }
    args.insert("title".to_owned(), json!(title));
    args.insert("fields".to_owned(), json!(fields));
    args.insert("submit".to_owned(), json!(submit));
    let mut display = json!({});
    display[display_keys::UI] = json!({
        "format": ui_formats::FORM,
        "title": title,
        "payload": {"fields": fields, "submit": submit},
    });
    if !repairs.is_empty() {
        display["repairs"] = json!(repairs);
    }
    // Read only where no conversation shows the form (the chat flow replaces it with the answers).
    Done::ok("The form could not be shown here: nobody is there to fill it in. Ask your question in your answer instead.".to_owned(), display)
}

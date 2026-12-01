//! Mockups in the conversation (docs/DESIGN-MODULE-PLAN.md, phase 3): the route MOCKUP.
//!
//! The mockup itself (its screens, versions and files) belongs to the design plugin (`design@1`),
//! reached by method name; nothing here knows its store. This module is the chat flow's part:
//!
//! 1. [`plan`]: the MOCKUP decision says which mockup, its title, the screens to draw and the
//!    options the user asked for. The host starts the mockup (`design.mockup.create`), reads the
//!    project's style and part names (`design.styles.read`: names, never code) and says all of it
//!    in one host note, so the model's `mockup` calls only have to draw.
//! 2. The DRAW loop ([`crate::agent_loop::LoopKind::Mockup`]) draws: one `mockup` call per screen.
//!    Its stage message ([`draw_live`]) names the mockup and the screens still to draw.
//! 3. [`after_calls`], after each step's calls: a request for options copies the first screen once
//!    per option (`design.option.create`) and tells the model which copy is whose; the run's one
//!    `mockup` entry per mockup is written, or brought up to date, from the calls that saved a
//!    screen (the conversation draws it; the model does not read it).
//! 4. [`approved`]: an approval (the design plugin's `design.changed`) writes the approved entry.
//!
//! An approved mockup's screens are checks a plan task may pick ([`approved_screens`]): a pick
//! `screen:<mockup_id>/<screen_id>@<version>` becomes a contract check of kind `screen`
//! ([`screen_contract_checks`]), which the host runs by comparing the built page with the screen.

use crate::agent_loop::RunEnv;
use crate::data::Dataset;
use crate::host::Host;
use crate::journal::Journal;
use crate::schemas::{self, MockupPlan};
use cc_protocol::contracts::chatflow::kinds as chatflow_kinds;
use cc_protocol::contracts::frame::{JournalEntry, kinds};
use cc_protocol::contracts::memory::{ContractCheck, check_kinds};
use cc_protocol::contracts::tools::display_keys;
use cc_protocol::{RpcError, codes};
use serde_json::{Value, json};

/// The design plugin's methods this module calls (`design@1`, by name).
const MOCKUP_CREATE: &str = "design.mockup.create";
const MOCKUP_GET: &str = "design.mockup.get";
const MOCKUP_LIST: &str = "design.mockup.list";
const STYLES_READ: &str = "design.styles.read";
const OPTION_CREATE: &str = "design.option.create";
/// The design plugin's topic: `{mockup_id, screen_id?, version?, kind}`.
pub const CHANGED_TOPIC: &str = "design.changed";

/// The MOCKUP decision's `mockup` for an interface not drawn yet.
const NEW: &str = "new";
/// How a plan task's `checks` names an approved screen: `screen:<mockup_id>/<screen_id>@<version>`.
pub const SCREEN_CHECK: &str = "screen:";

fn str_field<'a>(data: &'a Value, field: &str) -> &'a str {
    data.get(field).and_then(Value::as_str).unwrap_or("")
}

/// One call to the design plugin, asked once: when nothing serves it the frame answers at once.
async fn ask(host: &Host, method: &str, params: Value) -> Result<Value, RpcError> {
    host.ctx().call(method, params).await
}

/// Nothing serves the method (the frame's refusal names the category; a plugin's own does not).
fn unserved(error: &RpcError) -> bool {
    error.code == codes::UNKNOWN_METHOD || (error.code == codes::UNAVAILABLE && error.data.as_ref().is_some_and(|data| data.get("category").is_some()))
}

/// Whether a design plugin is active (`frame.plugins.list`): the structural fact behind offering
/// the MOCKUP route. A failure to ask counts as not available.
pub async fn available(env: &RunEnv) -> bool {
    let Ok(listed) = env.host.get::<Value>("frame.plugins.list", json!({})).await else { return false };
    listed
        .get("plugins")
        .and_then(Value::as_array)
        .is_some_and(|plugins| plugins.iter().any(|plugin| str_field(plugin, "category") == "design" && str_field(plugin, "state") == "active"))
}

// ---- the conversation's mockups ------------------------------------------------------------------

/// The mockups the conversation has drawn (its `mockup` entries), oldest first, each with its
/// newest title.
pub fn of_conversation(entries: &[JournalEntry]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for entry in entries.iter().filter(|entry| entry.kind == chatflow_kinds::MOCKUP) {
        let (id, title) = (str_field(&entry.data, "mockup_id"), str_field(&entry.data, "title"));
        if id.is_empty() {
            continue;
        }
        match out.iter_mut().find(|(known, _)| known == id) {
            Some((_, known_title)) if !title.is_empty() => *known_title = title.to_owned(),
            Some(_) => {}
            None => out.push((id.to_owned(), title.to_owned())),
        }
    }
    out
}

/// A mockup as the MOCKUP decision's `mockup` names it: `<mockup_id>: <title>` (one line, no quotes).
fn label(id: &str, title: &str) -> String {
    let title: String = title.chars().filter(|c| !matches!(c, '"' | '\\' | '\n' | '\r')).collect();
    format!("{id}: {}", title.trim())
}

// ---- the project's styles ------------------------------------------------------------------------

/// The project's style names by kind and its part names, as the plan note says them (names only:
/// the code stays with the design plugin). Empty when the project has none, or nothing serves.
async fn styles_text(env: &RunEnv) -> String {
    let Ok(styles) = ask(&env.host, STYLES_READ, json!({"project_id": env.scope.project_id})).await else { return String::new() };
    let named = |list: &str| -> Vec<Value> { styles.get(list).and_then(Value::as_array).cloned().unwrap_or_default() };
    let mut by_kind: Vec<(String, Vec<String>)> = Vec::new();
    for token in named("tokens") {
        let name = str_field(&token, "name").trim().to_owned();
        if name.is_empty() {
            continue;
        }
        let kind = match str_field(&token, "kind").trim() {
            "" => "other",
            kind => kind,
        };
        match by_kind.iter_mut().find(|(known, _)| known == kind) {
            Some((_, names)) if !names.contains(&name) => names.push(name),
            Some(_) => {}
            None => by_kind.push((kind.to_owned(), vec![name])),
        }
    }
    let mut parts: Vec<String> = Vec::new();
    for part in named("parts") {
        let name = str_field(&part, "name").trim().to_owned();
        if !name.is_empty() && !parts.contains(&name) {
            parts.push(name);
        }
    }
    let mut text = String::new();
    if !by_kind.is_empty() {
        let lines: Vec<String> = by_kind.iter().map(|(kind, names)| env.data.text("mockup_style_kind", &[("kind", kind), ("names", &names.join(", "))])).collect();
        text.push_str(&env.data.text("mockup_styles", &[("tokens", &lines.join("\n"))]));
    }
    if !parts.is_empty() {
        text.push_str(&env.data.text("mockup_parts", &[("names", &parts.join(", "))]));
    }
    text
}

// ---- the MOCKUP decision and the mockup's start --------------------------------------------------

/// The run's `mockup_plan` note: the mockup the host started and what is to be drawn.
fn plan_note<'a>(entries: &'a [JournalEntry], run_id: &str) -> Option<&'a JournalEntry> {
    entries.iter().rev().find(|entry| entry.kind == kinds::NOTE && str_field(&entry.data, "run_id") == run_id && str_field(&entry.data, "purpose") == "mockup_plan")
}

fn strings(data: &Value, field: &str) -> Vec<String> {
    data.get(field).and_then(Value::as_array).map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect()).unwrap_or_default()
}

/// Each text once, trimmed, in order; empty ones left out.
fn distinct(items: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        let item = item.trim().to_owned();
        if !item.is_empty() && !out.iter().any(|known| known.eq_ignore_ascii_case(&item)) {
            out.push(item);
        }
    }
    out
}

/// The MOCKUP stage: decide what to draw, start the mockup and say it all in one host note
/// (`mockup_plan`). When no mockup can be started the note is `mockup_failed`, and the turn
/// answers in words. Returns whether a mockup is ready to be drawn.
pub async fn plan(env: &RunEnv, journal: &mut Journal) -> Result<bool, RpcError> {
    let entries = journal.entries_vec();
    let known = of_conversation(&entries);
    let mut labels = vec![NEW.to_owned()];
    labels.extend(known.iter().map(|(id, title)| label(id, title)));
    let shape = crate::flow::stage_shape(env, "MOCKUP")?.filled(schemas::MOCKUPS_PLACEHOLDER, &labels, None);
    let (decided, raw) = crate::flow::decide_json::<MockupPlan>(env, journal, "MOCKUP", &shape, "").await?;
    let title = match decided.title.trim() {
        "" => decided.screens.first().map(|screen| screen.name.trim().to_owned()).filter(|name| !name.is_empty()).unwrap_or_else(|| "Mockup".to_owned()),
        title => title.to_owned(),
    };
    let mut screens: Vec<(String, String)> = Vec::new();
    for screen in &decided.screens {
        let name = screen.name.trim().to_owned();
        if !name.is_empty() && !screens.iter().any(|(known, _)| known.eq_ignore_ascii_case(&name)) {
            screens.push((name, screen.shows.trim().to_owned()));
        }
    }
    if screens.is_empty() {
        screens.push((title.clone(), String::new()));
    }
    // One way to do a screen is no choice between options.
    let options = Some(distinct(decided.options.clone())).filter(|options| options.len() > 1).unwrap_or_default();
    // The mockup the message changes, when the decision names one the conversation has.
    let chosen = decided.mockup.split_once(':').map(|(id, _)| id.trim()).filter(|id| known.iter().any(|(known, _)| known == id)).map(str::to_owned);
    let existing = match &chosen {
        Some(id) => ask(&env.host, MOCKUP_GET, json!({"mockup_id": id})).await.ok(),
        None => None,
    };
    let failed = |why: String| json!({"text": env.data.text("mockup_unavailable", &[("why", &why)]), "purpose": "mockup_failed", "run_id": env.run_id, "host_message": true});
    let (mockup_id, title, existing_lines) = match (&chosen, existing) {
        (Some(id), Some(got)) => {
            let lines: Vec<String> = got
                .get("screens")
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
                .map(|screen| env.data.text("mockup_existing_line", &[("name", str_field(screen, "name")), ("screen_id", str_field(screen, "id")), ("mockup_id", id)]))
                .collect();
            let kept = got.pointer("/mockup/title").and_then(Value::as_str).filter(|title| !title.trim().is_empty()).map(str::to_owned).unwrap_or(title);
            (id.clone(), kept, lines)
        }
        _ => match ask(&env.host, MOCKUP_CREATE, json!({"project_id": env.scope.project_id, "session_id": env.session_id, "title": title})).await {
            Ok(made) => match made.pointer("/mockup/id").and_then(Value::as_str).filter(|id| !id.is_empty()) {
                Some(id) => (id.to_owned(), title, Vec::new()),
                None => {
                    journal.append(kinds::NOTE, failed("the design plugin answered without the mockup's id".to_owned())).await?;
                    return Ok(false);
                }
            },
            Err(error) if error.code == codes::CANCELLED => return Err(error),
            Err(error) => {
                let why = if unserved(&error) { env.data.text("mockup_no_design", &[]) } else { error.message.trim().trim_end_matches('.').to_owned() };
                journal.append(kinds::NOTE, failed(why)).await?;
                return Ok(false);
            }
        },
    };
    // A new mockup in a project with no look of its own: its first screen is drawn by the host from
    // the template library ([`crate::style`]), as options of three styles, and the DRAW loop looks
    // at them and draws the rest.
    if existing_lines.is_empty()
        && let Some((first, first_shows)) = screens.first().cloned()
        && let Some(drawn) = crate::style::first_draft(env, journal, &mockup_id, &title, &first, &first_shows).await?
    {
        let mut by_kind: Vec<(String, Vec<String>)> = Vec::new();
        for (name, _, kind) in &drawn.tokens {
            match by_kind.iter_mut().find(|(known, _)| known == kind) {
                Some((_, names)) => names.push(name.clone()),
                None => by_kind.push((kind.clone(), vec![name.clone()])),
            }
        }
        let lines: Vec<String> = by_kind.iter().map(|(kind, names)| env.data.text("mockup_style_kind", &[("kind", kind), ("names", &names.join(", "))])).collect();
        let styles = env.data.text("mockup_styles", &[("tokens", &lines.join("\n"))]);
        let drawn_lines: Vec<String> =
            drawn.screens.iter().map(|(id, name)| env.data.text("mockup_drafted_line", &[("name", name), ("screen_id", id), ("mockup_id", &mockup_id)])).collect();
        let rest: Vec<(String, String)> = screens.iter().skip(1).cloned().collect();
        let rest_lines: Vec<String> = rest
            .iter()
            .enumerate()
            .map(|(index, (name, shows))| env.data.text("mockup_screen_line", &[("n", &(index + 1).to_string()), ("name", name), ("shows", shows)]).trim_end_matches([':', ' ']).to_owned())
            .collect();
        let rest_text = if rest_lines.is_empty() { String::new() } else { env.data.text("mockup_drafted_rest", &[("screens", &rest_lines.join("\n"))]) };
        let text = env.data.text(
            "mockup_plan_drafted",
            &[("title", &title), ("mockup_id", &mockup_id), ("count", &drawn.screens.len().to_string()), ("drawn", &drawn_lines.join("\n")), ("styles", &styles), ("rest", &rest_text)],
        );
        let names: Vec<&String> = rest.iter().map(|(name, _)| name).collect();
        let empty: Vec<String> = Vec::new();
        journal
            .append(
                kinds::NOTE,
                json!({"text": text, "purpose": "mockup_plan", "run_id": env.run_id, "host_message": true, "mockup_id": mockup_id, "title": title, "screens": names, "options": empty, "drafted": true, "detail": decided, "raw": raw}),
            )
            .await?;
        return Ok(true);
    }
    let styles = styles_text(env).await;
    let screen_lines: Vec<String> = screens
        .iter()
        .enumerate()
        .map(|(index, (name, shows))| env.data.text("mockup_screen_line", &[("n", &(index + 1).to_string()), ("name", name), ("shows", shows)]).trim_end_matches([':', ' ']).to_owned())
        .collect();
    let options_text = if options.is_empty() { String::new() } else { env.data.text("mockup_options_ahead", &[("names", &options.join(", "))]) };
    let text = if existing_lines.is_empty() {
        env.data.text("mockup_plan", &[("title", &title), ("mockup_id", &mockup_id), ("styles", &styles), ("screens", &screen_lines.join("\n")), ("options", &options_text)])
    } else {
        env.data.text(
            "mockup_plan_existing",
            &[("title", &title), ("mockup_id", &mockup_id), ("existing", &existing_lines.join("\n")), ("styles", &styles), ("screens", &screen_lines.join("\n")), ("options", &options_text)],
        )
    };
    let names: Vec<&String> = screens.iter().map(|(name, _)| name).collect();
    journal
        .append(
            kinds::NOTE,
            json!({"text": text, "purpose": "mockup_plan", "run_id": env.run_id, "host_message": true, "mockup_id": mockup_id, "title": title, "screens": names, "options": options, "detail": decided, "raw": raw}),
        )
        .await?;
    Ok(true)
}

// ---- the DRAW loop's own data ---------------------------------------------------------------------

/// One screen a `mockup` call of the run saved (its result's `display.mockup`).
#[derive(Debug, Clone, PartialEq)]
struct Saved {
    seq: u64,
    mockup_id: String,
    title: String,
    screen_id: String,
    name: String,
    version: u64,
    /// The call replaced a screen that existed.
    changed: bool,
}

/// The screens the run's `mockup` calls saved, in order.
fn saved_by(entries: &[JournalEntry], run_id: &str) -> Vec<Saved> {
    entries
        .iter()
        .filter(|entry| entry.kind == kinds::TOOL_RESULT && str_field(&entry.data, "run_id") == run_id && entry.data.get("ok").and_then(Value::as_bool) == Some(true))
        .filter_map(|entry| {
            let saved = entry.data.get("display")?.get(display_keys::MOCKUP)?;
            let (mockup_id, screen_id) = (str_field(saved, "mockup_id"), str_field(saved, "screen_id"));
            (!mockup_id.is_empty() && !screen_id.is_empty()).then(|| Saved {
                seq: entry.seq,
                mockup_id: mockup_id.to_owned(),
                title: str_field(saved, "title").to_owned(),
                screen_id: screen_id.to_owned(),
                name: str_field(saved, "name").to_owned(),
                version: saved.get("version").and_then(Value::as_u64).unwrap_or(0),
                changed: saved.get("changed").and_then(Value::as_bool).unwrap_or(false),
            })
        })
        .collect()
}

/// The DRAW loop's stage text: the mockup every call names and the listed screens not drawn yet.
/// Empty when the run started no mockup (the tool's own results then carry the ids).
pub fn draw_live(data: &Dataset, entries: &[JournalEntry], run_id: &str) -> String {
    let Some(note) = plan_note(entries, run_id) else { return String::new() };
    let mockup_id = str_field(&note.data, "mockup_id");
    let drawn: Vec<String> = saved_by(entries, run_id).into_iter().filter(|saved| saved.mockup_id == mockup_id).map(|saved| saved.name).collect();
    let left: Vec<String> = strings(&note.data, "screens").into_iter().filter(|name| !drawn.iter().any(|done| done.eq_ignore_ascii_case(name))).collect();
    let left = if left.is_empty() { String::new() } else { data.text("draw_left", &[("names", &left.join(", "))]) };
    data.text("draw_live", &[("mockup_id", mockup_id), ("left", &left)])
}

/// After a step's calls: when one of them (a result after `since`) saved a screen, the options the
/// user asked for are made from it, and the run's `mockup` entries are brought up to date.
pub async fn after_calls(env: &RunEnv, journal: &mut Journal, since: u64) -> Result<(), RpcError> {
    let entries = journal.entries_vec();
    let saved = saved_by(&entries, &env.run_id);
    if !saved.iter().any(|saved| saved.seq >= since) {
        return Ok(());
    }
    make_options(env, journal, &entries, &saved, since).await?;
    record(env, journal, &saved).await
}

/// The screens of the run's `mockup_options` notes: `(mockup_id, screen_id, name)`.
fn option_screens(entries: &[JournalEntry], run_id: &str) -> Vec<(String, String, String)> {
    entries
        .iter()
        .filter(|entry| entry.kind == kinds::NOTE && str_field(&entry.data, "run_id") == run_id && str_field(&entry.data, "purpose") == "mockup_options")
        .flat_map(|entry| {
            let mockup_id = str_field(&entry.data, "mockup_id").to_owned();
            entry
                .data
                .get("screens")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default()
                .into_iter()
                .map(move |screen| (mockup_id.clone(), str_field(&screen, "id").to_owned(), str_field(&screen, "name").to_owned()))
        })
        .filter(|(_, id, _)| !id.is_empty())
        .collect()
}

/// A request for options (the plan note's `options`): the first screen drawn for the mockup is
/// copied once per option, and one host note says which copy is whose. Made once per run.
async fn make_options(env: &RunEnv, journal: &mut Journal, entries: &[JournalEntry], saved: &[Saved], since: u64) -> Result<(), RpcError> {
    let Some(note) = plan_note(entries, &env.run_id) else { return Ok(()) };
    let options = strings(&note.data, "options");
    let mockup_id = str_field(&note.data, "mockup_id").to_owned();
    let made = entries.iter().any(|entry| entry.kind == kinds::NOTE && str_field(&entry.data, "run_id") == env.run_id && str_field(&entry.data, "purpose") == "mockup_options");
    let Some(base) = saved.iter().find(|saved| saved.seq >= since && saved.mockup_id == mockup_id && !saved.changed) else { return Ok(()) };
    if options.len() < 2 || made {
        return Ok(());
    }
    let answer = ask(&env.host, OPTION_CREATE, json!({"mockup_id": mockup_id, "screen_id": base.screen_id, "names": options})).await;
    let copies: Vec<Value> = match answer {
        Ok(answer) => answer.get("screens").and_then(Value::as_array).cloned().unwrap_or_default(),
        Err(error) if error.code == codes::CANCELLED => return Err(error),
        Err(error) => {
            let text = env.data.text("mockup_options_failed", &[("error", error.message.trim().trim_end_matches('.')), ("names", &options.join(", "))]);
            journal.append(kinds::NOTE, json!({"text": text, "purpose": "mockup_options", "run_id": env.run_id, "host_message": true, "mockup_id": mockup_id, "screens": []})).await?;
            return Ok(());
        }
    };
    // Each option's copy: the one named after it, else the one in its place.
    let copy_of = |index: usize, option: &str| -> Option<(String, String)> {
        let by_name = copies.iter().find(|copy| str_field(copy, "name").eq_ignore_ascii_case(option));
        by_name.or_else(|| copies.get(index)).map(|copy| (str_field(copy, "id").to_owned(), option.to_owned())).filter(|(id, _)| !id.is_empty())
    };
    let screens: Vec<(String, String)> = options.iter().enumerate().filter_map(|(index, option)| copy_of(index, option)).collect();
    if screens.len() < options.len() {
        let text = env.data.text("mockup_options_failed", &[("error", "the design plugin made no copy for every option"), ("names", &options.join(", "))]);
        journal.append(kinds::NOTE, json!({"text": text, "purpose": "mockup_options", "run_id": env.run_id, "host_message": true, "mockup_id": mockup_id, "screens": []})).await?;
        return Ok(());
    }
    let lines: Vec<String> = screens.iter().skip(1).map(|(id, name)| env.data.text("mockup_option_line", &[("name", name), ("screen_id", id)])).collect();
    let text = env.data.text("mockup_options", &[("first", &options[0]), ("mockup_id", &mockup_id), ("options", &lines.join("\n")), ("next", &options[1])]);
    let listed: Vec<Value> = screens.iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
    journal
        .append(kinds::NOTE, json!({"text": text, "purpose": "mockup_options", "run_id": env.run_id, "host_message": true, "mockup_id": mockup_id, "screens": listed}))
        .await?;
    Ok(())
}

/// The run's `mockup` entry of each mockup it saved a screen of: `{mockup_id, title, screens:
/// [{id, name}], version, status, summary, run_id}`, written once and then kept up to date in
/// place, so a turn shows one card per mockup however many calls drew it.
async fn record(env: &RunEnv, journal: &mut Journal, saved: &[Saved]) -> Result<(), RpcError> {
    let entries = journal.entries_vec();
    let options = option_screens(&entries, &env.run_id);
    let mut mockups: Vec<&str> = Vec::new();
    for screen in saved {
        if !mockups.contains(&screen.mockup_id.as_str()) {
            mockups.push(&screen.mockup_id);
        }
    }
    for mockup_id in mockups {
        let of_mockup: Vec<&Saved> = saved.iter().filter(|saved| saved.mockup_id == mockup_id).collect();
        // Every screen once, under its newest name, in the order first saved; then the options' copies.
        let mut screens: Vec<(String, String)> = Vec::new();
        for screen in &of_mockup {
            match screens.iter_mut().find(|(id, _)| *id == screen.screen_id) {
                Some((_, name)) => *name = screen.name.clone(),
                None => screens.push((screen.screen_id.clone(), screen.name.clone())),
            }
        }
        for (_, id, name) in options.iter().filter(|(of, _, _)| of == mockup_id) {
            if !screens.iter().any(|(known, _)| known == id) {
                screens.push((id.clone(), name.clone()));
            }
        }
        let version = of_mockup.iter().map(|saved| saved.version).max().unwrap_or(0);
        let existing = entries.iter().rev().find(|entry| entry.kind == chatflow_kinds::MOCKUP && str_field(&entry.data, "run_id") == env.run_id && str_field(&entry.data, "mockup_id") == mockup_id);
        // The title: what a call or the plan said, what the conversation knew, else the design plugin's.
        let mut title = of_mockup.iter().map(|saved| saved.title.trim()).find(|title| !title.is_empty()).map(str::to_owned);
        if title.is_none() {
            title = plan_note(&entries, &env.run_id).filter(|note| str_field(&note.data, "mockup_id") == mockup_id).map(|note| str_field(&note.data, "title").to_owned()).filter(|title| !title.is_empty());
        }
        if title.is_none() {
            title = of_conversation(&entries).into_iter().find(|(id, _)| id == mockup_id).map(|(_, title)| title).filter(|title| !title.is_empty());
        }
        if title.is_none() {
            title = ask(&env.host, MOCKUP_GET, json!({"mockup_id": mockup_id})).await.ok().and_then(|got| got.pointer("/mockup/title").and_then(Value::as_str).map(str::to_owned)).filter(|title| !title.trim().is_empty());
        }
        let title = title.unwrap_or_else(|| "Mockup".to_owned());
        // One plain sentence: the screens drawn new, else the ones changed.
        let named = |changed: bool| -> Vec<String> {
            let mut names: Vec<String> = Vec::new();
            for screen in of_mockup.iter().filter(|saved| saved.changed == changed) {
                if !names.contains(&screen.name) {
                    names.push(screen.name.clone());
                }
            }
            names
        };
        let (drawn, changed) = (named(false), named(true));
        let summary = match (drawn.len(), changed.len()) {
            (0, _) => env.data.text("mockup_summary_changed", &[("names", &changed.join(", "))]),
            (1, _) => env.data.text("mockup_summary_one", &[("names", &drawn[0])]),
            (count, _) => env.data.text("mockup_summary_many", &[("count", &count.to_string()), ("names", &drawn.join(", "))]),
        };
        let listed: Vec<Value> = screens.iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
        match existing {
            Some(entry) => {
                let seq = entry.seq;
                if entry.data.get("screens") != Some(&json!(listed)) {
                    journal.set(seq, "screens", json!(listed)).await?;
                }
                if entry.data.get("version").and_then(Value::as_u64) != Some(version) {
                    journal.set(seq, "version", json!(version)).await?;
                }
                if str_field(&entry.data, "summary") != summary {
                    journal.set(seq, "summary", json!(summary)).await?;
                }
                if str_field(&entry.data, "title") != title {
                    journal.set(seq, "title", json!(title)).await?;
                }
            }
            None => {
                journal
                    .append(chatflow_kinds::MOCKUP, json!({"mockup_id": mockup_id, "title": title, "screens": listed, "version": version, "status": "draft", "summary": summary, "run_id": env.run_id}))
                    .await?;
            }
        }
    }
    Ok(())
}

/// A mockup was approved (`design.changed`, kind `approved`): its conversation gets the approved
/// entry, once per approved version. A mockup made outside a conversation has none to write to.
pub async fn approved(host: &Host, data: &Dataset, mockup_id: &str) -> Result<(), RpcError> {
    let got = ask(host, MOCKUP_GET, json!({"mockup_id": mockup_id})).await?;
    let Some(mockup) = got.get("mockup") else { return Ok(()) };
    let session_id = str_field(mockup, "session_id");
    if str_field(mockup, "status") != "approved" || session_id.is_empty() {
        return Ok(());
    }
    let version = mockup.get("approved_version").or_else(|| mockup.get("version")).and_then(Value::as_u64).unwrap_or(0);
    let entries = host.journal_read(session_id, 0).await?;
    let written = entries.iter().any(|entry| {
        entry.kind == chatflow_kinds::MOCKUP && str_field(&entry.data, "mockup_id") == mockup_id && str_field(&entry.data, "status") == "approved" && entry.data.get("version").and_then(Value::as_u64) == Some(version)
    });
    if written {
        return Ok(());
    }
    let screens: Vec<Value> = got
        .get("screens")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        // An option not chosen is not part of what was approved.
        .filter(|screen| screen.get("option_of").is_none_or(Value::is_null))
        .map(|screen| json!({"id": str_field(screen, "id"), "name": str_field(screen, "name")}))
        .collect();
    let summary = data.text("mockup_summary_approved", &[("version", &version.to_string())]);
    host.journal_append(session_id, chatflow_kinds::MOCKUP, json!({"mockup_id": mockup_id, "title": str_field(mockup, "title"), "screens": screens, "version": version, "status": "approved", "summary": summary}))
        .await
        .map(|_| ())
}

// ---- an approved mockup's screens as checks -------------------------------------------------------

/// One screen of an approved mockup a plan task may take as its check.
#[derive(Debug, Clone, PartialEq)]
pub struct ApprovedScreen {
    /// What `checks` picks: `screen:<mockup_id>/<screen_id>@<version>`.
    pub check: String,
    pub name: String,
    pub title: String,
}

/// The screens of the conversation's approved mockups (the mockups it drew, and the project's
/// mockups made for this session), as the design plugin holds them now. Empty when there is none,
/// or when nothing serves mockups.
pub async fn approved_screens(env: &RunEnv, entries: &[JournalEntry]) -> Vec<ApprovedScreen> {
    let mut ids: Vec<String> = of_conversation(entries).into_iter().map(|(id, _)| id).collect();
    // Only asked when the project can have mockups at all: one call, answered at once otherwise.
    let listed = match ask(&env.host, MOCKUP_LIST, json!({"project_id": env.scope.project_id})).await {
        Ok(listed) => listed.get("mockups").and_then(Value::as_array).cloned().unwrap_or_default(),
        Err(_) => return Vec::new(),
    };
    for mockup in &listed {
        let id = str_field(mockup, "id");
        if str_field(mockup, "session_id") == env.session_id && !id.is_empty() && !ids.iter().any(|known| known == id) {
            ids.push(id.to_owned());
        }
    }
    let mut out = Vec::new();
    for mockup in listed.iter().filter(|mockup| str_field(mockup, "status") == "approved" && ids.iter().any(|id| id == str_field(mockup, "id"))) {
        let id = str_field(mockup, "id");
        let version = mockup.get("approved_version").or_else(|| mockup.get("version")).and_then(Value::as_u64).unwrap_or(0);
        let Ok(got) = ask(&env.host, MOCKUP_GET, json!({"mockup_id": id})).await else { continue };
        for screen in got.get("screens").and_then(Value::as_array).into_iter().flatten().filter(|screen| screen.get("option_of").is_none_or(Value::is_null)) {
            let screen_id = str_field(screen, "id");
            if screen_id.is_empty() {
                continue;
            }
            out.push(ApprovedScreen { check: format!("{SCREEN_CHECK}{id}/{screen_id}@{version}"), name: str_field(screen, "name").to_owned(), title: str_field(mockup, "title").to_owned() });
        }
    }
    out
}

/// The approved screens as a planning stage's message lists them; empty for none.
pub fn screens_text(data: &Dataset, screens: &[ApprovedScreen]) -> String {
    if screens.is_empty() {
        return String::new();
    }
    let list: Vec<String> = screens.iter().map(|screen| data.text("plan_screen_check", &[("check", &screen.check), ("name", &screen.name), ("title", &screen.title)])).collect();
    data.text("plan_screen_checks", &[("list", &list.join("\n"))])
}

/// Whether a plan task's check names an approved screen (not a command).
pub fn is_screen_check(check: &str) -> bool {
    check.trim().starts_with(SCREEN_CHECK)
}

/// The checks that are commands, in order.
pub fn commands_only(checks: &[String]) -> Vec<String> {
    checks.iter().filter(|check| !is_screen_check(check)).cloned().collect()
}

/// The contract checks of the screens `checks` names (kind `screen`), each once. The address the
/// built page opens at is not known when a plan is written: the spec ends after the version, and
/// the host that runs the check fills it from how the project is served.
pub fn screen_contract_checks(checks: &[String]) -> Vec<ContractCheck> {
    let mut out: Vec<ContractCheck> = Vec::new();
    for check in checks {
        let Some(named) = check.trim().strip_prefix(SCREEN_CHECK) else { continue };
        let Some((mockup_id, screen_id, version, url)) = check_kinds::parse_screen_spec(named) else { continue };
        let spec = check_kinds::screen_spec(&mockup_id, &screen_id, version, &url);
        if !out.iter().any(|known| known.spec == spec) {
            out.push(ContractCheck { name: format!("screen {mockup_id}/{screen_id}"), kind: check_kinds::SCREEN.to_owned(), spec, expect: None });
        }
    }
    out
}

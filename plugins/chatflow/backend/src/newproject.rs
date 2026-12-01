//! Route NEW: a new project made from a starter (`docs/BUILDER-PLAN.md` 2.4), and its data,
//! sign-in and files (7.1, 7.6), with at most two small model steps.
//!
//! 1. The host shortlists starters by the message (`templates.search {kind: "starter"}`).
//! 2. NEW: the model picks one name from that list (an enum), says whether what is made keeps
//!    records or has accounts (`needs_data`), and copies the person's own setup when they name one
//!    (`own_setup`: "use Supabase").
//! 3. A form asks only the starter's variables, their defaults filled (the `ui` entry the person
//!    answers, as the `form` tool's). When the starter takes a backend (`meta.backend` optional
//!    with `needs_data` yes, or required) and the person named no setup of their own, the same
//!    form asks one more thing: where it should run.
//! 4. The host picks the backend from that answer: "On my computer only" and "Decide later" take
//!    the default that fits the starter; a place takes the backends whose `meta.hosts` name it
//!    (`templates.search {kind: "backend", facts: {framework, hosts}}`): one is taken, several go to
//!    NEW_BACKEND, where the model picks one name; none takes the default, said in the reply.
//!    A person's own setup takes no backend: it is written into the project's `AGENTS.md`.
//! 5. The host makes the project (`templates.project.create.run`: folder, steps, files, the
//!    backend merged in, its secrets in the Keychain, git, open, preview); its progress lines are
//!    shown as they come (`templates.job.get`, published as `chatflow.live`).
//! 6. A conversation is started in the new project with the person's message, in the mode of the
//!    conversation it came from, which runs there as a normal plan; this turn's reply says so (a
//!    `new_done` host note, then REPLY).
//!
//! A run parked while the form waits is resumed without asking again: the starter it picked and
//! the form's id are in a transcript-only note (`new_pick`). With nobody there to answer (a job a
//! manager runs), the starter's defaults are used and the reply says so.
//!
//! The project goes to `~/Projects/<name>`: a conversation's form has no folder picker (the
//! sidebar's New project has one).

use crate::agent_loop::{FormAnswer, RunEnv, await_form};
use crate::journal::Journal;
use cc_protocol::RpcError;
use cc_protocol::contracts::chatflow::{LiveFields, form_fields, kinds as chatflow_kinds, topics as chatflow_topics, ui_states};
use cc_protocol::contracts::frame::{JournalEntry, kinds};
use serde::Deserialize;
use serde_json::{Map, Value, json};

pub const STAGE: &str = "NEW";
/// The backend pick, when more than one backend fits the starter and the place.
pub const BACKEND_STAGE: &str = "NEW_BACKEND";
const STARTERS: &str = "@starters";
const BACKENDS: &str = "@backends";
/// Starters shown to the model.
const SHORT: u32 = 6;
/// The flow a new project's conversation runs in.
const FLOW: &str = "chatflow-coding";
/// The form field of the place question (not a variable of any starter: those are snake_case
/// words, this one has a dash).
const WHERE_FIELD: &str = "where-it-runs";

/// The places the question offers, in order: (host id, its text key). `later` is no host.
const PLACES: &[(&str, &str)] = &[
    ("local", "new_where_local"),
    ("own-server", "new_where_server"),
    ("vercel", "new_where_vercel"),
    ("netlify", "new_where_netlify"),
    ("cloudflare", "new_where_cloudflare"),
    ("render", "new_where_render"),
    ("fly", "new_where_fly"),
    ("railway", "new_where_railway"),
    ("later", "new_where_later"),
];
/// The places that take the default backend without filtering by host.
const ANYWHERE: &[&str] = &["local", "later"];

fn str_field<'a>(data: &'a Value, field: &str) -> &'a str {
    data.get(field).and_then(Value::as_str).unwrap_or("")
}

#[derive(Debug, Clone, Deserialize)]
struct Pick {
    starter: String,
    #[serde(default)]
    needs_data: String,
    #[serde(default)]
    own_setup: String,
}

#[derive(Debug, Clone, Deserialize)]
struct BackendPick {
    backend: String,
}

/// The backend a project gets, and the words the reply says about it.
#[derive(Debug, Clone, Default)]
struct Backend {
    name: String,
    /// The host item (`host-<id>`), empty when not decided.
    host: String,
    /// A sentence for the reply, starting with a space; empty when there is nothing to say.
    said: String,
}

/// Whether route NEW can be offered: a templates plugin is active.
pub async fn available(env: &RunEnv) -> bool {
    crate::style::active(env, "templates").await
}

/// The person's own setup as the model copied it; "none" and the like are none.
fn own_setup(text: &str) -> String {
    let text = text.trim().trim_matches(['"', '\'', '.']).trim();
    match text.to_ascii_lowercase().as_str() {
        "" | "none" | "no" | "n/a" | "na" | "-" | "nothing" | "empty" => String::new(),
        _ => text.to_owned(),
    }
}

/// The form fields of a starter's variables.
fn fields(item: &Value) -> Vec<Value> {
    item.get("variables")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|variable| {
            let kind = match str_field(variable, "type") {
                "choice" => form_fields::CHOICE,
                "toggle" => form_fields::TOGGLE,
                _ => form_fields::TEXT,
            };
            let mut field = Map::new();
            field.insert("name".into(), json!(str_field(variable, "name")));
            field.insert("label".into(), json!(str_field(variable, "label")));
            field.insert("kind".into(), json!(kind));
            if let Some(choices) = variable.get("choices").filter(|choices| choices.as_array().is_some_and(|list| !list.is_empty())) {
                field.insert("options".into(), choices.clone());
            }
            if let Some(default) = variable.get("default").filter(|default| !default.is_null()) {
                field.insert("default".into(), default.clone());
            }
            Value::Object(field)
        })
        .collect()
}

/// The place question as a form field: one choice, "Decide later" chosen.
fn where_field(env: &RunEnv) -> Value {
    let options: Vec<String> = PLACES.iter().map(|(_, key)| env.data.text(key, &[])).collect();
    json!({
        "name": WHERE_FIELD,
        "label": env.data.text("new_where_label", &[]),
        "kind": form_fields::CHOICE,
        "options": options,
        "default": env.data.text("new_where_later", &[]),
    })
}

/// The host id of the answered place (`later` when unanswered or unknown).
fn place_of(env: &RunEnv, answer: Option<&Value>) -> &'static str {
    let said = answer.and_then(Value::as_str).unwrap_or("").trim();
    PLACES.iter().find(|(_, key)| env.data.text(key, &[]) == said).map(|(id, _)| *id).unwrap_or("later")
}

/// Backends that fit the starter's framework (and the place, when given), best match first,
/// without the one that keeps no data.
async fn fitting(env: &RunEnv, message: &str, framework: &str, place: Option<&str>) -> Vec<Value> {
    let mut facts = Map::new();
    if !framework.is_empty() {
        facts.insert("framework".into(), json!(framework));
    }
    if let Some(place) = place {
        facts.insert("hosts".into(), json!([place]));
    }
    let asked = json!({"kind": "backend", "query": message, "facts": facts, "limit": SHORT});
    let found = env.host.ctx().call("templates.search", asked).await;
    found
        .ok()
        .and_then(|found| found.get("hits").and_then(Value::as_array).cloned())
        .unwrap_or_default()
        .into_iter()
        .filter(|hit| !hit.get("tags").and_then(Value::as_array).is_some_and(|tags| tags.iter().any(|tag| tag.as_str() == Some("no-data"))))
        .collect()
}

/// The default among backends: the one tagged `default`, else the first.
fn default_of(hits: &[Value]) -> Option<&Value> {
    hits.iter().find(|hit| hit.get("tags").and_then(Value::as_array).is_some_and(|tags| tags.iter().any(|tag| tag.as_str() == Some("default")))).or(hits.first())
}

/// Step 4: the backend for the starter and the place.
async fn choose_backend(env: &RunEnv, journal: &mut Journal, message: &str, starter_title: &str, framework: &str, place: &str) -> Result<Option<Backend>, RpcError> {
    let host = if place == "later" { String::new() } else { format!("host-{place}") };
    let place_words = PLACES.iter().find(|(id, _)| *id == place).map(|(_, key)| env.data.text(key, &[])).unwrap_or_default();
    let anywhere = || async { fitting(env, message, framework, None).await };
    let said = |hit: &Value| env.data.text("new_backend_done", &[("backend", str_field(hit, "title"))]);
    if ANYWHERE.contains(&place) {
        let hits = anywhere().await;
        return Ok(default_of(&hits).map(|hit| Backend { name: str_field(hit, "name").to_owned(), host, said: said(hit) }));
    }
    let hits = fitting(env, message, framework, Some(place)).await;
    if hits.is_empty() {
        // Nothing in the library runs there yet: the default, which runs anywhere Docker runs.
        let hits = anywhere().await;
        return Ok(default_of(&hits).map(|hit| Backend {
            name: str_field(hit, "name").to_owned(),
            host,
            said: env.data.text("new_backend_no_fit", &[("host", &place_words), ("backend", str_field(hit, "title"))]),
        }));
    }
    if hits.len() == 1 {
        return Ok(Some(Backend { name: str_field(&hits[0], "name").to_owned(), host, said: said(&hits[0]) }));
    }
    let names: Vec<String> = hits.iter().map(|hit| str_field(hit, "name").to_owned()).filter(|name| !name.is_empty()).collect();
    let picked = match crate::flow::stage_shape(env, BACKEND_STAGE) {
        Ok(shape) => {
            let shape = shape.filled(BACKENDS, &names, None);
            let lines: Vec<String> = hits.iter().map(|hit| env.data.text("style_line", &[("name", str_field(hit, "name")), ("title", str_field(hit, "title")), ("summary", str_field(hit, "summary"))])).collect();
            let live = env.data.text("new_backend_live", &[("message", message), ("starter", starter_title), ("host", &place_words), ("lines", &lines.join("\n"))]);
            let (pick, _) = crate::flow::decide_json::<BackendPick>(env, journal, BACKEND_STAGE, &shape, &live).await?;
            pick.backend
        }
        // A data set without the stage: the best match.
        Err(_) => String::new(),
    };
    let hit = hits.iter().find(|hit| str_field(hit, "name") == picked).unwrap_or(&hits[0]);
    Ok(Some(Backend { name: str_field(hit, "name").to_owned(), host, said: said(hit) }))
}

/// The starter picked and the form asked, kept for a run that is parked and resumed: a
/// transcript-only note (no text: neither the model nor the chat reads it).
const PICK_NOTE: &str = "new_pick";
/// Between two looks at the project creation's progress.
const PROGRESS_EVERY: std::time::Duration = std::time::Duration::from_millis(700);

/// This run's entry of `kind` whose `purpose` (a note) or `call_id` (a form) is `value`, newest
/// first.
fn this_run<'a>(entries: &'a [JournalEntry], run_id: &str, kind: &str, field: &str, value: &str) -> Option<&'a JournalEntry> {
    entries.iter().rev().find(|entry| entry.kind == kind && str_field(&entry.data, "run_id") == run_id && str_field(&entry.data, field) == value)
}

/// The starter's defaults, as the answers of a form nobody filled in.
fn defaults(item: &Value) -> Map<String, Value> {
    fields(item)
        .into_iter()
        .filter_map(|field| {
            let name = str_field(&field, "name").to_owned();
            let value = field.get("default").cloned()?;
            (!name.is_empty()).then_some((name, value))
        })
        .collect()
}

/// The project creation, its progress lines shown as they come (`chatflow.live`, the way a
/// decision's text is shown while it streams): the creation's own answer.
async fn create(env: &RunEnv, params: Value, job_id: &str) -> Result<Value, RpcError> {
    let ctx = env.host.ctx();
    let made = ctx.call("templates.project.create.run", params);
    tokio::pin!(made);
    let mut live = LiveFields { session_id: env.session_id.clone(), run_id: env.run_id.clone(), stage: "new project".to_owned(), fields: Vec::new(), done: false };
    let mut shown = 0usize;
    let answer = loop {
        tokio::select! {
            answer = &mut made => break answer,
            _ = tokio::time::sleep(PROGRESS_EVERY) => {
                // `templates.job.get` reads the lines back (the `templates.progress` events carry the same).
                let Ok(job) = ctx.call("templates.job.get", json!({"job_id": job_id})).await else { continue };
                let lines: Vec<String> = job.get("lines").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).collect();
                if lines.len() > shown {
                    shown = lines.len();
                    if let Some(last) = lines.iter().rev().find(|line| !line.trim().is_empty()) {
                        live.fields = vec![("progress".to_owned(), last.trim().to_owned())];
                        if let Ok(value) = serde_json::to_value(&live) {
                            ctx.publish(chatflow_topics::LIVE, value);
                        }
                    }
                }
            }
        }
    };
    live.done = true;
    if let Ok(value) = serde_json::to_value(&live) {
        ctx.publish(chatflow_topics::LIVE, value);
    }
    answer
}

/// The route NEW stage: everything above, ending in a `new_done` host note for the reply. A run
/// parked while the form waited and resumed asks nothing again: the starter it picked and the
/// form it showed are read back, and an answer already given is used.
pub async fn run(env: &RunEnv, journal: &mut Journal) -> Result<(), RpcError> {
    let message = journal.entries().filter(|entry| entry.kind == kinds::USER_MESSAGE).last().map(|entry| str_field(&entry.data, "text").to_owned()).unwrap_or_default();
    let entries = journal.entries_vec();
    if this_run(&entries, &env.run_id, kinds::NOTE, "purpose", "new_done").is_some() {
        return Ok(());
    }
    let (pick, call_id) = match this_run(&entries, &env.run_id, kinds::NOTE, "purpose", PICK_NOTE) {
        Some(note) => (
            Pick { starter: str_field(&note.data, "starter").to_owned(), needs_data: str_field(&note.data, "needs_data").to_owned(), own_setup: str_field(&note.data, "own_setup").to_owned() },
            str_field(&note.data, "call_id").to_owned(),
        ),
        None => {
            let found = env.host.ctx().call("templates.search", json!({"kind": "starter", "query": message, "limit": SHORT})).await;
            let hits: Vec<Value> = found.ok().and_then(|found| found.get("hits").and_then(Value::as_array).cloned()).unwrap_or_default();
            let names: Vec<String> = hits.iter().map(|hit| str_field(hit, "name").to_owned()).filter(|name| !name.is_empty()).collect();
            if names.is_empty() {
                journal.note(&env.run_id, "new_done", &env.data.text("new_none", &[]), true).await?;
                return Ok(());
            }
            let shape = crate::flow::stage_shape(env, STAGE)?.filled(STARTERS, &names, None);
            let lines: Vec<String> = hits.iter().map(|hit| env.data.text("style_line", &[("name", str_field(hit, "name")), ("title", str_field(hit, "title")), ("summary", str_field(hit, "summary"))])).collect();
            let live = env.data.text("new_live", &[("message", &message), ("lines", &lines.join("\n"))]);
            let (mut pick, _) = crate::flow::decide_json::<Pick>(env, journal, STAGE, &shape, &live).await?;
            if !names.contains(&pick.starter) {
                pick.starter = names[0].clone();
            }
            let call_id = format!("new-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
            journal
                .append(
                    kinds::NOTE,
                    json!({
                        "text": "", "purpose": PICK_NOTE, "run_id": env.run_id, "host_message": false,
                        "starter": pick.starter, "needs_data": pick.needs_data, "own_setup": pick.own_setup, "call_id": call_id,
                    }),
                )
                .await?;
            (pick, call_id)
        }
    };
    let starter = pick.starter.clone();
    let item = env.host.ctx().call("templates.get", json!({"name": starter})).await?;
    let title = str_field(&item, "title").to_owned();
    let meta = item.get("meta").cloned().unwrap_or(Value::Null);
    let framework = str_field(&meta, "framework").to_owned();

    // The backend slot: decided by the host from the starter and the model's one fact.
    let slot = str_field(&meta, "backend");
    let wants_backend = slot == "required" || (slot == "optional" && pick.needs_data == "yes");
    let setup = if slot == "optional" || slot == "required" { own_setup(&pick.own_setup) } else { String::new() };
    let ask_where = wants_backend && setup.is_empty();

    // Only what the starter needs, with its defaults, and the place when a backend comes. A form
    // this run showed before it was parked is answered, or waited for, not asked again.
    let shown = this_run(&entries, &env.run_id, chatflow_kinds::UI, "call_id", &call_id).cloned();
    let mut unattended = false;
    let answer = match shown {
        Some(form) if str_field(&form.data, "state") == ui_states::ANSWERED => form.data.get("answer").cloned().unwrap_or(Value::Null),
        Some(form) if str_field(&form.data, "state") == ui_states::CLOSED => {
            journal.note(&env.run_id, "new_done", &env.data.text("new_cancelled", &[]), true).await?;
            return Ok(());
        }
        shown => {
            let mut questions = fields(&item);
            if ask_where {
                questions.push(where_field(env));
            }
            let ui = json!({
                "format": "form",
                "title": env.data.text("new_form_title", &[("title", &title)]),
                "payload": {"fields": questions, "submit": env.data.text("new_form_submit", &[])},
            });
            match await_form(env, journal, &call_id, &ui, shown.map(|form| form.seq)).await? {
                FormAnswer::Stopped => return Ok(()),
                // Nobody is there to fill it in (a job a manager runs, a replay): the defaults.
                FormAnswer::Answered { ok: false, text } if text == env.data.text("form_unattended", &[]) => {
                    unattended = true;
                    Value::Object(defaults(&item))
                }
                FormAnswer::Answered { ok: false, .. } => {
                    journal.note(&env.run_id, "new_done", &env.data.text("new_cancelled", &[]), true).await?;
                    return Ok(());
                }
                FormAnswer::Answered { ok: true, .. } => journal
                    .entries_vec()
                    .into_iter()
                    .rev()
                    .find(|entry| entry.kind == chatflow_kinds::UI && str_field(&entry.data, "call_id") == call_id)
                    .and_then(|entry| entry.data.get("answer").cloned())
                    .unwrap_or(Value::Null),
            }
        }
    };
    let mut variables = answer.as_object().cloned().unwrap_or_default();
    let place_answer = variables.remove(WHERE_FIELD);

    let backend = if ask_where {
        let place = place_of(env, place_answer.as_ref());
        choose_backend(env, journal, &message, &title, &framework, place).await?.unwrap_or_default()
    } else if !setup.is_empty() {
        Backend { said: env.data.text("new_own_setup_done", &[("setup", &setup)]), ..Backend::default() }
    } else {
        Backend::default()
    };

    env.set_stage("new project");
    let job_id = format!("job-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]);
    let params = json!({
        "starter": starter, "parent_dir": "", "variables": variables, "job_id": job_id, "preview": true,
        "backend": backend.name, "host": backend.host, "own_setup": setup,
    });
    let made = match create(env, params, &job_id).await {
        Ok(made) => made,
        Err(error) => {
            let why = error.message.trim().to_owned();
            journal.note(&env.run_id, "new_done", &env.data.text("new_failed", &[("why", &why)]), true).await?;
            return Ok(());
        }
    };
    let project_id = str_field(&made, "project_id").to_owned();
    let root = str_field(&made, "root").to_owned();
    let preview = if made.get("preview").and_then(Value::as_bool) == Some(true) { env.data.text("new_preview", &[]) } else { String::new() };

    // The person's message runs in the new project, in a conversation of its own, in the mode of
    // the conversation it came from.
    let mode = if env.mode.trim().is_empty() { "auto" } else { env.mode.as_str() };
    let mut session_id = String::new();
    if !project_id.is_empty()
        && let Ok(session) = env.host.ctx().call("frame.session.create", json!({"project_id": project_id, "kind": "chat", "title": ""})).await
    {
        session_id = str_field(&session, "id").to_owned();
        if !session_id.is_empty()
            && let Err(error) = env.host.ctx().call(&format!("{FLOW}.turn"), json!({"session_id": session_id, "text": message, "mode": mode})).await
        {
            tracing::warn!("the new project's first turn did not start: {}", error.message);
        }
    }
    let name = root.rsplit('/').next().unwrap_or(&root).to_owned();
    let defaults_said = if unattended { env.data.text("new_unattended", &[]) } else { String::new() };
    let text = env.data.text("new_done", &[("name", &name), ("title", &title), ("root", &root), ("preview", &preview), ("backend", &backend.said), ("defaults", &defaults_said)]);
    journal
        .append(
            kinds::NOTE,
            json!({
                "text": text, "purpose": "new_done", "run_id": env.run_id, "host_message": true, "project_id": project_id,
                "session_id": session_id, "root": root, "starter": starter, "backend": backend.name, "host": backend.host,
                "unattended": unattended,
            }),
        )
        .await?;
    Ok(())
}

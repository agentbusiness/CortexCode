//! A first draft from the template library (`docs/BUILDER-PLAN.md` 1.2-1.3), before the DRAW loop.
//!
//! When a new mockup is started in a project with no look of its own (the design plugin reads no
//! tokens in its code) and a templates plugin serves `templates@1`:
//!
//! 1. STYLE: the host shortlists pages, palettes, type pairs and scales (`templates.search`, by the
//!    screen's own words), and the model picks one name per part from each list (an enum each).
//! 2. The host mixes three variants (`templates.mix`, seeds 0, 1 and 2): the model never writes a
//!    token value.
//! 3. SECTION, once per section of the chosen page: the section's markup from the library is the
//!    last thing before the answer, and the model writes the real words into it. The host joins the
//!    sections into the first screen (`design.screen.write`), the first mix as its root tokens.
//! 4. The host copies the screen once for each other mix (`design.option.create`) and gives each
//!    copy its mix's tokens (`design.screen.edit`, `set_var`): the person's first sight is a choice
//!    of three, and the Style strip restyles any of them at once.
//!
//! The DRAW loop then looks at the options and fixes what the pictures show, and draws the other
//! screens. Nothing here is a decision a structural fact can make: the facts decide, the model
//! picks names.

use crate::agent_loop::RunEnv;
use crate::journal::Journal;
use crate::llm;
use crate::prompts;
use cc_protocol::contracts::chatflow::kinds as chatflow_kinds;
use cc_protocol::{RpcError, codes};
use serde::Deserialize;
use serde_json::{Value, json};

pub const STAGE: &str = "STYLE";
pub const SECTION_STAGE: &str = "SECTION";
const PAGES: &str = "@pages";
const PALETTES: &str = "@palettes";
const TYPE_PAIRS: &str = "@type_pairs";
const SCALES: &str = "@scales";
/// Candidates shown per part.
const SHORT: u32 = 6;
/// Sections of one page drawn at most.
const SECTIONS_MAX: usize = 8;

fn str_field<'a>(data: &'a Value, field: &str) -> &'a str {
    data.get(field).and_then(Value::as_str).unwrap_or("")
}

#[derive(Debug, Clone, Deserialize)]
struct Pick {
    page: String,
    palette: String,
    type_pair: String,
    scale: String,
}

/// One item of a short list.
#[derive(Debug, Clone)]
struct Short {
    name: String,
    title: String,
    summary: String,
}

/// What the first draft made: the screens (the first, then its options) with their names, the
/// mockup's version after the last change, and the first mix's tokens.
#[derive(Debug, Clone)]
pub struct Drawn {
    pub screens: Vec<(String, String)>,
    pub version: u64,
    pub tokens: Vec<(String, String, String)>,
}

/// Whether a plugin of `category` is active (`frame.plugins.list`).
pub async fn active(env: &RunEnv, category: &str) -> bool {
    let Ok(listed) = env.host.get::<Value>("frame.plugins.list", json!({})).await else { return false };
    listed
        .get("plugins")
        .and_then(Value::as_array)
        .is_some_and(|plugins| plugins.iter().any(|plugin| str_field(plugin, "category") == category && str_field(plugin, "state") == "active"))
}

/// Whether the project has a look of its own: tokens the design plugin read from its code.
async fn has_look(env: &RunEnv) -> bool {
    match env.host.ctx().call("design.styles.read", json!({"project_id": env.scope.project_id})).await {
        Ok(styles) => styles.get("tokens").and_then(Value::as_array).is_some_and(|tokens| !tokens.is_empty()),
        Err(_) => false,
    }
}

async fn shortlist(env: &RunEnv, kind: &str, query: &str) -> Vec<Short> {
    let Ok(found) = env.host.ctx().call("templates.search", json!({"kind": kind, "query": query, "limit": SHORT})).await else { return Vec::new() };
    found
        .get("hits")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|hit| Short { name: str_field(hit, "name").to_owned(), title: str_field(hit, "title").to_owned(), summary: str_field(hit, "summary").to_owned() })
        .filter(|short| !short.name.is_empty())
        .collect()
}

/// A model's section as HTML: a fence and words around it dropped, from the first tag to the last.
fn markup_of(answer: &str) -> Option<String> {
    let start = answer.find('<')?;
    let end = answer.rfind('>')?;
    (end > start).then(|| answer[start..=end].trim().to_owned())
}

/// SECTION: the model writes one section's words into its markup.
async fn write_section(env: &RunEnv, journal: &mut Journal, live: &str) -> Result<String, RpcError> {
    let env = &env.without_tools();
    let messages = crate::fit::fitted(env, journal, |entries| {
        let mut messages = crate::prewarm::conversation(&env.prefix, &env.data, entries, env.image_input);
        messages.push(prompts::stage_message(&env.data, &env.prefix.role, SECTION_STAGE, live));
        messages
    })
    .await?;
    let step = crate::agent_loop::next_step(&journal.entries_vec(), &env.run_id);
    let call = env.call(SECTION_STAGE, "none", messages, None, Some(json!("none")), step, false);
    let any = env.stops.any();
    let called = llm::chat(journal, call, &any).await?;
    Ok(called.result.content)
}

/// The first draft, when the project has no look and the library is there; None leaves the
/// drawing to the DRAW loop as before.
pub async fn first_draft(env: &RunEnv, journal: &mut Journal, mockup_id: &str, title: &str, screen: &str, shows: &str) -> Result<Option<Drawn>, RpcError> {
    if env.data.stage(STAGE).is_none() || env.data.stage(SECTION_STAGE).is_none() || !active(env, "templates").await || has_look(env).await {
        return Ok(None);
    }
    let query = format!("{screen}. {shows}");
    let parts = [("page", "Pages", PAGES), ("palette", "Palettes", PALETTES), ("type-pair", "Type pairs", TYPE_PAIRS), ("scale", "Scales", SCALES)];
    let mut shape = crate::flow::stage_shape(env, STAGE)?;
    let mut lists = Vec::new();
    for (kind, label, placeholder) in parts {
        let short = shortlist(env, kind, &query).await;
        if short.is_empty() {
            return Ok(None);
        }
        let names: Vec<String> = short.iter().map(|item| item.name.clone()).collect();
        shape = shape.filled(placeholder, &names, None);
        let lines: Vec<String> = short.iter().map(|item| env.data.text("style_line", &[("name", &item.name), ("title", &item.title), ("summary", &item.summary)])).collect();
        lists.push(env.data.text("style_list", &[("kind", label), ("lines", &lines.join("\n"))]));
    }
    let live = env.data.text("style_live", &[("screen", screen), ("shows", shows), ("lists", &lists.join("\n"))]);
    let (pick, _) = crate::flow::decide_json::<Pick>(env, journal, STAGE, &shape, &live).await?;

    // Three mixes: the picks, then two neighbours.
    let mut mixes: Vec<(String, Vec<(String, String, String)>)> = Vec::new();
    for seed in 0..3u64 {
        let mixed = env.host.ctx().call("templates.mix", json!({"palette": pick.palette, "type_pair": pick.type_pair, "scale": pick.scale, "seed": seed})).await?;
        let palette = str_field(&mixed, "palette").to_owned();
        let tokens: Vec<(String, String, String)> = mixed
            .get("tokens")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .map(|token| (str_field(token, "name").to_owned(), str_field(token, "value").to_owned(), str_field(token, "kind").to_owned()))
            .filter(|(name, _, _)| !name.is_empty())
            .collect();
        if mixes.iter().all(|(known, _)| *known != palette) || mixes.is_empty() {
            mixes.push((palette, tokens));
        }
    }
    let palette_title = |name: &str| -> String {
        let bare = name.trim_start_matches("palette-").replace('-', " ");
        let mut chars = bare.chars();
        chars.next().map(|first| first.to_uppercase().collect::<String>() + chars.as_str()).unwrap_or_default()
    };

    // The page's sections, each written by the model.
    let page = env.host.ctx().call("templates.get", json!({"name": pick.page})).await?;
    let sections: Vec<String> =
        page.get("registryDependencies").and_then(Value::as_array).into_iter().flatten().filter_map(Value::as_str).map(str::to_owned).take(SECTIONS_MAX).collect();
    if sections.is_empty() {
        return Ok(None);
    }
    let (_, first_tokens) = mixes.first().cloned().unwrap_or_default();
    let token_names: Vec<&str> = first_tokens.iter().map(|(name, _, _)| name.as_str()).collect();
    let mut html = Vec::new();
    let mut css = String::from(":root {\n");
    for (name, value, _) in &first_tokens {
        css.push_str(&format!("  {name}: {value};\n"));
    }
    css.push_str("}\nbody { margin: 0; background: var(--background); color: var(--text); font-family: var(--font-body); }\n");
    let total = sections.len().to_string();
    for (index, name) in sections.iter().enumerate() {
        if env.stops.cancel.is_cancelled() {
            return Err(RpcError::cancelled());
        }
        let item = env.host.ctx().call("templates.get", json!({"name": name})).await?;
        let files: Vec<Value> = item.get("files").and_then(Value::as_array).cloned().unwrap_or_default();
        let by_role = |role: &str| files.iter().find(|file| str_field(file, "role") == role).map(|file| str_field(file, "content").to_owned()).unwrap_or_default();
        let (markup, style) = (by_role("markup"), by_role("style"));
        if markup.trim().is_empty() {
            continue;
        }
        env.set_stage(&format!("mockup: section {} of {total}", index + 1));
        let live = env.data.text(
            "section_live",
            &[("screen", screen), ("shows", shows), ("tokens", &token_names.join(", ")), ("n", &(index + 1).to_string()), ("total", &total), ("title", str_field(&item, "title")), ("markup", markup.trim())],
        );
        let written = match write_section(env, journal, &live).await {
            Ok(answer) => markup_of(&answer).unwrap_or_else(|| markup.trim().to_owned()),
            Err(error) if error.code == codes::CANCELLED => return Err(error),
            // A section the model could not write keeps the library's words.
            Err(_) => markup.trim().to_owned(),
        };
        html.push(written);
        css.push_str(&style);
        css.push('\n');
    }
    env.set_stage("mockup");
    if html.is_empty() {
        return Ok(None);
    }
    let page_html = format!("<main class=\"page\">\n{}\n</main>", html.join("\n"));
    let first_name = env.data.text("style_option", &[("screen", screen), ("palette", &palette_title(&mixes[0].0))]);
    let written = env
        .host
        .ctx()
        .call("design.screen.write", json!({"mockup_id": mockup_id, "name": first_name, "html": page_html, "css": css, "by": "model", "note": format!("First draft from {}", pick.page)}))
        .await?;
    let screen_id = written.pointer("/screen/id").and_then(Value::as_str).unwrap_or("").to_owned();
    let mut version = written.pointer("/version/n").and_then(Value::as_u64).unwrap_or(0);
    let mut screens = vec![(screen_id.clone(), first_name)];

    // One copy per other mix, with that mix's tokens.
    if mixes.len() > 1 && !screen_id.is_empty() {
        let names: Vec<String> = mixes[1..].iter().map(|(palette, _)| env.data.text("style_option", &[("screen", screen), ("palette", &palette_title(palette))])).collect();
        if let Ok(made) = env.host.ctx().call("design.option.create", json!({"mockup_id": mockup_id, "screen_id": screen_id, "names": names})).await {
            let copies: Vec<Value> = made.get("screens").and_then(Value::as_array).cloned().unwrap_or_default();
            for (copy, (_, tokens)) in copies.iter().zip(mixes[1..].iter()) {
                let copy_id = str_field(copy, "id").to_owned();
                let ops: Vec<Value> = tokens.iter().map(|(name, value, _)| json!({"op": "set_var", "name": name, "value": value})).collect();
                if let Ok(edited) = env.host.ctx().call("design.screen.edit", json!({"mockup_id": mockup_id, "screen_id": copy_id, "ops": ops, "by": "model", "note": "Option style"})).await {
                    version = edited.pointer("/version/n").and_then(Value::as_u64).unwrap_or(version);
                }
                screens.push((copy_id, str_field(copy, "name").to_owned()));
            }
        }
    }

    // The conversation's card for the mockup, and the screens the DRAW loop's record keeps.
    let listed: Vec<Value> = screens.iter().map(|(id, name)| json!({"id": id, "name": name})).collect();
    journal.append(cc_protocol::contracts::frame::kinds::NOTE, json!({"text": "", "purpose": "mockup_options", "run_id": env.run_id, "host_message": false, "mockup_id": mockup_id, "screens": listed})).await?;
    let summary = env.data.text("mockup_summary_drafted", &[("name", screen), ("count", &screens.len().to_string())]);
    journal
        .append(chatflow_kinds::MOCKUP, json!({"mockup_id": mockup_id, "title": title, "screens": listed, "version": version, "status": "draft", "summary": summary, "run_id": env.run_id}))
        .await?;
    Ok(Some(Drawn { screens, version, tokens: first_tokens }))
}

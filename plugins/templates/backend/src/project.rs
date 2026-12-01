//! `templates.project.create.run`: a new project from a starter, with no model step.
//!
//! 1. The folder `<parent>/<name>` is made (`~/Projects` when no parent is given); a folder that
//!    exists and holds anything is refused.
//! 2. The backend's secrets are generated (in memory only).
//! 3. The starter's steps run in it, in order, through `tools.run` (the same sandbox and Python
//!    environment as the model's `run`), `{{variable}}` filled; a step whose `when` does not hold is
//!    skipped. A failing step ends the job with its output's last lines, unless it is `optional`.
//! 4. The starter's files are written (`files[]` with a `target`), `{{variable}}` filled; then the
//!    backend's, when one is named: a file whose role is `append` is added to the end of its target
//!    (the `AGENTS.md` fragment, `.gitignore` lines, `.env.example` names), one whose role is
//!    `launch` adds its configurations to `.claude/launch.json`, any other is written in place. The
//!    person's own setup, when given, is added to `AGENTS.md` instead of a backend.
//! 5. The packages: the starter's and the backend's `dependencies` and `devDependencies`, one list
//!    per folder (the backend's `meta.dir`), the backend's version winning, installed exactly.
//! 6. The backend's steps run (in its `meta.dir` unless they name a `cwd`); the ones that say
//!    `with_secrets` (the database it starts, the first migration, the development data) get its
//!    secrets in their environment. No other step does: not the package installs (step 5), not
//!    the starter's own steps, not a backend step that installs its packages.
//! 7. Git starts (`git init`, a first commit when the computer has a git identity).
//! 8. The frame opens the project (`frame.project.open`); the graph records the starter and the
//!    backend it came from and the host it will run on; the secrets are kept in the Keychain
//!    (`preview.secret.set`), from where the app's processes get them; the preview starts
//!    (`preview.start.run`) when a preview plugin serves it.
//!
//! Every step is a line of the job: published as `templates.progress` at once and kept in the
//! stream `templates.jobs`, so a card shows it live and reads it back after a restart. No line
//! carries a secret's value.

use crate::library::{Library, Loaded, safe_join};
use crate::service::Core;
use crate::store;
use cc_protocol::contracts::now_ms;
use cc_protocol::contracts::templates::{Item, Job, ProjectCreateParams, ProjectCreateResult, Step, generate, kinds, roles, topics};
use cc_protocol::{RpcError, codes};
use serde_json::{Map, Value, json};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A step may run this long (an install on a slow network).
const STEP_TIMEOUT_MS: u64 = 20 * 60 * 1000;
/// Output lines of a failing step shown in the job.
const TAIL_LINES: usize = 12;

/// A folder name: lowercase letters, digits and `-`, from what the person typed.
pub fn folder_name(text: &str) -> String {
    let mut out = String::new();
    for c in text.trim().chars() {
        if c.is_ascii_alphanumeric() {
            out.push(c.to_ascii_lowercase());
        } else if !out.is_empty() && !out.ends_with('-') {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(64).collect()
}

/// `~` and `~/…` as the home folder.
fn expand_home(path: &str) -> PathBuf {
    let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
    match path.trim() {
        "" => home.join("Projects"),
        "~" => home,
        other => match other.strip_prefix("~/") {
            Some(rest) => home.join(rest),
            None => PathBuf::from(other),
        },
    }
}

/// A variable's value as text (a toggle is `true` / `false`).
fn text_of(value: &Value) -> String {
    match value {
        Value::String(text) => text.clone(),
        Value::Bool(on) => on.to_string(),
        Value::Null => String::new(),
        other => other.to_string(),
    }
}

/// `{{name}}` in `text` filled from `vars`; unknown names stay as they are.
pub fn fill(text: &str, vars: &BTreeMap<String, String>) -> String {
    let mut out = text.to_owned();
    for (name, value) in vars {
        out = out.replace(&format!("{{{{{name}}}}}"), value);
    }
    out
}

/// A value written into a string of the file's language: a title with a quote, a backslash or a
/// brace must not end the literal it stands in.
fn escaped(value: &str, extension: &str, f_string: bool) -> String {
    let mut out = String::with_capacity(value.len());
    for c in value.chars() {
        match extension {
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\'' => out.push_str("\\'"),
                '`' => out.push_str("\\`"),
                '$' => out.push_str("\\$"),
                '\n' => out.push_str("\\n"),
                '\r' => {}
                other => out.push(other),
            },
            "py" => match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\'' => out.push_str("\\'"),
                '{' if f_string => out.push_str("{{"),
                '}' if f_string => out.push_str("}}"),
                '\n' => out.push_str("\\n"),
                '\r' => {}
                other => out.push(other),
            },
            "json" | "toml" => match c {
                '\\' => out.push_str("\\\\"),
                '"' => out.push_str("\\\""),
                '\n' => out.push_str("\\n"),
                '\r' | '\t' => {}
                other => out.push(other),
            },
            "html" | "htm" | "svelte" | "vue" | "astro" => match c {
                '&' => out.push_str("&amp;"),
                '<' => out.push_str("&lt;"),
                '>' => out.push_str("&gt;"),
                '"' => out.push_str("&quot;"),
                other => out.push(other),
            },
            _ => out.push(c),
        }
    }
    out
}

/// `{{name}}` in a project file's text filled from `vars`, each value escaped for the strings of
/// the file's language (its extension); a Python line with an f-string doubles a value's braces.
fn fill_file(text: &str, vars: &BTreeMap<String, String>, target: &Path) -> String {
    let extension = target.extension().and_then(|ext| ext.to_str()).unwrap_or("").to_ascii_lowercase();
    if !text.contains("{{") {
        return text.to_owned();
    }
    let mut out = String::with_capacity(text.len());
    for line in text.split_inclusive('\n') {
        if !line.contains("{{") {
            out.push_str(line);
            continue;
        }
        let f_string = extension == "py" && (line.contains("f\"") || line.contains("f'"));
        let mut filled = line.to_owned();
        for (name, value) in vars {
            let placeholder = format!("{{{{{name}}}}}");
            if filled.contains(&placeholder) {
                filled = filled.replace(&placeholder, &escaped(value, &extension, f_string));
            }
        }
        out.push_str(&filled);
    }
    out
}

/// Whether a step's `when` holds: `<variable>` is a toggle that is on, `<variable> == <value>`
/// (or `!=`) compares its text.
fn holds(when: Option<&str>, vars: &BTreeMap<String, String>) -> bool {
    let Some(when) = when.map(str::trim).filter(|when| !when.is_empty()) else { return true };
    if let Some((name, value)) = when.split_once("!=") {
        return vars.get(name.trim()).map(String::as_str).unwrap_or("") != value.trim().trim_matches(['"', '\'']);
    }
    if let Some((name, value)) = when.split_once("==") {
        return vars.get(name.trim()).map(String::as_str).unwrap_or("") == value.trim().trim_matches(['"', '\'']);
    }
    matches!(vars.get(when).map(String::as_str), Some("true" | "yes" | "on" | "1"))
}

/// The starter's variables: its defaults, then what was given, plus `name` and `parent`; then a
/// backend's defaults for names the starter does not have.
fn variables(item: &Item, backend: Option<&Item>, params: &ProjectCreateParams, name: &str, parent: &Path) -> BTreeMap<String, String> {
    let mut vars = BTreeMap::new();
    for variable in &item.variables {
        vars.insert(variable.name.clone(), text_of(&variable.default));
    }
    for variable in backend.map(|backend| backend.variables.as_slice()).unwrap_or_default() {
        vars.entry(variable.name.clone()).or_insert_with(|| text_of(&variable.default));
    }
    for (key, value) in &params.variables {
        vars.insert(key.clone(), text_of(value));
    }
    vars.insert("name".to_owned(), name.to_owned());
    vars.insert("parent".to_owned(), parent.display().to_string());
    if vars.get("title").is_none_or(|title| title.trim().is_empty()) {
        vars.insert("title".to_owned(), name.to_owned());
    }
    vars
}

/// A secret's value, from the operating system's randomness (a v4 UUID's random bytes): letters
/// and digits only, so it is safe in a URL, a shell word and the Keychain.
fn generated(how: &str) -> String {
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    let length = match how {
        generate::RANDOM_64 => 64,
        generate::PASSWORD => 24,
        _ => 32,
    };
    let mut out = String::with_capacity(length);
    while out.len() < length {
        for (index, byte) in uuid::Uuid::new_v4().into_bytes().into_iter().enumerate() {
            // Bytes 6 and 8 carry the UUID's version and variant; bytes from 248 up would favour
            // the first 8 letters (248 = 4 × 62).
            if index != 6 && index != 8 && byte < 248 && out.len() < length {
                out.push(ALPHABET[(byte % 62) as usize] as char);
            }
        }
    }
    out
}

/// One job's lines as they come.
struct Progress {
    core: Arc<Core>,
    job: Job,
}

impl Progress {
    async fn line(&mut self, line: impl Into<String>) {
        let line = line.into();
        self.job.lines.push(line.clone());
        self.core.frame.publish(topics::PROGRESS, json!({"job_id": self.job.id, "line": line, "state": self.job.state, "project_id": self.job.project_id}));
        if let Err(error) = store::job_line(&self.core.graph, &self.job.id, &line, &self.job.state, self.job.project_id.as_deref()).await {
            tracing::warn!("templates: a job line was not kept: {}", error.message);
        }
    }

    async fn fail(&mut self, why: String) -> RpcError {
        self.job.state = "failed".to_owned();
        self.job.ended = Some(now_ms());
        self.line(why.clone()).await;
        RpcError::new(codes::INTERNAL, why).with_data(json!({"job": self.job}))
    }
}

/// The last lines of a command's output.
fn tail(output: &str) -> String {
    let lines: Vec<&str> = output.lines().filter(|line| !line.trim().is_empty()).collect();
    lines[lines.len().saturating_sub(TAIL_LINES)..].join("\n")
}

/// A command in `cwd`, with `env` (names to values; secrets stay out of the command line).
async fn run(core: &Core, cwd: &Path, command: &str, env: &Map<String, Value>) -> Result<(i32, String), RpcError> {
    let answer = core
        .frame
        .call("tools.run", json!({"workspace": cwd.display().to_string(), "command": command, "timeout_ms": STEP_TIMEOUT_MS, "background": false, "env": env}))
        .await?;
    let code = answer.get("exit_code").and_then(Value::as_i64).map(|code| code as i32).unwrap_or(-1);
    let output = answer.get("output").and_then(Value::as_str).unwrap_or("").to_owned();
    Ok((code, output))
}

/// Run an item's steps in order. `base` is the folder a step runs in when it names none.
async fn run_steps(
    core: &Core,
    progress: &mut Progress,
    root: &Path,
    base: &Path,
    steps: &[Step],
    vars: &BTreeMap<String, String>,
    env: &Map<String, Value>,
) -> Result<(), RpcError> {
    for (index, step) in steps.iter().enumerate() {
        let title = if step.title.is_empty() { format!("Step {}", index + 1) } else { step.title.clone() };
        if !holds(step.when.as_deref(), vars) {
            continue;
        }
        let cwd = match step.cwd.as_deref().map(|cwd| fill(cwd, vars)).filter(|cwd| !cwd.trim().is_empty()) {
            Some(cwd) => match safe_join(root, &cwd) {
                Some(path) => path,
                None => return Err(progress.fail(format!("{title}: its folder `{cwd}` is outside the project. The template needs fixing.")).await),
            },
            None => base.to_path_buf(),
        };
        let command = fill(&step.run, vars);
        progress.line(format!("{title}: {command}")).await;
        let started = now_ms();
        // The secrets only for a step that says it needs them.
        let none = Map::new();
        let env = if step.with_secrets { env } else { &none };
        match run(core, &cwd, &command, env).await {
            Ok((0, _)) => progress.line(format!("{title}: done in {} s", (now_ms() - started) / 1000)).await,
            Ok((code, output)) if step.optional => {
                progress.line(format!("{title} did not finish (exit {code}), and the project does without it for now:\n{}", tail(&output))).await;
            }
            Ok((code, output)) => {
                let offline = output.contains("ENOTFOUND") || output.contains("EAI_AGAIN") || output.contains("getaddrinfo");
                let next = if offline { "This step needs the network once; connect and make the project again." } else { "Fix what the output names, or choose another starter." };
                return Err(progress.fail(format!("{title} failed (exit {code}):\n{}\n{next}", tail(&output))).await);
            }
            Err(error) if step.optional => progress.line(format!("{title} could not run ({}); the project does without it for now", error.message)).await,
            Err(error) => return Err(progress.fail(format!("{title} could not run: {}. The tools plugin runs the steps; check it is on.", error.message)).await),
        }
    }
    Ok(())
}

/// `existing` with `addition` at its end after a blank line, or `None` when it is there already.
fn appended(existing: &str, addition: &str) -> Option<String> {
    let addition = addition.trim_matches('\n');
    if addition.trim().is_empty() || existing.contains(addition.trim()) {
        return None;
    }
    let mut out = existing.trim_end_matches('\n').to_owned();
    if !out.is_empty() {
        out.push_str("\n\n");
    }
    out.push_str(addition);
    out.push('\n');
    Some(out)
}

/// A `.claude/launch.json` with `addition`'s configurations added (one of the same name replaced).
fn merged_launch(existing: &str, addition: &str) -> Result<String, String> {
    let mut base: Value = if existing.trim().is_empty() {
        json!({"version": "0.0.1", "configurations": []})
    } else {
        serde_json::from_str(existing).map_err(|error| format!("the project's .claude/launch.json is not JSON ({error})"))?
    };
    let added: Value = serde_json::from_str(addition).map_err(|error| format!("the template's launch file is not JSON ({error})"))?;
    let Some(object) = base.as_object_mut() else { return Err("the project's .claude/launch.json is not an object".to_owned()) };
    let list = object.entry("configurations").or_insert_with(|| json!([]));
    if !list.is_array() {
        *list = json!([]);
    }
    if let Some(list) = list.as_array_mut() {
        for config in added.get("configurations").and_then(Value::as_array).into_iter().flatten() {
            let name = config.get("name").and_then(Value::as_str).unwrap_or("");
            match list.iter().position(|known| known.get("name").and_then(Value::as_str) == Some(name)) {
                Some(index) => list[index] = config.clone(),
                None => list.push(config.clone()),
            }
        }
    }
    serde_json::to_string_pretty(&base).map(|text| text + "\n").map_err(|error| error.to_string())
}

/// Write an item's project files (those with a `target`). Returns how many were written.
async fn write_files(progress: &mut Progress, loaded: &Loaded, root: &Path, vars: &BTreeMap<String, String>) -> Result<usize, RpcError> {
    let mut written = 0;
    for file in loaded.item.files.iter().filter(|file| !file.target.is_empty()) {
        let (Some(source), Some(target)) = (safe_join(&loaded.dir, &file.path), safe_join(root, &fill(&file.target, vars))) else {
            return Err(progress.fail(format!("The template's file `{}` points outside its folder. The template needs fixing.", file.path)).await);
        };
        let bytes = match std::fs::read(&source) {
            Ok(bytes) => bytes,
            Err(error) => return Err(progress.fail(format!("The template's file {} could not be read ({error}).", source.display())).await),
        };
        let bytes = match String::from_utf8(bytes) {
            Ok(text) => {
                let text = fill_file(&text, vars, &target);
                let existing = std::fs::read_to_string(&target).unwrap_or_default();
                match file.role.as_str() {
                    roles::APPEND => match appended(&existing, &text) {
                        Some(text) => text.into_bytes(),
                        None => continue,
                    },
                    roles::LAUNCH => match merged_launch(&existing, &text) {
                        Ok(text) => text.into_bytes(),
                        Err(why) => return Err(progress.fail(format!("{why}. Fix the file, or make the project again.")).await),
                    },
                    _ => text.into_bytes(),
                }
            }
            Err(raw) => raw.into_bytes(),
        };
        if let Some(folder) = target.parent()
            && let Err(error) = std::fs::create_dir_all(folder)
        {
            return Err(progress.fail(format!("{} could not be made ({error}).", folder.display())).await);
        }
        if let Err(error) = std::fs::write(&target, bytes) {
            return Err(progress.fail(format!("{} could not be written ({error}).", target.display())).await);
        }
        written += 1;
    }
    Ok(written)
}

/// An npm package spec's name: `@scope/name@1.2.3` is `@scope/name`.
fn package_name(spec: &str) -> &str {
    match spec.rfind('@') {
        Some(at) if at > 0 => &spec[..at],
        _ => spec,
    }
}

/// The packages to install, by folder: `(dependencies, devDependencies)`, later items' versions
/// winning over earlier ones of the same package.
fn packages<'a>(items: impl IntoIterator<Item = &'a Item>) -> BTreeMap<String, (Vec<String>, Vec<String>)> {
    let mut by_folder: BTreeMap<String, (Vec<String>, Vec<String>)> = BTreeMap::new();
    fn add(list: &mut Vec<String>, specs: &[String]) {
        for spec in specs.iter().map(|spec| spec.trim()).filter(|spec| !spec.is_empty()) {
            list.retain(|known| package_name(known) != package_name(spec));
            list.push(spec.to_owned());
        }
    }
    for item in items {
        if item.dependencies.is_empty() && item.dev_dependencies.is_empty() {
            continue;
        }
        let folder = if item.meta.kind == kinds::BACKEND { item.meta.dir.trim().trim_matches('/').to_owned() } else { String::new() };
        let (deps, dev) = by_folder.entry(folder).or_default();
        add(deps, &item.dependencies);
        add(dev, &item.dev_dependencies);
    }
    by_folder
}

/// A shell word for a package spec (letters, digits and `@/._-^~` pass; anything else is quoted).
fn spec_word(spec: &str) -> String {
    if spec.chars().all(|c| c.is_ascii_alphanumeric() || "@/._-^~".contains(c)) { spec.to_owned() } else { format!("'{}'", spec.replace('\'', "")) }
}

/// Install the packages of the starter and the backend, one exact install per folder and kind.
/// No secret is in its environment: a package's install scripts are code nobody here wrote; the
/// secrets go only to the backend's own steps (migrate, seed).
async fn install(core: &Core, progress: &mut Progress, root: &Path, items: &[&Item]) -> Result<(), RpcError> {
    for (folder, (deps, dev)) in packages(items.iter().copied()) {
        let Some(cwd) = safe_join(root, &folder) else {
            return Err(progress.fail(format!("The backend's folder `{folder}` is outside the project. The template needs fixing.")).await);
        };
        if !cwd.join("package.json").is_file() {
            return Err(progress.fail(format!("There is no package.json in {} to add the packages to. The template needs fixing.", cwd.display())).await);
        }
        let place = if folder.is_empty() { "the project".to_owned() } else { format!("{folder}/") };
        for (list, flag, what) in [(&deps, "", "packages"), (&dev, " -D", "build packages")] {
            if list.is_empty() {
                continue;
            }
            let command = format!("npm install --save-exact{flag} {}", list.iter().map(|spec| spec_word(spec)).collect::<Vec<_>>().join(" "));
            let step = Step { run: command, title: format!("Add the {what} to {place}"), ..Step::default() };
            run_steps(core, progress, root, &cwd, std::slice::from_ref(&step), &BTreeMap::new(), &Map::new()).await?;
        }
    }
    Ok(())
}

/// The `AGENTS.md` section that records the person's own setup in place of a backend.
fn own_setup_section(setup: &str) -> String {
    format!(
        "## Our own setup\n\nThe database, sign-in or hosting this project uses is the person's own: {}.\n\n1. Use it as it is; do not add another database, sign-in library or host.\n2. Its addresses and keys come from the environment; ask the person for any that are missing.\n",
        setup.trim().trim_end_matches('.')
    )
}

/// An item of one kind, or a not-found error that says where the names are.
fn named(library: &Library, name: &str, kind: &str) -> Result<Loaded, RpcError> {
    library
        .get(name)
        .filter(|loaded| loaded.item.meta.kind == kind)
        .cloned()
        .ok_or_else(|| RpcError::not_found(format!("no {kind} named `{name}`. The names are in templates.list {{kind: \"{kind}\"}}.")))
}

/// `templates.project.create.run`.
pub async fn create(core: Arc<Core>, library: Arc<Library>, params: ProjectCreateParams) -> Result<ProjectCreateResult, RpcError> {
    let starter = named(&library, &params.starter, kinds::STARTER)?;
    let own_setup = params.own_setup.trim().to_owned();
    // The person's own setup takes the place of a backend item.
    let backend = match params.backend.trim() {
        "" => None,
        _ if !own_setup.is_empty() => None,
        name => Some(named(&library, name, kinds::BACKEND)?),
    };
    let host = match params.host.trim() {
        "" => None,
        name => Some(named(&library, name, kinds::HOST)?),
    };
    let item = starter.item.clone();
    let typed = if params.name.trim().is_empty() { params.variables.get("name").map(text_of).unwrap_or_default() } else { params.name.clone() };
    let name = match folder_name(&typed) {
        name if name.is_empty() => folder_name(&item.name),
        name => name,
    };
    let parent = expand_home(&params.parent_dir);
    let root = parent.join(&name);
    let job_id = params.job_id.clone().filter(|id| !id.trim().is_empty()).unwrap_or_else(|| format!("job-{}", &uuid::Uuid::new_v4().simple().to_string()[..12]));
    let mut progress = Progress { core: core.clone(), job: Job { id: job_id, state: "running".to_owned(), started: now_ms(), ended: None, lines: Vec::new(), project_id: None } };
    match &backend {
        Some(backend) => progress.line(format!("Making {} with {} in {}", item.title, backend.item.title, root.display())).await,
        None => progress.line(format!("Making {} in {}", item.title, root.display())).await,
    }

    if root.is_dir() && std::fs::read_dir(&root).map(|mut entries| entries.next().is_some()).unwrap_or(true) {
        return Err(progress.fail(format!("{} already exists and is not empty. Choose another name or folder.", root.display())).await);
    }
    if let Err(error) = std::fs::create_dir_all(&root) {
        return Err(progress.fail(format!("The folder {} could not be made ({error}). Choose another folder.", root.display())).await);
    }
    let vars = variables(&item, backend.as_ref().map(|backend| &backend.item), &params, &name, &parent);
    // The backend's secrets: in memory until the Keychain keeps them; the steps get them in their
    // environment, never on a command line or in a file.
    let mut secrets: Map<String, Value> = Map::new();
    for spec in backend.as_ref().map(|backend| backend.item.secrets.as_slice()).unwrap_or_default() {
        secrets.insert(spec.name.clone(), Value::String(generated(&spec.generate)));
    }

    run_steps(&core, &mut progress, &root, &root, &item.steps, &vars, &Map::new()).await?;

    let mut written = write_files(&mut progress, &starter, &root, &vars).await?;
    if let Some(backend) = &backend {
        written += write_files(&mut progress, backend, &root, &vars).await?;
    }
    if !own_setup.is_empty() {
        let agents = root.join("AGENTS.md");
        let existing = std::fs::read_to_string(&agents).unwrap_or_default();
        if let Some(text) = appended(&existing, &own_setup_section(&own_setup)) {
            if let Err(error) = std::fs::write(&agents, text) {
                return Err(progress.fail(format!("{} could not be written ({error}).", agents.display())).await);
            }
            written += 1;
        }
    }
    if written > 0 {
        progress.line(format!("Wrote {written} files: the project's AGENTS.md, how it runs and its first plan")).await;
    }

    let mut items: Vec<&Item> = vec![&item];
    if let Some(backend) = &backend {
        items.push(&backend.item);
    }
    install(&core, &mut progress, &root, &items).await?;
    if let Some(backend) = &backend {
        let base = match backend.item.meta.dir.trim().trim_matches('/') {
            "" => Some(root.clone()),
            dir => safe_join(&root, dir),
        };
        let Some(base) = base else {
            return Err(progress.fail(format!("The backend's folder `{}` is outside the project. The template needs fixing.", backend.item.meta.dir)).await);
        };
        run_steps(&core, &mut progress, &root, &base, &backend.item.steps, &vars, &secrets).await?;
    }

    match run(&core, &root, "git init -q", &Map::new()).await {
        Ok((0, _)) => {
            let message = format!("Start from the {} starter", item.title);
            match run(&core, &root, &format!("git add -A && git commit -q -m '{}'", message.replace('\'', "")), &Map::new()).await {
                Ok((0, _)) => progress.line("Git started, with a first commit").await,
                _ => progress.line("Git started; the first commit waits for your name and email in git").await,
            }
        }
        _ => progress.line("Git could not start here; the project works without it").await,
    }

    let project = match core.frame.call("frame.project.open", json!({"root": root.display().to_string()})).await {
        Ok(project) => project,
        Err(error) => return Err(progress.fail(format!("The project could not be opened: {}. Open {} with Open project.", error.message, root.display())).await),
    };
    let project_id = project.get("id").and_then(Value::as_str).unwrap_or("").to_owned();
    progress.job.project_id = Some(project_id.clone());
    let mut origins = vec![item.name.clone()];
    if let Some(backend) = &backend {
        origins.push(backend.item.name.clone());
    }
    if let Err(error) = store::started_from(&core.graph, &project_id, &origins, host.as_ref().map(|host| host.item.name.as_str())).await {
        tracing::warn!("templates: the origin of {project_id} was not recorded: {}", error.message);
    }
    progress.line("Opened").await;

    // The secrets go to the Keychain, from where the preview's processes read them at start.
    let mut kept: Vec<String> = Vec::new();
    for (secret, value) in &secrets {
        match core.frame.call("preview.secret.set", json!({"project_id": project_id, "name": secret, "value": value})).await {
            Ok(_) => kept.push(secret.clone()),
            Err(error) => {
                let why = if crate::frame::absent(&error) { "no preview plugin is on".to_owned() } else { error.message };
                progress.line(format!("{secret} was not kept ({why}); the app uses a development value until it is set as a secret of the project")).await;
            }
        }
    }
    if !kept.is_empty() {
        progress.line(format!("Kept {} in the Keychain for the app: {}", if kept.len() == 1 { "one secret" } else { "the secrets" }, kept.join(", "))).await;
    }

    let mut preview = false;
    if params.preview {
        match core.frame.call("preview.start.run", json!({"project_id": project_id})).await {
            Ok(_) => {
                preview = true;
                progress.line("Preview started").await;
            }
            Err(error) if crate::frame::absent(&error) => {}
            Err(error) => progress.line(format!("The preview did not start: {}", error.message)).await,
        }
    }
    progress.job.state = "done".to_owned();
    progress.job.ended = Some(now_ms());
    progress.line("Ready").await;
    Ok(ProjectCreateResult {
        project_id,
        root: root.display().to_string(),
        job: progress.job,
        preview,
        backend: backend.map(|backend| backend.item.name).unwrap_or_default(),
        secrets: kept,
    })
}

/// `templates.job.get`: the job's lines from the stream.
pub async fn job(core: &Core, job_id: &str) -> Result<Job, RpcError> {
    // Jobs are short: the last day of the stream holds them.
    let read = core.graph.read(store::JOBS, now_ms().saturating_sub(24 * 3600 * 1000)).await?;
    let mut job = Job { id: job_id.to_owned(), ..Job::default() };
    for record in read.records.iter().filter(|record| record.value.get("job_id").and_then(Value::as_str) == Some(job_id)) {
        if job.started == 0 {
            job.started = record.at_ms;
        }
        job.lines.push(record.value.get("line").and_then(Value::as_str).unwrap_or("").to_owned());
        job.state = record.value.get("state").and_then(Value::as_str).unwrap_or("running").to_owned();
        if let Some(project_id) = record.value.get("project_id").and_then(Value::as_str) {
            job.project_id = Some(project_id.to_owned());
        }
        if job.state != "running" {
            job.ended = Some(record.at_ms);
        }
    }
    if job.lines.is_empty() {
        return Err(RpcError::not_found(format!("no job `{job_id}` in the last day")));
    }
    Ok(job)
}

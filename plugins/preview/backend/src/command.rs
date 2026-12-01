//! The shell script one run of a preview is, built from its [`Spec`] and the port it was given.
//!
//! - **The port.** `PORT` is set, and the command's own port is rewritten (`--port N`,
//!   `--port=N`, `-p N`, `PORT=N`, the address of `python -m http.server` and of Django's
//!   `runserver`). A known dev server that names no port is given `--port`. A launch
//!   configuration with `autoPort: false` keeps its port and its words as written.
//! - **A package script** (`npm run dev`) whose text is one plain command is run as that command,
//!   with the project's `node_modules/.bin` on the PATH, so its port can be rewritten and Vite can
//!   be given a configuration; a script with `&&`, pipes or quotes runs through the package
//!   manager as it is, with `PORT` only.
//! - **Vite** (`vite`, `vite dev`, `vite serve`) is started with `--config` naming a wrapper the
//!   plugin writes ([`stamp_config`]): it loads the project's own configuration and adds the
//!   stamping plugin, which marks every element with its source place in development only.
//! - **Secrets** are read from the Keychain by the script's first lines ([`crate::secrets`]).

use crate::secrets::{export_line, shell_word};
use crate::sources::{Program, Spec};
use cc_protocol::contracts::lang::servers;
use std::path::{Path, PathBuf};

/// Dev servers that take `--port <n>`.
const PORT_FLAG_TOOLS: &[&str] = &[
    "vite", "astro", "next", "nuxt", "nuxi", "ng", "webpack-dev-server", "parcel", "eleventy", "vue-cli-service", "react-router", "remix", "svelte-kit", "hugo", "jekyll",
    "flask", "uvicorn", "storybook", "docusaurus", "gatsby", "solid-start", "vinxi", "wrangler",
];

/// Vite's own commands that do not serve the project in development.
const VITE_NOT_DEV: &[&str] = &["build", "preview", "optimize"];

/// What makes a line more than plain words: operators, quotes, expansions (`$PORT`), globs.
const SHELL_OPERATORS: &[&str] = &["&", "|", ";", "$", "`", ">", "<", "\"", "'", "\\", "\n", "*", "?", "~", "(", ")"];

/// One run, ready for `tools.run`.
#[derive(Debug, Clone, Default)]
pub struct Built {
    /// The whole script (secret lookups, PATH, the folder, the command).
    pub script: String,
    /// The command as a person reads it.
    pub shown: String,
    /// Environment for the run (no secret values).
    pub env: Vec<(String, String)>,
    /// The command was started with the stamping configuration.
    pub stamped: bool,
    /// The given port is passed in a way the command is known to use.
    pub port_used: bool,
}

/// What [`build`] needs besides the spec.
pub struct Inputs<'a> {
    /// Where the project's tree is (its root, or a copy).
    pub root: &'a Path,
    pub project_id: &'a str,
    /// The port given; None when the configuration keeps its own.
    pub port: Option<u16>,
    /// Try to start Vite with the stamping configuration.
    pub stamping: bool,
    /// The stamping plugin's file.
    pub stamp_file: Option<&'a Path>,
    /// The CortexCode home (where a wrapper goes when the project has no `node_modules`).
    pub home: &'a Path,
    /// A short name of the preview, unique per preview (for the wrapper's file name).
    pub tag: &'a str,
    /// The names of the project's secrets.
    pub secrets: &'a [String],
}

/// The name of a program word (`./node_modules/.bin/vite` -> `vite`).
fn base(word: &str) -> &str {
    word.rsplit('/').next().unwrap_or(word)
}

/// Whether a word is an environment assignment (`NODE_ENV=development`).
fn assignment(word: &str) -> bool {
    word.split_once('=').is_some_and(|(name, _)| crate::secrets::valid_name(name))
}

/// The index of the program among `words`: past assignments and `cross-env`, `npx`, `pnpm exec`,
/// `yarn`, `bunx`, `dotenv --`.
fn program_at(words: &[String]) -> Option<usize> {
    let mut at = 0;
    while at < words.len() {
        let word = base(&words[at]);
        if assignment(&words[at]) || word == "cross-env" || word == "npx" || word == "bunx" || word == "env" {
            at += 1;
            continue;
        }
        if (word == "pnpm" || word == "yarn") && words.get(at + 1).is_some_and(|next| next == "exec" || next == "dlx") {
            at += 2;
            continue;
        }
        if word == "dotenv" {
            match words[at..].iter().position(|w| w == "--") {
                Some(dash) => {
                    at += dash + 1;
                    continue;
                }
                None => return None,
            }
        }
        return Some(at);
    }
    None
}

/// Whether a line is one plain command whose words can be split at spaces.
fn plain(line: &str) -> bool {
    !line.trim().is_empty() && !SHELL_OPERATORS.iter().any(|operator| line.contains(operator))
}

fn split(line: &str) -> Vec<String> {
    line.split_whitespace().map(str::to_owned).collect()
}

/// The words of a package script the command runs, when it is one plain command, with the
/// arguments the command passes to it after; None for any other command.
fn expand_script(root: &Path, words: &[String]) -> Option<Vec<String>> {
    let script = servers::script_of(words)?;
    let text = servers::package_script(root, script)?;
    if !plain(&text) {
        return None;
    }
    let mut expanded = split(&text);
    // `npm run dev -- --host`: what follows `--`; `pnpm dev --host`: what follows the script.
    let manager = base(&words[0]);
    let after = match words.iter().position(|word| word == "--") {
        Some(dash) => &words[dash + 1..],
        None if manager != "npm" => {
            let at = words.iter().position(|word| word == script).map(|at| at + 1).unwrap_or(words.len());
            &words[at..]
        }
        None => &[][..],
    };
    expanded.extend(after.iter().cloned());
    Some(expanded)
}

/// Rewrite the port the words name; with `add`, give a known dev server `--port` when it names
/// none. Whether the port is passed in a way the program is known to use.
fn set_port(words: &mut Vec<String>, port: u16, add: bool) -> bool {
    let port_text = port.to_string();
    let mut named = false;
    let mut at = 0;
    while at < words.len() {
        let word = words[at].clone();
        if (word == "--port" || word == "-p") && words.get(at + 1).is_some_and(|next| next.parse::<u16>().is_ok()) {
            words[at + 1] = port_text.clone();
            named = true;
            at += 2;
            continue;
        }
        if word.starts_with("--port=") {
            words[at] = format!("--port={port}");
            named = true;
        } else if word.starts_with("PORT=") {
            words[at] = format!("PORT={port}");
            named = true;
        }
        at += 1;
    }
    // `python -m http.server [port]`.
    if let Some(at) = words.iter().position(|word| word == "http.server") {
        match words.get(at + 1) {
            Some(next) if next.parse::<u16>().is_ok() => words[at + 1] = port_text.clone(),
            _ => words.insert(at + 1, port_text.clone()),
        }
        return true;
    }
    // Django: `manage.py runserver [addr:]port`.
    if let Some(at) = words.iter().position(|word| word == "runserver") {
        match words.get(at + 1) {
            Some(next) if !next.starts_with('-') => {
                let host = next.rsplit_once(':').map(|(host, _)| host).unwrap_or("127.0.0.1");
                words[at + 1] = format!("{host}:{port}");
            }
            _ => words.insert(at + 1, port_text.clone()),
        }
        return true;
    }
    if named {
        return true;
    }
    let tool = program_at(words).map(|at| base(&words[at]).to_owned()).unwrap_or_default();
    if add && PORT_FLAG_TOOLS.contains(&tool.as_str()) {
        words.push("--port".to_owned());
        words.push(port_text);
        return true;
    }
    false
}

/// Whether the words run Vite's development server.
fn runs_vite(words: &[String]) -> bool {
    let Some(at) = program_at(words) else { return false };
    if base(&words[at]) != "vite" {
        return false;
    }
    !words.get(at + 1).is_some_and(|next| VITE_NOT_DEV.contains(&next.as_str()))
}

/// The project's Vite configuration: the one `--config` / `-c` names (taken out of the words), else
/// `vite.config.*` in `dir`.
fn take_vite_config(words: &mut Vec<String>, dir: &Path) -> Option<PathBuf> {
    let mut named: Option<String> = None;
    let mut at = 0;
    while at < words.len() {
        if (words[at] == "--config" || words[at] == "-c") && at + 1 < words.len() {
            named = Some(words.remove(at + 1));
            words.remove(at);
            continue;
        }
        if let Some(value) = words[at].strip_prefix("--config=") {
            named = Some(value.to_owned());
            words.remove(at);
            continue;
        }
        at += 1;
    }
    if let Some(named) = named {
        let path = Path::new(&named);
        return Some(if path.is_absolute() { path.to_path_buf() } else { dir.join(path) });
    }
    ["vite.config.ts", "vite.config.mts", "vite.config.cts", "vite.config.js", "vite.config.mjs", "vite.config.cjs"].iter().map(|name| dir.join(name)).find(|path| path.is_file())
}

/// JSON text of a string (a JavaScript string literal).
fn js_string(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| "\"\"".to_owned())
}

/// `file://` URL of an absolute path.
fn file_url(path: &Path) -> String {
    let mut url = String::from("file://");
    for byte in path.to_string_lossy().bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'/' | b'-' | b'_' | b'.' | b'~' => url.push(byte as char),
            other => url.push_str(&format!("%{other:02X}")),
        }
    }
    url
}

/// Write the wrapper configuration that loads the project's own (`project_config`, or none) and
/// adds the stamping plugin; its path. It goes into `<dir>/node_modules/.cortex-preview/` (inside
/// the project's ignored dependencies, where Vite may write its temporary files and resolves `vite`
/// from), or under the home when the project has no `node_modules`.
pub fn stamp_config(dir: &Path, project_config: Option<&Path>, stamp_file: &Path, home: &Path, project_id: &str, tag: &str) -> Result<PathBuf, String> {
    let folder = if dir.join("node_modules").is_dir() {
        dir.join("node_modules").join(".cortex-preview")
    } else {
        home.join("preview").join(project_id.replace(['/', ':'], "-"))
    };
    std::fs::create_dir_all(&folder).map_err(|error| format!("{}: {error}", folder.display()))?;
    let path = folder.join(format!("vite.config.{tag}.mjs"));
    let project = match project_config {
        Some(config) => js_string(&config.to_string_lossy()),
        None => "null".to_owned(),
    };
    let text = format!(
        "// Written by CortexCode's preview plugin before each start: the project's own Vite\n\
         // configuration with the source-place stamp added (development only). Not part of the\n\
         // project; it is written again at every start.\n\
         import {{ loadConfigFromFile }} from 'vite';\n\
         \n\
         const ROOT = {root};\n\
         const PROJECT_CONFIG = {project};\n\
         const STAMP = {stamp};\n\
         \n\
         export default async (env) => {{\n\
         \x20 const {{ default: stamp }} = await import(/* @vite-ignore */ STAMP);\n\
         \x20 const loaded = PROJECT_CONFIG ? await loadConfigFromFile(env, PROJECT_CONFIG, ROOT) : null;\n\
         \x20 const config = loaded ? loaded.config : {{}};\n\
         \x20 return {{ ...config, root: config.root ?? ROOT, plugins: [...(config.plugins ?? []), stamp({{ root: ROOT }})] }};\n\
         }};\n",
        root = js_string(&dir.to_string_lossy()),
        stamp = js_string(&file_url(stamp_file)),
    );
    std::fs::write(&path, text).map_err(|error| format!("{}: {error}", path.display()))?;
    Ok(path)
}

/// The `node_modules/.bin` folders a package script would find its programs in, nearest first.
fn bin_dirs(dir: &Path, root: &Path) -> Vec<PathBuf> {
    let mut dirs = Vec::new();
    for ancestor in dir.ancestors().take(6) {
        let bin = ancestor.join("node_modules").join(".bin");
        if bin.is_dir() && !dirs.contains(&bin) {
            dirs.push(bin);
        }
        if ancestor == root.parent().unwrap_or(root) {
            break;
        }
    }
    dirs
}

/// Build one run of `spec`.
pub fn build(spec: &Spec, inputs: &Inputs<'_>) -> Built {
    let dir = match &spec.cwd {
        Some(cwd) => inputs.root.join(cwd),
        None => inputs.root.to_path_buf(),
    };
    let mut env: Vec<(String, String)> = spec.env.clone();
    if let Some(port) = inputs.port {
        env.retain(|(name, _)| name != "PORT");
        env.push(("PORT".to_owned(), port.to_string()));
    }
    let mut lines: Vec<String> = inputs.secrets.iter().filter(|name| crate::secrets::valid_name(name)).map(|name| export_line(inputs.project_id, name)).collect();
    if spec.cwd.is_some() {
        lines.push(format!("cd {} || exit 1", shell_word(&dir.to_string_lossy())));
    }

    // The words to run, when the command is plain enough to have them.
    let words: Option<Vec<String>> = match &spec.program {
        Program::Words(words) => Some(words.clone()),
        Program::Line(line) if plain(line) => Some(split(line)),
        Program::Line(_) | Program::Attach => None,
    };
    let Some(mut words) = words.filter(|words| !words.is_empty()) else {
        // A shell line as it is: the port through `PORT` only.
        let line = match &spec.program {
            Program::Line(line) => line.trim().to_owned(),
            Program::Words(words) => words.join(" "),
            Program::Attach => String::new(),
        };
        lines.push(line.clone());
        return Built { script: lines.join("\n"), shown: line, env, stamped: false, port_used: false };
    };

    let mut path_dirs: Vec<PathBuf> = Vec::new();
    if let Some(expanded) = expand_script(&dir, &words) {
        words = expanded;
        path_dirs = bin_dirs(&dir, inputs.root);
    }
    let port_used = match inputs.port {
        Some(port) if spec.auto_port => set_port(&mut words, port, true),
        _ => false,
    };
    let shown = words.iter().map(|word| shell_word(word)).collect::<Vec<_>>().join(" ");
    let mut stamped = false;
    if inputs.stamping
        && runs_vite(&words)
        && let Some(stamp_file) = inputs.stamp_file
    {
        let project_config = take_vite_config(&mut words, &dir);
        match stamp_config(&dir, project_config.as_deref(), stamp_file, inputs.home, inputs.project_id, inputs.tag) {
            Ok(wrapper) => {
                words.push("--config".to_owned());
                words.push(wrapper.to_string_lossy().into_owned());
                stamped = true;
            }
            Err(error) => tracing::warn!("preview: the stamping configuration was not written ({error}); the page is served without source places"),
        }
    }
    if !path_dirs.is_empty() {
        let joined = path_dirs.iter().map(|dir| dir.to_string_lossy().into_owned()).collect::<Vec<_>>().join(":");
        lines.push(format!("export PATH={}:\"$PATH\"", shell_word(&joined)));
    }
    // The server takes the job's process (`exec`), so stopping the job stops it; assignments in
    // front stay in front (`NODE_ENV=development exec vite`).
    let assignments = words.iter().take_while(|word| assignment(word)).count();
    let quoted: Vec<String> = words.iter().map(|word| shell_word(word)).collect();
    let mut line = quoted[..assignments].join(" ");
    if assignments < quoted.len() {
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str("exec ");
        line.push_str(&quoted[assignments..].join(" "));
    }
    lines.push(line);
    Built { script: lines.join("\n"), shown, env, stamped, port_used }
}

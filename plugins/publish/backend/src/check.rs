//! The check before publishing, all on this computer, in plain words; only what is critical blocks
//! (`docs/BUILDER-PLAN.md` 8.6):
//!
//! 1. Secrets in the source: the security plugin's `secaudit.py scan --json` (classes `obvious`,
//!    `cloud-deploy`), run as a job; and in what was built: a scan of the build folder for
//!    key-shaped strings.
//! 2. Secret-shaped values in variables that reach the browser (`VITE_*`, `NEXT_PUBLIC_*`,
//!    `PUBLIC_*`, `REACT_APP_*`, `EXPO_PUBLIC_*`, `NUXT_PUBLIC_*`, `GATSBY_*`).
//! 3. Known-vulnerable dependencies: `secaudit.py deps --json`, live (OSV); a critical advisory
//!    blocks.
//! 4. What is exposed: `.env` or `.git` in the build folder, source maps, debug mode, admin pages
//!    without a sign-in check (a guess from names, said so), database ports open to every network
//!    in compose files, the example's default passwords.
//! 5. Data rules: every table in the schema (Drizzle, Prisma, Supabase migrations) has a check of
//!    the signed-in person where it is used; "could not tell" rather than a guess.
//!
//! After going live, [`headers`] reads the real address: HSTS, a content security policy, cookie
//! flags, `Access-Control-Allow-Origin: *` with credentials, as warnings.

use crate::project::App;
use crate::service::Core;
use cc_protocol::contracts::publish::{CheckResult, Finding, severity};
use regex::Regex;
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;
use std::time::Duration;

/// Folders never walked.
const SKIP_DIRS: &[&str] = &["node_modules", ".git", "target", ".venv", "venv", "__pycache__", ".next", ".nuxt", ".svelte-kit", ".turbo", ".cache", "vendor", ".vercel", ".netlify"];
/// At most this many files are read per walk, each at most this big.
const MAX_FILES: usize = 20_000;
const MAX_BYTES: u64 = 2 << 20;
/// Browser-exposed variable prefixes.
const BROWSER_PREFIXES: &[&str] = &["VITE_", "NEXT_PUBLIC_", "PUBLIC_", "REACT_APP_", "EXPO_PUBLIC_", "NUXT_PUBLIC_", "GATSBY_"];

fn finding(sev: &str, check: &str, text: String, path: Option<String>, line: Option<u32>, fix: &str) -> Finding {
    Finding { severity: sev.to_owned(), text, path, line, fix: Some(fix.to_owned()), check: check.to_owned() }
}

/// The files under `dir`, skipping dependency and build caches (and `skip`, relative).
pub fn walk(dir: &Path, skip: &[&str]) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let mut stack = vec![dir.to_path_buf()];
    while let Some(folder) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&folder) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_symlink() {
                continue;
            }
            if kind.is_dir() {
                let rel = path.strip_prefix(dir).map(|rel| rel.to_string_lossy().replace('\\', "/")).unwrap_or_default();
                if SKIP_DIRS.contains(&name.as_str()) || skip.contains(&rel.as_str()) {
                    continue;
                }
                stack.push(path);
            } else if out.len() < MAX_FILES {
                out.push(path);
            }
        }
    }
    out
}

fn read_small(path: &Path) -> Option<String> {
    let meta = std::fs::metadata(path).ok()?;
    if meta.len() > MAX_BYTES {
        return None;
    }
    std::fs::read_to_string(path).ok()
}

fn rel(root: &Path, path: &Path) -> String {
    path.strip_prefix(root).map(|rel| rel.to_string_lossy().replace('\\', "/")).unwrap_or_else(|_| path.to_string_lossy().into_owned())
}

/// Key-shaped strings: name, pattern, whether finding one blocks.
fn key_shapes() -> &'static [(&'static str, Regex, bool)] {
    static SHAPES: OnceLock<Vec<(&'static str, Regex, bool)>> = OnceLock::new();
    SHAPES.get_or_init(|| {
        let shapes: [(&str, &str, bool); 9] = [
            ("a private key", r"-----BEGIN [A-Z ]*PRIVATE KEY-----", true),
            ("an AWS access key", r"\bAKIA[0-9A-Z]{16}\b", true),
            ("a GitHub token", r"\b(?:gh[pousr]_[A-Za-z0-9]{36,}|github_pat_[A-Za-z0-9_]{22,})\b", true),
            ("a Slack token", r"\bxox[baprs]-[A-Za-z0-9-]{10,}\b", true),
            ("a Stripe secret key", r"\b(?:sk|rk)_live_[A-Za-z0-9]{16,}\b", true),
            ("an OpenAI key", r"\bsk-(?:proj-)?[A-Za-z0-9_-]{32,}\b", true),
            ("an Anthropic key", r"\bsk-ant-[A-Za-z0-9_-]{20,}\b", true),
            ("a database address with its password", r#"\b(?:postgres|postgresql|mysql|mongodb(?:\+srv)?|redis|amqp)://[^:\s/"'@]+:[^@\s"']{4,}@"#, true),
            ("a JSON web token", r"\beyJ[A-Za-z0-9_-]{10,}\.eyJ[A-Za-z0-9_-]{10,}\.[A-Za-z0-9_-]{10,}\b", false),
        ];
        shapes.into_iter().filter_map(|(name, pattern, blocks)| Regex::new(pattern).ok().map(|re| (name, re, blocks))).collect()
    })
}

/// A JSON web token whose payload says it is a Supabase service role (it bypasses every rule).
fn service_role_jwt(token: &str) -> bool {
    use base64::Engine;
    let Some(payload) = token.split('.').nth(1) else { return false };
    base64::engine::general_purpose::URL_SAFE_NO_PAD.decode(payload.trim_end_matches('=')).ok().and_then(|bytes| String::from_utf8(bytes).ok()).is_some_and(|text| text.contains("service_role"))
}

/// The key-shaped strings in one text: (name, line, blocks).
fn keys_in(text: &str) -> Vec<(&'static str, u32, bool)> {
    let mut out = Vec::new();
    for (name, re, blocks) in key_shapes() {
        for found in re.find_iter(text) {
            let line = text[..found.start()].matches('\n').count() as u32 + 1;
            if *name == "a JSON web token" {
                if service_role_jwt(found.as_str()) {
                    out.push(("a Supabase service-role key", line, true));
                }
                continue;
            }
            out.push((*name, line, *blocks));
            break;
        }
    }
    out
}

/// Where the security plugin's tool is: the live folder's copy.
fn secaudit(core: &Core) -> Option<PathBuf> {
    let live = core.env.live_root.clone().unwrap_or_else(|| core.env.home.join("live"));
    let file = live.join("plugins/skills-security/data/scripts/secaudit.py");
    file.is_file().then_some(file)
}

/// The one JSON object a `--json` run printed.
fn json_of(output: &str) -> Option<Value> {
    output.lines().rev().find(|line| line.trim_start().starts_with('{')).and_then(|line| serde_json::from_str(line.trim()).ok())
}

/// 1. Secrets in the source, through `secaudit.py scan --json`.
async fn source_secrets(core: &Core, app: &App, findings: &mut Vec<Finding>, skipped: &mut Vec<String>) {
    let Some(tool) = secaudit(core) else {
        skipped.push("Secrets in the source were not checked: the security skills plugin is not installed.".to_owned());
        return;
    };
    let script = format!(
        "python3 {} scan --json {} --classes obvious,cloud-deploy",
        crate::secrets::shell_word(&tool.to_string_lossy()),
        crate::secrets::shell_word(&app.root.to_string_lossy())
    );
    let output = match crate::jobs::run_job(core, &app.root, &script, &[], &mut |_: &str| {}).await {
        Ok(output) => output,
        Err(failed) => {
            skipped.push(format!("Secrets in the source were not checked: {} {}", failed.text, failed.tail.lines().last().unwrap_or("")).trim().to_owned());
            return;
        }
    };
    let Some(hits) = json_of(&output).and_then(|value| value.get("hits").and_then(Value::as_array).cloned()) else {
        skipped.push("Secrets in the source were not checked: the security tool gave no answer.".to_owned());
        return;
    };
    for hit in hits {
        let path = hit.get("path").and_then(Value::as_str).unwrap_or_default();
        let name = Path::new(path).file_name().map(|name| name.to_string_lossy().into_owned()).unwrap_or_default();
        // A local .env is where secrets belong; whether it is committed or served is checked apart.
        if name.starts_with(".env") && !name.contains("example") && !name.contains("sample") {
            continue;
        }
        let why = hit.get("why").and_then(Value::as_str).unwrap_or_default();
        let line = hit.get("line").and_then(Value::as_u64).map(|line| line as u32);
        let at = Some(rel(&app.root, Path::new(path)));
        let strong = ["private key block", "AWS access key id", "GitHub token", "Slack token", "Stripe live key", "connection string with password"].contains(&why);
        if strong {
            findings.push(finding(
                severity::BLOCK,
                "secret-in-source",
                format!("A secret is written in the code ({why})."),
                at,
                line,
                "Move the value into the project's secrets and read it from the environment, remove it from the file, then replace the key at its provider: a committed key may already be copied.",
            ));
        } else {
            findings.push(finding(
                severity::WARN,
                "secret-in-source",
                format!("This looks like a secret written in the code ({why})."),
                at,
                line,
                "If it is a real secret, read it from the environment instead; if it is an example value, leave it.",
            ));
        }
    }
}

/// 3. Known-vulnerable dependencies, through `secaudit.py deps --json`.
async fn dependencies(core: &Core, app: &App, findings: &mut Vec<Finding>, skipped: &mut Vec<String>) {
    let Some(tool) = secaudit(core) else { return };
    let script = format!("python3 {} deps --json --root {}", crate::secrets::shell_word(&tool.to_string_lossy()), crate::secrets::shell_word(&app.root.to_string_lossy()));
    let output = match crate::jobs::run_job(core, &app.root, &script, &[], &mut |_: &str| {}).await {
        Ok(output) => output,
        Err(failed) => {
            skipped.push(format!("Dependencies were not checked for known problems: {}", failed.text));
            return;
        }
    };
    let Some(answer) = json_of(&output) else {
        skipped.push("Dependencies were not checked for known problems: the security tool gave no answer.".to_owned());
        return;
    };
    if let Some(why) = answer.get("skipped").and_then(Value::as_str) {
        skipped.push(format!("Dependencies were not checked for known problems: {why}."));
    }
    let mut minor = 0usize;
    for item in answer.get("vulnerable").and_then(Value::as_array).cloned().unwrap_or_default() {
        let level = item.get("severity").and_then(Value::as_str).unwrap_or_default().to_ascii_lowercase();
        let name = item.get("name").and_then(Value::as_str).unwrap_or_default();
        let version = item.get("version").and_then(Value::as_str).unwrap_or_default();
        let lockfile = item.get("lockfile").and_then(Value::as_str).map(|file| rel(&app.root, Path::new(file)));
        let fix = match (item.get("fixed").and_then(Value::as_str), item.get("command").and_then(Value::as_str)) {
            (Some(fixed), Some(command)) => format!("Upgrade {name} to {fixed}: {command}"),
            (Some(fixed), None) => format!("Upgrade {name} to {fixed} or later."),
            _ => format!("Upgrade {name} to a version without the problem, or replace it."),
        };
        if level.contains("critical") {
            findings.push(finding(severity::BLOCK, "dependency", format!("{name} {version} has a critical known security problem."), lockfile, None, &fix));
        } else if level.contains("high") {
            findings.push(finding(severity::WARN, "dependency", format!("{name} {version} has a serious known security problem."), lockfile, None, &fix));
        } else {
            minor += 1;
        }
    }
    if minor > 0 {
        findings.push(finding(
            severity::WARN,
            "dependency",
            format!("{minor} dependenc{} with smaller known problems.", if minor == 1 { "y" } else { "ies" }),
            None,
            None,
            "Upgrade the dependencies when convenient (the Security tab lists them).",
        ));
    }
}

/// `NAME=value` lines of an env file.
fn env_lines(text: &str) -> Vec<(u32, String, String)> {
    text.lines()
        .enumerate()
        .filter_map(|(at, line)| {
            let line = line.trim();
            if line.starts_with('#') {
                return None;
            }
            let line = line.strip_prefix("export ").unwrap_or(line);
            let (name, value) = line.split_once('=')?;
            let value = value.trim().trim_matches(['"', '\'']).to_owned();
            Some((at as u32 + 1, name.trim().to_owned(), value))
        })
        .collect()
}

/// 2. Secret-shaped values in variables that reach the browser; 4. the example's passwords,
/// debug settings in the real settings, and a `.env` that git would take.
fn env_files(app: &App, findings: &mut Vec<Finding>) {
    let root = &app.root;
    let real = [".env", ".env.local", ".env.production", ".env.production.local"];
    let examples = [".env.example", ".env.sample", ".env.template", ".env.dist"];
    let weak = ["password", "changeme", "change-me", "change_me", "admin", "secret", "postgres", "root", "123456", "12345678", "example", "test", "default", "pass"];
    let mut example_values: Vec<(String, String)> = Vec::new();
    for file in examples {
        let Some(text) = read_small(&root.join(file)) else { continue };
        for (line, name, value) in env_lines(&text) {
            let upper = name.to_ascii_uppercase();
            if (upper.contains("PASSWORD") || upper.contains("SECRET") || upper.ends_with("_KEY")) && weak.contains(&value.to_ascii_lowercase().as_str()) {
                example_values.push((name.clone(), value.clone()));
                findings.push(finding(
                    severity::WARN,
                    "default-password",
                    format!("The example settings give {name} the default value \"{value}\"."),
                    Some(file.to_owned()),
                    Some(line),
                    "Make sure the real settings use a strong value of their own (the host can make one).",
                ));
            }
        }
    }
    let gitignore = read_small(&root.join(".gitignore")).unwrap_or_default();
    for file in real {
        let Some(text) = read_small(&root.join(file)) else { continue };
        if file == ".env" && !gitignore.lines().any(|line| matches!(line.trim(), ".env" | ".env*" | "*.env" | ".env.*" | "/.env")) && root.join(".git").exists() {
            findings.push(finding(
                severity::WARN,
                "env-committed",
                "The .env file is not in .gitignore: git would take its secrets with the code.".to_owned(),
                Some(".gitignore".to_owned()),
                None,
                "Add a line .env to .gitignore.",
            ));
        }
        for (line, name, value) in env_lines(&text) {
            let upper = name.to_ascii_uppercase();
            if let Some(prefix) = BROWSER_PREFIXES.iter().find(|prefix| upper.starts_with(*prefix)) {
                let named_secret = ["SECRET", "PRIVATE", "PASSWORD", "SERVICE_ROLE", "SERVICE_KEY"].iter().any(|word| upper.contains(word))
                    || (upper.contains("TOKEN") && !upper.contains("PUBLISHABLE") && !upper.contains("ANON") && !upper.contains("PUBLIC_TOKEN"));
                let shaped = keys_in(&value).iter().any(|(_, _, blocks)| *blocks);
                if named_secret || shaped {
                    findings.push(finding(
                        severity::BLOCK,
                        "browser-env",
                        format!("{name} reaches the browser ({prefix} variables are built into the page): every visitor can read it."),
                        Some(file.to_owned()),
                        Some(line),
                        &format!("Rename it without the {prefix} prefix and read it only in server code; if the site was ever published with it, replace the key at its provider."),
                    ));
                }
            }
            if example_values.iter().any(|(n, v)| *n == name && *v == value) && file.contains("production") {
                findings.push(finding(
                    severity::BLOCK,
                    "default-password",
                    format!("The live settings still give {name} the example's default value."),
                    Some(file.to_owned()),
                    Some(line),
                    "Set a strong value of its own in the live settings.",
                ));
            }
            if upper == "APP_DEBUG" && value.eq_ignore_ascii_case("true") && file.contains("production") {
                findings.push(finding(severity::BLOCK, "debug", "Debug mode is on in the live settings: errors would show the code and settings to visitors.".to_owned(), Some(file.to_owned()), Some(line), "Set APP_DEBUG=false in the live settings."));
            }
        }
    }
}

/// 4. Debug mode left on in the code (Django, Flask).
fn debug_mode(app: &App, files: &[(String, String)], findings: &mut Vec<Finding>) {
    static DJANGO: OnceLock<Option<Regex>> = OnceLock::new();
    static FLASK: OnceLock<Option<Regex>> = OnceLock::new();
    let django = DJANGO.get_or_init(|| Regex::new(r"(?m)^DEBUG\s*=\s*True\b").ok());
    let flask = FLASK.get_or_init(|| Regex::new(r"\.run\([^)]*debug\s*=\s*True").ok());
    let _ = app;
    for (path, text) in files {
        if !path.ends_with(".py") {
            continue;
        }
        for re in [django, flask].into_iter().flatten() {
            if let Some(found) = re.find(text) {
                let line = text[..found.start()].matches('\n').count() as u32 + 1;
                findings.push(finding(
                    severity::WARN,
                    "debug",
                    "Debug mode is switched on in the code: on a live site errors would show the code and settings to visitors.".to_owned(),
                    Some(path.clone()),
                    Some(line),
                    "Read the debug switch from the environment and leave it off unless set.",
                ));
            }
        }
    }
}

/// 4. Admin-looking pages without a sign-in check: a guess from names, said so.
fn admin_routes(app: &App, files: &[(String, String)], findings: &mut Vec<Finding>) {
    static AUTH: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(auth) = AUTH.get_or_init(|| Regex::new(r"(?i)(auth|session|clerk|currentUser|getUser|requireUser|requireAdmin|isAdmin|protect|signIn|login|lucia|next-auth|withAuth|getServerSession|redirect\(['\x22]/login)").ok()) else { return };
    let middleware = files.iter().any(|(path, text)| (path == "middleware.ts" || path == "middleware.js" || path == "src/middleware.ts" || path == "src/middleware.js") && auth.is_match(text));
    if middleware {
        return;
    }
    let route_roots = ["app/", "src/app/", "pages/", "src/pages/", "src/routes/", "routes/", "app/routes/"];
    let mut seen = std::collections::BTreeSet::new();
    for (path, text) in files {
        let Some(base) = route_roots.iter().find(|base| path.starts_with(*base)) else { continue };
        let inner = &path[base.len()..];
        let parts: Vec<&str> = inner.split('/').collect();
        let Some(at) = parts.iter().position(|part| {
            let stem = part.split('.').next().unwrap_or(part).trim_matches(['(', ')', '[', ']', '+']);
            matches!(stem, "admin" | "dashboard" | "internal" | "manage" | "backoffice")
        }) else {
            continue;
        };
        let section = format!("{base}{}", parts[..=at].join("/"));
        if !seen.insert(section.clone()) {
            continue;
        }
        // The section is protected when one of its files (a layout, a guard) checks the person.
        let protected = files.iter().any(|(other, body)| other.starts_with(&section) && auth.is_match(body)) || auth.is_match(text);
        if !protected {
            findings.push(finding(
                severity::WARN,
                "admin-open",
                format!("{section} looks like an admin page, and nothing in it checks who is signed in (a guess from its name)."),
                Some(path.clone()),
                None,
                "Check the signed-in person (and that they may see it) in this section's layout or a middleware; if it is meant to be public, leave it.",
            ));
        }
    }
}

/// 4. Database ports open to every network in compose files.
fn compose_ports(app: &App, findings: &mut Vec<Finding>) {
    static PORT: OnceLock<Option<Regex>> = OnceLock::new();
    let Some(port) = PORT.get_or_init(|| Regex::new(r#"(?m)^\s*-\s*["']?(?:(\d+\.\d+\.\d+\.\d+):)?(\d+):(5432|3306|27017|6379|9200|5984|11211|1433|26257|8529)(?:/tcp)?["']?\s*$"#).ok()) else { return };
    let Ok(entries) = std::fs::read_dir(&app.root) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if !(name.starts_with("docker-compose") || name.starts_with("compose")) || !(name.ends_with(".yml") || name.ends_with(".yaml")) {
            continue;
        }
        let Some(text) = read_small(&entry.path()) else { continue };
        for found in port.captures_iter(&text) {
            let bound = found.get(1).map(|m| m.as_str());
            if bound.is_some_and(|ip| ip.starts_with("127.")) {
                continue;
            }
            let line = text[..found.get(0).map(|m| m.start()).unwrap_or(0)].matches('\n').count() as u32 + 1;
            let db = &found[3];
            findings.push(finding(
                severity::WARN,
                "database-port",
                format!("The database port {db} is open to every network in {name}, if this file runs on a server."),
                Some(name.clone()),
                Some(line),
                &format!("Bind it to this machine only (\"127.0.0.1:{db}:{db}\") or remove the ports line: the app reaches the database inside Docker's network."),
            ));
        }
    }
}

/// 5. Data rules: every table has a check of the signed-in person where it is used.
fn data_rules(files: &[(String, String)], findings: &mut Vec<Finding>) {
    static DRIZZLE: OnceLock<Option<Regex>> = OnceLock::new();
    static PRISMA: OnceLock<Option<Regex>> = OnceLock::new();
    static PERSON: OnceLock<Option<Regex>> = OnceLock::new();
    static SQL_TABLE: OnceLock<Option<Regex>> = OnceLock::new();
    static SQL_RLS: OnceLock<Option<Regex>> = OnceLock::new();
    let (Some(drizzle), Some(prisma), Some(person), Some(sql_table), Some(sql_rls)) = (
        DRIZZLE.get_or_init(|| Regex::new(r#"(?m)export\s+const\s+(\w+)\s*=\s*(?:pgTable|sqliteTable|mysqlTable)\(\s*["'`](\w+)["'`]"#).ok()).as_ref(),
        PRISMA.get_or_init(|| Regex::new(r"(?m)^model\s+(\w+)\s*\{").ok()).as_ref(),
        PERSON.get_or_init(|| Regex::new(r"(?i)(auth\(|getSession|session\.user|currentUser|requireUser|getUser\(|userId|user_id|ctx\.user|locals\.user|request\.user|req\.user|getServerSession|clerk|lucia)").ok()).as_ref(),
        SQL_TABLE.get_or_init(|| Regex::new(r"(?im)create\s+table\s+(?:if\s+not\s+exists\s+)?(?:public\.)?\x22?(\w+)\x22?").ok()).as_ref(),
        SQL_RLS.get_or_init(|| Regex::new(r"(?im)alter\s+table\s+(?:if\s+exists\s+)?(?:only\s+)?(?:public\.)?\x22?(\w+)\x22?\s+enable\s+row\s+level\s+security").ok()).as_ref(),
    ) else {
        return;
    };
    // (identifier in code, table name as a person reads it, schema file)
    let mut tables: Vec<(String, String, String)> = Vec::new();
    for (path, text) in files {
        if [".ts", ".js", ".mjs"].iter().any(|ext| path.ends_with(ext)) && (text.contains("pgTable") || text.contains("sqliteTable") || text.contains("mysqlTable")) {
            for found in drizzle.captures_iter(text) {
                tables.push((found[1].to_owned(), found[2].to_owned(), path.clone()));
            }
        }
        if path.ends_with("schema.prisma") {
            for found in prisma.captures_iter(text) {
                let model = &found[1];
                let mut camel = model.to_owned();
                if let Some(first) = camel.get(0..1) {
                    camel.replace_range(0..1, &first.to_ascii_lowercase());
                }
                tables.push((format!(".{camel}."), model.to_owned(), path.clone()));
            }
        }
    }
    let code: Vec<&(String, String)> = files
        .iter()
        .filter(|(path, _)| [".ts", ".tsx", ".js", ".jsx", ".mjs", ".svelte", ".vue", ".astro"].iter().any(|ext| path.ends_with(ext)) && !path.contains("test") && !path.contains("migrations/"))
        .collect();
    for (ident, table, schema) in &tables {
        let users: Vec<&&(String, String)> = code.iter().filter(|(path, text)| path != schema && text.contains(ident.as_str())).collect();
        if users.is_empty() {
            continue;
        }
        let checked = users.iter().any(|(_, text)| person.is_match(text));
        if !checked {
            findings.push(finding(
                severity::WARN,
                "data-rules",
                format!("Could not tell who may read or change the table {table}: none of the {} file{} that use{} it check{} the signed-in person.", users.len(), if users.len() == 1 { "" } else { "s" }, if users.len() == 1 { "s" } else { "" }, if users.len() == 1 { "s" } else { "" }),
                Some(users[0].0.clone()),
                None,
                &format!("In the server code that reads or writes {table}, check who is signed in and limit it to their own rows (or say in a comment why it is public)."),
            ));
        }
    }
    // Supabase: a table without row level security is open to anyone with the public key.
    let migrations: Vec<&(String, String)> = files.iter().filter(|(path, _)| path.starts_with("supabase/migrations/") && path.ends_with(".sql")).collect();
    if !migrations.is_empty() {
        let mut created = std::collections::BTreeMap::new();
        let mut secured = std::collections::BTreeSet::new();
        for (path, text) in &migrations {
            for found in sql_table.captures_iter(text) {
                created.entry(found[1].to_ascii_lowercase()).or_insert_with(|| path.clone());
            }
            for found in sql_rls.captures_iter(text) {
                secured.insert(found[1].to_ascii_lowercase());
            }
        }
        for (table, path) in created {
            if !secured.contains(&table) {
                findings.push(finding(
                    severity::BLOCK,
                    "data-rules",
                    format!("The table {table} has no row level security: anyone with the site's public key can read and change all of it."),
                    Some(path),
                    None,
                    &format!("Add a migration: alter table {table} enable row level security; then a policy for who may read and write its rows."),
                ));
            }
        }
    }
}

/// 1 and 4 in what was built: `.env`, `.git`, source maps and key-shaped strings in the folder a
/// static host would serve.
pub fn build_output(app: &App, output: &Path, findings: &mut Vec<Finding>) {
    let shown = rel(&app.root, output);
    let mut maps = 0usize;
    let mut stack = vec![output.to_path_buf()];
    let mut read = 0usize;
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let at = rel(&app.root, &path);
            if name == ".git" {
                findings.push(finding(severity::BLOCK, "served-git", format!("The built site contains a .git folder ({at}): visitors could download the whole history."), Some(at), None, "Remove the .git folder from what the build writes."));
                continue;
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                stack.push(path);
                continue;
            }
            if name.starts_with(".env") {
                findings.push(finding(severity::BLOCK, "served-env", format!("The built site contains {name}: every visitor could read its settings."), Some(at), None, "Keep .env files out of the folder the build writes (they belong in the project root only)."));
                continue;
            }
            if name.ends_with(".map") {
                maps += 1;
            }
            if read >= MAX_FILES || ![".js", ".mjs", ".cjs", ".html", ".css", ".json", ".map", ".txt", ".xml"].iter().any(|ext| name.ends_with(ext)) {
                continue;
            }
            read += 1;
            let Some(text) = read_small(&path) else { continue };
            for (key, line, blocks) in keys_in(&text) {
                findings.push(finding(
                    if blocks { severity::BLOCK } else { severity::WARN },
                    "secret-in-build",
                    format!("The built site contains {key}: every visitor can read it."),
                    Some(at.clone()),
                    Some(line),
                    "Find where the value enters the page (a browser-exposed variable or an import of a server file), move it to server code or the project's secrets, then replace the key at its provider.",
                ));
            }
        }
    }
    if maps > 0 {
        findings.push(finding(
            severity::WARN,
            "source-maps",
            format!("The built site in {shown} serves {maps} source map{}: anyone can read the original code.", if maps == 1 { "" } else { "s" }),
            None,
            None,
            "Turn source maps off for the production build (Vite: build.sourcemap false), unless you want the code readable.",
        ));
    }
}

/// The whole check. `output` is the folder a static host would serve, when it was built.
pub async fn run(core: &Core, app: &App, output: Option<&Path>) -> CheckResult {
    let mut findings = Vec::new();
    let mut skipped = Vec::new();
    // The project's own text files, read once for the structural checks.
    let skip_output: Vec<String> = app.shape.output.iter().filter(|dir| dir.as_str() != ".").cloned().collect();
    let root = app.root.clone();
    let files: Vec<(String, String)> = tokio::task::spawn_blocking(move || {
        let skip: Vec<&str> = skip_output.iter().map(String::as_str).collect();
        walk(&root, &skip)
            .into_iter()
            .filter(|path| {
                let name = path.to_string_lossy();
                [".ts", ".tsx", ".js", ".jsx", ".mjs", ".svelte", ".vue", ".astro", ".py", ".prisma", ".sql"].iter().any(|ext| name.ends_with(ext))
            })
            .filter_map(|path| read_small(&path).map(|text| (rel(&root, &path), text)))
            .collect()
    })
    .await
    .unwrap_or_default();

    source_secrets(core, app, &mut findings, &mut skipped).await;
    env_files(app, &mut findings);
    dependencies(core, app, &mut findings, &mut skipped).await;
    debug_mode(app, &files, &mut findings);
    admin_routes(app, &files, &mut findings);
    compose_ports(app, &mut findings);
    data_rules(&files, &mut findings);
    if let Some(output) = output {
        build_output(app, output, &mut findings);
    }
    findings.sort_by(|a, b| (a.severity != severity::BLOCK).cmp(&(b.severity != severity::BLOCK)));
    let blocked = findings.iter().any(|f| f.severity == severity::BLOCK);
    CheckResult { findings, blocked, skipped }
}

/// After going live: what the live address's answer shows, as warnings.
pub async fn headers(url: &str) -> Vec<Finding> {
    let mut out = Vec::new();
    let Ok(client) = reqwest::Client::builder().timeout(Duration::from_secs(15)).build() else { return out };
    let Ok(answer) = client.get(url).send().await else {
        out.push(finding(severity::WARN, "headers", format!("{url} did not answer the check of its security settings yet."), None, None, "Open the address in a minute; it may still be starting."));
        return out;
    };
    let headers = answer.headers();
    let has = |name: &str| headers.get(name).is_some();
    if url.starts_with("https://") && !has("strict-transport-security") {
        out.push(finding(severity::WARN, "headers", "The site does not tell browsers to always use HTTPS (no Strict-Transport-Security header).".to_owned(), None, None, "Send Strict-Transport-Security: max-age=31536000 from the app or its host."));
    }
    if !has("content-security-policy") {
        out.push(finding(severity::WARN, "headers", "The site has no content security policy, which limits the damage of injected scripts.".to_owned(), None, None, "Add a Content-Security-Policy header that allows only the site's own scripts."));
    }
    for cookie in headers.get_all("set-cookie") {
        let Ok(text) = cookie.to_str() else { continue };
        let name = text.split('=').next().unwrap_or("a cookie").trim();
        let lower = text.to_ascii_lowercase();
        let mut missing = Vec::new();
        if url.starts_with("https://") && !lower.contains("secure") {
            missing.push("Secure");
        }
        if !lower.contains("httponly") {
            missing.push("HttpOnly");
        }
        if !lower.contains("samesite") {
            missing.push("SameSite");
        }
        if !missing.is_empty() {
            out.push(finding(severity::WARN, "cookies", format!("The cookie {name} is set without {}.", missing.join(", ")), None, None, &format!("Set the cookie {name} with {}.", missing.join(", "))));
        }
    }
    let origin_any = headers.get("access-control-allow-origin").and_then(|v| v.to_str().ok()) == Some("*");
    let credentials = headers.get("access-control-allow-credentials").and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("true"));
    if origin_any && credentials {
        out.push(finding(severity::WARN, "cors", "The site lets every other site read its answers with the visitor's cookies (CORS * with credentials).".to_owned(), None, None, "Allow only the origins that need it, or drop credentials."));
    }
    out
}

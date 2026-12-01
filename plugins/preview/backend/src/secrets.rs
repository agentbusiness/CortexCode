//! A project's secrets (an API key its app reads from the environment): values in the macOS
//! Keychain, through Apple's `/usr/bin/security`, or on Linux in the Secret Service, through
//! `secret-tool`: one item per value, service [`SERVICE`], account `<project_id>/<name>`. The graph
//! holds the names only (`ProjectSecret`, `store.rs`).
//!
//! A value reaches the app's process without passing through a file or this plugin: the command
//! a preview runs starts with one line per secret that asks the store for it
//! ([`export_line`]), so the job's script holds the question, never the answer. The one value
//! this plugin reads itself goes to a host step that starts a process with it
//! (`preview.secret.values`, the publish plugin's deploy), never to a shell or a model.
//!
//! An item trusts the program that made it; `/usr/bin/security` makes and reads every item, so a
//! new build of this plugin asks nothing. A value goes to it on stdin, never on a command line.
//! All of these calls block (they start a program and may wait for the person): call them from
//! `spawn_blocking`.

/// The items' service.
pub const SERVICE: &str = "CortexCode project secrets";

fn account(project_id: &str, name: &str) -> String {
    format!("{project_id}/{name}")
}

/// Whether `name` can be an environment variable's name: a letter or `_`, then letters, digits
/// and `_`.
pub fn valid_name(name: &str) -> bool {
    let mut chars = name.chars();
    chars.next().is_some_and(|first| first.is_ascii_alphabetic() || first == '_') && chars.all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// Whether the store can keep `text` and give it back unchanged: plain ASCII, no quote, backslash
/// or control character (the one line `security -i` reads).
pub fn keepable(text: &str) -> bool {
    !text.is_empty() && text.is_ascii() && !text.chars().any(|c| c == '"' || c == '\\' || c.is_control())
}

/// Keep `value` for `name` (replacing what was kept).
pub fn set(project_id: &str, name: &str, value: &str) -> Result<(), String> {
    if !keepable(value) {
        return Err(format!("the value of {name} has a quote, a backslash or a character outside plain ASCII, which {} does not keep", store::STORE));
    }
    store::set(SERVICE, &account(project_id, name), value)
}

/// The value kept for `name`, if any (for [`crate::service`]'s `preview.secret.values`: a host
/// step that starts a process with it).
pub fn get(project_id: &str, name: &str) -> Result<Option<String>, String> {
    store::get(SERVICE, &account(project_id, name))
}

/// Remove what was kept for `name`; nothing kept is not an error.
pub fn delete(project_id: &str, name: &str) -> Result<(), String> {
    store::delete(SERVICE, &account(project_id, name))
}

/// Whether the store answers: a lookup of an item nobody made comes back empty, not failed.
pub fn reachable() -> Result<&'static str, String> {
    store::get(SERVICE, "cortexcode-probe/none").map(|_| store::STORE)
}

/// A word as the shell reads it back unchanged.
pub fn shell_word(word: &str) -> String {
    if !word.is_empty() && word.chars().all(|c| c.is_ascii_alphanumeric() || "-_./:=@%+,".contains(c)) {
        word.to_owned()
    } else {
        format!("'{}'", word.replace('\'', "'\\''"))
    }
}

/// The shell line that puts the secret `name` into the environment of what follows it, read from
/// the store when the line runs (`name` is a [`valid_name`]).
pub fn export_line(project_id: &str, name: &str) -> String {
    let account = shell_word(&account(project_id, name));
    let service = shell_word(SERVICE);
    format!("export {name}=\"$({})\"", store::lookup_command(&service, &account))
}

/// Generic passwords in the macOS login Keychain.
#[cfg(target_os = "macos")]
mod store {
    use std::io::Write;
    use std::process::{Command, Stdio};

    pub const STORE: &str = "the Keychain";
    const SECURITY: &str = "/usr/bin/security";
    /// `security`'s exit status for "no such item".
    const NOT_FOUND: i32 = 44;

    pub fn get(service: &str, account: &str) -> Result<Option<String>, String> {
        let output = Command::new(SECURITY)
            .args(["find-generic-password", "-s", service, "-a", account, "-w"])
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("cannot run {SECURITY}: {error}"))?;
        if output.status.success() {
            let text = String::from_utf8(output.stdout).map_err(|_| "the Keychain item is not text".to_owned())?;
            return Ok(Some(text.trim_end_matches('\n').to_owned()));
        }
        if output.status.code() == Some(NOT_FOUND) {
            return Ok(None);
        }
        Err(format!("Keychain: {}", String::from_utf8_lossy(&output.stderr).trim()))
    }

    pub fn set(service: &str, account: &str, secret: &str) -> Result<(), String> {
        // One line of `security -i`, each value in quotes.
        if !super::keepable(service) || !super::keepable(account) {
            return Err("the Keychain item's name has a quote, backslash or control character".to_owned());
        }
        let mut child = Command::new(SECURITY)
            .arg("-i")
            .stdin(Stdio::piped())
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("cannot run {SECURITY}: {error}"))?;
        let line = format!("add-generic-password -U -s \"{service}\" -a \"{account}\" -w \"{secret}\"\n");
        child.stdin.take().ok_or("no stdin")?.write_all(line.as_bytes()).map_err(|error| format!("Keychain: {error}"))?;
        let output = child.wait_with_output().map_err(|error| format!("Keychain: {error}"))?;
        let errors = String::from_utf8_lossy(&output.stderr);
        // `security -i` exits 0 even when a command fails; a failure is written to stderr.
        if !output.status.success() || !errors.trim().is_empty() {
            return Err(format!("Keychain: {}", errors.trim()));
        }
        Ok(())
    }

    pub fn delete(service: &str, account: &str) -> Result<(), String> {
        let output = Command::new(SECURITY)
            .args(["delete-generic-password", "-s", service, "-a", account])
            .stdin(Stdio::null())
            .output()
            .map_err(|error| format!("cannot run {SECURITY}: {error}"))?;
        if output.status.success() || output.status.code() == Some(NOT_FOUND) {
            return Ok(());
        }
        Err(format!("Keychain: {}", String::from_utf8_lossy(&output.stderr).trim()))
    }

    /// The command that prints the value (both arguments already shell words).
    pub fn lookup_command(service: &str, account: &str) -> String {
        format!("{SECURITY} find-generic-password -s {service} -a {account} -w 2>/dev/null")
    }
}

/// The Secret Service (libsecret), through `secret-tool`: an item whose attributes are the same
/// service and account as the macOS Keychain item.
#[cfg(not(target_os = "macos"))]
mod store {
    use std::io::Write;
    use std::process::{Command, Output, Stdio};

    pub const STORE: &str = "the Secret Service";
    const TOOL: &str = "secret-tool";

    /// `secret-tool <command> <args> service <service> account <account>`, with `input` on stdin.
    fn run(command: &str, args: &[&str], service: &str, account: &str, input: Option<&str>) -> Result<Output, String> {
        let mut child = Command::new(TOOL)
            .arg(command)
            .args(args)
            .args(["service", service, "account", account])
            .stdin(if input.is_some() { Stdio::piped() } else { Stdio::null() })
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .spawn()
            .map_err(|error| format!("cannot run {TOOL} ({error}); install libsecret-tools"))?;
        if let Some(input) = input {
            let mut stdin = child.stdin.take().ok_or("no stdin")?;
            stdin.write_all(input.as_bytes()).map_err(|error| format!("{TOOL}: {error}"))?;
        }
        child.wait_with_output().map_err(|error| format!("{TOOL}: {error}"))
    }

    fn failed(output: &Output) -> String {
        format!("{TOOL}: {}", String::from_utf8_lossy(&output.stderr).trim())
    }

    /// `lookup` exits 1 and says nothing when there is no such item.
    pub fn get(service: &str, account: &str) -> Result<Option<String>, String> {
        let output = run("lookup", &[], service, account, None)?;
        if output.status.success() {
            let text = String::from_utf8(output.stdout).map_err(|_| "the Secret Service item is not text".to_owned())?;
            let text = text.trim_end_matches('\n');
            return Ok((!text.is_empty()).then(|| text.to_owned()));
        }
        if output.stderr.iter().all(u8::is_ascii_whitespace) {
            return Ok(None);
        }
        Err(failed(&output))
    }

    pub fn set(service: &str, account: &str, secret: &str) -> Result<(), String> {
        let label = format!("--label={service} ({account})");
        let output = run("store", &[label.as_str()], service, account, Some(secret))?;
        if output.status.success() { Ok(()) } else { Err(failed(&output)) }
    }

    /// `clear` exits 0 whether or not an item matched.
    pub fn delete(service: &str, account: &str) -> Result<(), String> {
        let output = run("clear", &[], service, account, None)?;
        if output.status.success() || output.stderr.iter().all(u8::is_ascii_whitespace) { Ok(()) } else { Err(failed(&output)) }
    }

    /// The command that prints the value (both arguments already shell words).
    pub fn lookup_command(service: &str, account: &str) -> String {
        format!("{TOOL} lookup service {service} account {account} 2>/dev/null")
    }
}

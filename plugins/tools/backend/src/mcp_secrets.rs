//! What an outside MCP server needs that is not for the graph: the values of its environment
//! variables and request headers (an API key, an `Authorization`). They live in the macOS
//! Keychain, through Apple's `/usr/bin/security`, or on Linux in the Secret Service, through
//! `secret-tool`: one item per value, service `CortexCode MCP`, account `<server>:<kind>:<name>`.
//! The server's record in the graph holds the names only ([`crate::mcp_client`]).
//!
//! Every value goes there, not only the ones that look like secrets: nothing here guesses which
//! value is one.
//!
//! An item trusts the program that made it; this plugin's executable is signed anew by every build,
//! so an item it made itself would ask the person again after each update. `/usr/bin/security`
//! stays the same program: it makes and reads every item, so nothing asks. A value goes to it on
//! stdin, never on a command line. All of these calls block (they start a program and may wait for
//! the person): call them from `spawn_blocking`.

/// The item's service.
const SERVICE: &str = "CortexCode MCP";

/// An environment variable of a stdio server.
pub const ENV: &str = "env";
/// A request header of an HTTP server.
pub const HEADER: &str = "header";

fn account(server: &str, kind: &str, name: &str) -> String {
    format!("{server}:{kind}:{name}")
}

/// Whether the store can keep `text` and give it back unchanged: plain ASCII, no quote, backslash
/// or control character (the one line `security -i` reads).
pub fn keepable(text: &str) -> bool {
    !text.is_empty() && text.is_ascii() && !text.chars().any(|c| c == '"' || c == '\\' || c.is_control())
}

/// The value kept for `name`; None when there is none.
pub fn get(server: &str, kind: &str, name: &str) -> Result<Option<String>, String> {
    store::get(SERVICE, &account(server, kind, name))
}

/// Keep `value` for `name` (replacing what was kept).
pub fn set(server: &str, kind: &str, name: &str, value: &str) -> Result<(), String> {
    if !keepable(value) {
        return Err(format!("the value of {name} has a quote, a backslash or a character outside plain ASCII, which {} does not keep", store::STORE));
    }
    store::set(SERVICE, &account(server, kind, name), value)
}

/// Remove what was kept for `name`; nothing kept is not an error.
pub fn delete(server: &str, kind: &str, name: &str) -> Result<(), String> {
    store::delete(SERVICE, &account(server, kind, name))
}

/// The store's name in a sentence.
pub fn store_name() -> &'static str {
    store::STORE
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
}

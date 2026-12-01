//! Reading a server's output: lines without terminal colour codes, the address it says it serves
//! on, and the errors it prints while it builds.

use std::collections::VecDeque;

/// How many of the last lines a crash report carries.
pub const CRASH_LINES: usize = 40;

/// A line without terminal escape sequences (colours, cursor moves) and carriage-return redraws.
pub fn plain(line: &str) -> String {
    // A line redrawn in place keeps what was drawn last.
    let line = line.rsplit('\r').find(|part| !part.is_empty()).unwrap_or("");
    let mut out = String::with_capacity(line.len());
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        if c != '\u{1b}' {
            if !c.is_control() || c == '\t' {
                out.push(c);
            }
            continue;
        }
        match chars.peek() {
            // CSI: parameters, then one final byte in @..~.
            Some('[') => {
                chars.next();
                for next in chars.by_ref() {
                    if ('@'..='~').contains(&next) {
                        break;
                    }
                }
            }
            // OSC: up to BEL or ESC \.
            Some(']') => {
                chars.next();
                while let Some(next) = chars.next() {
                    if next == '\u{7}' {
                        break;
                    }
                    if next == '\u{1b}' {
                        chars.next();
                        break;
                    }
                }
            }
            Some(_) => {
                chars.next();
            }
            None => {}
        }
    }
    out
}

/// The local address a line says the server answers on (`Local: http://localhost:5173/`,
/// `Running on http://127.0.0.1:5000`), with `0.0.0.0` as `localhost`. Addresses of other
/// computers (`Network: http://192.168...`) and of documentation are not it.
pub fn printed_url(line: &str) -> Option<String> {
    let mut at = 0;
    while let Some(found) = line[at..].find("http") {
        let start = at + found;
        let rest = &line[start..];
        if rest.starts_with("http://") || rest.starts_with("https://") {
            let end = rest.find(|c: char| c.is_whitespace() || matches!(c, '"' | '\'' | '<' | '>' | '`' | ')' | ']' | ',')).unwrap_or(rest.len());
            let candidate = rest[..end].trim_end_matches(['.', ';', ':']);
            if crate::net::local(candidate) && crate::net::parse(candidate).is_some_and(|address| address.port > 0) {
                return Some(crate::net::reachable_url(candidate));
            }
            at = start + end.max(1);
        } else {
            at = start + 4;
        }
    }
    None
}

/// The program a shell's line says it could not find: `sh: vite: command not found`,
/// `bash: line 1: vite: command not found`, `sh: 1: vite: not found`, `zsh: command not found: vite`.
fn missing_program(line: &str) -> Option<String> {
    let line = line.trim();
    let name = match line.split_once("command not found: ") {
        Some((_, name)) => name,
        None => {
            let before = line.strip_suffix(": command not found").or_else(|| line.strip_suffix(": not found"))?;
            before.rsplit(": ").next()?
        }
    };
    let name = name.trim();
    (!name.is_empty() && !name.contains(char::is_whitespace)).then(|| name.to_owned())
}

/// Whether a line starts an error the server reports while it builds or serves.
pub fn error_start(line: &str) -> bool {
    let trimmed = line.trim_start();
    const MARKERS: &[&str] = &[
        "Internal server error",
        "error during build",
        "Failed to compile",
        "Failed to resolve import",
        "Module not found",
        "Module build failed",
        "Build failed",
        "Compiled with problems",
        "✘ [ERROR]",
        "[plugin:",
        "Unhandled Runtime Error",
        "Pre-transform error",
        "Transform failed",
        "Traceback (most recent call last)",
    ];
    MARKERS.iter().any(|marker| trimmed.contains(marker))
        || trimmed.starts_with("ERROR")
        || trimmed.starts_with("Error:")
        || trimmed.starts_with("error:")
        || trimmed.starts_with("error ")
        || trimmed.starts_with("⨯ ")
        || trimmed.starts_with("SyntaxError")
        || trimmed.starts_with("TypeError")
        || trimmed.starts_with("ReferenceError")
        || trimmed.contains(": error TS")
        || trimmed.contains("[vite] error")
}

/// The output read so far: the last lines (for a crash), the address printed, the error being read.
#[derive(Default)]
pub struct Reader {
    /// Whole lines consumed from the run's output.
    pub consumed: u64,
    pub last: VecDeque<String>,
    pub printed: Option<String>,
    /// The error block being read: its lines.
    block: Vec<String>,
    /// The last error reported, so the same one printed again is not reported twice in a row.
    reported: Option<String>,
}

impl Reader {
    /// Take one plain line; an error block that ended with it is answered.
    pub fn line(&mut self, line: String) -> Option<String> {
        if self.printed.is_none() {
            self.printed = printed_url(&line);
        }
        self.last.push_back(line.clone());
        while self.last.len() > CRASH_LINES {
            self.last.pop_front();
        }
        let mut done = None;
        if self.block.is_empty() {
            if error_start(&line) {
                self.block.push(line);
            }
        } else if line.trim().is_empty() {
            done = self.finish();
        } else if error_start(&line) && !line.starts_with(char::is_whitespace) && self.block.len() > 1 {
            // A new error right after the last one.
            done = self.finish();
            self.block.push(line);
        } else {
            self.block.push(line);
        }
        done
    }

    /// The error being read, when the output paused: the server printed all it had.
    pub fn flush(&mut self) -> Option<String> {
        if self.block.is_empty() { None } else { self.finish() }
    }

    fn finish(&mut self) -> Option<String> {
        let text = std::mem::take(&mut self.block).join("\n").trim().to_owned();
        if text.is_empty() || self.reported.as_deref() == Some(text.as_str()) {
            return None;
        }
        self.reported = Some(text.clone());
        Some(text)
    }

    /// The program a shell said it could not find, from the last lines (the newest wins): the
    /// command's own program, or one a script of it runs (seen: `npm run dev` with the project's
    /// packages not installed ended with 127 for `vite`, and `npm` was reported missing).
    pub fn not_found(&self) -> Option<String> {
        self.last.iter().rev().find_map(|line| missing_program(line))
    }

    /// The last lines, for a crash report.
    pub fn tail(&self) -> String {
        self.last.iter().cloned().collect::<Vec<_>>().join("\n")
    }

    /// A new run starts: nothing of the old one counts.
    pub fn reset(&mut self) {
        *self = Reader::default();
    }
}

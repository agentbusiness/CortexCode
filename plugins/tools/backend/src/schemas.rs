//! Model-facing tool specs and the usage guide. Both are stable for the life of a session (changing
//! them would invalidate the prompt cache); only the edit format chosen per context varies.

use cc_protocol::contracts::model::ToolSpec;
use cc_protocol::contracts::tools::SchemasResult;
use serde_json::{Value, json};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EditFormat {
    Hashline,
    Replace,
    Whole,
}

impl EditFormat {
    pub fn parse(text: Option<&str>) -> EditFormat {
        match text.map(str::trim) {
            Some("replace") | Some("str_replace") => EditFormat::Replace,
            Some("whole") | Some("write") => EditFormat::Whole,
            _ => EditFormat::Hashline,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            EditFormat::Hashline => "hashline",
            EditFormat::Replace => "replace",
            EditFormat::Whole => "whole",
        }
    }
}

fn intent() -> Value {
    json!({"type": "string", "description": "What this call is for, in a few words (the user sees it)."})
}

/// Every URI `read` takes, with what it gives. The one place they are listed for the model.
const READ_PATH: &str = "What to read: a file or folder relative to the workspace (a file may end in a line range: src/app.ts:120-180, or name one definition: src/app.ts#Cart::total), or one of these.\n\
Find code by meaning: graph://search/<words>.\n\
One function or class, by its name: symbol://<name> (its code, what it takes and returns), graph://used-by/<name> (every place that uses it), graph://uses/<name> (everything it uses), graph://impact/<name> (what a change to it reaches), graph://path/<name>/<name> (how two relate), outline://<path> (what a file contains). For a Python local value before a line executes: graph://value/<path>?line=<line>&name=<variable>.\n\
Language server, at path:line:col: definition://<path:line:col>, references://<path:line:col> (every use), hover://<path:line:col> (type and docs), diagnostics://<path> (errors; diagnostics:// for every file).\n\
Host: artifact://<id> (a saved long output; may end in :range), task://<id> and agent://<name> (background agents and their tasks), board:// (messages between agents), schedule:// (routines: what runs on a clock), rule:// (project rules), skill://<plugin>/<name> (a how-to).\n\
{online}\n\
Another repository, read-only (<project>: its name or path): <project>:<path>, graph://<project>/search/<words>, symbol://<project>/<name>, outline://<project>/<path>.";

/// The online reads, or (offline) only the local notes: an offline project is not shown a fetch it
/// cannot use (seen: a model trying a PR's URL three ways in a workspace without network).
fn read_path(offline: bool) -> String {
    let online = if offline {
        "Research notes (local): research://notes/<topic>."
    } else {
        "Online: research://search/<words>, research://fetch/<url> (a page or PDF as text), research://notes/<topic>."
    };
    READ_PATH.replace("{online}", online)
}

pub fn read_spec(offline: bool) -> ToolSpec {
    ToolSpec {
        name: "read".to_owned(),
        // Online reads named in the description: a model that wants to go online picks its tool by
        // what the tools say they do (seen: a call named `research` with read's arguments).
        description: if offline {
            "See a file or folder, or find code by meaning or name. For exact text, use run with grep -rn."
        } else {
            "See a file or folder, find code by meaning or name, search online. Exact text: run grep -rn."
        }
        .to_owned(),
        parameters: json!({
            "type": "object",
            "properties": {
                "intent": intent(),
                "path": {"type": "string", "description": read_path(offline)},
                "range": {"type": "string", "description": "Lines to read: 50 (from line 50 on), 50-120, 50+30 (30 lines from line 50), or 5-16,40-52. Without a range a long file comes back as an outline of its definitions."}
            },
            "required": ["intent", "path"]
        }),
    }
}

pub fn edit_spec(format: EditFormat) -> ToolSpec {
    let path = json!({"type": "string", "description": "File to change, relative to the workspace; a one-off probe: `tmp/<name>`."});
    let content = json!({"type": "string", "description": "The whole text of a new file or a file of empty stubs, without read's N:hhhh| prefixes. An existing file is changed by `edits`, only where it needs changing."});
    let (description, properties) = match format {
        EditFormat::Hashline => (
            "Change a read file by N:hhhh anchors, at most two top-level definitions a call. New file: `content`.",
            json!({
                "intent": intent(),
                "path": path,
                "edits": {
                    "type": "array",
                    "description": "The changes to one or two top-level definitions of the file (a class with its methods is one): checked against the current file and applied together, or none is. If the file changed since your read, nothing is written and you get its current lines with fresh anchors. E.g. {\"op\":\"replace\",\"at\":\"12:ab3k\",\"to\":\"14:cd7m\",\"text\":\"...\"}.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "op": {"type": "string", "enum": ["replace", "insert_after", "insert_before", "delete"], "description": "replace or delete lines at..to; insert text after or before line at."},
                            "at": {"type": "string", "description": "Anchor of the (first) line. \"0\" means before line 1 (insert_after only)."},
                            "to": {"type": "string", "description": "Anchor of the last line of a range (replace, delete); leave out for one line."},
                            "text": {"type": "string", "description": "The new lines, without N:hhhh| prefixes (replace, insert_after, insert_before)."}
                        },
                        "required": ["op", "at"]
                    }
                },
                "content": content
            }),
        ),
        EditFormat::Replace => (
            "Change a read file by exact text, at most two top-level definitions per call. New file: `content`.",
            json!({
                "intent": intent(),
                "path": path,
                "old": {"type": "string", "description": "Exact text to replace, without read's N:hhhh| prefixes. It must match the file exactly once, whitespace included (or set all)."},
                "new": {"type": "string", "description": "Replacement text."},
                "all": {"type": "boolean", "description": "Replace every occurrence."},
                "content": content
            }),
        ),
        EditFormat::Whole => (
            "Write one whole file: its complete new text.",
            json!({"intent": intent(), "path": path, "content": content}),
        ),
    };
    let required = match format {
        EditFormat::Whole => json!(["intent", "path", "content"]),
        _ => json!(["intent", "path"]),
    };
    ToolSpec {
        name: "edit".to_owned(),
        description: description.to_owned(),
        parameters: json!({"type": "object", "properties": properties, "required": required}),
    }
}

pub fn terminal_spec() -> ToolSpec {
    ToolSpec {
        name: "terminal".to_owned(),
        description: "Only for a program that waits for input or redraws (REPL, editor, ssh). Everything else: run.".to_owned(),
        parameters: json!({
            "type": "object",
            "properties": {
                "intent": intent(),
                "action": {
                    "type": "string",
                    "enum": ["open", "send", "read", "close"],
                    "description": "open starts one (your shell, or `program`) and returns its id and screen; send types `keys` and returns the screen once it stops changing (or matches `until`); read returns the screen (▌ marks the cursor); close ends it. The user sees these terminals."
                },
                "id": {"type": "string", "description": "The id open returned (send, read, close)."},
                "keys": {"type": "string", "description": "What to type (send): text plus <Enter>, <Tab>, <Esc>, <BS>, <Up>, <Down>, <Left>, <Right> and <C-c> (any <C-letter>); <lt> types `<`. E.g. \"python3<Enter>\", \"<C-c>\"."},
                "until": {"type": "string", "description": "Return as soon as the screen matches this regex (e.g. a prompt)."},
                "wait_ms": {"type": "integer", "description": "Longest wait for the screen (default 10000, at most 600000)."},
                "program": {"type": "string", "description": "open: a command line to run instead of your shell (e.g. `git rebase -i HEAD~3`); the terminal ends when it exits."}
            },
            "required": ["intent", "action"]
        }),
    }
}

pub fn run_spec() -> ToolSpec {
    ToolSpec {
        name: "run".to_owned(),
        description: "Run bash: build, test, grep, scripts. Project files: read with read, change with edit; no cat, sed.".to_owned(),
        parameters: json!({
            "type": "object",
            "properties": {
                "intent": intent(),
                "command": {"type": "string", "description": "The command line. Every run starts in the repository root: a cd lasts for this command only, exports carry over. A failing test run shows its counts and every failing test with its error; the whole output is artifact://<id>. Long output is saved whole as artifact://<id>: you see its head and tail and can read any range of it."},
                "timeout_ms": {"type": "integer", "description": "Kill the command and everything it started after this many milliseconds (default 600000)."},
                "background": {"type": "boolean", "description": "Start as a background job (servers, watchers, long builds) and return at once; you are woken when it exits."},
                "wake": {
                    "type": "object",
                    "description": "Background jobs: also wake you when output matches `pattern` (regex) or after `silence_s` seconds without output.",
                    "properties": {"pattern": {"type": "string", "description": "Regex in rolling 64 KiB output windows; full output stays in the artifact."}, "silence_s": {"type": "number"}}
                },
                "cwd": {"type": "string", "description": "Run this one command in another directory."},
                "permission": {"type": "string", "description": "Only for an install, another write outside the workspace, or a program the sandbox cannot start: why this command needs it, e.g. \"install the image library the thumbnails need\". Commands may write only in the workspace, temp dirs, package caches and your Python venv (python and pip use it, so `pip install` needs no flags). An install changes the user's machine, so in ask mode the user is asked first; then the command runs with writes anywhere. Never for what commands may do already."}
            },
            "required": ["intent", "command"]
        }),
    }
}

/// `mockup`: one screen of a mockup, written whole as HTML (and CSS). Run by [`crate::design`].
pub fn mockup_spec() -> ToolSpec {
    ToolSpec {
        name: "mockup".to_owned(),
        description: "Write or change one screen of a mockup. For project files use edit.".to_owned(),
        parameters: json!({
            "type": "object",
            "properties": {
                "intent": intent(),
                "name": {"type": "string", "description": "The screen's name as the person would say it, e.g. \"Export\"."},
                "html": {"type": "string", "description": "The screen's whole HTML: the markup inside the body, with real texts. Use the project's style and part names the stage message lists; no scripts, no outside files."},
                "css": {"type": "string", "description": "The screen's own CSS, when it needs more than the project's styles."},
                "mockup_id": {"type": "string", "description": "The mockup to add the screen to or change it in (from an earlier result). Leave out to start a new mockup."},
                "screen": {"type": "string", "description": "The screen to change (from an earlier result). Leave out to add a new screen."},
                "title": {"type": "string", "description": "A new mockup's title, e.g. \"Export dialog\"."}
            },
            "required": ["intent", "name", "html"]
        }),
    }
}

/// `look`: a page, a part of it or a mockup screen as a picture. Run by [`crate::design`].
pub fn look_spec() -> ToolSpec {
    ToolSpec {
        name: "look".to_owned(),
        description: "See a page, one part of it, or a mockup screen as a picture. For text use read.".to_owned(),
        parameters: json!({
            "type": "object",
            "properties": {
                "intent": intent(),
                "target": {"type": "string", "description": "What to see: tab:<id> (a page you opened with `cx browser open <url>`, as it is in view), tab:<id> <selector or ref=N> (one part of it), or screen:<mockup_id>/<screen_id> (a mockup screen as it is now)."}
            },
            "required": ["intent", "target"]
        }),
    }
}

/// `image`: make a picture, or change one. Run by [`crate::image`] through the image plugin; offered
/// only while this computer makes pictures ([`with_image_tool`]).
pub fn image_spec() -> ToolSpec {
    ToolSpec {
        name: "image".to_owned(),
        description: "Make or change a picture (use mockup for screens)".to_owned(),
        parameters: json!({
            "type": "object",
            "properties": {
                "intent": intent(),
                "prompt": {"type": "string", "description": "What the picture shows, or with `edit` what should change: the person's words first, then subject, place, light, kind of picture. Colours and mood of the project are added for you."},
                "size": {"type": "string", "enum": ["square", "wide", "tall", "banner", "icon"], "description": "The place it fills: wide for a hero, banner for a thin band, square for a card, tall for a phone or poster, icon for an app icon. Default square."},
                "count": {"type": "integer", "description": "1 to 4 variants; 2 to 4 when the person should choose. Default 1."},
                "edit": {"type": "string", "description": "The picture to change: its key from an earlier result (picture:pic-…). Leave out to make a new picture."},
                "region": {
                    "type": "object",
                    "description": "With `edit`: only this part changes, as fractions of the width and height from the top left, e.g. {\"x\":0.6,\"y\":0.1,\"w\":0.3,\"h\":0.3}.",
                    "properties": {"x": {"type": "number"}, "y": {"type": "number"}, "w": {"type": "number"}, "h": {"type": "number"}}
                }
            },
            "required": ["intent", "prompt"]
        }),
    }
}

/// The guide's line for `image` in the "which tool" list, and how its result reads.
const IMAGE_WHICH: &str = "image: to make a picture for the work (a hero, an illustration, a product shot, an icon) or to change one by its key. Screens are drawn with mockup; icons in the interface are SVG or the project's icon set.";
const IMAGE_READS: &str = "- image: one line naming each picture (picture:pic-…) and the next step; the pictures themselves come with the result, several as one sheet left to right, then top to bottom.\n";
/// Where the "how results read" list ends, in [`guide`].
const BEFORE_FAILURE_LINE: &str = "- A failure says what went wrong; its last sentence is the next step.\n";

/// Add the `image` tool to `result`: its spec, its version and its lines in the guide (the next
/// number of the "which tool" list, and how its result reads).
pub fn with_image_tool(result: &mut SchemasResult) {
    if result.tools.iter().any(|spec| spec.name == "image") {
        return;
    }
    result.tools.push(image_spec());
    result.versions["image"] = json!("image@1");
    let guide = &mut result.guide;
    if let Some(at) = guide.find(AFTER_WHICH_TOOL) {
        // The next number after the list's last numbered line.
        let list_start = guide.find("Which tool:\n").unwrap_or(0);
        let next = guide[list_start..at].lines().filter_map(|line| line.split_once(". ").and_then(|(number, _)| number.trim().parse::<u32>().ok())).max().unwrap_or(0) + 1;
        guide.insert_str(at, &format!("{next}. {IMAGE_WHICH}\n"));
    }
    if let Some(at) = guide.find(BEFORE_FAILURE_LINE) {
        guide.insert_str(at, IMAGE_READS);
    }
}

/// `form`: a small form the person fills in; its answers are the result. Run by [`crate::design`]
/// (the check and repair of the fields) and shown by the chat flow.
pub fn form_spec() -> ToolSpec {
    ToolSpec {
        name: "form".to_owned(),
        description: "Ask the person with a small form. For one free answer just ask.".to_owned(),
        parameters: json!({
            "type": "object",
            "properties": {
                "intent": intent(),
                "title": {"type": "string", "description": "What the form asks, in a few words, e.g. \"How should the export look?\"."},
                "fields": {
                    "type": "array",
                    "description": "The questions, in order. E.g. {\"name\":\"format\",\"label\":\"File format\",\"kind\":\"choice\",\"options\":[\"CSV\",\"JSON\"]}.",
                    "items": {
                        "type": "object",
                        "properties": {
                            "name": {"type": "string", "description": "The answer's name in the result, e.g. format."},
                            "label": {"type": "string", "description": "The question as the person reads it."},
                            "kind": {"type": "string", "enum": ["text", "choice", "multi", "toggle"], "description": "text: a free line; choice: one of `options`; multi: any of `options`; toggle: yes or no."},
                            "options": {"type": "array", "items": {"type": "string"}, "description": "What can be chosen (choice, multi)."},
                            "default": {"description": "The answer filled in at first: a text, an option, a list of options, or true/false."}
                        },
                        "required": ["name", "label", "kind"]
                    }
                },
                "submit": {"type": "string", "description": "The button's word (default Send)."}
            },
            "required": ["intent", "title", "fields"]
        }),
    }
}

/// What spans the tools: which tool for what, and how each result reads; each tool's own
/// mechanics are in its description (said once, there).
pub fn guide(format: EditFormat, offline: bool) -> String {
    let anchors = match format {
        EditFormat::Hashline => {
            "  N:hhhh (the line number and a four-character tag of the line's text) is the line's anchor: edit names lines by anchor, never by bare line number, and an anchor stops matching once its line changes."
        }
        EditFormat::Replace | EditFormat::Whole => "  The N:hhhh| prefix is not part of the file: leave it out of what you send to edit.",
    };
    let change = match format {
        EditFormat::Hashline => "each function it changed, whole, as it is now (other code: the changed lines and 2 around them), with new anchors; then any lines it removed",
        EditFormat::Replace | EditFormat::Whole => "each function it changed, whole, as it is now (other code: the changed lines and 2 around them); then any lines it removed",
    };
    // Local first: the project answers most questions, and the network is used only when it cannot
    // (seen: a request naming a pull request sent the model to the network before the code).
    let network = if offline {
        "This project has no network: commands cannot reach the internet, research://search and research://fetch do not answer, and nothing can be installed or downloaded. To find out how something works, use the project's files."
    } else {
        "To find out how something works (the code, an API, a tool), look in the project first: its files, docs and tests, graph://search. Go online only when the project cannot answer: read research://search/<words>, then read research://fetch/<url> for the page that answers it."
    };
    let read_for = if offline {
        "to see a file or folder, and to find code by meaning or by name (below)"
    } else {
        "to see a file or folder, to find code by meaning or by name (below), and to search and read online (research://search/<words>, research://fetch/<url>)"
    };
    let (how, fresh) = match format {
        EditFormat::Hashline => ("by anchors", ", with new anchors"),
        EditFormat::Replace | EditFormat::Whole => ("by exact text (old, new)", ""),
    };
    format!(
        "Which tool:\n\
1. read: {read_for}.\n\
2. edit: to change or write a file (below).\n\
3. run: to build, test, run a script, list files or search exact text (`grep -rn`). cat, head, tail, sed and here-documents on project files are blocked in run: read a project file with read, change it with edit. Check your change with the project's own tests that cover it and by running what the user asked to run; add a test when the request asks for one or the project already tests that code. Run a check whole: no `| tail` or `| grep`, the result shows each failure. A one-off try (call a function, print a value) is a file in `tmp/`, run from the project.\n\
4. terminal: only for a program that waits for input or redraws the screen. Everything else: run.\n\
5. An install, another write outside the workspace, or a program the sandbox cannot start (\"Operation not permitted\"): run the command that does it with `permission` saying why. An install changes the user's machine, so in ask mode the user is asked first; use it only when the task needs it. Never change the user's shell setup or tool settings (dotfiles, global config) to get a command through.\n\
6. {network}\n\
7. Git: a commit or push request is permission for its normal steps, including staging. Use run without `permission`; do not ask again. Only commit or push when requested. Destructive actions (discard edits, delete refs, rewrite history, force push) get a separate confirmation before running.\n\
8. mockup: to draw a screen of an interface before it is built: one call writes one screen whole. Project files are changed with edit.\n\
9. look: to see how something looks: a page you opened (`cx browser open <url>` prints its tab id), one part of it, or a mockup screen. For what a page says, read its text.\n\
10. form: to ask the person several things at once, or to let them pick from options. One free question is asked in your reply.\n\
Give every call a short `intent` first.\n\
\n\
Working with files:\n\
1. Read a file before you change it: its lines come numbered (N:hhhh|). A long file shows its definitions; read one of them with `path#Name`.\n\
2. Change an existing file with edit {how}, one or two top-level definitions per call (a class with its methods is one). Never rewrite, reformat or clean up code that works, and never write a file with working code whole again: code the task does not touch stays exactly as it is, unless the user asks to change it.\n\
3. The result shows each changed function as it is now{fresh}: your next edit uses that. Read the file again only after a command changed it.\n\
4. Write whole with `content` only a new file, a file of empty stubs, or a probe in the scratch folder `tmp/` (`tmp/<name>`, as often as you like; git ignores it).\n\
5. A refused edit wrote nothing: its message shows the current lines and what to send instead.\n\
6. Keep every existing name (function, type, field, variable, module, file): other code and other agents' tasks use it. Rename, move or delete one only when the task asks for it, and then change every use listed by graph://used-by/<name> in the same turn.\n\
7. Every edit and command is recorded and can be undone: `cx changed` lists your steps with their numbers, `cx undo --step N` puts back what step N changed. So try the change and run the check; a try that went wrong is one undo, not a reason to read more first.\n\
\n\
How results read:\n\
- A file: `path:` and then its lines as N:hhhh|text.\n{anchors}\n  A long file shows only its definitions; ⋮ N-M marks lines left out: read path:N-M to see them.\n\
- A folder: one entry per line; a name ending in / is a folder.\n\
- edit: {change}, then the file's errors, or `No errors.` and the next step.\n\
- run: the command's output, then `[exit N]`: exit 0 means it succeeded. A long output is cut in the middle: `[N lines not shown: read artifact://<id>:A-B for them]`.\n\
- A code result: one line, `path:line  signature — what it does`.\n\
- A call result: `path:line  in <function>: <calling line>` (used-by) or `path:line  calls <function>: <calling line>` (uses).\n\
- A value trace: source locations and statements, then the possible input origins and what was not followed.\n\
- mockup: one line naming the saved screen (screen:<mockup_id>/<screen_id>) and its version, then the next step.\n\
- look: one line saying what the picture shows; the picture itself comes with the result.\n\
- form: the person's answers, one `name: value` line each; `(no answer)` for a field left empty.\n\
- `…(masked <kind>)`: a secret value hidden from you (a key, a token, a password). Leave the line that holds it as it is.\n\
- A failure says what went wrong; its last sentence is the next step.\n\
\n\
Find code:\n\
- By meaning first: read graph://search/<words>. When nothing fits, search again with other words. Exact text: `grep -rn <text> .` in run.\n\
- A result names its code: read it with symbol://<name>. What else read takes (who uses a name, what a change reaches, a file's outline) is listed once, in read's `path`.\n\
- Before you change what a function takes or returns, read graph://used-by/<name>: every call listed there changes with it.\n\
\n\
`cx` (on PATH, through run) reaches background agents, their tasks, the board, the code graph, the browser and CortexCode's own plugins; `cx tools` lists its commands, and `cx research deep <topic>` runs a cited research job. To change how CortexCode itself works, edit its skills, prompts and texts in `$CORTEX_HOME/live/plugins/<id>/` (`data/` or `backend/data/`): an edit is live at once.\n"
    )
}

/// The guide's line about tools of outside MCP servers. It is in the guide only while such tools
/// are in the list: a guide names no tool the model does not have.
pub const OUTSIDE_TOOLS: &str = "11. <server>__<tool>: a tool of a server the person added. Use it when the request is about that service; its result is the server's own answer.";

/// Where the numbered "which tool" list ends, in [`guide`].
const AFTER_WHICH_TOOL: &str = "Give every call a short `intent` first.\n";

/// Add [`OUTSIDE_TOOLS`] to `guide` as the last line of its "which tool" list.
pub fn with_outside_tools(guide: &mut String) {
    if guide.contains(OUTSIDE_TOOLS) {
        return;
    }
    match guide.find(AFTER_WHICH_TOOL) {
        Some(at) => guide.insert_str(at, &format!("{OUTSIDE_TOOLS}\n")),
        None => guide.push_str(&format!("{OUTSIDE_TOOLS}\n")),
    }
}

/// `run` for a lead session: it looks and checks; agents change the files.
pub fn lead_run_spec() -> ToolSpec {
    let mut spec = run_spec();
    spec.description = "Run bash to look and check: tests, grep, git status, cx. Agents change the files.".to_owned();
    spec
}

/// The guide of a lead session while frontier agents do the work (docs/FRONTIER-AGENTS.md).
pub fn lead_guide(offline: bool) -> String {
    let network = if offline {
        "This project has no network: research://search and research://fetch do not answer."
    } else {
        "To find out how something works, look in the project first (its files, docs, tests, graph://search); go online only when it cannot answer (research://search/<words>, then research://fetch/<url>)."
    };
    format!(
        "You lead this work: agents change the files, you plan, watch and direct them.\n\
\n\
Which tool:\n\
1. read: to see a file or folder, and to find code by meaning (graph://search/<words>) or by name (symbol://<name>).\n\
2. run: to run the project's checks, search exact text (`grep -rn`), read git's state, and reach the agents with `cx` (`cx tools` lists its commands).\n\
3. Never change a file yourself, not even one line, and not through run: write what should change as a task for an agent.\n\
4. {network}\n\
Give every call a short `intent` first.\n\
\n\
How results read:\n\
- A file: `path:` and then its lines as N:hhhh|text. A long file shows only its definitions; read path:N-M for lines left out.\n\
- run: the command's output, then `[exit N]`: exit 0 means it succeeded. A long output is saved whole as artifact://<id>.\n\
- A code result: one line, `path:line  signature — what it does`.\n\
- A failure says what went wrong; its last sentence is the next step.\n"
    )
}

/// The tool specs and guide of a lead session while frontier agents do the work: read and run.
pub fn lead_schemas(offline: bool) -> SchemasResult {
    SchemasResult {
        tools: vec![read_spec(offline), lead_run_spec()],
        versions: json!({"read": "read@1", "run": "run-lead@1"}),
        guide: lead_guide(offline),
    }
}

/// The tool specs and guide for a workspace (`offline`: it holds the offline marker).
pub fn schemas(format: EditFormat, offline: bool) -> SchemasResult {
    SchemasResult {
        tools: vec![read_spec(offline), edit_spec(format), run_spec(), terminal_spec(), mockup_spec(), look_spec(), form_spec()],
        versions: json!({"read": "read@1", "edit": format!("edit-{}@1", format.name()), "run": "run@1", "terminal": "terminal@1", "mockup": "mockup@1", "look": "look@1", "form": "form@1"}),
        guide: guide(format, offline),
    }
}

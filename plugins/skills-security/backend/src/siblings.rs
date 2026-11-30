//! The same mistake elsewhere: what the host gathers after a finding is fixed, with no model step,
//! and the records it writes for each place a session then judges.
//!
//! 1. **The change.** The fixing session's own steps in the workspace's step log
//!    (`tools.timeline` for the session, `tools.timeline.diff` per file): the lines the fix took
//!    out and the condition it put in. The finding's stored commit is the one before the fix, so
//!    it is never read as the change.
//! 2. **The places.** The code graph's search on the fixed line and on its function's name (a
//!    renamed copy is close in meaning, not in spelling), and who calls that function, directly
//!    and through one more call. One place per function, without the fixed function itself, tests,
//!    and any place a finding already stands on.
//! 3. **The record.** A place is a finding with `source: variant` and `variant_of` the fixed one;
//!    its verdict is `found`, `ruled_out` or `unknown`, with one sentence of reason.

use crate::store::get;
use crate::triage::is_test_path;
use cc_protocol::contracts::memory::{EdgesResult, ImpactResult, OutlineResult, SearchResult, SecurityFinding, SecurityTraceStep, SymbolRef, methods as memory};
use cc_protocol::contracts::security::variant;
use cc_protocol::contracts::tools::{TimelineDiffParams, TimelineDiffResult, TimelineParams, TimelineResult, methods as tools};
use cc_protocol::{Ctx, RpcError, codes};
use serde_json::json;
use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path, PathBuf};

/// How many of the nearest symbols each of the two searches gives: the ones closest to the fixed
/// line and to its function. Callers are all taken.
const NEAREST: u32 = 8;

/// Every status a finding can have, for "is a finding already recorded at this place".
pub const EVERY_STATUS: [&str; 7] = ["open", "fixing", "accepted", "fixed", "verified", "gone", variant::NOTED];

/// One place to compare with the fix: a function of the project.
#[derive(Debug, Clone, PartialEq)]
pub struct Candidate {
    /// The id its record gets (`<class>:<file>:<function>`, as an audit's fingerprint).
    pub id: String,
    pub path: String,
    pub name: String,
    pub start_line: u32,
    pub end_line: u32,
    /// Why it is listed, as the brief says it (`it calls save_upload`).
    pub why: String,
}

impl Candidate {
    pub fn place(&self) -> String {
        format!("{}:{}", self.path, self.start_line)
    }
}

/// The fixing session's change, as the step log holds it.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Change {
    pub first_step: u64,
    pub last_step: u64,
    /// The unified diffs of the files the fix changed, the fixed file first.
    pub diff: String,
}

/// One search: the fixed finding, its change, the places, and where the judging session is.
#[derive(Debug, Clone)]
pub struct Job {
    pub project_id: String,
    pub root: PathBuf,
    pub fixed: SecurityFinding,
    pub change: Change,
    pub candidates: Vec<Candidate>,
    pub session_id: String,
    pub flow: String,
    /// The place the session is judging now, whether its verdict came, and when its step began
    /// (`started` once the flow took the step's turn and runs it).
    pub at: usize,
    pub answered: bool,
    pub started: bool,
    pub step_ms: u64,
    pub found: u32,
    pub ruled_out: u32,
    pub unknown: u32,
}

impl Job {
    /// What the search found, for the fixed finding's history.
    pub fn summary(&self) -> String {
        let places = |count: u32| format!("{count} place{}", if count == 1 { "" } else { "s" });
        format!(
            "searched for the same mistake elsewhere: {} found, {} ruled out, {} could not be told",
            places(self.found),
            self.ruled_out,
            self.unknown
        )
    }
}

/// Whether a failure is the other side being away for now (the search is tried again later).
pub fn transient(error: &RpcError) -> bool {
    matches!(error.code.as_str(), codes::UNAVAILABLE | codes::TIMEOUT)
}

/// A failure that is not "away for now" means "nothing there".
fn soft<T>(outcome: Result<T, RpcError>) -> Result<Option<T>, RpcError> {
    match outcome {
        Ok(value) => Ok(Some(value)),
        Err(error) if transient(&error) => Err(error),
        Err(_) => Ok(None),
    }
}

/// Whether a fixed finding's mistake can be looked for elsewhere: a fix made in a session, on a
/// line of code (a package upgrade and a sweep's structural check have no other place in the code),
/// not a variant itself (no chains), and not searched before.
pub fn searchable(finding: &SecurityFinding) -> bool {
    finding.status == "fixed"
        && finding.source != variant::SOURCE
        && finding.variant_of.is_none()
        && finding.variants_searched_ms.is_none()
        && finding.session_id.as_deref().is_some_and(|session| !session.is_empty())
        && finding.sink_path.as_deref().is_some_and(|path| !path.is_empty())
        && finding.sink_package.is_none()
        && finding.quick_fix.is_none()
        && finding.class != "dependencies"
        && !matches!(finding.source.as_str(), "sweep" | "watch")
}

fn relative(path: &str) -> &str {
    path.trim_start_matches("./")
}

// ---- the change -------------------------------------------------------------------------------------

/// The change the fixing session made in its workspace: the session's own steps that still stand
/// (the model's edits; a command's effects only when it edited nothing), one diff per file over
/// those steps. None when the log holds no such step.
pub async fn change_of(ctx: &Ctx, workspace: &str, session_id: &str, sink_path: &str) -> Result<Option<Change>, RpcError> {
    let params = TimelineParams { workspace: workspace.to_owned(), session_id: Some(session_id.to_owned()), ..Default::default() };
    let log: TimelineResult = get(ctx, tools::TIMELINE, serde_json::to_value(&params)?).await?;
    let standing = |label: &str| log.records.iter().filter(|step| !step.undone && step.label == label && !step.files.is_empty()).collect::<Vec<_>>();
    let mut steps = standing("edit");
    if steps.is_empty() {
        steps = standing("run");
    }
    // Path -> the first and last step that touched it. A test proves the fix; it is not the fix.
    let mut ranges: BTreeMap<String, (u64, u64)> = BTreeMap::new();
    for step in &steps {
        for file in step.files.iter().filter(|file| !file.binary && !is_test_path(&file.path)) {
            let range = ranges.entry(file.path.clone()).or_insert((step.seq, step.seq));
            range.0 = range.0.min(step.seq);
            range.1 = range.1.max(step.seq);
        }
    }
    let sink = relative(sink_path);
    let mut paths: Vec<&String> = ranges.keys().collect();
    paths.sort_by_key(|path| (relative(path) != sink, (*path).clone()));
    let mut diffs = Vec::new();
    let mut first_step = u64::MAX;
    let mut last_step = 0;
    for path in paths {
        let (from_seq, to_seq) = ranges[path];
        let params = TimelineDiffParams { workspace: workspace.to_owned(), path: path.clone(), from_seq, to_seq: Some(to_seq) };
        let Some(answer) = soft(get::<TimelineDiffResult>(ctx, tools::TIMELINE_DIFF, serde_json::to_value(&params)?).await)? else { continue };
        if answer.binary || answer.diff.trim().is_empty() {
            continue;
        }
        first_step = first_step.min(from_seq);
        last_step = last_step.max(to_seq);
        diffs.push(answer.diff.trim_end().to_owned());
    }
    if diffs.is_empty() {
        return Ok(None);
    }
    Ok(Some(Change { first_step, last_step, diff: diffs.join("\n") }))
}

// ---- the places -------------------------------------------------------------------------------------

/// The kinds of symbol that hold code to compare (as the code graph names what can be called).
fn holds_code(kind: &str) -> bool {
    matches!(kind, "function" | "method" | "component" | "macro" | "shell_function")
}

/// The function a finding's fingerprint names (`<class>:<file>:<function>`), lowercase as written.
fn fingerprint_function(id: &str) -> String {
    id.rsplit(':').next().unwrap_or_default().trim().to_ascii_lowercase()
}

/// A fingerprint's characters: lowercase letters, digits and `. _ : / @ + -`.
fn fingerprint(class: &str, path: &str, name: &str) -> String {
    format!("{class}:{path}:{name}").to_ascii_lowercase().chars().map(|c| if c.is_ascii_lowercase() || c.is_ascii_digit() || matches!(c, '.' | '_' | ':' | '/' | '@' | '+' | '-') { c } else { '-' }).collect()
}

/// The places to compare with a fixed finding, the closest first; `known` is every finding the
/// project has (a place one already stands on is not asked about again).
pub async fn candidates(ctx: &Ctx, project_id: &str, fixed: &SecurityFinding, known: &[SecurityFinding]) -> Result<Vec<Candidate>, RpcError> {
    let sink_path = relative(fixed.sink_path.as_deref().unwrap_or_default()).to_owned();
    let sink_line = fixed.sink_line.unwrap_or(0);
    let wanted = fingerprint_function(&fixed.id);
    // The fixed function: the one the fingerprint names in the sink's file, else the one around the line.
    let outline = soft(get::<OutlineResult>(ctx, memory::OUTLINE, json!({"project_id": project_id, "path": sink_path})).await)?.map(|outline| outline.symbols).unwrap_or_default();
    let code: Vec<&SymbolRef> = outline.iter().filter(|symbol| holds_code(&symbol.kind)).collect();
    let named = code.iter().find(|symbol| !wanted.is_empty() && (symbol.name.eq_ignore_ascii_case(&wanted) || symbol.qname.to_ascii_lowercase().ends_with(&wanted)));
    let around = code.iter().filter(|symbol| symbol.start_line <= sink_line && sink_line <= symbol.end_line).min_by_key(|symbol| symbol.end_line.saturating_sub(symbol.start_line));
    let function: Option<SymbolRef> = named.or(around).map(|symbol| (*symbol).clone());
    let name = function.as_ref().map(|symbol| symbol.name.clone()).unwrap_or_else(|| wanted.clone());

    let mut listed: Vec<(SymbolRef, String)> = Vec::new();
    let search = |text: String| json!({"project_id": project_id, "text": text, "limit": NEAREST});
    if let Some(line) = fixed.sink_text.as_deref().map(str::trim).filter(|line| line.chars().count() >= 8) {
        if let Some(found) = soft(get::<SearchResult>(ctx, memory::SEARCH, search(line.to_owned())).await)? {
            listed.extend(found.hits.into_iter().map(|hit| (hit.symbol, "its code is close to the line that was fixed".to_owned())));
        }
    }
    if !name.is_empty() {
        if let Some(found) = soft(get::<SearchResult>(ctx, memory::SEARCH, search(name.clone())).await)? {
            listed.extend(found.hits.into_iter().map(|hit| (hit.symbol, format!("its name or purpose is close to {name}"))));
        }
    }
    if let Some(function) = &function {
        if let Some(callers) = soft(get::<EdgesResult>(ctx, memory::CALLERS, json!({"project_id": project_id, "sid": function.sid, "depth": 1})).await)? {
            listed.extend(callers.sites.into_iter().map(|site| (site.caller, format!("it calls {name}"))));
        }
        if let Some(impact) = soft(get::<ImpactResult>(ctx, memory::IMPACT, json!({"project_id": project_id, "sids": [function.sid], "depth": 2})).await)? {
            listed.extend(impact.call_sites.into_iter().map(|site| (site.caller, format!("it reaches {name} through another function"))));
        }
    }

    let recorded = |path: &str, start: u32, end: u32| known.iter().any(|finding| finding.sink_path.as_deref().map(relative) == Some(path) && finding.sink_line.is_some_and(|line| start <= line && line <= end));
    let mut seen: HashSet<(String, u32)> = HashSet::new();
    let mut ids: HashSet<String> = known.iter().map(|finding| finding.id.clone()).collect();
    let mut out = Vec::new();
    for (symbol, why) in listed {
        let path = relative(&symbol.path).to_owned();
        if !holds_code(&symbol.kind) || path.is_empty() || symbol.start_line == 0 || symbol.end_line < symbol.start_line || is_test_path(&path) {
            continue;
        }
        let fixed_place = function.as_ref().is_some_and(|function| function.sid == symbol.sid) || (path == sink_path && symbol.start_line <= sink_line && sink_line <= symbol.end_line);
        if fixed_place || recorded(&path, symbol.start_line, symbol.end_line) || !seen.insert((path.clone(), symbol.start_line)) {
            continue;
        }
        // Two functions of one name in a file are told apart by their qualified names.
        let mut id = fingerprint(&fixed.class, &path, &symbol.name);
        if ids.contains(&id) && !symbol.qname.is_empty() {
            id = fingerprint(&fixed.class, &path, &symbol.qname);
        }
        if !ids.insert(id.clone()) {
            continue;
        }
        out.push(Candidate { id, path, name: symbol.name, start_line: symbol.start_line, end_line: symbol.end_line, why });
    }
    Ok(out)
}

// ---- reading the project's files --------------------------------------------------------------------

/// A project-relative path inside `root`, or None when it would leave it.
fn inside(root: &Path, rel: &str) -> Option<PathBuf> {
    let rel = relative(rel);
    let path = Path::new(rel);
    if rel.is_empty() || path.is_absolute() || path.components().any(|part| !matches!(part, Component::Normal(_) | Component::CurDir)) {
        return None;
    }
    let root = std::fs::canonicalize(root).ok()?;
    let real = std::fs::canonicalize(root.join(path)).ok()?;
    real.starts_with(&root).then_some(real)
}

fn lines_of(root: &Path, rel: &str) -> Option<Vec<String>> {
    let bytes = std::fs::read(inside(root, rel)?).ok()?;
    Some(String::from_utf8_lossy(&bytes).lines().map(str::to_owned).collect())
}

/// The text of one line of a project file (1-based), when the file has it.
pub fn line_text(root: &Path, rel: &str, line: u32) -> Option<String> {
    let index = usize::try_from(line).ok()?.checked_sub(1)?;
    lines_of(root, rel)?.into_iter().nth(index)
}

/// A place's code as the session reads it: every line with its number, so a verdict can name one.
pub fn code_of(root: &Path, candidate: &Candidate) -> Option<String> {
    let lines = lines_of(root, &candidate.path)?;
    let first = usize::try_from(candidate.start_line).ok()?.checked_sub(1)?;
    let last = usize::try_from(candidate.end_line).ok()?.min(lines.len());
    if first >= last {
        return None;
    }
    Some(lines[first..last].iter().enumerate().map(|(offset, text)| format!("{}: {text}", first + offset + 1)).collect::<Vec<_>>().join("\n"))
}

/// `path:line` as a verdict names it.
pub fn parse_place(text: &str) -> Option<(String, u32)> {
    let (path, line) = text.trim().rsplit_once(':')?;
    let line: u32 = line.trim().parse().ok().filter(|line| *line > 0)?;
    let path = relative(path.trim());
    (!path.is_empty()).then(|| (path.to_owned(), line))
}

// ---- the brief --------------------------------------------------------------------------------------

/// Put values into a template's `{name}` marks in one pass: a value is never read for marks, so
/// code that holds braces stays as it is.
pub fn fill(template: &str, values: &[(&str, &str)]) -> String {
    let mut out = String::with_capacity(template.len());
    let mut rest = template;
    while let Some(open) = rest.find('{') {
        out.push_str(&rest[..open]);
        let after = &rest[open + 1..];
        let known = after.find('}').and_then(|close| values.iter().find(|(name, _)| *name == &after[..close]).map(|(_, value)| (close, *value)));
        match known {
            Some((close, value)) => {
                out.push_str(value);
                rest = &after[close + 1..];
            }
            None => {
                out.push('{');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// One step's message: the fix and the one place the job is at.
pub fn brief(template: &str, job: &Job) -> Option<String> {
    let candidate = job.candidates.get(job.at)?;
    let fixed = &job.fixed;
    let fixed_place = match (fixed.sink_path.as_deref(), fixed.sink_line) {
        (Some(path), Some(line)) if line > 0 => format!("{path}:{line}"),
        (Some(path), _) => path.to_owned(),
        _ => "not named".to_owned(),
    };
    let mut wrong: Vec<String> = Vec::new();
    if !fixed.evidence_observed.trim().is_empty() {
        wrong.push(fixed.evidence_observed.trim().to_owned());
    }
    if let Some(line) = fixed.sink_text.as_deref().map(str::trim).filter(|line| !line.is_empty()) {
        wrong.push(format!("The line that was wrong: {line}"));
    }
    wrong.extend(fixed.trace.iter().filter(|step| !step.what.trim().is_empty()).map(|step| format!("{} {}:{} {}", step.kind, step.file, step.line, step.what.trim())));
    let wrong = if wrong.is_empty() { fixed.title.clone() } else { wrong.join("\n") };
    let code = code_of(&job.root, candidate).unwrap_or_else(|| format!("(read {} from line {} to {})", candidate.path, candidate.start_line, candidate.end_line));
    let number = (job.at + 1).to_string();
    let total = job.candidates.len().to_string();
    let place = candidate.place();
    Some(fill(
        template,
        &[
            ("id", fixed.id.as_str()),
            ("title", fixed.title.as_str()),
            ("fixed_place", fixed_place.as_str()),
            ("wrong", wrong.as_str()),
            ("diff", job.change.diff.as_str()),
            ("n", number.as_str()),
            ("total", total.as_str()),
            ("place", place.as_str()),
            ("name", candidate.name.as_str()),
            ("why", candidate.why.as_str()),
            ("code", code.as_str()),
        ],
    ))
}

// ---- the record -------------------------------------------------------------------------------------

/// A judged place as the finding the store keeps. `cited` is the line the verdict named: for
/// `found` the line of the place a fix must change (its sink), for `ruled_out` the line that has
/// the condition.
pub fn record(fixed: &SecurityFinding, candidate: &Candidate, verdict: &str, reason: &str, cited: Option<&(String, u32)>) -> SecurityFinding {
    let found = verdict == variant::FOUND;
    let reason = reason.trim().trim_end_matches('.').to_owned();
    let said = match cited {
        Some((path, line)) if verdict == variant::RULED_OUT && !reason.contains(&format!("{path}:{line}")) => format!("{reason} ({path}:{line})"),
        _ => reason.clone(),
    };
    let own = SecurityTraceStep { kind: if found { "step" } else { "sink" }.into(), file: candidate.path.clone(), line: candidate.start_line, what: candidate.name.clone() };
    let (trace, sink_line) = match cited {
        Some((path, line)) if found => (vec![own, SecurityTraceStep { kind: "sink".into(), file: path.clone(), line: *line, what: said.clone() }], *line),
        Some((path, line)) => (vec![SecurityTraceStep { kind: "step".into(), file: path.clone(), line: *line, what: "the condition is here".into() }, own], candidate.start_line),
        None => (vec![own], candidate.start_line),
    };
    let title = if found { format!("{} (also in {})", fixed.title, candidate.name) } else { format!("{} (compared with {})", fixed.title, candidate.name) };
    let mut out = SecurityFinding {
        id: candidate.id.clone(),
        class: fixed.class.clone(),
        verdict: verdict.to_owned(),
        title,
        evidence_how: format!("compared with the fix of {}", fixed.id),
        evidence_observed: said.clone(),
        reason: Some(said.clone()),
        trace,
        source: variant::SOURCE.into(),
        variant_of: Some(fixed.id.clone()),
        sink_path: Some(candidate.path.clone()),
        sink_line: Some(sink_line),
        ..Default::default()
    };
    if found {
        // The same cause: who can do what, how bad it is and what closes it are the fixed finding's.
        out.principal = fixed.principal.clone();
        out.control = fixed.control.clone();
        out.impact = fixed.impact.clone();
        out.result = fixed.result.clone();
        out.severity_likelihood = fixed.severity_likelihood.clone();
        out.severity_impact = fixed.severity_impact.clone();
        out.severity_overall = fixed.severity_overall.clone();
        out.fix_where = format!("{}:{sink_line}", candidate.path);
        out.fix_change = if fixed.fix_change.trim().is_empty() { format!("add the condition the fix of {} added", fixed.id) } else { fixed.fix_change.clone() };
        out.priority = fixed.priority;
        out.priority_reason = format!("the same mistake as fixed finding {}", fixed.id);
    } else if verdict == variant::UNKNOWN {
        out.missing_fact = Some(said);
    }
    out
}

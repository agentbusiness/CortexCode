//! Contract checks are written before any work is done, by a model that has not run anything yet,
//! so a check can be broken in itself (a test runner that is not installed, a wrong argument
//! syntax). The host runs the checks before the work (the baseline, which also shows the agent the
//! failing output it has to fix), and a constrained CHECKS decision keeps, replaces or drops each
//! check from what that output shows. A revision is run again; it is decided again only when a
//! check fails whose output no decision has seen yet (a replacement that passes, or a kept check
//! failing as before, settles the checks without another decision).
//!
//! Once a task is claimed its contract is frozen (memory holds its hash). The worker may then only
//! *propose* a revision, before the work (from the baseline) or after a failure: the planner judges
//! it in a fresh context (`agents.contract.propose`) and only an accepted revision, recorded with
//! the old hash and the reason, replaces the contract. A worker never rewrites its own contract:
//! one that did moved its check into Homebrew's `bin` and copied its files there to pass.
//!
//! The model judges; the host only runs commands.

use crate::agent_loop::RunEnv;
use crate::contract;
use crate::flow::decide_json;
use crate::journal::Journal;
use crate::data::Dataset;
use crate::schemas::Checks;
use cc_protocol::RpcError;
use cc_protocol::contracts::agents::{ProposeResult, VerifyReport, methods as agents_methods};
use cc_protocol::contracts::frame::{JournalEntry, kinds};
use cc_protocol::codes;
use cc_protocol::contracts::memory::{Contract, Task, check_kinds, methods as memory_methods};
use serde_json::{Value, json};



fn str_field<'a>(data: &'a Value, field: &str) -> &'a str {
    data.get(field).and_then(Value::as_str).unwrap_or("")
}

fn run_notes<'a>(journal: &'a Journal, run_id: &str, purpose: &str) -> Vec<&'a JournalEntry> {
    journal
        .entries()
        .filter(|entry| entry.kind == kinds::NOTE && str_field(&entry.data, "run_id") == run_id && str_field(&entry.data, "purpose") == purpose)
        .collect()
}

fn note_checks(entry: &JournalEntry) -> Vec<String> {
    entry
        .data
        .get("checks")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(|item| item.as_str().map(str::to_owned)).collect())
        .unwrap_or_default()
}

/// A check report as the model reads it.
pub fn report_text(data: &Dataset, heading: &str, report: &VerifyReport) -> String {
    let mut text = data.text(heading, &[]);
    for check in &report.checks {
        let spec = report.contract.checks.iter().find(|spec| spec.name == check.name).map(|spec| spec.spec.as_str()).unwrap_or("");
        let exit = check.exit_code.map(|code| code.to_string()).unwrap_or_else(|| "none".into());
        text.push_str(&data.text("check_output", &[("command", spec), ("exit", &exit), ("output", check.output_tail.trim_end())]));
    }
    text
}

/// The baseline once the checks stand: each check's command and whether it passes, with its
/// failing tests when the runner named them. The outputs served the CHECKS decision; after it they
/// only sat in front of the work (seen: 18 KB of baseline output before an agent's first step).
pub fn short_report(data: &Dataset, report: &VerifyReport) -> String {
    let mut text = data.text("baseline_short", &[]);
    for check in &report.checks {
        let spec = report.contract.checks.iter().find(|spec| spec.name == check.name).map(|spec| spec.spec.as_str()).unwrap_or("");
        if check.ok {
            text.push_str(&data.text("baseline_short_pass", &[("command", spec)]));
            continue;
        }
        let exit = check.exit_code.map(|code| code.to_string()).unwrap_or_else(|| "none".into());
        let tests = check.failed_tests.as_ref().filter(|names| !names.is_empty()).map(|names| names.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(", ")).unwrap_or_default();
        let key = if tests.is_empty() { "baseline_short_fail" } else { "baseline_short_tests" };
        text.push_str(&data.text(key, &[("command", spec), ("exit", &exit), ("tests", &tests)]));
    }
    text
}

fn describe(data: &Dataset, contract: &Contract) -> String {
    if contract.checks.is_empty() {
        return data.text("checks_none", &[]);
    }
    let mut text = data.text("checks_list", &[]);
    for check in &contract.checks {
        text.push_str(&data.text("decision_check", &[("command", &check.spec)]));
    }
    text
}

/// Keep the original typed checks, including each expected output and manual or screen check.
fn selected(contract: &Contract, commands: &[String]) -> Contract {
    Contract { checks: contract.checks.iter().filter(|check| check.kind != check_kinds::COMMAND || commands.contains(&check.spec)).cloned().collect() }
}

/// The CHECKS decision over `current`: a pick among the current checks (keep = pick again, drop =
/// leave out); never free text. No other command is offered: the host runs no build or test of
/// its own (owner, 2026-12-01), only the checks a task was given.
async fn decide(env: &RunEnv, journal: &mut Journal, live: &str, current: &Contract) -> Result<Contract, RpcError> {
    env.set_stage("checks");
    let offered = contract::commands(current);
    let shape = env.data.shape("CHECKS").cloned().ok_or_else(|| RpcError::internal("the data set has no CHECKS schema"))?;
    let shape = shape.filled(crate::schemas::VERIFIERS_PLACEHOLDER, &offered, None);
    let (decided, _) = decide_json::<Checks>(env, journal, "CHECKS", &shape, live).await?;
    Ok(selected(current, &decided.checks))
}

async fn record(env: &RunEnv, journal: &mut Journal, contract: &Contract, changed: bool, settled: bool, when: &str) -> Result<(), RpcError> {
    journal
        .append(
            kinds::NOTE,
            json!({
                "text": describe(&env.data, contract),
                "purpose": "checks",
                "run_id": env.run_id,
                "host_message": true,
                "checks": contract::commands(contract),
                "changed": changed,
                "settled": settled,
                "when": when,
            }),
        )
        .await
        .map(|_| ())
}

/// Before the work: baseline runs and CHECKS decisions until the checks stand. Idempotent per run
/// (a resumed run continues from its journal).
pub async fn refine(env: &RunEnv, journal: &mut Journal, proposed: &Contract) -> Result<Contract, RpcError> {
    let notes = run_notes(journal, &env.run_id, "checks");
    if let Some(last) = notes.last()
        && last.data.get("settled").and_then(Value::as_bool).unwrap_or(false)
    {
        return Ok(selected(proposed, &note_checks(last)));
    }
    let mut history: Vec<Vec<String>> = vec![contract::commands(proposed)];
    history.extend(notes.iter().map(|note| note_checks(note)));
    let mut current = match notes.last() {
        Some(last) => selected(proposed, &note_checks(last)),
        None => proposed.clone(),
    };
    let mut rounds = notes.len();
    // The checks whose baseline output a decision has seen: every check run before a decision.
    let mut judged: Vec<String> = history[..history.len() - 1].iter().flatten().cloned().collect();
    loop {
        if contract::commands(&current).is_empty() {
            record(env, journal, &current, false, true, "before").await?;
            return Ok(current);
        }
        env.set_stage("baseline");
        let any = env.stops.any();
        let command_checks = Contract { checks: current.checks.iter().filter(|check| check.kind == check_kinds::COMMAND).cloned().collect() };
        let (report, _) = contract::verify(&env.host, "baseline", &env.session_id, &env.scope.workspace, &command_checks, &any).await?;
        journal
            .append(
                kinds::NOTE,
                json!({
                    "text": report_text(&env.data, "baseline", &report),
                    "short": short_report(&env.data, &report),
                    "purpose": "baseline",
                    "run_id": env.run_id,
                    "host_message": true,
                    "passed": report.checks.iter().filter(|check| check.ok).count(),
                    "checks": report.checks.len(),
                    "failed_tests": failed_tests_by_command(&report),
                }),
            )
            .await?;
        // Structural stop: after a revision, a decision only when a check it has not seen fail fails
        // now. A replacement that passes, or one failing as a check the model kept failed, is settled.
        if report.ok || (rounds > 0 && !unjudged_failure(&report, &judged)) {
            record(env, journal, &current, false, true, "before").await?;
            return Ok(current);
        }
        judged.extend(contract::commands(&current));
        let revised = decide(env, journal, "", &current).await?;
        rounds += 1;
        let commands = contract::commands(&revised);
        let changed = commands != contract::commands(&current);
        // Structural stop: kept as is, a revision seen before, or the rounds are spent.
        let settled = !changed || history.contains(&commands) || rounds >= env.data.limits.check_rounds;
        record(env, journal, &revised, changed, settled, "before").await?;
        history.push(commands);
        current = revised;
        if settled {
            return Ok(current);
        }
    }
}

/// Whether a check failed in this report that no decision has seen the output of (by command).
fn unjudged_failure(report: &VerifyReport, judged: &[String]) -> bool {
    report.checks.iter().filter(|check| !check.ok).any(|check| {
        let command = report.contract.checks.iter().find(|spec| spec.name == check.name).map(|spec| spec.spec.as_str()).unwrap_or("");
        !judged.iter().any(|seen| seen == command)
    })
}

/// After the work failed its checks: one CHECKS decision over the failure. Returns the proposed
/// contract when the model replaced a check it judged broken (a proposal, see [`submit`]).
pub async fn propose_after_failure(env: &RunEnv, journal: &mut Journal, current: &Contract, report: &VerifyReport) -> Result<Option<(Contract, String)>, RpcError> {
    if !report.checks.iter().any(|check| !check.ok && report.contract.checks.iter().any(|spec| spec.name == check.name && spec.kind == check_kinds::COMMAND)) {
        return Ok(None);
    }
    let live = report_text(&env.data, "checks_after", report);
    let revised = decide(env, journal, &live, current).await?;
    let changed = contract::commands(&revised) != contract::commands(current);
    if !changed || revised.checks.is_empty() {
        return Ok(None);
    }
    Ok(Some((revised, live)))
}

/// Each failed check's failing tests by its command: the names when its report names them all,
/// `null` when it does not (its tests never ran, a build error first, or a report naming fewer):
/// unknown, never "no failing tests" (seen: a baseline whose `cargo test` stopped at a build error
/// recorded as `{}`, the same as nothing failing).
fn failed_tests_by_command(report: &VerifyReport) -> Value {
    let mut map = serde_json::Map::new();
    for check in report.checks.iter().filter(|check| !check.ok) {
        if let Some(spec) = report.contract.checks.iter().find(|spec| spec.name == check.name) {
            map.insert(spec.spec.clone(), check.failed_tests.as_ref().map_or(Value::Null, |names| json!(names)));
        }
    }
    Value::Object(map)
}

/// The failing tests of `report` that a baseline of this session named as failing before (the
/// newest baseline that knows that command's failing tests), as one line for the work's failure
/// note; empty when none did or no baseline knows. The work is still done only when the checks
/// pass: the line saves the steps spent proving that a failure was there before.
pub fn failed_before(data: &Dataset, journal: &Journal, run_id: &str, report: &VerifyReport) -> String {
    let mut lines = String::new();
    for check in report.checks.iter().filter(|check| !check.ok) {
        let (Some(now), Some(spec)) = (&check.failed_tests, report.contract.checks.iter().find(|spec| spec.name == check.name)) else { continue };
        let known = journal.entries().filter(|entry| entry.kind == kinds::NOTE && str_field(&entry.data, "purpose") == "baseline").filter_map(|note| {
            let names = note.data.get("failed_tests")?.get(&spec.spec)?.as_array()?;
            Some((str_field(&note.data, "run_id") == run_id, names.iter().filter_map(Value::as_str).map(str::to_owned).collect::<Vec<String>>()))
        }).last();
        let Some((this_run, before)) = known else { continue };
        let both: Vec<&String> = now.iter().filter(|name| before.contains(name)).collect();
        if both.is_empty() {
            continue;
        }
        // Every name: they are short, and a name left out is a failure the work is sent to prove again.
        let names = both.iter().map(|name| format!("`{name}`")).collect::<Vec<_>>().join(", ");
        let key = if this_run { "failed_before" } else { "failed_before_earlier" };
        lines.push_str(&data.text(key, &[("command", &spec.spec), ("count", &both.len().to_string()), ("of", &now.len().to_string()), ("names", &names)]));
    }
    lines
}

/// Every failed check names only tests that failed for the same command in this run's baseline.
pub fn no_worse(journal: &Journal, run_id: &str, report: &VerifyReport) -> bool {
    let Some(baseline) = run_notes(journal, run_id, "baseline").last().copied() else { return false };
    let failed: Vec<_> = report.checks.iter().filter(|check| !check.ok).collect();
    !failed.is_empty() && failed.iter().all(|check| {
        let Some(now) = check.failed_tests.as_ref().filter(|names| !names.is_empty()) else { return false };
        let Some(spec) = report.contract.checks.iter().find(|spec| spec.name == check.name) else { return false };
        baseline.data.get("failed_tests").and_then(|by_command| by_command.get(&spec.spec)).and_then(Value::as_array)
            .is_some_and(|before| now.iter().all(|name| before.iter().any(|known| known.as_str() == Some(name.as_str()))))
    })
}

/// A known failing check may pass to a pending dependent that explicitly has the same check.
pub async fn awaited(env: &RunEnv, task: &Task, report: &VerifyReport) -> bool {
    let Some(parent) = &task.parent_id else { return false };
    let Ok(list) = env.host.get::<cc_protocol::contracts::memory::TaskListResult>(memory_methods::TASK_LIST, json!({"project_id": task.project_id, "parent_id": parent})).await else { return false };
    report.checks.iter().filter(|check| !check.ok).all(|check| {
        report.contract.checks.iter().find(|spec| spec.name == check.name).is_some_and(|spec| list.tasks.iter().any(|other| {
            other.depends_on.contains(&task.id) && !matches!(other.status.as_str(), "done" | "cancelled" | "failed")
                && other.contract.checks.iter().any(|later| later.kind == spec.kind && later.spec == spec.spec && later.expect == spec.expect)
        }))
    })
}

/// The baseline output a proposal made before the work rests on.
pub fn baseline_evidence(journal: &Journal, run_id: &str) -> String {
    run_notes(journal, run_id, "baseline").last().map(|note| str_field(&note.data, "text").to_owned()).unwrap_or_default()
}

/// Submit a proposed revision of a claimed task's contract to its planner and journal the outcome
/// for the worker. Returns the contract in force afterwards (the accepted revision, or the frozen
/// contract unchanged). Idempotent per run: a resumed run reuses the outcome of the same proposal.
pub async fn submit(
    env: &RunEnv,
    journal: &mut Journal,
    task: &Task,
    proposed: &Contract,
    proposed_by: &str,
    evidence: &str,
    when: &str,
) -> Result<Contract, RpcError> {
    let commands = contract::commands(proposed);
    let earlier = journal
        .entries()
        .filter(|entry| {
            entry.kind == kinds::NOTE
                && str_field(&entry.data, "run_id") == env.run_id
                && str_field(&entry.data, "purpose") == "checks_proposal"
                && str_field(&entry.data, "when") == when
                && note_checks(entry) == commands
        })
        .map(|entry| entry.data.get("accepted").and_then(Value::as_bool).unwrap_or(false))
        .last();
    if let Some(accepted) = earlier {
        if !accepted || task.id.starts_with("local-") {
            return Ok(task.contract.clone());
        }
        let current: Task = env.host.get(memory_methods::TASK_GET, json!({"id": task.id})).await?;
        return Ok(current.contract);
    }
    let outcome = if task.id.starts_with("local-") {
        ProposeResult { accepted: false, reason: env.data.text("checks_no_reviewer", &[]), contract: task.contract.clone(), contract_hash: None }
    } else {
        // A foreground run's review is journaled in its own session; an agent's in its delegator's.
        let session = (task.assignee.is_none()).then(|| env.session_id.clone());
        let params = json!({
            "task_id": task.id,
            "contract": proposed,
            "proposed_by": proposed_by,
            "evidence": evidence,
            "workspace": env.scope.workspace,
            "session_id": session,
        });
        match env.host.call(agents_methods::PROPOSE, params).await {
            Ok(value) => cc_protocol::parse_params(value)?,
            Err(error) if error.code == codes::UNAVAILABLE || error.code == codes::UNKNOWN_METHOD => {
                ProposeResult { accepted: false, reason: env.data.text("checks_no_reviewer", &[]), contract: task.contract.clone(), contract_hash: None }
            }
            Err(error) => return Err(error),
        }
    };
    let mut text = if outcome.accepted {
        env.data.text("checks_accepted", &[("reason", outcome.reason.trim())])
    } else {
        env.data.text("checks_refused", &[("reason", outcome.reason.trim())])
    };
    text.push('\n');
    text.push_str(&describe(&env.data, &outcome.contract));
    journal
        .append(
            kinds::NOTE,
            json!({
                "text": text,
                "purpose": "checks_proposal",
                "run_id": env.run_id,
                "host_message": true,
                "checks": commands,
                "in_force": contract::commands(&outcome.contract),
                "accepted": outcome.accepted,
                "reason": outcome.reason,
                "contract_hash": outcome.contract_hash,
                "when": when,
            }),
        )
        .await?;
    Ok(outcome.contract)
}

/// The code audit's script in the live folder (`skills-security`), None when it is not installed.
fn security_script() -> Option<std::path::PathBuf> {
    let own = std::env::var_os("CORTEX_PLUGIN_LIVE").map(std::path::PathBuf::from)?;
    let script = own.parent()?.join("skills-security").join("data").join("scripts").join("secaudit.py");
    script.is_file().then_some(script)
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

/// The audit's check of what the run changed (`secaudit.py check-change`: the code patterns on the
/// lines the change added, and the dependencies it added or changed): its findings, whose last line
/// is the step to take; None when it found nothing, or could not run (no audit installed, no git,
/// the check broken in itself), which is never the work's failure.
pub async fn security_change(env: &RunEnv, cancel: &tokio_util::sync::CancellationToken) -> Option<String> {
    let script = security_script()?;
    let workspace = &env.scope.workspace;
    let command = format!("python3 -I {} check-change --root {}", quoted(&script.to_string_lossy()), quoted(workspace));
    let params = json!({"workspace": workspace, "command": command, "timeout_ms": SECURITY_CHECK_MS, "background": false});
    let outcome = match env.host.call_with(cc_protocol::contracts::tools::methods::RUN, params, crate::host::Effect::Idempotent, Some(cancel)).await {
        Ok(outcome) => outcome,
        Err(error) => {
            tracing::info!(session = %env.session_id, error = %error.message, "the change's security check could not run");
            return None;
        }
    };
    let run: cc_protocol::contracts::tools::RunResult = cc_protocol::parse_params(outcome).ok()?;
    let found = run.output.trim();
    // Exit 3 is "found something"; anything else (a usage error, a crash) is the check's own problem.
    (run.exit_code == Some(3) && !run.timed_out && !found.is_empty()).then(|| found.to_owned())
}

/// How long the change's security check may take (it reads the diff and asks OSV about changed
/// dependencies only).
const SECURITY_CHECK_MS: u64 = 90_000;

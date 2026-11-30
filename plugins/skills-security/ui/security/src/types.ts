/**
 * The memory plugin's security records (`memory.security.*`), as `protocol/src/contracts/memory.rs`
 * defines them (`Security*`). An `Option<T>` field is `T | null`, and may be absent from an older
 * peer; a `#[serde(default)]` scalar is always present.
 */

/** One audit run of a project by the security plugin. */
export interface SecurityAudit {
  id: string;
  started_ms: number;
  finished_ms?: number | null;
  /** Units (attack classes) the audit had, and lines it judged. */
  units: number;
  lines_judged: number;
  /** Confirmed findings, leads and hardening notes it produced. */
  findings: number;
  leads: number;
  hardening: number;
  /** The scope the audit was limited to (a path), when any. */
  scope?: string | null;
  skill_version: string;
  /** Where the Markdown export of the report was written, when it was. */
  report_path?: string | null;
  /** The map: the working tree read, its head, and what it holds (lists of scalars). */
  root?: string;
  git_head?: string;
  dirty?: boolean;
  files?: number;
  langs?: string[];
  stack?: string[];
  lockfiles?: string[];
  not_parsed?: string[];
  agent_files?: string[];
  /** When the dependency check ran, how many pinned packages it checked, why it did not run. */
  deps_checked_ms?: number | null;
  deps_packages?: number;
  deps_note?: string | null;
  /** The audit before this one; set when a newer audit began. */
  previous_id?: string | null;
  ended_ms?: number | null;
}

/** One step of a finding's trace, entry point first, sink last. */
export interface SecurityTraceStep {
  /** `entrypoint`, `step` or `sink`. */
  kind: string;
  file: string;
  line: number;
  what: string;
}

/** A fix the host can spell out exactly (today: a dependency upgrade). */
export interface SecurityQuickFix {
  /** `upgrade`. */
  kind: string;
  ecosystem: string;
  package: string;
  from: string;
  to: string;
  lockfile: string;
  /** The commands that make the change, in order. */
  commands: string[];
}

/** `confirmed`, `needs_validation`, `hardening` or `rejected`. */
export type SecurityVerdict = 'confirmed' | 'needs_validation' | 'hardening' | 'rejected';

/**
 * The verdict of a place the search after a fix compared with the fixed finding (`source:
 * variant`): `found` (the same condition is missing: an open finding), `ruled_out` (the condition
 * is there) or `unknown` (it could not be told).
 */
export type VariantVerdict = 'found' | 'ruled_out' | 'unknown';

/**
 * The lifecycle, moves the store allows: `open` -> `accepted` | `fixing` | `gone`, and `fixed` once
 * the host sees the sink gone; `fixing` -> `fixed` | `open`; `accepted` -> `open` | `gone`; `fixed`
 * -> `verified` | `open`; `verified` -> `open`; `gone` -> `open`. Accepting, not an issue, a reopen
 * and a forget are the person's; `verified` comes from the host's re-check. `noted` is a place the
 * search after a fix ruled out or could not decide: kept, never listed as open; `noted` -> `open`
 * (the person takes it up) | `gone`.
 */
export type SecurityStatus = 'open' | 'fixing' | 'accepted' | 'fixed' | 'verified' | 'gone' | 'noted';

/** `user`, `model`, `agent` (a model's command), `recheck` (the host saw the code) or `host`. */
export type SecurityBy = 'user' | 'model' | 'agent' | 'recheck' | 'host';

/**
 * One security finding of a project: a confirmed vulnerability, a lead (one fact outside the code
 * decides) or a hardening note. Identified by its fingerprint (`<class>:<file>:<function>`).
 */
export interface SecurityFinding {
  id: string;
  class: string;
  verdict: SecurityVerdict | VariantVerdict | string;
  title: string;
  principal: string;
  control: string;
  impact: string;
  /** The demonstrated result, one line. */
  result: string;
  evidence_how: string;
  evidence_observed: string;
  severity_likelihood?: string | null;
  severity_impact?: string | null;
  /** `critical`, `high`, `medium` or `low` for confirmed findings. */
  severity_overall?: string | null;
  fix_where: string;
  fix_change: string;
  fix_test: string;
  /** For a lead: the fact outside the code that decides it. */
  missing_fact?: string | null;
  /** A lead's deciding fact and how the owner checks it, apart; a rejected claim's disproof. */
  blocker?: string | null;
  check_how?: string | null;
  reason?: string | null;
  conditions?: string[];
  trace: SecurityTraceStep[];
  quick_fix?: SecurityQuickFix | null;
  /** Computed by the writer, with the store's age term: higher first. */
  priority: number;
  priority_reason: string;
  /** Who found it: `audit`, `watch`, `sweep`, or `variant` (the search after a fix). */
  source?: string;
  /** The strong host signal behind it, and the severity the host set (a floor). */
  signal?: string | null;
  host_severity?: string | null;
  /** A dependency finding's advisories, CISA KEV listing and FIRST EPSS score (0 to 1). */
  advisories?: string[];
  kev?: boolean;
  epss?: number | null;
  epss_percentile?: number | null;
  // Lifecycle, owned by the store:
  status: SecurityStatus | string;
  status_note: string;
  status_by: SecurityBy | string;
  status_ms: number;
  first_seen_ms: number;
  last_seen_ms: number;
  /** How many audits reported it. */
  seen_in: number;
  audit_id?: string | null;
  /** The session that fixes or fixed it, and the commit that holds the fix. */
  session_id?: string | null;
  fixed_commit?: string | null;
  /** The sink's place (the trace's last step), for the list. */
  sink_path?: string | null;
  sink_line?: number | null;
  /** The sink's evidence the host checks a fix against (the line as shown, secrets masked). */
  sink_text?: string | null;
  sink_package?: string | null;
  sink_version?: string | null;
  notified_ms?: number | null;
  /** The filter's judgment; absent: not judged yet. */
  triage?: SecurityTriageValue | null;
  triage_reason?: string | null;
  /** `host`, `model`, `investigation` or `user`. */
  triage_by?: string | null;
  triage_ms?: number | null;
  /** `called`, `imported`, `not_imported`, `transitive`, `dev` or `unknown`. */
  reachable?: string | null;
  /** The facts an investigation compiled. */
  evidence?: string[];
  muted_by?: string | null;
  investigation_session?: string | null;
  /** The same problem across projects. */
  fleet_key?: string | null;
  /** For a `variant`: the fixed finding this place was compared with. */
  variant_of?: string | null;
  /** On a fixed finding: when its other places with the same mistake were searched. */
  variants_searched_ms?: number | null;
}

/** What the filter decided: shown in colour (`alert`, `investigating`, not judged yet) or kept grey (`quiet`, `muted`). */
export type SecurityTriageValue = 'alert' | 'investigating' | 'quiet' | 'muted';

/** One lifecycle move of a finding. */
export interface SecurityStatusChange {
  status: SecurityStatus | string;
  note: string;
  by: SecurityBy | string;
  ms: number;
  session_id?: string | null;
  commit?: string | null;
  /** Set for a judgment of the filter. */
  triage?: string | null;
  /** On the move to `fixed`: the first and last step of the fixing session's change in the step log. */
  first_step?: number | null;
  last_step?: number | null;
}

/** `memory.security.findings` parameters. */
export interface SecurityFindingsParams {
  project_id: string;
  /** Statuses to list (absent: open, fixing and accepted). */
  status?: string[];
  class?: string;
  min_priority?: number;
}

/** `memory.security.findings` result. */
export interface SecurityFindingsResult {
  findings: SecurityFinding[];
}

/** `memory.security.finding` and `memory.security.forget` parameters. */
export interface SecurityFindingParams {
  project_id: string;
  id: string;
}

/** `memory.security.finding` result. */
export interface SecurityFindingDetail {
  finding: SecurityFinding;
  history: SecurityStatusChange[];
}

/** `memory.security.finding.update` parameters. */
export interface SecurityFindingUpdateParams {
  project_id: string;
  id: string;
  status: SecurityStatus;
  note: string;
  by: SecurityBy;
  session_id?: string;
  commit?: string;
}

/** `memory.security.summary` result: the active list's shape and the last audit. */
export interface SecuritySummary {
  last_audit?: SecurityAudit | null;
  open: number;
  fixing: number;
  accepted: number;
  fixed: number;
  verified: number;
  /** Open and fixing findings by overall severity (`critical`, `high`, `medium`, `low`, `lead`, `hardening`). */
  by_severity: Record<string, number>;
  /** Open and fixing findings whose dependency is exploited in the wild (CISA KEV). */
  kev?: number;
  /** Open and fixing findings by the filter's judgment. */
  alerts?: number;
  investigating?: number;
  quiet?: number;
  pending?: number;
}

/** `memory.security.recheck` result: what the host saw of each finding's sink. */
export interface SecurityRecheck {
  id: string;
  title: string;
  /** `unchanged`, `moved`, `gone` or `unknown`. */
  kind: string;
  line?: number | null;
  sentence: string;
  was: string;
  now?: string | null;
}

/** `memory.security.changed` payload. */
export interface SecurityChanged {
  project_id: string;
  id?: string | null;
  status?: string | null;
}

// ---- the security sentinel (`skills-security.*`, protocol/src/contracts/security.rs) ----

export interface SweepProgress {
  kind: string;
  phase: string;
  done: number;
  total: number;
  note: string;
  started_ms: number;
}

export interface FeedState {
  name: string;
  checked_ms?: number | null;
  ok: boolean;
  note: string;
}

export interface SweepRecord {
  kind: string;
  started_ms: number;
  finished_ms: number;
  projects: number;
  packages: number;
  findings: number;
  alerts: number;
  quiet: number;
  errors: string[];
}

export interface SentinelStatus {
  running?: SweepProgress | null;
  last?: SweepRecord | null;
  next_delta_ms?: number | null;
  next_full_ms?: number | null;
  feeds: FeedState[];
  judging: number;
  investigations: number;
  /** Fixed findings whose other places with the same mistake are being searched or wait for it. */
  variant_searches?: number;
  machine: string[];
}

export interface FleetProject {
  project_id: string;
  name: string;
  root: string;
  open: number;
  alerts: number;
  investigating: number;
  quiet: number;
  pending: number;
  by_severity: Record<string, number>;
  urgent: number;
  posture: string[];
  last_audit_ms?: number | null;
  error?: string | null;
}

export interface FleetGroup {
  key: string;
  title: string;
  severity: string;
  triage: string;
  project_ids: string[];
  fix?: string | null;
}

export interface Fleet {
  projects: FleetProject[];
  groups: FleetGroup[];
  status: SentinelStatus;
}

export type MuteKind = 'finding' | 'similar' | 'package' | 'advisory' | 'path';

export interface MuteRule {
  key: string;
  kind: MuteKind | string;
  label: string;
  note: string;
  created_ms: number;
  until_ms?: number | null;
}

export interface AffectedHit {
  project_id: string;
  name: string;
  what: string;
  path: string;
}

export interface AffectedResult {
  query: string;
  hits: AffectedHit[];
  checked: number;
  note: string;
}

export interface InvestigateResult {
  session_id?: string | null;
  queued: boolean;
}

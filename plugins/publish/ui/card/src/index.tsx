/**
 * card.publish@1 — the Publish card (`docs/BUILDER-PLAN.md` 8.7).
 *
 * - In the project card: one row, the site's address (or "Not online yet") and one button,
 *   Publish again (or Publish).
 * - Over the window while workbench state `publish.open` is `{project_id}` (the Design view's
 *   Publish button sets it; closing clears it). The first time: one question, three big choices
 *   with pictures: On my phone · Share a link (with the mesh update) · Put it online. Put it online
 *   lists only the places that fit the app; each asks only for what it needs (a token pasted,
 *   masked, with "Where do I find this?"; a server's address; a yes to install Docker). Then the
 *   check, blocking findings first with Fix this (sent to the conversation); then the steps live;
 *   then the address big with Copy and Open, who may see it (four plain choices), the live
 *   version, earlier versions with Roll back, Unpublish, Add my domain.
 * - No number fields. Every wait shows what is happening. A failure is a card with its next step.
 *   Esc goes back one view, then closes.
 * - Share a link: the share gateway (`gateway`) in one click; when no gateway is set up, the card
 *   says so and offers a quick link (`quick-link`, a Cloudflare quick tunnel, for testing only).
 * - My own server on the mesh (`mesh-node`): each server joined to the mesh is a place; Add a
 *   server shows the node's install steps with an invitation (`mesh.pair.start`).
 */

import { useEffect, useMemo, useRef, useState, type ReactNode } from 'react';
import { createPortal } from 'react-dom';
import { ago, definePlugin, errorMessage, getShared, setShared, useClient, useEvent, useHost, useQuery, useSelection, useShared } from '@cortex/sdk';
import { say, sessionFor } from './say';
import './publish.css';

// ---- the contract's shapes (publish@1) ----

interface TargetInfo {
  target_id?: string;
  kind: string;
  label: string;
  line: string;
  ready: boolean;
  needs?: 'token' | 'server' | 'nothing' | 'cli';
  note?: string;
  consent?: string;
  token_page?: string;
  token_hint?: string;
  takes: string[];
  access: string[];
  can_rollback: boolean;
  can_domain: boolean;
}
interface TargetsList { app: { kind: string; from: string; build?: string; output?: string }; targets: TargetInfo[] }
interface Finding { severity: 'block' | 'warn'; text: string; path?: string; line?: number; fix?: string; check: string }
interface CheckResult { findings: Finding[]; blocked: boolean; skipped: string[] }
interface JobStep { id: string; title: string; state: string; detail?: string; line?: string }
interface Failure { text: string; next: string; findings?: Finding[] }
interface PublishJob { id: string; state: string; text: string; action: string; project_id: string; target_id: string; deployment_id?: string; steps: JobStep[]; url?: string; failure?: Failure; warnings?: Finding[] }
interface InviteInfo { invite_id: string; name: string; until_ms: number; revoked: boolean }
interface DnsRecord { type: string; name: string; value: string }
interface DomainInfo { domain_id: string; name: string; verified: boolean; records: DnsRecord[] }
interface Deployment {
  deployment_id: string; project_id: string; target_id: string; target_kind: string; target_label: string; version: number; url: string;
  access_mode: string; status: string; made_ms: number; invites?: InviteInfo[]; domains?: DomainInfo[]; warnings?: string[]; can_rollback: boolean;
}
interface PhoneResult { url: string; qr_svg: string; secure_note?: string }

type View = 'home' | 'phone' | 'where' | 'setup' | 'check' | 'job' | 'site' | 'server';

/** The words the card says about a quick link, wherever it shows one. */
const QUICK_NOTE = "For testing: Cloudflare's quick links are not for real use. The link works while this computer is on and the app runs.";

const PANELS = new Set(['coolify', 'dokploy']);

/** Who may see it, in plain words. */
const ACCESS: Array<{ mode: string; label: string; line: string }> = [
  { mode: 'anyone', label: 'Anyone', line: 'Anyone with the address.' },
  { mode: 'password', label: 'With a password', line: 'One password for everyone you give it to.' },
  { mode: 'invited', label: 'Invited people', line: 'A link for each person, until a date you choose.' },
  { mode: 'mesh', label: 'My mesh', line: 'Only your own computers. Not ready yet.' },
];

/** How long an invitation lasts, named, never a number field. */
const INVITE_SPANS: Array<{ label: string; days: number }> = [
  { label: 'A day', days: 1 },
  { label: 'A week', days: 7 },
  { label: 'A month', days: 30 },
];

// ---- pictures for the big choices ----

const Phone = () => (
  <svg viewBox="0 0 48 48" aria-hidden="true"><rect x="14" y="5" width="20" height="38" rx="3" /><line x1="21" y1="38" x2="27" y2="38" /><rect x="18" y="11" width="12" height="12" /></svg>
);
const Link = () => (
  <svg viewBox="0 0 48 48" aria-hidden="true"><path d="M20 28l8-8" /><path d="M22 14l3-3a7 7 0 0 1 10 10l-3 3" /><path d="M26 34l-3 3a7 7 0 0 1-10-10l3-3" /></svg>
);
const Globe = () => (
  <svg viewBox="0 0 48 48" aria-hidden="true"><circle cx="24" cy="24" r="17" /><ellipse cx="24" cy="24" rx="7" ry="17" /><line x1="7" y1="24" x2="41" y2="24" /></svg>
);

// ---- messages to the conversation ----

function fixMessage(findings: Finding[]): string {
  const lines = findings.map((f) => `- ${f.text}${f.path ? ` (${f.path}${f.line ? `:${f.line}` : ''})` : ''}${f.fix ? `\n  Fix: ${f.fix}` : ''}`);
  return [
    findings.length === 1 ? 'Before this app can be published, this must be fixed:' : 'Before this app can be published, these must be fixed:',
    '',
    ...lines,
    '',
    'Fix each in the code, then run `cx publish check` until no [block] line is left.',
  ].join('\n');
}

function copy(text: string, notify: (m: string) => void) {
  void navigator.clipboard?.writeText(text).then(() => notify('Copied.')).catch(() => notify('Copy did not work; select the text instead.'));
}

// ---- the component ----

function PublishCard() {
  const client = useClient();
  const host = useHost();
  const selection = useSelection();
  const { projectId } = selection;
  const [opened, setOpened] = useShared<{ project_id: string } | null>('publish.open', null);
  const [defaultMode] = useShared<'ask' | 'auto'>('agents.defaultMode', 'auto');
  const open = Boolean(projectId && opened?.project_id === projectId);

  const deployments = useQuery<Deployment[]>(
    projectId ? `publish.list:${projectId}` : null,
    async (c) => (await c.call<{ deployments: Deployment[] }>('publish.list', { project_id: projectId }))?.deployments ?? [],
    { topics: ['publish.changed'] },
  );
  const targets = useQuery<TargetsList>(
    projectId && open ? `publish.targets.list:${projectId}` : null,
    (c) => c.call<TargetsList>('publish.targets.list', { project_id: projectId }),
    { topics: ['publish.changed', 'mesh.changed'] },
  );

  const list = deployments.data ?? [];
  const live = list.find((d) => d.status === 'live') ?? null;
  const lastTarget = live?.target_id ?? list[0]?.target_id ?? null;

  const [view, setView] = useState<View>('home');
  const [back, setBack] = useState<View[]>([]);
  const [chosen, setChosen] = useState<TargetInfo | null>(null);
  const [busy, setBusy] = useState<string | null>(null);
  const [problem, setProblem] = useState<{ text: string; next: string; findings?: Finding[] } | null>(null);
  const [check, setCheck] = useState<CheckResult | null>(null);
  const [jobId, setJobId] = useState<string | null>(null);
  const [job, setJob] = useState<PublishJob | null>(null);

  const go = (next: View) => {
    setBack((stack) => [...stack, view]);
    setProblem(null);
    setView(next);
  };
  const close = () => {
    setOpened(null);
    setBack([]);
    setProblem(null);
    if (!getShared('card.open')) setShared('overlay.open', false);
  };
  const goBack = () => {
    const previous = back[back.length - 1];
    if (previous === undefined) return close();
    setProblem(null);
    setView(previous);
    setBack((stack) => stack.slice(0, -1));
  };

  // Opening: the site when one is live, else the one question.
  useEffect(() => {
    if (!open) return;
    setShared('overlay.open', true);
    setBack([]);
    setProblem(null);
    setView(job?.state === 'running' ? 'job' : live ? 'site' : 'home');
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [open]);

  // Esc backs out.
  useEffect(() => {
    if (!open) return;
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') {
        event.preventDefault();
        goBack();
      }
    };
    // Capture: the card host's Esc (on document) sees `defaultPrevented` and stays open.
    window.addEventListener('keydown', onKey, true);
    return () => window.removeEventListener('keydown', onKey, true);
  });

  // The job, live: on every change and once a second while it runs.
  const readJob = async (id: string) => {
    try {
      const next = await client.call<PublishJob>('publish.job.get', { job_id: id });
      setJob(next);
      if (next.state !== 'running') {
        void deployments.refresh();
        if (next.state === 'failed' && next.failure) setProblem(next.failure);
      }
    } catch {
      // The next look tries again.
    }
  };
  useEvent(jobId ? 'publish.changed' : null, (_topic, data) => {
    const change = data as { job_id?: string };
    if (jobId && change?.job_id === jobId) void readJob(jobId);
  });
  useEffect(() => {
    if (!jobId || job?.state !== 'running') return;
    const timer = setInterval(() => void readJob(jobId), 1000);
    return () => clearInterval(timer);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [jobId, job?.state]);

  async function act<T>(name: string, work: () => Promise<T>): Promise<T | undefined> {
    setBusy(name);
    setProblem(null);
    try {
      return await work();
    } catch (cause) {
      setProblem({ text: errorMessage(cause), next: '' });
      return undefined;
    } finally {
      setBusy(null);
    }
  }

  async function fix(findings: Finding[]) {
    await act('fix', async () => {
      const session = await sessionFor(client, selection);
      await say(client, session, fixMessage(findings), defaultMode);
      host.notify('Sent to Cortex.');
    });
  }

  async function publishTo(targetId: string, access?: { mode: string }) {
    if (!projectId) return;
    const started = await act('publish', () => client.call<PublishJob>('publish.run', { project_id: projectId, target_id: targetId, ...(access ? { access } : {}) }));
    if (!started) return;
    setJob(started);
    setJobId(started.id);
    go('job');
  }

  async function runJob(method: 'publish.rollback.run' | 'publish.unpublish.run', deploymentId: string) {
    const started = await act(method, () => client.call<PublishJob>(method, { deployment_id: deploymentId }));
    if (!started) return;
    setJob(started);
    setJobId(started.id);
    go('job');
  }

  async function runCheck(target: TargetInfo) {
    if (!projectId) return;
    setCheck(null);
    go('check');
    const result = await act('check', () => client.call<CheckResult>('publish.check.run', { project_id: projectId, target_id: target.target_id }));
    if (result) setCheck(result);
  }

  /** The member a server-on-the-mesh place is, as its label names it. */
  const memberOf = (target: TargetInfo) => (target.kind === 'mesh-node' ? { host: target.label.replace(/^My own server\s*/, '') } : {});

  async function choose(target: TargetInfo) {
    setChosen(target);
    if (target.ready && target.target_id) return runCheck(target);
    if (target.kind === 'mesh-node' && target.needs === 'server' && !target.target_id) return go('server');
    if (target.needs === 'nothing' && !target.consent && !target.note) {
      // One click: the token is kept, or the place needs nothing more.
      const added = await act('add', () => client.call<{ target: TargetInfo }>('publish.target.add', { project_id: projectId, kind: target.kind, ...memberOf(target) }));
      if (added?.target.ready) {
        setChosen(added.target);
        return runCheck(added.target);
      }
      if (added) setChosen(added.target);
    }
    go('setup');
  }

  /** A place of the list by its kind, reading the list when it is not here yet. */
  async function placeOf(kind: string): Promise<TargetInfo | undefined> {
    const list = targets.data ?? (await act('list', () => client.call<TargetsList>('publish.targets.list', { project_id: projectId })));
    return list?.targets.find((t) => t.kind === kind);
  }

  /** Share a link: the gateway in one click; without one, the card offers a quick link. */
  async function share() {
    const gateway = await placeOf('gateway');
    if (!gateway) {
      setProblem({ text: 'A link to share is not offered for this app.', next: 'Choose Put it online instead.' });
      return;
    }
    await choose(gateway);
  }

  async function quickLink() {
    const quick = await placeOf('quick-link');
    if (!quick) {
      setProblem({ text: 'A quick link is not offered for this app.', next: 'Choose Put it online instead.' });
      return;
    }
    await choose(quick);
  }

  if (!projectId) return null;

  // ---- the row in the project card ----
  const row = (
    <section className="cx-cs cx-publish" data-section="publish" data-build={__CORTEX_BUILD__}>
      <div className="cx-cs-l"><span className="ap">Site</span></div>
      <div className="cx-cs-b">
        <div className="cx-cs-row">
          {live ? <span className="t cx-mono" title={live.url}>{live.url || 'Live'}</span> : <span className="t faint">Not online yet.</span>}
          <span className="grow" />
          {live && lastTarget ? (
            <button type="button" className="detent tiny send" disabled={busy === 'publish' || job?.state === 'running'}
              onClick={() => { setOpened({ project_id: projectId }); void publishTo(lastTarget); }}>Publish again</button>
          ) : (
            <button type="button" className="detent tiny send" onClick={() => setOpened({ project_id: projectId })}>Publish</button>
          )}
        </div>
      </div>
    </section>
  );

  if (!open) return row;

  const title = view === 'phone' ? 'On my phone' : view === 'site' ? 'Your site' : view === 'job' ? (job?.action === 'rollback' ? 'Rolling back' : job?.action === 'unpublish' ? 'Taking it off line' : 'Publishing') : 'Publish';
  const overlay = (
    <div className="cx-publish-layer" role="presentation" onMouseDown={(event) => { if (event.target === event.currentTarget) close(); }}>
      <div className="cx-panel cx-publish-card" role="dialog" aria-modal="true" aria-label={title}>
        <div className="cx-publish-head">
          {back.length > 0 && <button type="button" className="detent tiny" onClick={goBack}>Back</button>}
          <span className="cx-publish-title">{title}</span>
          <span className="grow" />
          <button type="button" className="detent tiny" aria-label="Close" onClick={close}>Close</button>
        </div>
        <div className="cx-publish-body">
          {view === 'home' && (
            <Home
              busy={busy}
              onPhone={() => go('phone')}
              onShare={() => void share()}
              onOnline={() => go('where')}
              onSite={live ? () => go('site') : null}
            />
          )}
          {view === 'phone' && <PhoneView projectId={projectId} />}
          {view === 'where' && (
            <Where
              list={targets.data}
              loading={targets.data === undefined}
              busy={busy}
              onChoose={(target) => void choose(target)}
              onServer={() => go('server')}
            />
          )}
          {view === 'server' && (
            <AddServer base={targets.data?.targets.find((t) => t.kind === 'mesh-node')?.token_page} notify={host.notify} />
          )}
          {view === 'setup' && chosen && (
            <Setup
              target={chosen}
              busy={busy}
              openPage={(url) => void host.shell?.openExternal?.(url)}
              onQuick={() => void quickLink()}
              onServer={() => go('server')}
              onAdd={async (fields) => {
                const added = await act('add', () => client.call<{ target: TargetInfo }>('publish.target.add', { project_id: projectId, kind: chosen.kind, ...memberOf(chosen), ...fields }));
                if (!added) return;
                setChosen(added.target);
                if (added.target.ready) void runCheck(added.target);
              }}
            />
          )}
          {view === 'check' && chosen && (
            <CheckView
              result={check}
              busy={busy}
              onAgain={() => void runCheck(chosen)}
              onFix={(findings) => void fix(findings)}
              onPublish={() => chosen.target_id && void publishTo(chosen.target_id)}
            />
          )}
          {view === 'job' && job && (
            <JobView job={job} onSite={() => { setBack([]); setView('site'); }} />
          )}
          {view === 'site' && live && (
            <Site
              live={live}
              earlier={list.filter((d) => d.target_id === live.target_id && d.status === 'previous')}
              target={targets.data?.targets.find((t) => t.target_id === live.target_id) ?? null}
              busy={busy}
              running={job?.state === 'running'}
              notify={host.notify}
              act={act}
              onPublishAgain={() => void publishTo(live.target_id)}
              onRollback={(d) => void runJob('publish.rollback.run', d.deployment_id)}
              onUnpublish={() => void runJob('publish.unpublish.run', live.deployment_id)}
              onElsewhere={() => go('where')}
              onOpen={(url) => void client.call('browser.open', { url }).catch(() => host.shell?.openExternal?.(url))}
            />
          )}
          {view === 'site' && !live && <p className="cx-publish-say">Nothing is online now.</p>}
        </div>
        {problem && (
          <div className="cx-publish-problem" role="alert">
            <div className="cx-publish-problem-text">{problem.text}</div>
            {problem.next && <div className="cx-publish-problem-next">{problem.next}</div>}
            <div className="cx-publish-acts">
              <button type="button" className="detent tiny" onClick={() => setProblem(null)}>Put away</button>
              <span className="grow" />
              {(problem.findings?.length ?? 0) > 0 && (
                <button type="button" className="detent tiny send" disabled={busy === 'fix'} onClick={() => void fix(problem.findings ?? [])}>Fix this</button>
              )}
            </div>
          </div>
        )}
      </div>
    </div>
  );

  const root = document.getElementById('cc') ?? document.body;
  return (
    <>
      {row}
      {createPortal(overlay, root)}
    </>
  );
}

// ---- views ----

function Big(props: { picture: ReactNode; title: string; line: string; disabled?: boolean; note?: string; onClick?: () => void }) {
  return (
    <button type="button" className="cx-publish-big" disabled={props.disabled} onClick={props.onClick}>
      <span className="cx-publish-pic">{props.picture}</span>
      <span className="cx-publish-big-t">{props.title}</span>
      <span className="cx-publish-big-l">{props.disabled && props.note ? props.note : props.line}</span>
    </button>
  );
}

function Home(props: { busy: string | null; onPhone(): void; onShare(): void; onOnline(): void; onSite: (() => void) | null }) {
  const waiting = props.busy === 'add' || props.busy === 'list';
  return (
    <>
      <p className="cx-publish-q">Where should it go?</p>
      <div className="cx-publish-bigs">
        <Big picture={<Phone />} title="On my phone" line="See it on your phone, on this Wi-Fi. Nothing to sign up for." onClick={props.onPhone} />
        <Big picture={<Link />} title="Share a link" line="An address for the people you send it to. Nothing to sign up for." disabled={waiting} note="Looking for the gateway…" onClick={props.onShare} />
        <Big picture={<Globe />} title="Put it online" line="On your own account or server, with its own address." onClick={props.onOnline} />
      </div>
      {waiting && <p className="cx-publish-say" aria-live="polite">Looking for the gateway…</p>}
      {props.onSite && <button type="button" className="detent cx-publish-wide" onClick={props.onSite}>Your site that is online</button>}
    </>
  );
}

function PhoneView({ projectId }: { projectId: string }) {
  const client = useClient();
  const [result, setResult] = useState<PhoneResult | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let stopped = false;
    const ask = async () => {
      try {
        const next = await client.call<PhoneResult>('publish.phone', { project_id: projectId });
        if (!stopped) {
          setResult(next);
          setError(null);
        }
      } catch (cause) {
        if (!stopped) setError(errorMessage(cause));
      }
    };
    void ask();
    // Kept on while this view is open: asked again every 10 seconds; it stops 30 seconds after.
    const timer = setInterval(() => void ask(), 10_000);
    return () => {
      stopped = true;
      clearInterval(timer);
      void client.call('publish.phone.stop', { project_id: projectId }).catch(() => undefined);
    };
  }, [client, projectId]);
  if (error) return <div className="cx-publish-problem" role="alert"><div className="cx-publish-problem-text">{error}</div></div>;
  if (!result) return <p className="cx-publish-say" aria-live="polite">Starting the app and opening it to your network…</p>;
  return (
    <div className="cx-publish-phone">
      <div className="cx-publish-qr" dangerouslySetInnerHTML={{ __html: result.qr_svg }} />
      <p className="cx-publish-say">Point your phone's camera at the code. Your phone must be on the same Wi-Fi as this computer.</p>
      <p className="cx-mono cx-publish-url">{result.url}</p>
      {result.secure_note && <p className="cx-publish-note">{result.secure_note}</p>}
      <p className="cx-publish-faint">It stays open to your network only while this is open.</p>
    </div>
  );
}

function Where(props: { list: TargetsList | undefined; loading: boolean; busy: string | null; onChoose(target: TargetInfo): void; onServer(): void }) {
  if (props.loading || !props.list) return <p className="cx-publish-say" aria-live="polite">Looking at what the app is…</p>;
  const mine = props.list.targets.filter((t) => t.target_id);
  const offered = props.list.targets.filter((t) => !t.target_id);
  const row = (t: TargetInfo) => (
    <button key={`${t.kind}:${t.target_id ?? ''}`} type="button" className="cx-publish-place" disabled={props.busy === 'add'} onClick={() => props.onChoose(t)}>
      <span className="cx-publish-place-t">{t.label}</span>
      <span className="cx-publish-place-l">{t.ready && t.target_id ? 'Ready.' : t.note ?? t.line}</span>
    </button>
  );
  return (
    <>
      {mine.length > 0 && <p className="cx-publish-q">Your places</p>}
      {mine.map(row)}
      {offered.length > 0 && <p className="cx-publish-q">{mine.length > 0 ? 'Somewhere else' : 'Where should it live?'}</p>}
      {offered.map(row)}
      <button type="button" className="detent cx-publish-wide" onClick={props.onServer}>Add a server to your mesh</button>
    </>
  );
}

/** A server joins the mesh: the node's install steps, with an invitation for it. */
function AddServer({ base, notify }: { base?: string; notify(message: string): void }) {
  const client = useClient();
  const [invite, setInvite] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  useEffect(() => {
    let stopped = false;
    client
      .call<{ code: string; expires_ms: number; invitation?: string }>('mesh.pair.start', {})
      .then((made) => { if (!stopped) setInvite(made.invitation || made.code); })
      .catch((cause) => { if (!stopped) setError(errorMessage(cause)); });
    return () => { stopped = true; };
  }, [client]);
  const files = base ?? 'https://github.com/agentbusiness/CortexCode/releases/latest/download';
  const steps: Array<{ say: string; code: string }> = [
    { say: 'On the server, get the install script and its checksum, and check it:', code: `curl -fsSLO ${files}/install.sh\ncurl -fsSLO ${files}/SHA256SUMS\nsha256sum -c --ignore-missing SHA256SUMS` },
    { say: 'Read it before it runs:', code: 'less install.sh' },
    { say: 'Run it with this invitation:', code: invite ? `sudo bash install.sh '${invite}'` : '' },
  ];
  return (
    <>
      <p className="cx-publish-q">Add a server to your mesh</p>
      <p className="cx-publish-say">A Linux server you rent becomes one of your computers. Publishing to it then needs no SSH keys and no ports opened by hand.</p>
      {error && <div className="cx-publish-problem" role="alert"><div className="cx-publish-problem-text">{error}</div><div className="cx-publish-problem-next">Open Settings &gt; Mesh, then try again.</div></div>}
      <ol className="cx-publish-steps">
        {steps.map((step, i) => (
          <li key={i} className="cx-publish-step">
            <div className="cx-publish-step-b">
              <span className="cx-publish-step-t">{step.say}</span>
              {step.code ? (
                <div className="cx-publish-inline">
                  <pre className="cx-mono cx-publish-code">{step.code}</pre>
                  <button type="button" className="detent tiny" onClick={() => copy(step.code, notify)}>Copy</button>
                </div>
              ) : (
                <span className="cx-publish-say" aria-live="polite">Making an invitation…</span>
              )}
            </div>
          </li>
        ))}
      </ol>
      <p className="cx-publish-faint">The invitation works for one hour, for one computer. Once the server has joined, it shows up in the list as My own server.</p>
    </>
  );
}

function Setup(props: { target: TargetInfo; busy: string | null; openPage(url: string): void; onQuick(): void; onServer(): void; onAdd(fields: Record<string, unknown>): Promise<void> }) {
  const t = props.target;
  const checking = props.busy === 'add' || props.busy === 'list';
  // Hooks first: the same Setup stays mounted while the chosen place changes kind.
  const [token, setToken] = useState('');
  const [address, setAddress] = useState('');
  if (t.kind === 'gateway' && !t.ready) {
    return (
      <>
        <p className="cx-publish-q">{t.note ?? 'Sharing links need a gateway.'}</p>
        <p className="cx-publish-say">A quick link is an address from Cloudflare to the app running on this computer.</p>
        <p className="cx-publish-note">{QUICK_NOTE}</p>
        <div className="cx-publish-acts">
          <button type="button" className="detent" disabled={checking} onClick={() => void props.onAdd({})}>{checking ? 'Looking…' : 'Look for the gateway again'}</button>
          <span className="grow" />
          <button type="button" className="detent send" disabled={checking} onClick={props.onQuick}>Use a quick link</button>
        </div>
      </>
    );
  }
  if (t.kind === 'quick-link' || t.kind === 'mesh-node') {
    if (t.kind === 'mesh-node' && !t.target_id && t.needs === 'server') {
      return (
        <>
          <p className="cx-publish-q">{t.label}</p>
          <p className="cx-publish-say">{t.note ?? t.line}</p>
          <div className="cx-publish-acts"><span className="grow" /><button type="button" className="detent send" onClick={props.onServer}>Add a server</button></div>
        </>
      );
    }
    return (
      <>
        <p className="cx-publish-q">{t.label}</p>
        <p className="cx-publish-say">{t.line}</p>
        {t.note && <p className="cx-publish-note">{t.note}</p>}
        {t.kind === 'quick-link' && <p className="cx-publish-faint">{QUICK_NOTE}</p>}
        <div className="cx-publish-acts">
          <span className="grow" />
          <button type="button" className="detent send" disabled={checking} onClick={() => void props.onAdd({})}>{checking ? (t.kind === 'mesh-node' ? 'Asking the server…' : 'Checking…') : 'Check again'}</button>
        </div>
      </>
    );
  }
  const askAddress =t.kind === 'server' || PANELS.has(t.kind);
  const askToken = t.kind !== 'server' && t.kind !== 'github-pages' && (t.needs === 'token' || PANELS.has(t.kind) || !t.ready);
  const waiting = props.busy === 'add';
  if (t.consent) {
    return (
      <>
        <p className="cx-publish-q">{t.label}</p>
        <p className="cx-publish-say">{t.consent}</p>
        <div className="cx-publish-acts">
          <span className="grow" />
          <button type="button" className="detent send" disabled={waiting} onClick={() => void props.onAdd({ host: t.label.replace(/^My server /, ''), consent: true })}>
            {waiting ? 'Installing Docker…' : 'Install Docker'}
          </button>
        </div>
      </>
    );
  }
  return (
    <form className="cx-publish-setup" onSubmit={(event) => { event.preventDefault(); void props.onAdd({ ...(askAddress && address.trim() ? { host: address.trim() } : {}), ...(askToken && token.trim() ? { token: token.trim() } : {}) }); }}>
      <p className="cx-publish-q">{t.label}</p>
      <p className="cx-publish-say">{t.line}</p>
      {t.note && <p className="cx-publish-note">{t.note}</p>}
      {askAddress && (
        <label className="cx-publish-label">
          {t.kind === 'server' ? 'Server address' : 'Panel address'}
          <span className="field"><input type="text" value={address} autoFocus spellCheck={false} autoCapitalize="off"
            placeholder={t.kind === 'server' ? 'root@203.0.113.5' : 'panel.example.com'} onChange={(event) => setAddress(event.target.value)} /></span>
        </label>
      )}
      {askToken && (
        <label className="cx-publish-label">
          Token
          <span className="field"><input type="password" value={token} autoFocus={!askAddress} autoComplete="off" spellCheck={false}
            placeholder="Paste it here" onChange={(event) => setToken(event.target.value)} /></span>
        </label>
      )}
      {askToken && (t.token_hint || t.token_page) && (
        <p className="cx-publish-faint">
          {t.token_hint} {t.token_page && <button type="button" className="cx-publish-linkish" onClick={() => props.openPage(t.token_page!)}>Where do I find this?</button>}
        </p>
      )}
      {t.kind === 'server' && <p className="cx-publish-faint">This computer signs in with your SSH key; a password is never asked or kept.</p>}
      <div className="cx-publish-acts">
        <span className="grow" />
        <button type="submit" className="detent send" disabled={waiting || (askAddress && !address.trim()) || (askToken && !token.trim() && t.needs === 'token')}>
          {waiting ? (t.kind === 'server' ? 'Looking at the server…' : 'Checking…') : 'Continue'}
        </button>
      </div>
    </form>
  );
}

function FindingLine({ finding }: { finding: Finding }) {
  return (
    <li className={`cx-publish-finding ${finding.severity}`}>
      <span className="cx-publish-finding-t">{finding.text}</span>
      {finding.path && <span className="cx-mono cx-publish-faint"> {finding.path}{finding.line ? `:${finding.line}` : ''}</span>}
    </li>
  );
}

function CheckView(props: { result: CheckResult | null; busy: string | null; onAgain(): void; onFix(findings: Finding[]): void; onPublish(): void }) {
  const r = props.result;
  const [showWarnings, setShowWarnings] = useState(false);
  if (props.busy === 'check' || !r) return <p className="cx-publish-say" aria-live="polite">Checking for secrets, settings the browser sees, known problems in packages, exposed files and data rules…</p>;
  const blocking = r.findings.filter((f) => f.severity === 'block');
  const warnings = r.findings.filter((f) => f.severity === 'warn');
  return (
    <>
      {blocking.length > 0 ? (
        <>
          <p className="cx-publish-q">{blocking.length === 1 ? 'One thing must be fixed first' : `${blocking.length} things must be fixed first`}</p>
          <ul className="cx-publish-findings">{blocking.map((f, i) => <FindingLine key={i} finding={f} />)}</ul>
          <div className="cx-publish-acts">
            <button type="button" className="detent" onClick={props.onAgain}>Check again</button>
            <span className="grow" />
            <button type="button" className="detent send" disabled={props.busy === 'fix'} onClick={() => props.onFix(blocking)}>Fix this</button>
          </div>
        </>
      ) : (
        <p className="cx-publish-q">{warnings.length === 0 ? 'Nothing to fix.' : 'Nothing blocks it.'}</p>
      )}
      {warnings.length > 0 && (
        <>
          <button type="button" className="cx-publish-linkish" aria-expanded={showWarnings} onClick={() => setShowWarnings(!showWarnings)}>
            {warnings.length === 1 ? 'One thing worth knowing' : `${warnings.length} things worth knowing`}
          </button>
          {showWarnings && <ul className="cx-publish-findings">{warnings.map((f, i) => <FindingLine key={i} finding={f} />)}</ul>}
        </>
      )}
      {r.skipped.length > 0 && <p className="cx-publish-faint">{r.skipped.join(' ')}</p>}
      {blocking.length === 0 && (
        <div className="cx-publish-acts">
          <span className="grow" />
          <button type="button" className="detent send" disabled={props.busy === 'publish'} onClick={props.onPublish}>Publish</button>
        </div>
      )}
    </>
  );
}

function JobView({ job, onSite }: { job: PublishJob; onSite(): void }) {
  return (
    <>
      <ol className="cx-publish-steps">
        {job.steps.map((step) => (
          <li key={step.id} className={`cx-publish-step ${step.state}`} data-state={step.state}>
            <span className={`cx-pip cx-pip-${step.state === 'running' ? 'running' : step.state === 'failed' ? 'failed' : step.state === 'done' ? 'done' : 'waiting'}`} />
            <div className="cx-publish-step-b">
              <span className="cx-publish-step-t">{step.title}</span>
              {step.detail && step.state !== 'waiting' && <span className="cx-mono cx-publish-faint">{step.detail}</span>}
              {step.line && <span className="cx-mono cx-publish-line" aria-live={step.state === 'running' ? 'polite' : undefined}>{step.line}</span>}
            </div>
          </li>
        ))}
      </ol>
      {job.state === 'done' && (
        <>
          {job.url && <p className="cx-publish-address cx-mono">{job.url}</p>}
          <p className="cx-publish-say">{job.text}</p>
          <div className="cx-publish-acts">
            <span className="grow" />
            <button type="button" className="detent send" onClick={onSite}>{job.action === 'unpublish' ? 'Done' : 'See your site'}</button>
          </div>
        </>
      )}
    </>
  );
}

function Site(props: {
  live: Deployment;
  earlier: Deployment[];
  target: TargetInfo | null;
  busy: string | null;
  running: boolean;
  notify(message: string): void;
  act<T>(name: string, work: () => Promise<T>): Promise<T | undefined>;
  onPublishAgain(): void;
  onRollback(d: Deployment): void;
  onUnpublish(): void;
  onElsewhere(): void;
  onOpen(url: string): void;
}) {
  const client = useClient();
  const { live } = props;
  const modes = props.target?.access ?? ['anyone'];
  const [mode, setMode] = useState(live.access_mode);
  const [password, setPassword] = useState('');
  const [guest, setGuest] = useState('');
  const [span, setSpan] = useState(INVITE_SPANS[1]?.days ?? 7);
  const [link, setLink] = useState<string | null>(null);
  const [sureOff, setSureOff] = useState(false);
  const [domainOpen, setDomainOpen] = useState(false);
  useEffect(() => setMode(live.access_mode), [live.access_mode]);

  const saveAccess = async (next: string, extra: Record<string, unknown> = {}) => {
    const result = await props.act('access', () => client.call<{ access_mode: string; link?: string }>('publish.access.set', { deployment_id: live.deployment_id, access: { mode: next, ...extra } }));
    if (result?.link) setLink(result.link);
    if (result) props.notify(next === 'anyone' ? 'Anyone with the address can see it now.' : 'Saved.');
  };

  return (
    <>
      <div className="cx-publish-address-row">
        <span className="cx-publish-address cx-mono">{live.url || 'Online'}</span>
      </div>
      <div className="cx-publish-acts">
        {live.url && <button type="button" className="detent" onClick={() => copy(live.url, props.notify)}>Copy</button>}
        {live.url && <button type="button" className="detent" onClick={() => props.onOpen(live.url)}>Open</button>}
        <span className="grow" />
        <button type="button" className="detent send" disabled={props.running || props.busy === 'publish'} onClick={props.onPublishAgain}>Publish again</button>
      </div>
      <p className="cx-publish-faint">Version {live.version} on {live.target_label}, published {ago(live.made_ms)}.</p>
      {live.target_kind === 'quick-link' && <p className="cx-publish-note">{QUICK_NOTE}</p>}
      {(live.warnings?.length ?? 0) > 0 && <ul className="cx-publish-findings">{live.warnings!.map((w, i) => <li key={i} className="cx-publish-finding warn">{w}</li>)}</ul>}

      <p className="cx-publish-q">Who may see it</p>
      <div className="cx-publish-access" role="radiogroup" aria-label="Who may see it">
        {ACCESS.map((choice) => {
          const offered = modes.includes(choice.mode) && choice.mode !== 'mesh';
          return (
            <button key={choice.mode} type="button" role="radio" aria-checked={mode === choice.mode} className="cx-publish-choice" disabled={!offered || props.busy === 'access'}
              title={offered ? choice.line : choice.mode === 'mesh' ? choice.line : 'This place can only show the site to anyone; publish on your own server for this.'}
              onClick={() => { setMode(choice.mode); setLink(null); if (choice.mode === 'anyone' && live.access_mode !== 'anyone') void saveAccess('anyone'); }}>
              <span className="cx-publish-choice-t">{choice.label}</span>
              <span className="cx-publish-choice-l">{offered || choice.mode === 'mesh' ? choice.line : 'Only on your own server.'}</span>
            </button>
          );
        })}
      </div>
      {mode === 'password' && (
        <form className="cx-publish-inline" onSubmit={(event) => { event.preventDefault(); void saveAccess('password', { password }).then(() => setPassword('')); }}>
          <span className="field"><input type="password" value={password} autoComplete="new-password" placeholder={live.access_mode === 'password' ? 'A new password' : 'The password'} onChange={(event) => setPassword(event.target.value)} /></span>
          <button type="submit" className="detent send" disabled={!password.trim() || props.busy === 'access'}>{props.busy === 'access' ? 'Saving…' : 'Save'}</button>
        </form>
      )}
      {mode === 'invited' && (
        <>
          <form className="cx-publish-inline" onSubmit={(event) => { event.preventDefault(); void saveAccess('invited', { invite: { name: guest.trim(), until_ms: Date.now() + span * 86_400_000 } }).then(() => setGuest('')); }}>
            <span className="field"><input type="text" value={guest} placeholder="Who is it for?" onChange={(event) => setGuest(event.target.value)} /></span>
            <div className="seg-set" role="group" aria-label="For how long">
              {INVITE_SPANS.map((s) => <button key={s.days} type="button" aria-pressed={span === s.days} onClick={() => setSpan(s.days)}>{s.label}</button>)}
            </div>
            <button type="submit" className="detent send" disabled={!guest.trim() || props.busy === 'access'}>{props.busy === 'access' ? 'Making…' : 'Make a link'}</button>
          </form>
          {link && (
            <div className="cx-publish-inline">
              <span className="cx-mono cx-publish-link" title={link}>{link}</span>
              <button type="button" className="detent" onClick={() => copy(link, props.notify)}>Copy</button>
            </div>
          )}
          {(live.invites ?? []).filter((i) => !i.revoked && i.until_ms > Date.now()).map((invite) => (
            <div key={invite.invite_id} className="cx-cs-row cx-publish-invite">
              <span className="t">{invite.name}</span>
              <span className="cx-publish-faint">until {new Date(invite.until_ms).toLocaleDateString()}</span>
              <span className="grow" />
              <button type="button" className="detent tiny" disabled={props.busy === 'revoke'} onClick={() => void props.act('revoke', () => client.call('publish.invite.revoke', { invite_id: invite.invite_id }))}>Take back</button>
            </div>
          ))}
        </>
      )}

      {props.earlier.length > 0 && (
        <>
          <p className="cx-publish-q">Earlier versions</p>
          {props.earlier.slice(0, 5).map((d) => (
            <div key={d.deployment_id} className="cx-cs-row cx-publish-version">
              <span className="t">Version {d.version}</span>
              <span className="cx-publish-faint">{ago(d.made_ms)}</span>
              <span className="grow" />
              {d.can_rollback && <button type="button" className="detent tiny" disabled={props.running} onClick={() => props.onRollback(d)}>Roll back</button>}
            </div>
          ))}
        </>
      )}

      {props.target?.can_domain && (
        domainOpen ? <DomainView live={live} onDone={() => setDomainOpen(false)} notify={props.notify} /> : (
          <button type="button" className="detent cx-publish-wide" onClick={() => setDomainOpen(true)}>
            {(live.domains ?? []).length > 0 ? `Your domain: ${(live.domains ?? []).map((d) => d.name).join(', ')}` : 'Add my domain'}
          </button>
        )
      )}

      <div className="cx-publish-acts cx-publish-foot">
        <button type="button" className="detent" onClick={props.onElsewhere}>Somewhere else</button>
        <span className="grow" />
        {sureOff ? (
          <>
            <span className="cx-publish-faint">Take it off line?</span>
            <button type="button" className="detent" onClick={() => setSureOff(false)}>No</button>
            <button type="button" className="detent send" disabled={props.running} onClick={() => { setSureOff(false); props.onUnpublish(); }}>Yes, unpublish</button>
          </>
        ) : (
          <button type="button" className="detent" disabled={props.running} onClick={() => setSureOff(true)}>Unpublish</button>
        )}
      </div>
    </>
  );
}

function DomainView({ live, onDone, notify }: { live: Deployment; onDone(): void; notify(message: string): void }) {
  const client = useClient();
  const existing = live.domains?.[0] ?? null;
  const [typed, setTyped] = useState('');
  const [domain, setDomain] = useState<{ domain_id: string; name: string; records: DnsRecord[]; can_set_up: boolean } | null>(existing ? { ...existing, can_set_up: false } : null);
  const [state, setState] = useState<{ verified: boolean; secure: boolean; note?: string } | null>(existing ? { verified: existing.verified, secure: false } : null);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [cfToken, setCfToken] = useState('');
  const [askToken, setAskToken] = useState(false);
  const done = useRef(false);

  // Looked at every five seconds while this is open, until it answers securely.
  useEffect(() => {
    if (!domain || state?.secure) return;
    done.current = false;
    const look = async () => {
      try {
        const next = await client.call<{ verified: boolean; secure: boolean; note?: string }>('publish.domain.check.run', { domain_id: domain.domain_id });
        if (!done.current) setState(next);
      } catch {
        // The next look tries again.
      }
    };
    void look();
    const timer = setInterval(() => void look(), 5000);
    return () => {
      done.current = true;
      clearInterval(timer);
    };
  }, [client, domain, state?.secure]);

  const add = async () => {
    setBusy('add');
    setError(null);
    try {
      const result = await client.call<{ domain_id: string; name: string; records: DnsRecord[]; can_set_up: boolean }>('publish.domain.add', { deployment_id: live.deployment_id, domain: typed });
      setDomain(result);
      setState({ verified: false, secure: false });
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(null);
    }
  };
  const setUp = async () => {
    if (!domain) return;
    setBusy('setup');
    setError(null);
    try {
      setState(await client.call('publish.domain.setup.run', { domain_id: domain.domain_id, ...(cfToken.trim() ? { token: cfToken.trim() } : {}) }));
      notify('The records were added at Cloudflare.');
      setAskToken(false);
    } catch (cause) {
      setError(errorMessage(cause));
      setAskToken(true);
    } finally {
      setBusy(null);
    }
  };

  const status = useMemo(() => {
    if (!state) return '';
    if (state.secure) return 'Your domain works, with a secure link.';
    return state.note ?? (state.verified ? 'It points here.' : 'Waiting for the records…');
  }, [state]);

  return (
    <div className="cx-publish-domain">
      <p className="cx-publish-q">Your domain</p>
      {!domain ? (
        <form className="cx-publish-inline" onSubmit={(event) => { event.preventDefault(); void add(); }}>
          <span className="field"><input type="text" value={typed} autoFocus spellCheck={false} autoCapitalize="off" placeholder="shop.example.com" onChange={(event) => setTyped(event.target.value)} /></span>
          <button type="submit" className="detent send" disabled={!typed.trim() || busy === 'add'}>{busy === 'add' ? 'Adding…' : 'Add'}</button>
        </form>
      ) : (
        <>
          {domain.records.length > 0 ? (
            <>
              <p className="cx-publish-say">At the company where you bought {domain.name}, add {domain.records.length === 1 ? 'this record' : 'these records'}:</p>
              <table className="cx-publish-records">
                <thead><tr><th>Type</th><th>Name</th><th>Value</th><th /></tr></thead>
                <tbody>
                  {domain.records.map((r, i) => (
                    <tr key={i}>
                      <td className="cx-mono">{r.type}</td>
                      <td className="cx-mono">{r.name}</td>
                      <td className="cx-mono">{r.value}</td>
                      <td><button type="button" className="detent tiny" onClick={() => copy(r.value, notify)}>Copy</button></td>
                    </tr>
                  ))}
                </tbody>
              </table>
            </>
          ) : (
            <p className="cx-publish-say">The host adds the records for {domain.name} itself.</p>
          )}
          <p className="cx-publish-say" aria-live="polite">{status}</p>
          {domain.can_set_up && !state?.verified && (
            askToken ? (
              <form className="cx-publish-inline" onSubmit={(event) => { event.preventDefault(); void setUp(); }}>
                <span className="field"><input type="password" value={cfToken} autoComplete="off" placeholder="A Cloudflare token for this domain's DNS" onChange={(event) => setCfToken(event.target.value)} /></span>
                <button type="submit" className="detent send" disabled={busy === 'setup'}>{busy === 'setup' ? 'Adding…' : 'Set it up'}</button>
              </form>
            ) : (
              <button type="button" className="detent send" disabled={busy === 'setup'} onClick={() => void setUp()}>{busy === 'setup' ? 'Adding the records…' : 'Set it up for me'}</button>
            )
          )}
        </>
      )}
      {error && <div className="cx-publish-problem" role="alert"><div className="cx-publish-problem-text">{error}</div></div>}
      <div className="cx-publish-acts">
        <span className="grow" />
        <button type="button" className="detent" onClick={onDone}>Done</button>
      </div>
    </div>
  );
}

export default definePlugin({ slot: 'card.publish@1', component: PublishCard });

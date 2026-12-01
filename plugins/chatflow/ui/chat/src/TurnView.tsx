import { createContext, memo, useContext, useState, type ReactNode } from 'react';
import { clock, duration, kinds, setShared, showPane, useHost, useQuery, useSelection, useSlotState, useUiPlugins, type ChatFocus, type Json, type JournalEntry, type Task } from '@cortex/sdk';
import { Activity, activityItems, isScaffolding } from './Activity';
import { Attachments } from './Attachments';
import { Edits, type ChangedNote, type EditedFile } from './Edits';
import { KNOWLEDGE, PLAN } from './plan';
import { PlanCard, PlanContext, type PlanActions } from './PlanCard';
import { MarkdownBlock } from './Markdown';
import { routeText, str, type Block, type Step, type Turn } from './transcript';

/**
 * The entry the conversation was asked to bring into view (a notification click, an attribution):
 * folded steps that hold it open, and the step itself opens.
 */
export interface Reveal {
  seq: number | null;
  kind?: string | null;
  check?: string | null;
}
export const RevealContext = createContext<Reveal>({ seq: null });

/** Whether a step holds the revealed entry (its call or its result). */
export function holds(step: Step, seq: number | null): boolean {
  return seq !== null && (step.call.seq === seq || step.result?.seq === seq);
}

export interface TurnActions extends PlanActions {
  /** Answer an ask-mode approval (`chatflow.approve`); resolves when the flow took the answer. */
  approve: (seq: number, approve: boolean) => Promise<void>;
  openFile: (path: string) => void;
  openLink: (url: string) => void;
  /** A file an answer names: code opens in the editor (at its line), Markdown in its view. */
  openNamedFile: (path: string, line: number | null) => void;
  /** Put the files a turn edited back as they were before it, from the edit tool's own results
   * (turns without a Changed note; null: not possible here). */
  undoEdits: ((turn: Turn, files: EditedFile[]) => Promise<void>) | null;
  /** Undo a turn's steps through the step log (null: not possible here). */
  undoSteps: ((note: ChangedNote) => Promise<void>) | null;
  /** The net diff of one path over a turn's steps, from the step log. */
  stepDiff: ((note: ChangedNote, path: string) => Promise<string>) | null;
  /** Send a message to this conversation as the composer does: a turn, or a steer while a run goes. */
  say: (text: string) => Promise<void>;
}

/** After a restart: what happened to each call that was open (drawn by the conversation itself). */
const RESUMED = 'resumed';
/** A note the Design view writes for edits made by hand (`purpose`); the model reads it as a host note. */
const HAND_EDIT = 'design_edit';
/** The route NEW made a project (`{project_id, session_id, root, starter}`): offer to open it. */
const NEW_DONE = 'new_done';

/** A host note drawn for the person as itself, not folded into the work's activity line: hand
 * edits (of a mockup or of the running app), and a project the conversation made. */
function isHandEdit(block: Block): boolean {
  if (block.kind !== 'entry' || block.entry.kind !== kinds.NOTE) return false;
  const purpose = str(block.entry.data.purpose);
  return purpose === HAND_EDIT || (purpose === NEW_DONE && str(block.entry.data.project_id) !== '');
}

/** A turn's blocks in reading order: each run of scaffolding as one group, everything else as itself. */
export type Segment = { kind: 'group'; key: string; blocks: Block[] } | { kind: 'entry'; key: string; block: Block };

/** The model step a block belongs to (`run_id:step` of its reasoning, prose or call), when tagged. */
function stepKey(block: Block): string | null {
  const data = block.kind === 'steps' ? block.steps[0]?.call.data : block.entry.data;
  if (!data || data.host === true || typeof data.step !== 'number') return null;
  return `${str(data.run_id)}:${data.step}`;
}

/**
 * The flow of a step is what the model said, then what it did. Its reasoning is journaled first,
 * so a step's reasoning is held back and folded into the group of that step's calls, after the
 * prose it led to; a step without calls (the answer) keeps its reasoning before the prose.
 */
export function segments(blocks: readonly Block[]): Segment[] {
  const withCalls = new Set<string>();
  for (const block of blocks) {
    const key = block.kind === 'steps' ? stepKey(block) : null;
    if (key) withCalls.add(key);
  }
  const out: Segment[] = [];
  let held: Block[] = [];
  let heldKey: string | null = null;
  const group = (first: Block, ...rest: Block[]) => out.push({ kind: 'group', key: `a${first.key}`, blocks: [first, ...rest] });
  // Scaffolding joins the group before it only within the same step: a later step's reasoning
  // starts its own group, so the list reads step by step (blocks without a step join either way).
  const append = (block: Block) => {
    const last = out.at(-1);
    const key = stepKey(block);
    const lastKey = last?.kind === 'group' ? stepKey(last.blocks[0]!) : null;
    if (last?.kind === 'group' && (key === null || lastKey === null || key === lastKey)) last.blocks.push(block);
    else group(block);
  };
  const releaseHeld = () => {
    if (held.length) {
      const [first, ...rest] = held as [Block, ...Block[]];
      group(first, ...rest);
      held = [];
      heldKey = null;
    }
  };
  for (const block of blocks) {
    if (isHandEdit(block)) {
      releaseHeld();
      out.push({ kind: 'entry', key: block.key, block });
      continue;
    }
    const key = stepKey(block);
    if (block.kind === 'entry' && block.entry.kind === kinds.REASONING && key && withCalls.has(key)) {
      if (heldKey !== key) releaseHeld();
      held.push(block);
      heldKey = key;
      continue;
    }
    if (isScaffolding(block)) {
      if (block.kind === 'steps' && key && key === heldKey) {
        const [first, ...rest] = held as [Block, ...Block[]];
        group(first, ...rest, block);
        held = [];
        heldKey = null;
      } else {
        releaseHeld();
        append(block);
      }
      continue;
    }
    // Prose, a notice, a card: the step's prose comes before its calls, so the held reasoning stays held.
    if (!(key && key === heldKey)) releaseHeld();
    out.push({ kind: 'entry', key: block.key, block });
  }
  releaseHeld();
  return out;
}

/**
 * One exchange: what was asked, then the work and the answer in the order they happened. Each run
 * of the work's scaffolding (steps, reasoning, notes for the model) is one activity line where it
 * happened, and what the model wrote for the person between them (its prose, the answer, notices,
 * approvals, cards) follows the line it came after, so the turn reads in the order it ran. The last
 * line carries the turn's cost; once the turn is done, a card lists what it edited.
 */
export const TurnView = memo(function TurnView({ turn, actions, live, progress = '', liveLines = [] }: { turn: Turn; actions: TurnActions; live: boolean; progress?: string; liveLines?: string[] }) {
  const route = turn.routes.map((entry) => str(entry.data.route)).filter(Boolean).join(' → ');
  const last = turn.routes.at(-1);
  // A route that only answers carries the model's own restatement of the question, not work.
  const routeDetail = last && !['STATUS', 'ANSWER', 'LOOKUP'].includes(str(last.data.route)) ? routeText(last) : '';
  const parts = segments(turn.blocks);
  const closingAt = parts.map((part) => part.kind).lastIndexOf('group');
  // The running line is always the turn's last thing: once the model writes text after its
  // scaffolding, that scaffolding folds to a finished line and the running line follows the text.
  const trailing = closingAt >= 0 && live && parts.at(-1)?.kind !== 'group';
  // The turn's task rows (`task_link`, in the order the plan made them) are one list; a
  // `task_start` note (the host writes one where a task's work begins) makes that task's row the
  // open one, and everything after it nests under that row until the next task starts. The root
  // task (the plan's goal) is not drawn when its tasks are. What comes before any task stays at
  // the top level.
  type Section = { kind: 'section'; key: string; taskId: string; title: string; number: number; children: ReactNode[] };
  const body: Array<ReactNode | Section> = [];
  const sections = new Map<string, Section>();
  let current: Section | null = null;
  const links = turn.blocks.filter((block): block is Extract<Block, { kind: 'entry' }> => block.kind === 'entry' && block.entry.kind === kinds.TASK_LINK);
  const hasChildren = links.some((block) => str(block.entry.data.parent_id) !== '');
  const place = (node: ReactNode) => (current ? current.children : body).push(node);
  const section = (key: string, taskId: string, title: string): Section => {
    // Numbered in the plan's order: Task 1, Task 2, ...
    const made: Section = { kind: 'section', key, taskId, title, number: sections.size + 1, children: [] };
    sections.set(taskId, made);
    body.push(made);
    return made;
  };
  parts.forEach((part, index) => {
    if (part.kind === 'group') {
      const closing = index === closingAt && !trailing;
      place(<Activity key={part.key} turn={turn} items={activityItems(part.blocks)} live={live && closing} progress={closing ? progress : ''} liveLines={closing ? liveLines : []} closing={closing} onOpenFile={actions.openFile} />);
    } else if (part.block.kind === 'entry') {
      const entry = part.block.entry;
      if (entry.kind === kinds.TASK_LINK) {
        if (hasChildren && str(entry.data.parent_id) === '') return;
        if (!sections.has(str(entry.data.task_id))) section(part.key, str(entry.data.task_id), str(entry.data.title) || str(entry.data.task_id));
        return;
      }
      if (entry.kind === kinds.NOTE && str(entry.data.purpose) === 'task_start') {
        const taskId = str(entry.data.task_id);
        current = sections.get(taskId) ?? section(part.key, taskId, str(entry.data.text));
        return;
      }
      place(<EntryView key={part.key} entry={entry} actions={actions} />);
    }
  });
  // No scaffolding: the line (what the turn cost) closes the turn.
  if (closingAt < 0 || trailing) {
    place(<Activity key="activity" turn={turn} items={closingAt < 0 ? activityItems(turn.blocks.filter((block) => !isHandEdit(block))) : []} live={live} progress={progress} liveLines={liveLines} after={trailing} onOpenFile={actions.openFile} />);
  }
  const isSection = (item: ReactNode | Section): item is Section => typeof item === 'object' && item !== null && (item as Section).kind === 'section';
  const rendered: ReactNode[] = body.map((item) => (isSection(item)
    ? (
      <section key={item.key} className="cx-task-run" data-task={item.taskId}>
        <TaskLinkRow taskId={item.taskId} title={item.title} number={item.number} actions={actions} />
        {item.children.length > 0 && <div className="cx-task-run-body">{item.children}</div>}
      </section>
    )
    : item));
  if (!live) rendered.push(<Edits key="edits" turn={turn} actions={{ onOpenFile: actions.openFile, onUndoSteps: actions.undoSteps, onUndoLegacy: actions.undoEdits ? (files) => actions.undoEdits!(turn, files) : null, stepDiff: actions.stepDiff }} />);
  return (
    <>
      {turn.user && (
        <article className="turn you" data-seq={turn.user.seq} aria-label="Your message">
          <div className="turn-h">
            <span className="ap">{typeof turn.user.data.from_steer === 'number' ? 'You steered' : 'You asked'}</span>
            {typeof turn.user.data.from_steer === 'number' && <span className="cx-aside">arrived as the last run ended, so it started this one</span>}
            <span className="grow" />
            <time className="ap faint">{clock(turn.user.ts_ms)}</time>
          </div>
          {str(turn.user.data.text) && <p className="say">{str(turn.user.data.text)}</p>}
          <Attachments data={turn.user.data} />
        </article>
      )}
      {(turn.blocks.length > 0 || turn.routes.length > 0) && (
        <article className="turn model" aria-label="CortexCode's work">
          <div className="turn-h">
            <span className="ap live">Cortex</span>
            {route && <span className="ap origin">{route}</span>}
            <span className="grow" />
            <time className="ap faint">{clock(turn.blocks[0]?.kind === 'entry' ? turn.blocks[0].entry.ts_ms : turn.startedMs)}</time>
          </div>
          {routeDetail && <p className="cx-route-detail">{routeDetail}</p>}
          <div className="message-body">{rendered}</div>
        </article>
      )}
    </>
  );
});

function EntryView({ entry, actions }: { entry: JournalEntry; actions: TurnActions }) {
  const data = entry.data;
  switch (entry.kind) {
    case kinds.ASSISTANT_MESSAGE: {
      const text = str(data.text);
      const streaming = data.streaming === true;
      return (
        <div className={`prose markdown cx-answer${streaming ? ' stream' : ''}`} data-seq={entry.seq} data-streaming={streaming ? 'true' : 'false'}>
          <MarkdownBlock text={text} onLink={actions.openLink} onFile={actions.openNamedFile} />
        </div>
      );
    }
    case kinds.STEER: {
      // A steer that arrived too late for its run became the next turn (`as_turn`): it is drawn
      // once, as that turn's message (the user_message with `from_steer`).
      if (data.as_turn === true) return null;
      const kind = str(data.kind) || 'steer';
      const consumed = data.consumed === true;
      const target = str(data.target);
      const state = consumed
        ? kind === 'followup' ? 'Sent after the run' : 'Taken in before the next step'
        : kind === 'followup' ? 'Queued for after the run' : 'Waiting for the next step';
      return (
        <div className="cx-steer" data-seq={entry.seq} data-kind={kind} data-consumed={consumed ? 'true' : 'false'}>
          <div className="turn-h">
            <span className="ap">{kind === 'followup' ? 'You followed up' : 'You steered'}</span>
            {target && target !== 'chat' && <span className="ap origin">to @{target}</span>}
            <span className="grow" />
            <span className={`ap ${consumed ? 'faint' : 'hot'}`}>{state}</span>
          </div>
          {str(data.text) && <p className="say">{str(data.text)}</p>}
          <Attachments data={data} />
        </div>
      );
    }
    case kinds.STATUS: {
      const state = str(data.state);
      // A turn that ended waiting for the person (`blocked`: it needs something only they can give;
      // `stopped`: a guard ended work that repeated itself) says so as a card, with what it needs;
      // the session list shows "needs you", and this is where the answer is asked for.
      if (state === 'blocked' || state === 'stopped') {
        return (
          <div className="notice commitment cx-needs-you" data-seq={entry.seq} role="alert">
            <span className="kindmark" />
            <span className="ap lbl">{state === 'blocked' ? 'Needs you' : 'Stopped · needs you'}</span>
            <p>{str(data.detail) || 'The work cannot go on without you.'}</p>
            <p className="cx-needs-you-hint">Answer in the message box below; the work goes on from your answer.</p>
          </div>
        );
      }
      if (state !== 'failed' && state !== 'cancelled') return null;
      return (
        <div className={`notice ${state === 'failed' ? 'contradiction' : 'context'}`} data-seq={entry.seq}>
          <span className="kindmark" />
          <span className="ap lbl">{state === 'failed' ? 'The run failed' : 'Stopped'}</span>
          <p>{str(data.detail) || (state === 'failed' ? 'No detail was given.' : 'The run was stopped.')}</p>
        </div>
      );
    }
    case kinds.ERROR:
      return (
        <div className="notice contradiction" role="alert" data-seq={entry.seq}>
          <span className="kindmark" />
          <span className="ap lbl">Trouble{str(data.code) ? ` · ${str(data.code)}` : ''}</span>
          <p>{str(data.message)}</p>
        </div>
      );
    case kinds.TASK_LINK:
      return <TaskLinkRow taskId={str(data.task_id)} title={str(data.title)} actions={actions} />;
    case kinds.AGENT_SPAWNED: {
      const session = str(data.session_id);
      return (
        <ol className="sources-list cx-single">
          <li>
            <button type="button" className="stream-row" disabled={!session} onClick={() => session && actions.openSession(session)}
              title={session ? 'Show the agent\'s session' : undefined}>
              <span className="dot" aria-hidden />
              <span className="who">Agent</span>
              <span className="subject">@{str(data.agent)} {str(data.task_id) ? `· ${str(data.task_id)}` : ''}</span>
              <span className="row-end">{session ? 'open' : ''}</span>
            </button>
          </li>
        </ol>
      );
    }
    case kinds.VERIFICATION:
      return <Verification entry={entry} />;
    case kinds.APPROVAL:
      return <Approval entry={entry} onAnswer={actions.approve} />;
    case kinds.NOTE:
      // Bookkeeping notes without text (a stage closed) are not drawn; notes written for the model
      // (a skill's text, referenced projects) are one line, opened on demand. A task's start is
      // the header of its section (TurnView), not a note.
      if (!str(data.text) || str(data.purpose) === 'task_start') return null;
      if (str(data.purpose) === HAND_EDIT) return <HandEdits entry={entry} />;
      if (str(data.purpose) === NEW_DONE && str(data.project_id)) return <NewProjectDone entry={entry} />;
      return <p className="cx-note" data-seq={entry.seq}>{str(data.text)}</p>;
    case PLAN:
      return <PlanCard entry={entry} actions={actions} />;
    // Knowledge is kept at once; the run's learned line counts it.
    case KNOWLEDGE:
      return null;
    case RESUMED:
      return <Resumed entry={entry} actions={actions} />;
    default:
      return <PluginEntry entry={entry} />;
  }
}

/**
 * An entry of a kind the conversation does not draw: the plugin on `chat.entry.<kind>@1` draws it
 * (a mockup, an interface a tool sent). Props to the plugin: `{ entry, sessionId }`. A kind no
 * plugin draws shows nothing.
 */
function PluginEntry({ entry }: { entry: JournalEntry }) {
  const host = useHost();
  const plugins = useUiPlugins();
  const slot = `chat.entry.${entry.kind}@1`;
  if (!/^[a-z][a-z0-9_-]*$/.test(entry.kind) || !plugins.some((plugin) => plugin.slot === slot)) return null;
  return (
    <div className="cx-entry" data-seq={entry.seq} data-kind={entry.kind}>
      <host.Slot name={slot} props={{ entry, sessionId: entry.session_id }} className="cx-entry-slot" />
    </div>
  );
}

/**
 * A project the conversation made (route NEW): its name and one button that opens it, in the
 * conversation where the request goes on (the note's `session_id`), else the project itself.
 */
function NewProjectDone({ entry }: { entry: JournalEntry }) {
  const selection = useSelection();
  const projectId = str(entry.data.project_id);
  const sessionId = str(entry.data.session_id);
  const root = str(entry.data.root);
  const name = root.split('/').filter(Boolean).pop() || 'the new project';
  return (
    <ol className="sources-list cx-single" data-seq={entry.seq}>
      <li>
        <button type="button" className="stream-row" onClick={() => selection.select(projectId, sessionId || null)} title={root || undefined}>
          <span className="dot" aria-hidden />
          <span className="who">New project</span>
          <span className="subject">{name}</span>
          <span className="row-end">open</span>
        </button>
      </li>
    </ol>
  );
}

/**
 * Hand edits of a mockup, or of the running app (`source: "live"`, no `mockup_id`), one line
 * each, as the person did them ("You moved Format above Period.").
 */
function HandEdits({ entry }: { entry: JournalEntry }) {
  const edits = Array.isArray(entry.data.edits) ? entry.data.edits.filter((edit): edit is string => typeof edit === 'string' && edit.trim() !== '') : [];
  const said = (edit: string) => {
    const text = edit.trim();
    const line = /^you\b/i.test(text) ? text : `You ${text.charAt(0).toLowerCase()}${text.slice(1)}`;
    return /[.!?]$/.test(line) ? line : `${line}.`;
  };
  const live = str(entry.data.source) === 'live';
  if (edits.length === 0) return <p className="cx-note" data-seq={entry.seq}>{live ? 'You changed the running app by hand.' : 'You edited the mockup by hand.'}</p>;
  return (
    <div className="cx-hand-edits" data-seq={entry.seq}>
      {edits.map((edit, index) => <p key={index} className="cx-note">{said(edit)}</p>)}
    </div>
  );
}

interface ResumedCall {
  callId: string;
  tool: string;
  subject: string;
}

function resumedCalls(value: Json | undefined): ResumedCall[] {
  if (!Array.isArray(value)) return [];
  return value.flatMap((item) => (item && typeof item === 'object' && !Array.isArray(item)
    ? [{ callId: str(item.call_id), tool: str(item.tool), subject: str(item.subject) }]
    : []));
}

/** `a`, `a and b`, `a, b and c`. */
function listed(parts: ReactNode[]): ReactNode[] {
  return parts.flatMap((part, index) => (index === 0 ? [part] : [index === parts.length - 1 ? ' and ' : ', ', part]));
}

/**
 * After a restart (`resumed`): each call that was open when the app stopped, by what became of it.
 * Saved (its effect is in the step log), Waiting (an approval still asked, a job still running) and
 * Not known (its result was lost), each with its next step where there is one.
 */
function Resumed({ entry, actions }: { entry: JournalEntry; actions: TurnActions }) {
  const { entries } = useContext(PlanContext);
  const [left, setLeft] = useSlotState<Record<string, boolean>>('resumed.left', {});
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const saved = resumedCalls(entry.data.saved);
  const unknown = resumedCalls(entry.data.unknown);
  const waiting = Array.isArray(entry.data.waiting)
    ? entry.data.waiting.flatMap((item) => (item && typeof item === 'object' && !Array.isArray(item) ? [{ kind: str(item.kind), subject: str(item.subject) }] : []))
    : [];
  // The approvals still asked, in the order they were asked: a waiting answer points at its own.
  const pending = entries.filter((other) => other.kind === kinds.APPROVAL && str(other.data.state) === 'pending');
  let nth = 0;
  const waits = waiting.map((wait) => {
    if (wait.kind !== 'approval') return { ...wait, approval: null };
    const named = wait.subject ? pending.find((other) => str(other.data.question).includes(wait.subject) || JSON.stringify(other.data.args ?? '').includes(wait.subject)) : undefined;
    const approval = named ?? pending[nth] ?? null;
    nth++;
    return { ...wait, approval };
  });
  // Once the person wrote again, the entry is history: what it offered was taken or passed over.
  const answered = entries.some((other) => other.seq > entry.seq && (other.kind === kinds.USER_MESSAGE || other.kind === kinds.STEER));
  const key = `${entry.session_id}:${entry.seq}`;
  const offers = !answered && left[key] !== true;
  const edits = saved.every((call) => call.tool === 'edit');
  const files = [...new Set(saved.map((call) => call.subject).filter(Boolean))];
  const again = async (call: ResumedCall) => {
    setBusy(call.callId || call.subject);
    setError(null);
    try {
      await actions.say(call.tool === 'run' || call.tool === ''
        ? `The result of \`${call.subject}\` was lost when the app restarted. Run it again.`
        : `The result of ${call.tool} \`${call.subject}\` was lost when the app restarted. Do it again.`);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(null);
    }
  };
  const showApproval = (seq: number) => {
    const focus: ChatFocus = { sessionId: entry.session_id, seq, kind: 'approval' };
    setShared('chat.focus', focus);
  };
  const steps = offers && (unknown.some((call) => call.subject) || waits.some((wait) => wait.approval !== null || wait.kind === 'job'));
  return (
    <div className="notice context cx-resumed" data-seq={entry.seq} data-kind="resumed">
      <span className="kindmark" />
      <span className="ap lbl">After the restart</span>
      <ul className="cx-checks cx-resumed-list">
        {saved.length > 0 && (
          <li data-group="saved">
            <span className="ap origin">Saved</span>
            <span className="cx-resumed-what">
              {saved.length} {edits ? 'edit' : 'step'}{saved.length === 1 ? '' : 's'}
              {files.length > 0 && <> in {listed(files.map((file) => (edits
                ? <button key={file} type="button" className="cx-file-link" onClick={() => actions.openFile(file)}>{file}</button>
                : <code key={file}>{file}</code>)))}</>}
            </span>
          </li>
        )}
        {waits.map((wait, index) => (
          <li key={`w${index}`} data-group="waiting">
            <span className="ap hot">Waiting</span>
            <span className="cx-resumed-what">
              {wait.kind === 'approval' ? <>Your answer: allow <code>{wait.subject || 'the call'}</code></> : <><code>{wait.subject || 'A job'}</code> is still running.</>}
            </span>
          </li>
        ))}
        {unknown.map((call, index) => (
          <li key={`u${index}`} data-group="unknown">
            <span className="ap live">Not known</span>
            <span className="cx-resumed-what"><code>{call.subject || call.tool || 'A call'}</code> was running. Its result was lost.</span>
          </li>
        ))}
        {saved.length + waits.length + unknown.length === 0 && (
          <li data-group="none"><span className="cx-resumed-what">Nothing was under way when the app stopped.</span></li>
        )}
      </ul>
      {steps && (
        <div className="acts">
          {unknown.filter((call) => call.subject).map((call, index) => (
            <button key={`u${index}`} type="button" className={`detent${index === 0 ? ' send' : ''}`} data-action="again" disabled={busy !== null}
              title={`Run ${call.subject} again`} onClick={() => void again(call)}>
              <span className="cx-resumed-step">{busy === (call.callId || call.subject) ? 'Sending…' : <>Run {call.subject} again</>}</span>
            </button>
          ))}
          {waits.map((wait, index) => (wait.approval
            ? (
              <button key={`w${index}`} type="button" className="detent" data-action="answer" title={`Go to the question about ${wait.subject || 'the call'}`}
                onClick={() => showApproval(wait.approval!.seq)}>
                <span className="cx-resumed-step">Answer: {wait.subject || 'the call'}</span>
              </button>
            )
            : wait.kind === 'job'
              ? <button key={`w${index}`} type="button" className="detent" data-action="job" onClick={() => showPane('terminal')}>Show the job</button>
              : null))}
          <button type="button" className="detent" data-action="leave" onClick={() => setLeft((current) => ({ ...current, [key]: true }))}>Leave it</button>
        </div>
      )}
      {error && <p className="inline-error" role="alert">Not sent: {error}</p>}
    </div>
  );
}

/**
 * An ask-mode tool call waiting for the person: what it would do and why it needs a yes, with
 * Allow and Deny. Answered approvals stay in the transcript with the answer.
 */
function Approval({ entry, onAnswer }: { entry: JournalEntry; onAnswer: (seq: number, approve: boolean) => Promise<void> }) {
  const data = entry.data;
  const state = str(data.state) || 'pending';
  const [busy, setBusy] = useState<'allow' | 'deny' | null>(null);
  const [error, setError] = useState<string | null>(null);
  const classes = Array.isArray(data.classes) ? (data.classes as Json[]).map((c) => (typeof c === 'string' ? c : JSON.stringify(c))) : [];
  const args = data.args && typeof data.args === 'object' ? JSON.stringify(data.args, null, 2) : str(data.args);
  const answer = async (approve: boolean) => {
    setBusy(approve ? 'allow' : 'deny');
    setError(null);
    try {
      await onAnswer(entry.seq, approve);
    } catch (cause) {
      setError(cause instanceof Error ? cause.message : String(cause));
    } finally {
      setBusy(null);
    }
  };
  const pending = state === 'pending';
  return (
    <div className={`notice cx-approval${pending ? ' commitment' : state === 'approved' ? ' context' : ' overdue'}`} data-seq={entry.seq} data-state={state} role={pending ? 'alert' : undefined}>
      <span className="kindmark" />
      <span className="ap lbl">{pending ? 'Needs you' : state === 'approved' ? 'Allowed' : 'Denied'} · {str(data.tool) || 'tool'}</span>
      {str(data.question) && <p className="cx-approval-q">{str(data.question)}</p>}
      {classes.length > 0 && (
        <p className="cx-approval-classes">
          <span className="ap faint">Asks for</span>
          {classes.map((name) => <span key={name} className="ap origin">{name}</span>)}
        </p>
      )}
      {args && (
        <details className="cx-approval-args">
          <summary className="ap faint">What it would run</summary>
          <pre className="run-output">{args}</pre>
        </details>
      )}
      {pending && (
        <div className="acts">
          <button className="detent" type="button" data-action="allow" disabled={busy !== null} onClick={() => void answer(true)}>{busy === 'allow' ? 'Allowing…' : 'Allow'}</button>
          <button className="detent warn" type="button" data-action="deny" disabled={busy !== null} onClick={() => void answer(false)}>{busy === 'deny' ? 'Denying…' : 'Deny'}</button>
        </div>
      )}
      {error && <p className="inline-error">Not answered: {error}</p>}
    </div>
  );
}

function Verification({ entry }: { entry: JournalEntry }) {
  const report = entry.data.report as Record<string, Json> | undefined;
  const ok = report?.ok === true;
  const checks = Array.isArray(report?.checks) ? (report!.checks as Array<Record<string, Json>>) : [];
  return (
    <div className={`notice ${ok ? 'context' : 'contradiction'}`} data-seq={entry.seq}>
      <span className="kindmark" />
      <span className="ap lbl">{ok ? 'Contract verified' : 'Contract not met'} · {str(entry.data.task_id)}</span>
      <ul className="cx-checks">
        {checks.map((check, index) => (
          <li key={index} className={check.ok === true ? 'ok' : 'bad'} data-check={str(check.name)}>
            <span className="ap">{check.ok === true ? 'Pass' : 'Fail'}</span>
            <span className="cx-check-name">{str(check.name)}</span>
            {typeof check.duration_ms === 'number' && <span className="ap faint">{duration(check.duration_ms)}</span>}
            {check.ok !== true && str(check.output_tail) && <pre className="run-output">{str(check.output_tail)}</pre>}
          </li>
        ))}
      </ul>
    </div>
  );
}

/** A task's state in words, from the memory task it links to. */
export function taskState(task: Task | undefined): string {
  if (!task) return 'pending';
  const waits = (task.depends_on ?? []).length > 0 && task.status === 'pending';
  return waits ? 'pending' : task.status.replace(/_/g, ' ');
}

/**
 * A task the turn made (`task_link`): its title and, from the task record, its state (pending,
 * in progress, done, failed), live as the loop works it. Opens the task on the board.
 */
function TaskLinkRow({ taskId, title, number, actions }: { taskId: string; title: string; number?: number; actions: PlanActions }) {
  const { projectId } = useSelection();
  const tasks = useQuery<Task[]>(projectId ? `memory.task.list:${projectId}` : null, async (c) => (await c.call<{ tasks: Task[] }>('memory.task.list', { project_id: projectId }))?.tasks ?? [], { topics: ['memory.task.changed', 'agents.changed'] });
  const task = tasks.data?.find((item) => item.id === taskId);
  const state = taskState(task);
  return (
    <ol className="sources-list cx-single">
      <li>
        <button type="button" className="stream-row cx-task-link" data-task={taskId} data-state={state.replace(/ /g, '_')} onClick={() => actions.openTask(taskId)} title="Open the task on the board">
          <span className="dot" aria-hidden />
          <span className="who">{number ? `Task ${number}` : 'Task'}</span>
          <span className="subject">{title || taskId}</span>
          <span className="row-end cx-task-state">{state}</span>
        </button>
      </li>
    </ol>
  );
}

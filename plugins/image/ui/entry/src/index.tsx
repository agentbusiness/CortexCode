/**
 * chat.entry.image@1 — the picture entry of the conversation (an `image` journal entry:
 * `{job_id, kind, prompt, size, name?, alt?, project_id?}`, written by the chat flow from an `image`
 * tool call's `display.image`). The pictures appear as they are made, each preview sharpening at
 * every step; one click keeps one (saved into the project under the name shown, which can be
 * changed in place first); "More like this" makes four more with that one as the reference;
 * "Change" opens it in a viewer where a region is marked with the Brush or a Box and one line says
 * what should change; the viewer lists its versions, each of which can be brought back.
 * Props from the conversation: `{ entry, sessionId }`.
 */

import { useCallback, useEffect, useRef, useState, type KeyboardEvent as ReactKeyboardEvent, type PointerEvent as ReactPointerEvent } from 'react';
import { definePlugin, errorMessage, useClient, useQuery, type Json, type JournalEntry } from '@cortex/sdk';
import './entry.css';

interface JobItem {
  index: number;
  preview_path?: string;
  path?: string;
  picture?: string;
  width?: number;
  height?: number;
  done: boolean;
}

interface Job {
  job_id: string;
  kind: string;
  state: string;
  stage: string;
  step: number;
  of: number;
  note?: string;
  items: JobItem[];
  prompt?: string;
  error?: string;
}

interface Picture {
  key: string;
  kind: string;
  prompt: string;
  path: string;
  width: number;
  height: number;
  made_ms: number;
  kept: boolean;
  saved?: string[];
  edit_of?: string;
}

interface ReadResult {
  mime: string;
  data: string;
  width: number;
  height: number;
}

function str(value: Json | undefined): string {
  return typeof value === 'string' ? value : '';
}

/** What each stage reads as while it runs. */
const STAGE_WORDS: Record<string, string> = {
  queued: 'Waiting for the picture before it',
  download: 'Getting the picture model, once',
  room: 'Making room beside the language model',
  load: 'Loading the picture model',
  encode: 'Reading the prompt',
  denoise: 'Making the picture',
  decode: 'Finishing the pixels',
  save: 'Saving',
};

function ended(state: string): boolean {
  return state === 'done' || state === 'failed' || state === 'stopped';
}

/** A file name from words, as the plugin makes it (so the name shown is the name saved). */
function slug(words: string): string {
  const out = words.toLowerCase().replace(/[^a-z0-9]+/g, '-').replace(/^-+|-+$/g, '').slice(0, 48).replace(/-+$/, '');
  return out || 'picture';
}

/** A proposed name: the entry's own, else the prompt's first words. */
function proposedName(data: Record<string, Json>): string {
  const given = str(data.name);
  if (given) return slug(given);
  return slug(str(data.prompt).split(/\s+/).slice(0, 4).join(' '));
}

/** A picture's pixels (a key, or a preview file of the plugin), read when shown. */
function Thumb({ path, version, alt, size = 'preview' }: { path: string; version: string | number; alt: string; size?: 'preview' | 'full' }) {
  const read = useQuery<ReadResult>(path ? `image.read:${size}:${path}:${version}` : null, (c) => c.call<ReadResult>('image.read', { path, size }));
  if (read.data) return <img className="cx-image-pic" src={`data:${read.data.mime};base64,${read.data.data}`} alt={alt} draggable={false} />;
  return <span className="cx-image-blank" aria-label={read.error ? 'The picture could not be shown' : 'Loading the picture'} />;
}

function Progress({ job }: { job: Job }) {
  const words = job.note || STAGE_WORDS[job.stage] || 'Working';
  const share = job.of > 0 ? Math.min(1, job.step / job.of) : 0;
  return (
    <div className="cx-image-progress" role="status" aria-live="polite">
      <span className="ap">{words}{job.of > 0 && job.stage === 'denoise' ? ` · step ${job.step} of ${job.of}` : ''}</span>
      <span className="cx-image-meter" aria-hidden="true"><span style={{ width: `${Math.round(share * 100)}%` }} /></span>
    </div>
  );
}

interface Saved {
  files: Array<{ path: string }>;
  undoable: boolean;
}

/** One finished picture: keep it under the name shown (changed in place first), more like it, change it. */
function Variant({ item, job, name, data, onMore, onOpen }: {
  item: JobItem;
  job: Job;
  name: string;
  data: Record<string, Json>;
  onMore: (key: string) => void;
  onOpen: (key: string) => void;
}) {
  const client = useClient();
  const key = item.picture ?? '';
  const projectId = str(data.project_id);
  const [label, setLabel] = useState(item.index === 0 ? name : `${name}-${item.index + 1}`);
  const [saved, setSaved] = useState<Saved | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const keep = async () => {
    setBusy(true);
    setError(null);
    try {
      const alt = str(data.alt) || job.prompt || str(data.prompt);
      const result = await client.call<Saved>('image.save', { path: key, project_id: projectId, name_hint: label, alt });
      setSaved(result);
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };
  return (
    <figure className="cx-image-variant" data-picture={key}>
      <button type="button" className="cx-image-open" onClick={() => onOpen(key)} aria-label="Open to change it">
        <Thumb path={key} version="done" alt={job.prompt || 'A picture'} />
      </button>
      {saved
        ? <figcaption className="ap faint">Kept as {saved.files[0]?.path}{saved.undoable ? '' : ' (written directly)'}</figcaption>
        : (
          <figcaption className="cx-image-acts">
            {projectId && (
              <>
                <input className="cx-image-name" value={label} aria-label="File name" spellCheck={false}
                  onChange={(event) => setLabel(event.target.value)}
                  onBlur={() => setLabel(slug(label))} />
                <button type="button" className="detent send" disabled={!key || busy || !label.trim()} onClick={() => void keep()}>{busy ? 'Keeping…' : 'Keep'}</button>
              </>
            )}
            <button type="button" className="detent" disabled={!key} onClick={() => onMore(key)}>More like this</button>
            <button type="button" className="detent" disabled={!key} onClick={() => onOpen(key)}>Change</button>
          </figcaption>
        )}
      {error && <p className="inline-error" role="alert">Not kept: {error}</p>}
    </figure>
  );
}

/** One job: its pictures as they come, its progress, its end. */
function JobView({ jobId, name, data, onMore, onOpen }: {
  jobId: string;
  name: string;
  data: Record<string, Json>;
  onMore: (key: string) => void;
  onOpen: (key: string) => void;
}) {
  const client = useClient();
  const job = useQuery<Job>(jobId ? `image.job:${jobId}` : null, (c) => c.call<Job>('image.job.get', { job_id: jobId }), {
    topics: ['image.progress'],
    when: (_topic, event) => (event as { job_id?: string } | null)?.job_id === jobId,
  });
  const now = job.data;
  if (!now) {
    return job.error ? <p className="ap faint">This job is no longer kept here.</p> : <div className="cx-image-progress"><span className="ap">Starting…</span></div>;
  }
  const stop = () => void client.call('image.job.stop', { job_id: jobId }).catch(() => undefined);
  return (
    <div className="cx-image-job" data-job={jobId} data-state={now.state}>
      <div className={`cx-image-grid n${now.items.length}`}>
        {now.items.map((item) => item.done && item.picture
          ? <Variant key={item.index} item={item} job={now} name={name} data={data} onMore={onMore} onOpen={onOpen} />
          : (
            <figure key={item.index} className="cx-image-variant making">
              {item.preview_path
                ? <Thumb path={item.preview_path} version={now.step} alt="The picture as it is being made" />
                : <span className="cx-image-blank" />}
            </figure>
          ))}
      </div>
      {!ended(now.state) && (
        <div className="cx-image-running">
          <Progress job={now} />
          <button type="button" className="detent" onClick={stop}>Stop</button>
        </div>
      )}
      {now.state === 'failed' && <p className="inline-error" role="alert">{now.error ?? 'The picture was not made.'}</p>}
      {now.state === 'stopped' && <p className="ap faint">Stopped.</p>}
    </div>
  );
}

type Tool = 'brush' | 'box';

/** The viewer: the picture large, Brush and Box to mark a region, one line for the change, versions. */
function Viewer({ pictureKey, data, sessionId, onChanged, onClose }: {
  pictureKey: string;
  data: Record<string, Json>;
  sessionId?: string;
  onChanged: (jobId: string) => void;
  onClose: () => void;
}) {
  const client = useClient();
  const [shown, setShown] = useState(pictureKey);
  const [tool, setTool] = useState<Tool>('box');
  const [box, setBox] = useState<{ x: number; y: number; w: number; h: number } | null>(null);
  const [painted, setPainted] = useState(false);
  const [text, setText] = useState('');
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  const stage = useRef<HTMLDivElement>(null);
  const canvas = useRef<HTMLCanvasElement>(null);
  const drag = useRef<{ x: number; y: number } | null>(null);
  const picture = useQuery<{ picture: Picture; versions: Picture[] }>(`image.get:${shown}`, (c) => c.call<{ picture: Picture; versions: Picture[] }>('image.get', { key: shown }), {
    topics: ['image.changed'],
  });
  const current = picture.data?.picture;

  useEffect(() => {
    const onKey = (event: KeyboardEvent) => {
      if (event.key === 'Escape') onClose();
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [onClose]);

  const clear = useCallback(() => {
    setBox(null);
    setPainted(false);
    const surface = canvas.current;
    surface?.getContext('2d')?.clearRect(0, 0, surface.width, surface.height);
  }, []);

  useEffect(() => clear(), [shown, tool, clear]);

  /** A pointer's place as fractions of the picture. */
  const at = (event: ReactPointerEvent) => {
    const rect = stage.current?.getBoundingClientRect();
    if (!rect || rect.width === 0 || rect.height === 0) return { x: 0, y: 0 };
    return { x: Math.min(1, Math.max(0, (event.clientX - rect.left) / rect.width)), y: Math.min(1, Math.max(0, (event.clientY - rect.top) / rect.height)) };
  };
  const paint = (point: { x: number; y: number }, from?: { x: number; y: number }) => {
    const surface = canvas.current;
    const context = surface?.getContext('2d');
    if (!surface || !context) return;
    context.strokeStyle = 'rgba(255,255,255,1)';
    context.lineCap = 'round';
    context.lineJoin = 'round';
    context.lineWidth = Math.max(8, surface.width * 0.04);
    context.beginPath();
    const start = from ?? point;
    context.moveTo(start.x * surface.width, start.y * surface.height);
    context.lineTo(point.x * surface.width, point.y * surface.height);
    context.stroke();
    setPainted(true);
  };
  const down = (event: ReactPointerEvent<HTMLDivElement>) => {
    event.currentTarget.setPointerCapture(event.pointerId);
    const point = at(event);
    drag.current = point;
    if (tool === 'brush') paint(point);
    else setBox({ x: point.x, y: point.y, w: 0, h: 0 });
  };
  const move = (event: ReactPointerEvent<HTMLDivElement>) => {
    const start = drag.current;
    if (!start) return;
    const point = at(event);
    if (tool === 'brush') {
      paint(point, start);
      drag.current = point;
    } else {
      setBox({ x: Math.min(start.x, point.x), y: Math.min(start.y, point.y), w: Math.abs(point.x - start.x), h: Math.abs(point.y - start.y) });
    }
  };
  const up = () => {
    drag.current = null;
  };

  const send = async () => {
    const instruction = text.trim();
    if (!instruction || busy) return;
    setBusy(true);
    setError(null);
    try {
      const params: Record<string, unknown> = { path: shown, instruction, project_id: str(data.project_id) || undefined, session_id: sessionId };
      if (tool === 'box' && box && box.w > 0.01 && box.h > 0.01) params.region = box;
      if (tool === 'brush' && painted && canvas.current) params.mask_png = canvas.current.toDataURL('image/png').split(',')[1];
      const job = await client.call<Job>('image.edit.run', params);
      onChanged(job.job_id);
      onClose();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };
  const bringBack = async (key: string) => {
    setError(null);
    try {
      const restored = await client.call<Picture>('image.version.restore', { key });
      setShown(restored.key);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };
  const onLine = (event: ReactKeyboardEvent<HTMLInputElement>) => {
    if (event.key === 'Enter') {
      event.preventDefault();
      void send();
    }
  };

  const width = current?.width || 1024;
  const height = current?.height || 1024;
  const versions = picture.data?.versions ?? [];
  return (
    <div className="modal-backdrop" onClick={onClose}>
      <div className="modal-card cx-image-viewer" role="dialog" aria-label="Change the picture" onClick={(event) => event.stopPropagation()}>
        <div className="cx-image-tools" role="toolbar" aria-label="Mark what should change">
          <button type="button" className="detent" aria-pressed={tool === 'brush'} onClick={() => setTool('brush')}>Brush</button>
          <button type="button" className="detent" aria-pressed={tool === 'box'} onClick={() => setTool('box')}>Box</button>
          {(box || painted) && <button type="button" className="detent" onClick={clear}>Clear</button>}
          <span className="toolbar-spacer" />
          <button type="button" className="detent" onClick={onClose} aria-label="Close">Close</button>
        </div>
        <div ref={stage} className="cx-image-stage" style={{ aspectRatio: `${width} / ${height}` }} onPointerDown={down} onPointerMove={move} onPointerUp={up} onPointerCancel={up}>
          <Thumb path={shown} version="full" alt={current?.prompt || 'The picture'} size="full" />
          <canvas ref={canvas} className="cx-image-mask" width={Math.min(width, 1024)} height={Math.round(Math.min(width, 1024) * height / width)} data-tool={tool} />
          {box && tool === 'box' && box.w > 0 && (
            <span className="cx-image-box" style={{ left: `${box.x * 100}%`, top: `${box.y * 100}%`, width: `${box.w * 100}%`, height: `${box.h * 100}%` }} />
          )}
        </div>
        <input className="cx-image-line" value={text} autoFocus placeholder="What should change here?" aria-label="What should change here?"
          onChange={(event) => setText(event.target.value)} onKeyDown={onLine} disabled={busy} />
        {busy && <p className="ap faint" role="status">Starting the change…</p>}
        {error && <p className="inline-error" role="alert">{error}</p>}
        {versions.length > 1 && (
          <div className="cx-image-versions" aria-label="Versions">
            {versions.map((version, at) => (
              <figure key={version.key} className={version.key === shown ? 'current' : ''}>
                <button type="button" className="cx-image-open" onClick={() => setShown(version.key)} aria-label={`Show version ${at + 1}`}>
                  <Thumb path={version.key} version="done" alt={`Version ${at + 1}`} />
                </button>
                {version.key !== versions[versions.length - 1]?.key && (
                  <button type="button" className="detent tiny" onClick={() => void bringBack(version.key)}>Bring back</button>
                )}
              </figure>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}

function ImageEntry({ entry, sessionId }: { entry: JournalEntry; sessionId?: string }) {
  const client = useClient();
  const data = entry.data;
  const first = str(data.job_id);
  const [jobs, setJobs] = useState<string[]>(first ? [first] : []);
  const [open, setOpen] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const name = proposedName(data);
  const machine = useQuery<{ can_make: boolean; reason?: string }>('image.machine', (c) => c.call<{ can_make: boolean; reason?: string }>('image.machine.get', {}));

  useEffect(() => {
    if (first && !jobs.includes(first)) setJobs((known) => [first, ...known]);
  }, [first, jobs]);

  const more = async (key: string) => {
    setError(null);
    try {
      const job = await client.call<Job>('image.generate.run', {
        prompt: str(data.prompt),
        size: str(data.size) || 'square',
        count: 4,
        references: [key],
        project_id: str(data.project_id) || undefined,
        session_id: sessionId,
      });
      setJobs((known) => [...known, job.job_id]);
    } catch (cause) {
      setError(errorMessage(cause));
    }
  };

  const title = str(data.kind) === 'edit' ? 'Picture · changed' : 'Picture';
  return (
    <section className="notice cx-image" data-kind="image" aria-label="Picture">
      <span className="kindmark" />
      <span className="ap lbl">{title}{str(data.prompt) ? ` · ${str(data.prompt)}` : ''}</span>
      {machine.data && !machine.data.can_make && (
        <p className="cx-image-none">{machine.data.reason ?? 'This computer makes no pictures.'} Once a computer of your mesh lends its picture model, pictures are made there.</p>
      )}
      {jobs.map((jobId) => (
        <JobView key={jobId} jobId={jobId} name={name} data={data} onMore={(key) => void more(key)} onOpen={setOpen} />
      ))}
      {error && <p className="inline-error" role="alert">{error}</p>}
      {open && (
        <Viewer pictureKey={open} data={data} sessionId={sessionId}
          onChanged={(jobId) => setJobs((known) => [...known, jobId])} onClose={() => setOpen(null)} />
      )}
    </section>
  );
}

export default definePlugin({ slot: 'chat.entry.image@1', component: ImageEntry });

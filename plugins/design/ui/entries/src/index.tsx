/**
 * chat.entry.mockup@1 — the Mockup entry of the conversation (a `mockup` journal entry:
 * `{mockup_id, title, screens: [{id, name}], version, status, summary}`): what was drawn, with Open
 * in Design, Comment and Approve. Once the version it shows is approved it is context: the build is
 * checked against it. Props from the conversation: `{ entry, sessionId }`.
 */

import { useState } from 'react';
import { definePlugin, errorMessage, showPane, useClient, useQuery, useShared, type Json, type JournalEntry } from '@cortex/sdk';
import './entries.css';

/** What the entry reads of `design.mockup.get`: the mockup's state now. */
interface MockupNow {
  mockup: { id: string; title: string; status: string; version: number; approved_version?: number | null };
  screens: Array<{ id: string; name: string }>;
}

function str(value: Json | undefined): string {
  return typeof value === 'string' ? value : '';
}

function MockupEntry({ entry }: { entry: JournalEntry; sessionId?: string }) {
  const client = useClient();
  const data = entry.data;
  const mockupId = str(data.mockup_id);
  const version = typeof data.version === 'number' ? data.version : 0;
  const [shown, setShown] = useShared<string | null>('design.mockup', null);
  const [, setMode] = useShared<'look' | 'comment' | 'edit'>('design.mode', 'look');
  const [, setCompare] = useShared<{ mockup_id: string; screen_id: string; url: string } | null>('design.compare', null);
  const [tab] = useShared<string>('pane.tab', 'code');
  const [collapsed] = useShared<boolean>('layout.paneCollapsed', false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);
  // The mockup as it is now: an entry drawn before an approval, or before a deletion, says so.
  const now = useQuery<MockupNow>(
    mockupId ? `design.mockup.get:${mockupId}` : null,
    (c) => c.call<MockupNow>('design.mockup.get', { mockup_id: mockupId }),
    { topics: ['design.changed'], when: (_topic, change) => (change as { mockup_id?: string } | null)?.mockup_id === mockupId },
  );
  const live = now.data?.mockup;
  const approved = str(data.status) === 'approved'
    || (live !== undefined && live.status === 'approved' && (live.approved_version ?? live.version) >= version);
  const title = str(data.title) || live?.title || 'Untitled';
  const count = Array.isArray(data.screens) ? data.screens.length : now.data?.screens.length ?? 0;
  const summary = str(data.summary);
  const open = tab === 'design' && !collapsed && shown === mockupId;
  const gone = !now.data && Boolean(now.error) && now.errorCode !== 'unavailable';

  const show = (mode: 'look' | 'comment') => {
    setCompare(null);
    setShown(mockupId);
    setMode(mode);
    // The Design view comes to the front, and the pane opens if it was closed.
    showPane('design');
  };
  const approve = async () => {
    setBusy(true);
    setError(null);
    try {
      await client.call('design.approve', { mockup_id: mockupId });
      await now.refresh();
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(false);
    }
  };

  return (
    <section className={`notice cx-mockup ${approved ? 'context' : 'commitment'}`} data-kind="mockup" data-mockup={mockupId} data-status={approved ? 'approved' : 'draft'} aria-label="Mockup">
      <span className="kindmark" />
      <span className="ap lbl">
        Mockup · {title} · {approved ? 'approved' : `${count} screen${count === 1 ? '' : 's'}`}
      </span>
      {summary && <p>{summary}</p>}
      {approved && !summary && <p>Version {live?.approved_version ?? version}. The build is checked against it.</p>}
      {gone
        ? <p className="cx-mockup-gone">This mockup is no longer kept.</p>
        : (
          <div className="acts">
            <button type="button" className="detent" data-action="open" aria-pressed={open} disabled={!mockupId} onClick={() => show('look')}>Open in Design</button>
            {!approved && <button type="button" className="detent" data-action="comment" disabled={!mockupId} onClick={() => show('comment')}>Comment</button>}
            {!approved && <button type="button" className="detent send" data-action="approve" disabled={!mockupId || busy} onClick={() => void approve()}>{busy ? 'Approving…' : 'Approve'}</button>}
          </div>
        )}
      {error && <p className="inline-error" role="alert">Not approved: {error}</p>}
    </section>
  );
}

export default definePlugin({ slot: 'chat.entry.mockup@1', component: MockupEntry });

/**
 * settings.mcp@1 — the outside MCP servers the person added (`tools.mcp.servers`): each one's
 * state and tools, a switch to turn it off (`tools.mcp.enable`), Remove with a confirmation in
 * place (`tools.mcp.remove`), and a form to add one (`tools.mcp.connect`) from a name and a
 * command line or an address. A pasted `{"mcpServers": {...}}` config fills the form; nothing is
 * added until Add is pressed. The values of variables and headers go to the Keychain with the
 * call and are never read back: the list shows their names only.
 */

import { useState } from 'react';
import { definePlugin, errorMessage, useClient, useQuery, ServiceProblem } from '@cortex/sdk';
import './mcp.css';

interface ServerTool {
  name: string;
  model_name?: string;
  description?: string;
  for_model?: boolean;
  for_app?: boolean;
  interface?: boolean;
}

interface Server {
  name: string;
  transport: 'stdio' | 'http';
  command?: string;
  args?: string[];
  cwd?: string;
  url?: string;
  env?: string[];
  headers?: string[];
  enabled: boolean;
  state: 'stopped' | 'running' | 'failed';
  reason?: string;
  protocol?: string;
  title?: string;
  tool_count: number;
  tools?: ServerTool[];
}

/** What the form holds: plain text, as typed. */
interface Draft {
  name: string;
  /** A command line (`npx -y @example/server`) or an address (`https://…`). */
  line: string;
  /** Variables (a program) or headers (an address), one `NAME=value` per line. */
  pairs: string;
}

const EMPTY: Draft = { name: '', line: '', pairs: '' };

/** Whether the line is an address, not a program. */
function isAddress(line: string): boolean {
  return /^https?:\/\//i.test(line.trim());
}

/** One word of a command line, quoted when it holds a space or a quote. */
function word(text: string): string {
  return /^[A-Za-z0-9_@%+=:,./-]+$/.test(text) ? text : `'${text.replace(/'/g, `'\\''`)}'`;
}

/** `NAME=value` lines (or `Name: value` for a header) as an object; lines without a name are left out. */
export function readPairs(text: string): Record<string, string> {
  const pairs: Record<string, string> = {};
  for (const raw of text.split('\n')) {
    const line = raw.trim();
    if (!line || line.startsWith('#')) continue;
    const at = line.search(/[=:]/);
    if (at <= 0) continue;
    const name = line.slice(0, at).trim().replace(/^export\s+/, '');
    const value = line.slice(at + 1).trim().replace(/^(['"])(.*)\1$/, '$2');
    if (name && value) pairs[name] = value;
  }
  return pairs;
}

function isRecord(value: unknown): value is Record<string, unknown> {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

function pairsText(value: unknown): string {
  if (!isRecord(value)) return '';
  return Object.entries(value)
    .filter(([, item]) => typeof item === 'string' || typeof item === 'number')
    .map(([name, item]) => `${name}=${String(item)}`)
    .join('\n');
}

/** One server of a pasted config as a draft; null when it names neither a program nor an address. */
function draftOf(name: string, entry: unknown): Draft | null {
  if (!isRecord(entry)) return null;
  const url = typeof entry.url === 'string' ? entry.url : typeof entry.serverUrl === 'string' ? entry.serverUrl : '';
  if (url.trim()) return { name, line: url.trim(), pairs: pairsText(entry.headers) };
  const command = typeof entry.command === 'string' ? entry.command.trim() : '';
  if (!command) return null;
  const args = Array.isArray(entry.args) ? entry.args.filter((arg): arg is string | number => typeof arg === 'string' || typeof arg === 'number').map(String) : [];
  return { name, line: [command, ...args].map(word).join(' '), pairs: pairsText(entry.env) };
}

/**
 * The servers of a pasted config: `{"mcpServers": {name: {...}}}` (also `servers`, as some editors
 * write it), the inner object alone, or one server's own object. [] when the text is no such config.
 */
export function readConfig(text: string): Draft[] {
  let parsed: unknown;
  try {
    parsed = JSON.parse(text);
  } catch {
    // A fragment copied without its outer braces: `"name": {...}`.
    try {
      parsed = JSON.parse(`{${text.trim().replace(/,\s*$/, '')}}`);
    } catch {
      return [];
    }
  }
  if (!isRecord(parsed)) return [];
  const one = draftOf('', parsed);
  if (one) return [one];
  const group = isRecord(parsed.mcpServers) ? parsed.mcpServers : isRecord(parsed.servers) ? parsed.servers : parsed;
  const drafts: Draft[] = [];
  for (const [name, entry] of Object.entries(group)) {
    const draft = draftOf(name, entry);
    if (draft) drafts.push(draft);
  }
  return drafts;
}

function stateWords(server: Server): string {
  if (!server.enabled) return 'off';
  if (server.state === 'running') return `running · ${server.tool_count} ${server.tool_count === 1 ? 'tool' : 'tools'}`;
  if (server.state === 'failed') return 'failed';
  return 'not started';
}

function where(server: Server): string {
  if (server.transport === 'http') return server.url ?? '';
  return [server.command ?? '', ...(server.args ?? [])].map(word).join(' ');
}

function ServerRow({ server, busy, onSwitch, onRemove }: { server: Server; busy: boolean; onSwitch: () => void; onRemove: () => void }) {
  const [confirming, setConfirming] = useState(false);
  const [open, setOpen] = useState(false);
  const tools = server.tools ?? [];
  const kept = [...(server.env ?? []), ...(server.headers ?? [])];
  return (
    <li className="cx-mcp-server" data-server={server.name} data-state={server.enabled ? server.state : 'off'}>
      <div className="row">
        <span className="nm">{server.name}</span>
        <span className={`ap ${server.enabled && server.state === 'running' ? 'live' : 'faint'}`}>{stateWords(server)}</span>
        <span className="grow" />
        {confirming ? (
          <>
            <span className="ap">Remove {server.name}?</span>
            <button type="button" className="detent tiny warn" data-action="remove-yes" disabled={busy} onClick={() => { setConfirming(false); onRemove(); }}>Remove</button>
            <button type="button" className="detent tiny" data-action="remove-no" disabled={busy} onClick={() => setConfirming(false)}>Keep</button>
          </>
        ) : (
          <>
            {tools.length > 0 && <button type="button" className="detent tiny" aria-pressed={open} data-action="tools" onClick={() => setOpen(!open)}>Tools</button>}
            <button type="button" className="detent tiny" data-action="remove" disabled={busy} onClick={() => setConfirming(true)}>Remove</button>
            <button type="button" className="sw" data-action="switch" aria-pressed={server.enabled} aria-label={`${server.name} on`} disabled={busy} onClick={onSwitch} />
          </>
        )}
      </div>
      <p className="cx-mcp-where">{where(server)}</p>
      {kept.length > 0 && <p className="ap faint cx-mcp-kept">in the Keychain: {kept.join(', ')}</p>}
      {server.enabled && server.state === 'failed' && server.reason && <p className="inline-error" data-reason>{server.reason}</p>}
      {open && tools.length > 0 && (
        <ul className="cx-mcp-tools">
          {tools.map((tool) => (
            <li key={tool.name}>
              <span className="cx-mcp-tool">{tool.for_model ? tool.model_name || tool.name : tool.name}</span>
              <span className="cx-mcp-about">{tool.description}</span>
              {!tool.for_model && <span className="ap faint">its interface only</span>}
              {tool.interface && <span className="ap origin">shows an interface</span>}
            </li>
          ))}
        </ul>
      )}
    </li>
  );
}

function McpServers() {
  const client = useClient();
  const servers = useQuery<Server[]>(
    'tools.mcp.servers',
    async (c) => (await c.call<{ servers: Server[] }>('tools.mcp.servers', {}))?.servers ?? [],
    { topics: ['tools.mcp.changed'] },
  );
  const [draft, setDraft] = useState<Draft>(EMPTY);
  const [pasted, setPasted] = useState('');
  const [found, setFound] = useState<Draft[]>([]);
  const [busy, setBusy] = useState<string | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [note, setNote] = useState<string | null>(null);

  const run = async (what: string, work: () => Promise<string | null>) => {
    setBusy(what);
    setError(null);
    setNote(null);
    try {
      setNote(await work());
    } catch (cause) {
      setError(errorMessage(cause));
    } finally {
      setBusy(null);
      void servers.refresh();
    }
  };

  const paste = (text: string) => {
    setPasted(text);
    const drafts = text.trim() ? readConfig(text) : [];
    setFound(drafts);
    // One server: the form is filled at once. Several: the person picks which.
    if (drafts.length === 1 && drafts[0]) setDraft(drafts[0]);
  };

  const address = isAddress(draft.line);
  const ready = draft.name.trim() !== '' && draft.line.trim() !== '';

  const add = () =>
    run('add', async () => {
      const pairs = readPairs(draft.pairs);
      const params = address
        ? { name: draft.name.trim(), transport: 'http', url: draft.line.trim(), headers: pairs }
        : { name: draft.name.trim(), transport: 'stdio', command: draft.line.trim(), env: pairs };
      const added = await client.call<Server>('tools.mcp.connect', params);
      setDraft(EMPTY);
      setPasted('');
      setFound([]);
      if (added?.state === 'running') return `${added.name} is running with ${added.tool_count} ${added.tool_count === 1 ? 'tool' : 'tools'}.`;
      return `${added?.name ?? draft.name} was added, but it did not start${added?.reason ? `: ${added.reason}` : '.'}`;
    });

  const list = servers.data ?? [];

  return (
    <div className="cx-settings-panel-body cx-mcp" data-build={__CORTEX_BUILD__} data-panel="mcp">
      <section className="blk">
        <h3>MCP servers</h3>
        <p>Servers you add here give the model more tools, named <code>server__tool</code>, and can show their own interfaces in the conversation. Nothing is connected to unless you add it. In Ask mode you are asked before each of their tools is first used.</p>
        {!servers.data && (servers.error ? <ServiceProblem service="tools" state={servers} /> : <p className="hint">Reading the servers…</p>)}
        {servers.data && list.length === 0 && <p className="hint">None yet.</p>}
        {list.length > 0 && (
          <ul className="cx-mcp-list">
            {list.map((server) => (
              <ServerRow
                key={server.name}
                server={server}
                busy={busy !== null}
                onSwitch={() => void run('switch', async () => {
                  const next = await client.call<Server>('tools.mcp.enable', { name: server.name, on: !server.enabled });
                  if (!next?.enabled) return `${server.name} is off.`;
                  return next.state === 'running' ? `${server.name} is running.` : `${server.name} did not start${next.reason ? `: ${next.reason}` : '.'}`;
                })}
                onRemove={() => void run('remove', async () => {
                  await client.call('tools.mcp.remove', { name: server.name });
                  return `${server.name} was removed.`;
                })}
              />
            ))}
          </ul>
        )}
      </section>

      <section className="blk">
        <h3>Add a server</h3>
        <div className="cx-mcp-form">
          <span className="ap">Name</span>
          <label className="field"><input value={draft.name} placeholder="files" aria-label="Name" spellCheck={false} onChange={(event) => setDraft({ ...draft, name: event.target.value })} /></label>
          <span className="ap">Command or address</span>
          <label className="field"><input value={draft.line} placeholder="npx -y @example/server, or https://…" aria-label="Command or address" spellCheck={false} onChange={(event) => setDraft({ ...draft, line: event.target.value })} /></label>
          <span className="ap">{address ? 'Headers' : 'Variables'}</span>
          <textarea className="write cx-mcp-write" rows={2} value={draft.pairs} spellCheck={false} placeholder={address ? 'Authorization=Bearer …   (one per line; kept in the Keychain)' : 'API_KEY=…   (one per line; kept in the Keychain)'} aria-label={address ? 'Headers' : 'Variables'} onChange={(event) => setDraft({ ...draft, pairs: event.target.value })} />
          <span />
          <span className="cx-mcp-acts">
            <button type="button" className="detent send" data-action="add" disabled={busy !== null || !ready} onClick={() => void add()}>{busy === 'add' ? 'Connecting…' : 'Add'}</button>
            {ready && <span className="ap faint">{address ? 'an address: reached over the network' : 'a program: started on this computer, outside the sandbox'}</span>}
          </span>
          <span className="ap">Paste a config</span>
          <textarea className="write cx-mcp-write" rows={3} value={pasted} spellCheck={false} placeholder={'{"mcpServers": {"files": {"command": "npx", "args": ["-y", "@example/server"]}}}'} aria-label="Paste a config" onChange={(event) => paste(event.target.value)} />
          {pasted.trim() !== '' && (
            <>
              <span />
              {found.length === 0 ? (
                <span className="ap faint">No server found in that text yet.</span>
              ) : found.length === 1 ? (
                <span className="ap faint">The form above is filled in. Check it, then press Add.</span>
              ) : (
                <span className="cx-mcp-acts">
                  <span className="ap faint">Fill the form with</span>
                  {found.map((item) => (
                    <button key={item.name} type="button" className="detent tiny" aria-pressed={draft.name === item.name && draft.line === item.line} onClick={() => setDraft(item)}>{item.name}</button>
                  ))}
                </span>
              )}
            </>
          )}
        </div>
        {note && <p className="hint" data-note>{note}</p>}
        {error && <p className="inline-error">{error}</p>}
      </section>
    </div>
  );
}

export default definePlugin({ slot: 'settings.mcp@1', component: McpServers });

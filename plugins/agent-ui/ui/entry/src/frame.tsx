/**
 * The sealed frame: the host side of MCP Apps (`io.modelcontextprotocol/ui`, spec 2026-01-26) for
 * a tool's own page, and of the older OpenAI Apps SDK names through a `window.openai` shim.
 *
 * What keeps the page sealed:
 *
 * 1. Its own origin. The page runs in `<iframe sandbox="allow-scripts">` with no
 *    `allow-same-origin`: an opaque origin, with no cookies, no storage, no reach into the
 *    workbench, no pop-ups, no form posts, no top navigation and no device permissions.
 * 2. A policy built only from what the interface declared. The page is loaded from `srcdoc`
 *    with a Content-Security-Policy placed before any of its own markup. With nothing declared it
 *    may run its inline script and style and show `data:` pictures; it can reach no network.
 * 3. Every message checked. Only messages from the frame's own window, from an opaque origin, in
 *    JSON-RPC 2.0 shape are read. Everything else is ignored.
 * 4. Nothing sent before it is ready. The tool's input and result go in only after the page said
 *    `ui/initialize` and then `ui/notifications/initialized`.
 * 5. Everything it asks for is shown, and nothing happens on its word alone. A tool call goes
 *    through `chatflow.ui.call`, where the chat flow applies the same Allow and Deny as for a
 *    model's call. A link shows its whole address and opens only on "Open". A message or a note
 *    for the model is shown and sent only on "Send". Every request is listed under the frame.
 * 6. A page that leaves its own document (navigates the frame) is closed.
 *
 * Wire details marked `uncertain:` below could not be checked against a published schema here.
 */

import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { clock, errorMessage, flowMethod, useClient, useGround, useHost, type Json } from '@cortex/sdk';
import { arr, isObj, linkUrl, obj, pretty, show, str, type Obj } from './json';

// ─── the payload ────────────────────────────────────────────────────────────

export const APP_MIME = 'text/html;profile=mcp-app';
/** The MIME type the OpenAI Apps SDK used for the same thing. */
export const LEGACY_MIME = 'text/html+skybridge';

/** Whether a resource's MIME type is an interface this frame hosts. */
export function isAppMime(mime: string): boolean {
  const type = mime.toLowerCase().replace(/\s+/g, '');
  return type === APP_MIME || type === LEGACY_MIME;
}

/**
 * The `ui://` resource a tool (or its result) names as its interface: `_meta.ui.resourceUri`,
 * the flat `_meta["ui/resourceUri"]` of early servers, or the Apps SDK's
 * `_meta["openai/outputTemplate"]`. '' when it names none.
 */
export function resourceUriOf(meta: Json | undefined): string {
  const body = obj(meta);
  return str(obj(body.ui).resourceUri) || str(body['ui/resourceUri']) || str(body['openai/outputTemplate']);
}

export interface AppPayload {
  server: string;
  resourceUri: string;
  html: string;
  csp: Obj;
  /** Device permissions the page declared it wants (`camera`, `microphone`, …). None is given. */
  permissions: string[];
  toolName: string;
  toolInput: Json;
  toolResult: Json;
  /** Written for `window.openai`: the shim is put in before the page's own scripts. */
  legacy: boolean;
}

/** An `mcp-app` payload off the wire: `{server, resource_uri, html, csp?, permissions?, tool_name, tool_input, tool_result}`. */
export function readApp(payload: Json | undefined): AppPayload {
  const body = obj(payload);
  const html = str(body.html);
  const permissions = Array.isArray(body.permissions) ? body.permissions.map(show) : Object.keys(obj(body.permissions));
  const mime = (str(body.mime_type) || str(body.mime)).toLowerCase().replace(/\s+/g, '');
  return {
    server: str(body.server),
    resourceUri: str(body.resource_uri) || resourceUriOf(obj(body.tool_result)._meta),
    html,
    csp: obj(body.csp),
    permissions: permissions.filter(Boolean),
    toolName: str(body.tool_name),
    toolInput: body.tool_input ?? {},
    toolResult: body.tool_result ?? null,
    legacy: mime === LEGACY_MIME || /window\.openai\b|openai:set_globals/.test(html),
  };
}

// ─── the policy ─────────────────────────────────────────────────────────────

const DEFAULT_POLICY = "default-src 'none'; script-src 'unsafe-inline'; style-src 'unsafe-inline'; img-src data:; connect-src 'none'; frame-src 'none'; object-src 'none'; base-uri 'none'";

const HOST = "[a-z0-9]([a-z0-9-]*[a-z0-9])?(\\.[a-z0-9]([a-z0-9-]*[a-z0-9])?)*";
/** An origin an interface may declare: https or wss, an optional leading `*.`, an optional port. */
const SECURE_SOURCE = new RegExp(`^(https|wss)://(\\*\\.)?${HOST}(:\\d{1,5})?$`, 'i');
/** A server on this computer may be plain http or ws (a development server). */
const LOCAL_SOURCE = /^(http|ws):\/\/(localhost|127\.0\.0\.1)(:\d{1,5})?$/i;
const MAX_SOURCES = 40;

/**
 * The declared origins that may go into the policy. Anything that is not exactly an origin (a
 * path, a quote, a space, a semicolon, a scheme like `data:` or `*`) is dropped, so a declaration
 * can never add a directive or widen one beyond the origins it names.
 */
export function policySources(list: Json | undefined): string[] {
  const out: string[] = [];
  for (const raw of arr(list)) {
    const source = str(raw).trim().replace(/\/+$/, '');
    if ((SECURE_SOURCE.test(source) || LOCAL_SOURCE.test(source)) && !out.includes(source) && out.length < MAX_SOURCES) out.push(source);
  }
  return out;
}

/**
 * The page's Content-Security-Policy, built only from its declaration (`_meta.ui.csp`:
 * `connectDomains`, `resourceDomains`, `frameDomains`, `baseUriDomains`; the Apps SDK's
 * `connect_domains`, `resource_domains`, `frame_domains` are read as the same). The page's origin
 * is opaque, so `'self'` would mean nothing and is not written.
 */
export function buildPolicy(csp: Obj): string {
  const connect = policySources(csp.connectDomains ?? csp.connect_domains);
  const resource = policySources(csp.resourceDomains ?? csp.resource_domains);
  const frames = policySources(csp.frameDomains ?? csp.frame_domains);
  const base = policySources(csp.baseUriDomains ?? csp.base_uri_domains);
  if (connect.length + resource.length + frames.length + base.length === 0) return DEFAULT_POLICY;
  const list = (fixed: string, sources: string[]) => [fixed, ...sources].filter(Boolean).join(' ');
  const directives = [
    "default-src 'none'",
    `script-src ${list("'unsafe-inline'", resource)}`,
    `style-src ${list("'unsafe-inline'", resource)}`,
    `img-src ${list('data:', resource)}`,
  ];
  if (resource.length > 0) directives.push(`font-src ${resource.join(' ')}`, `media-src ${list('data:', resource)}`);
  directives.push(
    `connect-src ${connect.length > 0 ? connect.join(' ') : "'none'"}`,
    `frame-src ${frames.length > 0 ? frames.join(' ') : "'none'"}`,
    "object-src 'none'",
    `base-uri ${base.length > 0 ? base.join(' ') : "'none'"}`,
  );
  return directives.join('; ');
}

// ─── window.openai ──────────────────────────────────────────────────────────

/**
 * The older OpenAI Apps SDK surface, mapped onto the bridge. It runs inside the frame, before the
 * page's own scripts, and speaks to the host only through the same checked messages as any page.
 * ChatGPT-only calls (checkout, files, modals, close) answer a rejected promise, "not available
 * here".
 *
 * uncertain: the argument shapes (`sendFollowUpMessage({prompt})`, `openExternal({href})`,
 * `requestDisplayMode({mode})`), the `openai:set_globals` event with `detail.globals`, and
 * `toolOutput` being the result's `structuredContent` are written from the Apps SDK as known, not
 * from a schema.
 */
const OPENAI_SHIM = `(function(){
  var seq=0,waiting={},last=0;
  var globals={theme:'light',displayMode:'inline',maxHeight:640,locale:(navigator.language||'en-US'),
    safeArea:{insets:{top:0,right:0,bottom:0,left:0}},
    userAgent:{device:{type:'desktop'},capabilities:{hover:true,touch:false}},
    toolInput:{},toolOutput:null,toolResponseMetadata:null,widgetState:null,view:{mode:'inline'}};
  function send(m){parent.postMessage(m,'*');}
  function request(method,params){return new Promise(function(resolve,reject){
    var id='cx-openai-'+(++seq);waiting[id]={resolve:resolve,reject:reject};
    send({jsonrpc:'2.0',id:id,method:method,params:params||{}});});}
  function notify(method,params){send({jsonrpc:'2.0',method:method,params:params||{}});}
  function publish(changed){
    for(var key in changed){if(Object.prototype.hasOwnProperty.call(changed,key))globals[key]=changed[key];}
    try{window.dispatchEvent(new CustomEvent('openai:set_globals',{detail:{globals:changed}}));}catch(e){}
  }
  function context(c){
    var changed={};
    if(c.theme)changed.theme=c.theme;
    if(c.displayMode){changed.displayMode=c.displayMode;changed.view={mode:c.displayMode};}
    if(c.locale)changed.locale=c.locale;
    if(c.containerDimensions&&c.containerDimensions.maxHeight)changed.maxHeight=c.containerDimensions.maxHeight;
    publish(changed);
  }
  function unavailable(){return Promise.reject(new Error('not available here'));}
  function report(height){
    if(!(height>0)||Math.abs(height-last)<1)return;
    last=height;
    notify('ui/notifications/size-changed',{width:document.documentElement.scrollWidth,height:Math.ceil(height)});
  }
  function measure(){report(document.documentElement.scrollHeight);}
  window.addEventListener('message',function(event){
    if(event.source!==parent)return;
    var m=event.data;
    if(!m||m.jsonrpc!=='2.0')return;
    if(m.id!==undefined&&m.method===undefined){
      var held=waiting[m.id];
      if(!held)return;
      delete waiting[m.id];
      if(m.error)held.reject(new Error((m.error&&m.error.message)||'refused'));else held.resolve(m.result);
      return;
    }
    var p=m.params||{};
    if(m.method==='ui/notifications/tool-input')publish({toolInput:p.arguments||{}});
    else if(m.method==='ui/notifications/tool-result')publish({toolOutput:p.structuredContent!==undefined?p.structuredContent:(p.content||null),toolResponseMetadata:p._meta||null});
    else if(m.method==='ui/notifications/host-context-changed')context(p);
    else if(m.method==='ui/resource-teardown'&&typeof m.id==='string'&&m.id.indexOf('cx-host-')===0)send({jsonrpc:'2.0',id:m.id,result:{}});
  });
  var api={
    callTool:function(name,args){return request('tools/call',{name:String(name),arguments:args||{}}).then(function(result){
      result=result||{};
      if(result.result===undefined){
        var first=(result.content||[])[0];
        result.result=first&&typeof first.text==='string'?first.text:'';
      }
      return result;});},
    sendFollowUpMessage:function(options){return request('ui/message',{role:'user',content:[{type:'text',text:String((options&&options.prompt)||'')}]}).then(function(){});},
    openExternal:function(options){return request('ui/open-link',{url:String((options&&options.href)||'')}).then(function(){});},
    requestDisplayMode:function(options){return request('ui/request-display-mode',{mode:(options&&options.mode)||'inline'});},
    setWidgetState:function(state){publish({widgetState:state===undefined?null:state});return Promise.resolve();},
    notifyIntrinsicHeight:function(height){report(Number(height));},
    requestClose:unavailable,requestCheckout:unavailable,requestModal:unavailable,
    uploadFile:unavailable,selectFiles:unavailable,getFileDownloadUrl:unavailable
  };
  ['theme','displayMode','maxHeight','locale','safeArea','userAgent','toolInput','toolOutput','toolResponseMetadata','widgetState','view'].forEach(function(key){
    Object.defineProperty(api,key,{enumerable:true,get:function(){return globals[key];}});
  });
  Object.defineProperty(window,'openai',{value:api,writable:false,configurable:false});
  request('ui/initialize',{protocolVersion:'2026-01-26',appCapabilities:{},clientInfo:{name:'window.openai',version:'1'}}).then(function(result){
    context((result&&result.hostContext)||{});
    notify('ui/notifications/initialized',{});
    if(window.ResizeObserver)new ResizeObserver(measure).observe(document.documentElement);
    window.addEventListener('load',measure);
    measure();
  },function(){});
})();`;

/** The document the frame loads: the policy first, then the shim when asked for, then the page. */
export function buildDocument(app: AppPayload): string {
  const policy = buildPolicy(app.csp).replace(/"/g, '');
  const head = `<!doctype html><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="${policy}">`;
  return `${head}${app.legacy ? `<script>${OPENAI_SHIM}</script>` : ''}${app.html}`;
}

// ─── host context ───────────────────────────────────────────────────────────

const PROTOCOL = '2026-01-26';
const MIN_HEIGHT = 48;
const START_HEIGHT = 240;
/** A page may ask to be taller; past this it scrolls inside itself. */
const MAX_HEIGHT = 640;

/**
 * The theme's tokens as the spec's host style variables. The world here has no radius and no
 * shadow, and one hairline width, so those say so.
 */
function styleVariables(): Obj {
  const css = getComputedStyle(document.getElementById('cc') ?? document.documentElement);
  const token = (name: string, fallback: string) => css.getPropertyValue(name).trim() || fallback;
  const ground = token('--ground', '#14171A');
  const ink = token('--ink', '#E9EBEC');
  const ink2 = token('--ink-2', '#A8AFB3');
  const ink3 = token('--ink-3', '#828A8F');
  const unwritten = token('--unwritten', '#616A70');
  const rule = token('--rule', '#262B2F');
  const rule2 = token('--rule-2', '#3B4247');
  const rubric = token('--rubric', '#E2603F');
  const lift = token('--rubric-lift', '#F59A5B');
  const counter = token('--counter', '#6E9BB5');
  const wash = token('--rubric-wash', 'transparent');
  const variables: Obj = {
    '--color-background-primary': ground,
    '--color-background-secondary': ground,
    '--color-background-tertiary': wash,
    '--color-background-inverse': ink,
    '--color-background-ghost': 'transparent',
    '--color-background-info': 'transparent',
    '--color-background-danger': wash,
    '--color-background-success': 'transparent',
    '--color-background-warning': wash,
    '--color-background-disabled': ground,
    '--color-text-primary': ink,
    '--color-text-secondary': ink2,
    '--color-text-tertiary': ink3,
    '--color-text-inverse': ground,
    '--color-text-info': counter,
    '--color-text-danger': rubric,
    '--color-text-success': counter,
    '--color-text-warning': lift,
    '--color-text-disabled': unwritten,
    '--color-text-ghost': ink3,
    '--color-border-primary': rule2,
    '--color-border-secondary': rule,
    '--color-border-tertiary': rule,
    '--color-border-inverse': ink,
    '--color-border-ghost': 'transparent',
    '--color-border-info': counter,
    '--color-border-danger': rubric,
    '--color-border-success': counter,
    '--color-border-warning': lift,
    '--color-border-disabled': rule,
    '--color-ring-primary': rubric,
    '--color-ring-secondary': ink3,
    '--color-ring-inverse': ground,
    '--color-ring-info': counter,
    '--color-ring-danger': rubric,
    '--color-ring-success': counter,
    '--color-ring-warning': lift,
    '--font-sans': token('--font-reading', 'Georgia, serif'),
    '--font-mono': token('--font-mono', 'ui-monospace, Menlo, monospace'),
    '--font-weight-normal': '400',
    '--font-weight-medium': '500',
    '--font-weight-semibold': '600',
    '--font-weight-bold': '700',
    '--font-text-xs-size': '11px',
    '--font-text-sm-size': '13px',
    '--font-text-md-size': '14.5px',
    '--font-text-lg-size': '16px',
    '--font-heading-xs-size': '13px',
    '--font-heading-sm-size': '14.5px',
    '--font-heading-md-size': '16px',
    '--font-heading-lg-size': '18px',
    '--font-heading-xl-size': '20px',
    '--font-heading-2xl-size': '24px',
    '--font-heading-3xl-size': '28px',
    '--border-width-regular': '1px',
  };
  for (const size of ['xs', 'sm', 'md', 'lg']) variables[`--font-text-${size}-line-height`] = '1.45';
  for (const size of ['xs', 'sm', 'md', 'lg', 'xl', '2xl', '3xl']) variables[`--font-heading-${size}-line-height`] = '1.25';
  for (const size of ['xs', 'sm', 'md', 'lg', 'xl', 'full']) variables[`--border-radius-${size}`] = '0px';
  for (const size of ['hairline', 'sm', 'md', 'lg']) variables[`--shadow-${size}`] = 'none';
  return variables;
}

function hostContext(app: AppPayload, theme: 'light' | 'dark', width: number): Obj {
  return {
    toolInfo: { tool: { name: app.toolName, inputSchema: { type: 'object' } } },
    theme,
    styles: { variables: styleVariables() },
    displayMode: 'inline',
    availableDisplayModes: ['inline'],
    containerDimensions: { width: Math.max(0, Math.round(width)), maxHeight: MAX_HEIGHT },
    locale: navigator.language || 'en-US',
    timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone,
    userAgent: `CortexCode/${__CORTEX_PLUGIN_VERSION__}`,
    platform: 'desktop',
    deviceCapabilities: { touch: false, hover: true },
    safeAreaInsets: { top: 0, right: 0, bottom: 0, left: 0 },
  };
}

/**
 * Any tool answer as an MCP `CallToolResult`. The chat flow's own answer to `chatflow.ui.call`
 * is `{ok, output, display?, attachments?, denied?}`: `output` is the text a model would read,
 * `display` the structured data.
 */
function asToolResult(value: Json | undefined): Obj {
  if (isObj(value) && Array.isArray(value.content)) return value;
  if (isObj(value) && ('output' in value || 'ok' in value)) {
    const result: Obj = { content: [{ type: 'text', text: show(value.output) }], isError: value.ok === false };
    if (isObj(value.display)) result.structuredContent = value.display;
    return result;
  }
  if (value === undefined || value === null) return { content: [] };
  if (typeof value === 'string') return { content: [{ type: 'text', text: value }] };
  return { content: [{ type: 'text', text: pretty(value) }], structuredContent: isObj(value) ? value : { value } };
}

/** The text of MCP content: one block, a list of blocks, or a plain string. Only text is read. */
function blocksText(content: Json | undefined): string {
  if (typeof content === 'string') return content;
  const blocks = Array.isArray(content) ? content : content === undefined || content === null ? [] : [content];
  return blocks.map((block) => (isObj(block) && block.type === 'text' ? str(block.text) : '')).filter(Boolean).join('\n\n');
}

// ─── the frame ──────────────────────────────────────────────────────────────

type RpcId = string | number;

type Outcome = 'waiting' | 'done' | 'refused' | 'failed';

interface Asked {
  key: number;
  at: number;
  what: string;
  detail: string;
  outcome: Outcome;
  note: string;
}

/** Something the page wants that only the person can let happen. */
interface Consent {
  key: number;
  id: RpcId;
  kind: 'link' | 'message' | 'context';
  text: string;
  detail: string;
  value: Json;
}

const OUTCOME: Record<Outcome, { label: string; tone: string }> = {
  waiting: { label: 'Waiting', tone: 'hot' },
  done: { label: 'Done', tone: 'origin' },
  refused: { label: 'Refused', tone: 'live' },
  failed: { label: 'Failed', tone: 'live' },
};

const MAX_CALLS = 4;
const MAX_CONSENTS = 6;
const MAX_ASKED = 200;
/** A page that asks for more than this in its life is closed: it is not an interface any more. */
const MAX_REQUESTS = 1000;

/**
 * One sealed page, live. `uiId` is the entry's `ui_id`; `flow` the session's flow (its calls go
 * to `chatflow-<flow>.ui.call`, `.ui.answer` and `.turn`).
 */
export function SealedFrame({ app, uiId, sessionId, flow, title, open }: { app: AppPayload; uiId: string; sessionId: string; flow: string; title: string; open: boolean }) {
  const client = useClient();
  const host = useHost();
  const ground = useGround();
  const theme: 'light' | 'dark' = ground === 'page' ? 'light' : 'dark';
  const document_ = useMemo(() => buildDocument(app), [app]);

  const box = useRef<HTMLDivElement | null>(null);
  const frame = useRef<HTMLIFrameElement | null>(null);
  const [seen, setSeen] = useState(false);
  const [height, setHeight] = useState(START_HEIGHT);
  // Why the frame was closed, when it was: it left its own page, or it asked without end.
  const [left, setLeft] = useState<'' | 'left' | 'noisy'>('');
  const [asked, setAsked] = useState<Asked[]>([]);
  const [consents, setConsents] = useState<Consent[]>([]);
  const [busy, setBusy] = useState<number | null>(null);

  // What the message handler reads. It is set up once per document, so everything that changes
  // between renders is read through this.
  const live = useRef({ client, host, app, uiId, sessionId, flow, theme, open });
  live.current = { client, host, app, uiId, sessionId, flow, theme, open };
  const bridge = useRef({ loads: 0, gone: false, greeted: false, ready: false, sent: false, told: false, calls: 0, requests: 0, keys: 0, width: 0 });
  // The requests waiting for the person, as the handlers see them between renders.
  const pending = useRef<Consent[]>([]);
  const setPending = (next: Consent[]) => {
    pending.current = next;
    setConsents(next);
  };

  // The page is loaded when it first comes into view, not with every conversation that holds it.
  useEffect(() => {
    const element = box.current;
    if (!element || seen) return;
    if (typeof IntersectionObserver === 'undefined') {
      setSeen(true);
      return;
    }
    const observer = new IntersectionObserver((entries) => {
      if (entries.some((entry) => entry.isIntersecting)) setSeen(true);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [seen]);

  const post = (message: Obj) => {
    const state = bridge.current;
    if (state.gone || state.loads > 1) return;
    // The page's origin is opaque, so no origin can be named; the window is the frame's own, and a
    // frame that loaded anything after its first document is closed before another message goes.
    // (The page's scripts run, and may say hello, before its first load event: loads is 0 then.)
    frame.current?.contentWindow?.postMessage(message, '*');
  };
  const reply = (id: RpcId, result: Json) => post({ jsonrpc: '2.0', id, result });
  const refuse = (id: RpcId, code: number, message: string) => post({ jsonrpc: '2.0', id, error: { code, message } });

  const note = (what: string, detail: string, outcome: Outcome, said = ''): number => {
    const key = ++bridge.current.keys;
    setAsked((list) => [...list.slice(-(MAX_ASKED - 1)), { key, at: Date.now(), what, detail, outcome, note: said }]);
    return key;
  };
  const settle = (key: number, outcome: Outcome, said = '') => setAsked((list) => list.map((item) => (item.key === key ? { ...item, outcome, note: said } : item)));

  const sendToolData = () => {
    const { app: current } = live.current;
    post({ jsonrpc: '2.0', method: 'ui/notifications/tool-input', params: { arguments: isObj(current.toolInput) ? current.toolInput : {} } });
    if (current.toolResult !== null) post({ jsonrpc: '2.0', method: 'ui/notifications/tool-result', params: asToolResult(current.toolResult) });
  };

  const callTool = (id: RpcId, params: Obj) => {
    const state = bridge.current;
    const { client: rpc, sessionId: session, uiId: ui, flow: way } = live.current;
    const name = str(params.name);
    if (!name) return refuse(id, -32602, 'tools/call needs the name of a tool.');
    if (state.calls >= MAX_CALLS) {
      note(`Call the tool ${name}`, pretty(params.arguments ?? {}), 'refused', 'Too many calls at once.');
      return refuse(id, -32000, 'Too many calls at once. Wait for one to finish, then call again.');
    }
    state.calls++;
    const key = note(`Call the tool ${name}`, pretty(params.arguments ?? {}), 'waiting', 'The conversation asks you before it runs.');
    // The chat flow decides: it runs the call only if the tool is open to interfaces and the
    // person allows it, exactly as for a call the model makes.
    rpc.call<{ result?: Json }>(flowMethod(way, 'ui.call'), { session_id: session, ui_id: ui, tool: name, arguments: isObj(params.arguments) ? params.arguments : {} }).then(
      (answer) => {
        state.calls--;
        const result = obj(answer?.result);
        if (result.denied === true) settle(key, 'refused', 'You did not allow it.');
        else if (result.ok === false) settle(key, 'failed', show(result.output));
        else settle(key, 'done');
        // An answer for a page that is no longer the one loaded is not sent to its successor.
        if (bridge.current === state) reply(id, asToolResult(answer?.result));
      },
      (cause) => {
        state.calls--;
        const message = errorMessage(cause);
        settle(key, 'refused', message);
        // A tool that did not run is a tool result that says so, as MCP reports tool errors.
        if (bridge.current === state) reply(id, { content: [{ type: 'text', text: message }], isError: true });
      },
    );
  };

  const ask = (consent: Omit<Consent, 'key'>, what: string) => {
    if (pending.current.length >= MAX_CONSENTS) {
      note(what, consent.text, 'refused', 'Too many requests were already waiting for you.');
      return refuse(consent.id, -32000, 'Too many requests are waiting for the person. Ask again after they answer.');
    }
    const key = note(what, consent.detail ? `${consent.text}\n\n${consent.detail}` : consent.text, 'waiting');
    // A newer note for the model replaces one not yet sent: each one overwrites the last.
    const stale = consent.kind === 'context' ? pending.current.filter((item) => item.kind === 'context') : [];
    for (const item of stale) {
      refuse(item.id, -32000, 'Replaced by a newer context before it was sent.');
      settle(item.key, 'refused', 'Replaced by a newer one.');
    }
    setPending([...pending.current.filter((item) => !stale.includes(item)), { ...consent, key }]);
  };

  const request = (id: RpcId, method: string, params: Obj) => {
    const state = bridge.current;
    if (method === 'ui/initialize') {
      state.greeted = true;
      const { app: current, theme: now } = live.current;
      return reply(id, {
        protocolVersion: PROTOCOL,
        hostInfo: { name: 'CortexCode', version: __CORTEX_PLUGIN_VERSION__ },
        // uncertain: `updateModelContext` and `message` as capability names (they say which
        // content each takes); the rest are the spec's `McpUiHostCapabilities`.
        hostCapabilities: { openLinks: {}, serverTools: {}, logging: {}, updateModelContext: { text: {}, structuredContent: {} }, message: { text: {} } },
        hostContext: hostContext(current, now, box.current?.clientWidth ?? state.width),
      });
    }
    if (method === 'ping') return reply(id, {});
    if (!state.greeted) return refuse(id, -32600, 'Send ui/initialize first.');
    switch (method) {
      case 'tools/call':
        return callTool(id, params);
      case 'resources/read':
      case 'resources/list':
      case 'resources/templates/list':
      case 'prompts/list':
      case 'prompts/get':
      case 'sampling/createMessage':
        note(`Use ${method}`, pretty(params), 'refused', 'This host does not do that for an interface.');
        return refuse(id, -32000, `${method} is not offered to interfaces here. Use the tool input and result you were given, or call a tool.`);
      case 'ui/open-link': {
        const url = linkUrl(params.url);
        if (!url) {
          note('Open a link', show(params.url), 'refused', 'Only full https addresses are opened.');
          return refuse(id, -32000, 'Invalid URL: only a full https address can be opened.');
        }
        return ask({ id, kind: 'link', text: url, detail: '', value: url }, 'Open a link');
      }
      case 'ui/message': {
        const text = blocksText(params.content).trim();
        if (!text) return refuse(id, -32602, 'ui/message needs text content.');
        return ask({ id, kind: 'message', text, detail: '', value: text }, 'Send a message as you');
      }
      case 'ui/update-model-context': {
        const text = blocksText(params.content).trim();
        const structured = isObj(params.structuredContent) ? params.structuredContent : null;
        if (!text && !structured) return refuse(id, -32602, 'ui/update-model-context needs content or structuredContent.');
        // The chat flow keeps one answer per interface (`chatflow.ui.answer`), so one note for the
        // model can be recorded. A later one is refused here, said plainly, not dropped in silence.
        if (!live.current.open || state.told) {
          note('Tell the model something', text || pretty(structured), 'refused', 'This interface already gave the model its note; the conversation keeps one.');
          return refuse(id, -32000, 'The model already has a note from this interface, and this host keeps one. Use ui/message to say more.');
        }
        const value: Obj = {};
        if (text) value.content = [{ type: 'text', text }];
        if (structured) value.structuredContent = structured;
        return ask({ id, kind: 'context', text: text || 'Structured values, shown below.', detail: structured ? pretty(structured) : '', value }, 'Tell the model something');
      }
      case 'ui/request-display-mode':
        note(`Be shown as ${show(params.mode) || 'another size'}`, '', str(params.mode) === 'inline' ? 'done' : 'refused', str(params.mode) === 'inline' ? '' : 'Interfaces stay in the conversation.');
        return reply(id, { mode: 'inline' });
      default:
        note(`Use ${method}`, pretty(params), 'refused', 'This host does not know that request.');
        return refuse(id, -32601, `Method not found: ${method}`);
    }
  };

  const notification = (method: string, params: Obj) => {
    const state = bridge.current;
    switch (method) {
      case 'ui/notifications/initialized':
        if (!state.greeted) return;
        state.ready = true;
        // Once per page; a page that also carries the shim has two listeners, and each one says
        // it is ready, so there the data goes in again for the second.
        if (!state.sent || live.current.app.legacy) sendToolData();
        state.sent = true;
        return;
      case 'ui/notifications/size-changed': {
        const wanted = Number(params.height);
        if (Number.isFinite(wanted)) setHeight(Math.min(Math.max(Math.ceil(wanted), MIN_HEIGHT), MAX_HEIGHT));
        return;
      }
      default:
        // Logging and anything else it only tells us: read by nobody, answered by nothing.
        return;
    }
  };

  // The bridge: one listener for as long as this document is loaded. It is attached in the same
  // commit that puts the frame on the page, so the page's first message cannot come before it.
  useLayoutEffect(() => {
    if (!seen || left) return;
    bridge.current = { loads: 0, gone: false, greeted: false, ready: false, sent: false, told: bridge.current.told, calls: 0, requests: 0, keys: bridge.current.keys, width: bridge.current.width };
    const state = bridge.current;
    const element = frame.current;
    const onMessage = (event: MessageEvent) => {
      const target = frame.current?.contentWindow;
      if (!target || event.source !== target || event.origin !== 'null' || state.gone) return;
      const message: unknown = event.data;
      if (!isObj(message) || message.jsonrpc !== '2.0') return;
      const id = message.id;
      const hasId = typeof id === 'string' || typeof id === 'number';
      const params = obj(message.params);
      if (typeof message.method !== 'string') return;
      // Requests are counted; what it only tells us (its size, its log) is not.
      if (hasId && ++state.requests > MAX_REQUESTS) {
        state.gone = true;
        setLeft('noisy');
        setPending([]);
        return;
      }
      if (hasId) request(id, message.method, params);
      else notification(message.method, params);
      // A response can only answer the teardown request, which nothing waits for.
    };
    window.addEventListener('message', onMessage);
    return () => {
      window.removeEventListener('message', onMessage);
      // uncertain: the spec has the host ask (`ui/resource-teardown` is a request); the frame is
      // removed right after, so the answer is not waited for.
      if (state.ready && !state.gone && state.loads <= 1) {
        element?.contentWindow?.postMessage({ jsonrpc: '2.0', id: `cx-host-teardown-${Date.now()}`, method: 'ui/resource-teardown', params: { reason: 'The interface was closed.' } }, '*');
      }
      state.gone = true;
    };
    // The handlers read what changes through `live`; this runs once per document.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [seen, left, document_]);

  // The page is told when the ground changes or its box gets a new width.
  useEffect(() => {
    if (bridge.current.ready) post({ jsonrpc: '2.0', method: 'ui/notifications/host-context-changed', params: { theme, styles: { variables: styleVariables() } } });
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [theme]);
  useEffect(() => {
    const element = box.current;
    if (!element || typeof ResizeObserver === 'undefined') return;
    const observer = new ResizeObserver(() => {
      const width = Math.round(element.clientWidth);
      if (width === bridge.current.width) return;
      bridge.current.width = width;
      if (bridge.current.ready) post({ jsonrpc: '2.0', method: 'ui/notifications/host-context-changed', params: { containerDimensions: { width, maxHeight: MAX_HEIGHT } } });
    });
    observer.observe(element);
    return () => observer.disconnect();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  // The first load is the page itself. Any later load is the page having gone somewhere else:
  // the frame is closed, and nothing more is sent to it or read from it.
  const onLoad = () => {
    const state = bridge.current;
    state.loads++;
    if (state.loads > 1) {
      state.gone = true;
      setLeft('left');
      setPending([]);
    }
  };

  const answer = async (consent: Consent, allow: boolean) => {
    const { client: rpc, host: workbench, sessionId: session, uiId: ui, flow: way } = live.current;
    const done = (outcome: Outcome, said = '') => {
      settle(consent.key, outcome, said);
      setPending(pending.current.filter((item) => item.key !== consent.key));
    };
    if (!allow) {
      refuse(consent.id, -32000, consent.kind === 'link' ? 'Link opening denied by user' : consent.kind === 'message' ? 'Message denied by user' : 'Context update denied by user');
      return done('refused', 'You left it.');
    }
    setBusy(consent.key);
    try {
      if (consent.kind === 'link') {
        const problem = workbench.shell?.openExternal ? await workbench.shell.openExternal(show(consent.value)) : 'this needs the CortexCode app';
        if (problem) throw new Error(`Could not open the browser (${problem}).`);
      } else if (consent.kind === 'message') {
        // A message is the person speaking: a turn of their own, in ask mode, so whatever it
        // leads to still asks before it acts.
        await rpc.call(flowMethod(way, 'turn'), { session_id: session, text: show(consent.value), mode: 'ask' });
      } else {
        await rpc.call(flowMethod(way, 'ui.answer'), { session_id: session, ui_id: ui, action: 'submit', value: { model_context: consent.value } });
        bridge.current.told = true;
      }
      reply(consent.id, {});
      done('done');
    } catch (cause) {
      const message = errorMessage(cause);
      refuse(consent.id, -32000, message);
      done('failed', message);
    } finally {
      setBusy(null);
    }
  };

  const waiting = asked.filter((item) => item.outcome === 'waiting').length;
  return (
    <div className="cx-aui-sealed" ref={box}>
      {left ? (
        <p className="cx-aui-text">{left === 'left' ? 'This interface tried to leave its own page, so it was closed.' : 'This interface asked for more than an interface does, so it was closed.'} Nothing more is sent to it.</p>
      ) : seen ? (
        <iframe
          key={document_}
          ref={frame}
          className="cx-aui-frame"
          title={title || `Interface from ${app.server || 'a tool'}`}
          sandbox="allow-scripts"
          referrerPolicy="no-referrer"
          srcDoc={document_}
          style={{ height }}
          onLoad={onLoad}
        />
      ) : (
        <div className="cx-aui-frame-wait" style={{ height: START_HEIGHT }} />
      )}
      {app.permissions.length > 0 && <p className="ap faint cx-aui-declared">Asked for {app.permissions.join(', ')} · not given</p>}
      {consents.map((consent) => (
        <div key={consent.key} className="notice commitment cx-aui-consent" role="alert">
          <span className="kindmark" />
          <span className="ap lbl">
            {consent.kind === 'link' ? 'It wants to open a link' : consent.kind === 'message' ? 'It wants to say this as you' : 'It wants to tell the model this'}
          </span>
          <p className={consent.kind === 'link' ? 'cx-aui-address' : 'cx-aui-said'}>{consent.text}</p>
          {consent.detail && <pre className="cx-aui-pre">{consent.detail}</pre>}
          <div className="acts">
            <button type="button" className="detent" disabled={busy !== null} onClick={() => void answer(consent, true)}>
              {busy === consent.key ? (consent.kind === 'link' ? 'Opening…' : 'Sending…') : consent.kind === 'link' ? 'Open' : 'Send'}
            </button>
            <button type="button" className="detent warn" disabled={busy !== null} onClick={() => void answer(consent, false)}>Leave it</button>
          </div>
        </div>
      ))}
      {asked.length > 0 && (
        <details className="cx-aui-asked">
          <summary className="ap faint">What it asked for · {asked.length}{waiting > 0 ? ` · ${waiting} waiting` : ''}</summary>
          <ul>
            {asked.map((item) => (
              <li key={item.key}>
                <div className="cx-aui-asked-row">
                  <span className="ap faint">{clock(item.at)}</span>
                  <span className="cx-aui-asked-what">{item.what}</span>
                  <span className="grow" />
                  <span className={`ap ${OUTCOME[item.outcome].tone}`}>{OUTCOME[item.outcome].label}</span>
                </div>
                {item.note && <p className="cx-aui-hint">{item.note}</p>}
                {item.detail && <pre className="cx-aui-pre">{item.detail}</pre>}
              </li>
            ))}
          </ul>
        </details>
      )}
    </div>
  );
}

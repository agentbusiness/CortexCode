/**
 * What the Design view says to the conversation on the person's behalf: one sentence each, with
 * the names filled in. Plain words; no hint about how to do the work.
 */

/** After "Add phone version" (or tablet): the copy is made; the model adapts it. */
export function adaptScreen(p: { screen: string; mockupId: string; screenId: string; mockup: string; device: string; width: number }): string {
  return `Adapt the screen "${p.screen}" (screen:${p.mockupId}/${p.screenId}) of the mockup "${p.mockup}" to a ${p.device} ${p.width} pixels wide, keeping its content and its look.`;
}

/** "Fix this" on an app that did not start, with its last lines. */
export function fixStart(p: { name: string; lines: string[] }): string {
  return `The app "${p.name}" did not start; its last lines are below. Make it start.\n\n\`\`\`\n${p.lines.join('\n')}\n\`\`\``;
}

/** A comment on a part of the running page (until the live comment rail sends them). */
export function aboutPick(p: { url: string; tabId: string; selector: string; tag: string; text: string; component: string; source: string; device: string; comment: string }): string {
  return [
    `About one part of the running app at ${p.url}${p.device ? ` on ${p.device}` : ''} (tab:${p.tabId}):`,
    `selector: ${p.selector}`,
    p.source ? `source: ${p.source}` : '',
    p.component ? `component: ${p.component}` : '',
    p.tag ? `tag: ${p.tag}` : '',
    p.text ? `text: ${p.text}` : '',
    `Look at that part first (look tab:${p.tabId} ${p.selector}), then: ${p.comment}`,
  ].filter(Boolean).join('\n');
}

/** A file's name without its folders. */
function fileName(path: string): string {
  return path.split('/').filter(Boolean).at(-1) ?? path;
}

/**
 * The one line by a hand edit on the running page saying where it lands, before it is kept
 * (`design.live.edit`'s `reach` and `places`): "Changes Button.tsx: all 3 uses", "Changes the
 * token --accent: the whole app", "Changes this page only".
 */
export function reachLine(p: { reach?: string | null; path: string; places?: Array<{ path: string; line: number }>; token?: string; note?: string | null }): string {
  const count = p.places?.length ?? 0;
  const file = fileName(p.path);
  let line: string;
  switch (p.reach) {
    case 'token':
      line = `Changes the token ${p.token ?? 'it uses'}: the whole app`;
      break;
    case 'component':
      line = count > 1 ? `Changes ${file}: all ${count} uses` : `Changes ${file}: every place it is used`;
      break;
    case 'list':
      line = count > 1 ? `Changes ${file}: all ${count} items of the list` : `Changes ${file}: every item of the list`;
      break;
    case 'rule':
      line = count > 1 ? `Changes a style rule in ${file}: ${count} places use it` : `Changes a style rule in ${file}: everything it styles`;
      break;
    default:
      line = `Changes this page only · ${file}`;
  }
  return p.note ? `${line} · ${p.note}` : line;
}

/** A change that would reach every item drawn by a loop: asked before it is kept. */
export function repeatedLine(p: { count: number; name: string }): string {
  return p.count > 1 ? `This changes all ${p.count} ${p.name}s. Change them all?` : `This changes every ${p.name} like it. Change them all?`;
}

/** What the person sees when the host hands a change to the model. */
export function handoffLine(note?: string | null): string {
  return note ? `Cortex will make this change · ${note}` : 'Cortex will make this change';
}

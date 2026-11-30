# @cortex-ui/agent-ui-entry

An interface from a tool or an agent, in the conversation: a sealed frame or the app's own controls.

- **Plugin id:** `agent-ui.entry`
- **Slot:** `chat.entry.ui@1`
- **Build:** `npm run build` → `dist/` (`index.js`, `style.css`, `manifest.json`)

React, ReactDOM and `@cortex/sdk` are peer dependencies the workbench provides.

## Slot contract

- **Fills:** `chat.entry.ui@1` as `agent-ui.entry`
- **Props:** `{ entry, sessionId }` (the `ui` journal entry and its session; the conversation passes them for every entry of kind `ui`)
- **Hosts:** no slots
- **Workbench state read:** none
- **Workbench state written:** `design.mockup`, `design.mode`, `design.compare` (Open in Design, offered on an `mcp-app` interface whose `resource_uri` is `ui://design/<mockup_id>`, when the `pane.design@1` view is installed)
- **Own durable state (survives hot swaps):** none (what a person typed into an open interface, and a sealed page's request log, last as long as the entry is on screen)
- **Frame methods called:** `frame.session.get`, `chatflow-<flow>.ui.answer`, `chatflow-<flow>.ui.call`, `chatflow-<flow>.turn` (a sealed page's message, after Send), `frame.journal.read` (the AG-UI follower)
- **Topics followed:** none by the entry; the AG-UI follower (`agui.ts`) follows `journal.<session_id>` and `chatflow.live`
- **Shell bridge used:** `openExternal` (a link, after Open)

Styles use the theme's tokens and primitives only. Nothing is imported from the renderer or from another plugin: the package builds alone.

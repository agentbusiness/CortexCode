# Agent interfaces (`agent-ui`)

Interfaces a tool or an agent answers with, drawn in the conversation (`chat.entry.ui@1`: every `ui` journal entry), and the conversation offered to outside front ends as an AG-UI event stream (`agentui@1`).

A `ui` entry is `{ui_id, format, title, from, payload, state, answer?}`. There are two ways to draw one:

- **A sealed frame** (`format: mcp-app`): the tool's own page, hosted as MCP Apps defines it (spec 2026-01-26). It runs in an `<iframe sandbox="allow-scripts">` with an origin of its own, under a policy built only from the origins it declared (none declared: no network at all). Every message from it is checked; nothing is sent to it before it says it is ready. A tool call it asks for goes through `chatflow.ui.call`, with the same Allow and Deny as a model's call. A link shows its whole address and opens only on Open; a message or a note for the model is shown and sent only on Send. Everything it asked for is listed under it ("What it asked for"). A page that leaves its own document is closed. A page written for the older OpenAI Apps SDK gets a `window.openai` that maps onto the same bridge; ChatGPT-only calls answer "not available here".
- **The app's own controls** (`format: a2ui`, `format: form`): the interface is a description, and the app draws it with the theme's switches, segments, fields and buttons. A2UI's basic catalog is drawn; anything else is one line, "not shown: <component>". All text is data, never markup. Pictures load only from `https:` and `data:`. Adaptive Cards, json-render trees and Open-JSON-UI trees are translated into the same renderer; an MCP elicitation schema is read as a form.

An answer goes to the chat flow as `chatflow.ui.answer {session_id, ui_id, action, value}`:

| What was drawn | `value` on `submit` |
|---|---|
| a form (or an elicitation) | `{<field name>: value}`: text and choice a string, multi a list of strings, a toggle true or false, a number field a number |
| A2UI (or a translated card or tree) | `{version, action: {name, surfaceId, sourceComponentId, timestamp, context}, dataModel, values}`: the A2UI action event, with the data model as it stands |
| a sealed frame's note for the model, after Send | `{model_context: {content?, structuredContent?}}` |

One self-contained plugin folder, separable into its own repository (only `cc-protocol` and `@cortex/sdk` come from outside):

| Path | What |
|---|---|
| `plugin.toml` | identity, build commands and outputs, the backend, UI packages and their slots |
| `ui/` | one npm workspace (own `package-lock.json`, `@cortex/sdk` as a local dependency): `ui/entry` (chat.entry.ui@1), which builds `dist/` with `manifest.json` |
| `ui/entry/src/index.tsx` | the entry: the frame with its header, the states, the answer |
| `ui/entry/src/frame.tsx` | the sealed frame: policy, bridge, consent, the request log, the `window.openai` shim |
| `ui/entry/src/a2ui.tsx` | the A2UI renderer: surfaces, data model and bindings, the catalog, actions |
| `ui/entry/src/form.tsx` | the form |
| `ui/entry/src/translate.ts` | which description a payload is; elicitation to form; Adaptive Cards, json-render and Open-JSON-UI to A2UI |
| `ui/entry/src/agui.ts` | the journal and `chatflow.live` as AG-UI events (the table, and a follower for use inside the workbench) |
| `backend/` | `cc-agent-ui` (`agentui@1`): the same table in Rust (`src/agui.rs`) served over HTTP (`src/http.rs`) |

## The AG-UI stream

`agentui.server {}` answers `{base_url}`: `http://127.0.0.1:<port>/<key>`, a free port on this computer and a random key, both new at every start and kept nowhere.

- `GET <base_url>/agui/<session_id>`: server-sent events. A snapshot (`STATE_SNAPSHOT`, `MESSAGES_SNAPSHOT`), then every change as the chat flow writes it, until the front end leaves.
- `POST <base_url>/agui/<session_id>` with an AG-UI `RunAgentInput`: its last user message starts a turn (ask mode, or auto with `forwardedProps.mode: "auto"`), and the answer is that run's events, `RUN_STARTED` to `RUN_FINISHED` or `RUN_ERROR`.
- `agentui.events {session_id}` answers `{events}`: the snapshot alone, over CPP/1.

A request is served only at the endpoint's own address and, when it comes from a page, only from a page on this computer. The mapping is one table, written twice (`backend/src/agui.rs`, `ui/entry/src/agui.ts`) and kept in step: a `ui` entry of format `a2ui` travels as `CUSTOM {name: "a2ui"}` with its messages; the prompt prefix and token counts never leave.

The plugin keeps no records and writes no files.

## Build and run

```sh
cd backend && cargo build --release                 # -> backend/target/release/cc-agent-ui
cd ui && npm ci && npm run build                    # after the SDK is built (cd ../../ui/sdk && npm run build)
cortex-pack build plugins/agent-ui                  # -> plugins/agent-ui/target/agent-ui-<version>-<target>.ccplugin
```

`cortex-pack build plugins/agent-ui --install` packs the folder into a `.ccplugin` that the frame installs (`frame.plugins.install`), which swaps the backend and the UI package together; Settings > Plugins disables and enables the whole plugin.

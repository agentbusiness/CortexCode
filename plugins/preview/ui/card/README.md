# @cortex-ui/preview-card

The project's running app in the card: each service with its state in plain words (starting, with
the line it printed last; running, with its address; stopped), Show, Restart and Stop. The app
starts by itself the first time a project is opened in the window, when the project says how it
runs; otherwise one button, Run the app. Something wrong is one card: the cause in plain words and
Fix this, which sends it whole to the conversation.

- **Plugin id:** `preview.card`
- **Slot:** `card.preview@1`
- **Shared state written:** Show switches the person to the Design view's Live surface with that
  preview: `design.preview` (its id), `design.surface = "live"`, `design.pick = null`, and the
  pane brought forward (`showPane('design')`). Without the Design view, Show opens the address in
  a browser tab.
- **Build:** `npm run build` → `dist/` (`index.js`, `style.css`, `manifest.json`)

React, ReactDOM and `@cortex/sdk` are peer dependencies the workbench provides.

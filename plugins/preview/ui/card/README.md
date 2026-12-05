# @cortex-ui/preview-card

Each service has a row with its state, its address when ready, and its controls. A service that
failed to start shows “Not running” and can be retried if it has a start command. Declared
services start when the project first opens in the window.

- **Plugin id:** `preview.card`
- **Slot:** `card.preview@1`
- **Shared state written:** Show switches the person to the Design view's Live surface with that
  preview: `design.preview` (its id), `design.surface = "live"`, `design.pick = null`, and the
  pane brought forward (`showPane('design')`). Without the Design view, Show opens the address in
  a browser tab.
- **Build:** `npm run build` → `dist/` (`index.js`, `style.css`, `manifest.json`)

React, ReactDOM and `@cortex/sdk` are peer dependencies the workbench provides.

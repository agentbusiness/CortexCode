# @cortex-ui/publish-card

The Publish card. In the project card it is one row: the site's address (or "Not online yet")
and Publish again. Over the window, while workbench state `publish.open` is `{project_id}`: the
first time one question with three big choices (On my phone, Share a link through the share
gateway, or a quick link for testing when none is set up, Put it online); the places that fit the app, each asking only for what it needs (a token pasted
and masked, with "Where do I find this?"; a server's address; a yes to install Docker); the
check, blocking findings with Fix this; the steps live; then the address big with Copy and Open,
who may see it, earlier versions with Roll back, Unpublish and Add my domain. Esc goes back one
view, then closes.

- **Plugin id:** `publish.card`
- **Slot:** `card.publish@1`
- **Calls besides publish:** `mesh.pair.start` (Add a server's invitation), `browser.open`.
- **Shared state read:** `publish.open` `{project_id}` (set by the Design view's Publish button;
  the card clears it on close); `agents.defaultMode`; `card.open`.
- **Shared state written:** `publish.open` (null on close), `overlay.open` (true while the card is
  over the window, so the browser's native views step back).
- **Build:** `npm run build` → `dist/` (`index.js`, `style.css`, `manifest.json`)

React, ReactDOM and `@cortex/sdk` are peer dependencies the workbench provides.

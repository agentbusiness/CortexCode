# @cortex-ui/tools-settings-mcp

The outside MCP servers you added, in Settings: each one's state (running, off, failed and why)
and its tools, a switch to turn it off, Remove with a confirmation in place, and a form to add
one from a name and a command line or an address. A pasted `{"mcpServers": {...}}` config fills
the form. Values of variables and headers go to the Keychain; the panel only ever shows their
names.

- **Plugin id:** `tools.settings-mcp`
- **Slot:** `settings.mcp@1`
- **Build:** `npm run build` → `dist/` (`index.js`, `style.css`, `manifest.json`)

React, ReactDOM and `@cortex/sdk` are peer dependencies the workbench provides.

## Slot contract

- **Fills:** `settings.mcp@1` as `tools.settings-mcp`
- **Props:** none besides `slot`
- **Hosts:** no slots
- **Workbench state read / written:** none
- **Frame methods called:** `tools.mcp.servers`, `tools.mcp.connect`, `tools.mcp.enable`, `tools.mcp.remove`
- **Topics followed:** `tools.mcp.changed`

Styles use the theme's tokens and primitives only (`.blk`, `.row`, `.sw`, `.detent`, `.field`,
`.write`, `.ap`). Nothing is imported from the renderer or from another plugin.

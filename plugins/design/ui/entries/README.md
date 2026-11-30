# @cortex-ui/design-entries

The Mockup entry of the conversation: what was drawn, with Open in Design, Comment and Approve.

- **Plugin id:** `design.entries`
- **Slot:** `chat.entry.mockup@1`
- **Build:** `npm run build` → `dist/` (`index.js`, `style.css`, `manifest.json`)

React, ReactDOM and `@cortex/sdk` are peer dependencies the workbench provides.

## Slot contract

- **Fills:** `chat.entry.mockup@1` as `design.entries`
- **Props:** `{ entry, sessionId }` (the `mockup` journal entry and its session; the conversation passes them for every entry of kind `mockup`)
- **Hosts:** no slots
- **Workbench state read:** `design.mockup`, `pane.tab`, `layout.paneCollapsed` (whether this mockup is the one open in the Design view)
- **Workbench state written:** `design.mockup`, `design.mode` (`look` for Open in Design, `comment` for Comment), `design.compare` (cleared); the Design view is brought to the front
- **Own durable state (survives hot swaps):** none
- **Frame methods called:** `design.mockup.get` (the mockup as it is now), `design.approve`
- **Topics followed:** `design.changed` (for this mockup)

Styles use the theme's tokens and primitives only. Nothing is imported from the renderer or from another plugin: the package builds alone.

## The entry it draws

The chat flow writes one `mockup` entry per turn and mockup, and one more when a version is
approved: `{mockup_id, title, screens: [{id, name}], version, status: "draft"|"approved", summary,
run_id?}`. The entry reads `mockup_id`, `title`, `screens` (their count), `version`, `status` and
`summary`. A draft is a commitment with Open in Design, Comment and Approve; once the version it
shows is approved (its own `status`, or the mockup's approved version now) it is context, with
Open in Design only. A mockup that is no longer kept says so and offers nothing.

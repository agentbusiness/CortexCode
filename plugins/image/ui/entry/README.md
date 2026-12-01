# @cortex-ui/image-entry

The picture entry of the conversation: the pictures as they are made, keep one, more like this,
change a region, versions.

- **Plugin id:** `image.entry`
- **Slot:** `chat.entry.image@1`
- **Build:** `npm run build` → `dist/` (`index.js`, `style.css`, `manifest.json`)

React, ReactDOM and `@cortex/sdk` are peer dependencies the workbench provides.

## Slot contract

- **Fills:** `chat.entry.image@1` as `image.entry`
- **Props:** `{ entry, sessionId }` (the `image` journal entry and its session; the conversation
  passes them for every entry of kind `image`)
- **Hosts:** no slots
- **Workbench state read / written:** none
- **Own durable state (survives hot swaps):** none
- **Frame methods called:** `image.job.get`, `image.job.stop`, `image.read`, `image.save`,
  `image.generate.run` (More like this), `image.edit.run` (Change), `image.get`,
  `image.version.restore` (Bring back), `image.machine.get`
- **Topics followed:** `image.progress` (for its jobs), `image.changed` (the viewer's versions)

Styles use the theme's tokens and primitives only (`notice`, `detent`, `modal-backdrop`,
`modal-card`, `inline-error`). Nothing is imported from the renderer or from another plugin: the
package builds alone.

## The entry it draws

The chat flow writes one `image` entry per `image` tool call that started a job, from the call's
`display.image`: `{job_id, kind: "generate"|"edit", prompt, size, count, name?, alt?, project_id?,
pictures: [{key, path, width, height}]}`. The entry reads `job_id`, `kind`, `prompt`, `size`,
`name` (the proposed file name; else the prompt's first words), `alt` and `project_id`.

- While a job runs: a frame per picture fills with its preview as each step sharpens it, under it
  one line of what is happening ("Making room beside the language model", "Making the picture ·
  step 2 of 4") with a thin meter, and Stop.
- A finished picture: its file name, editable in place, with Keep (`image.save` into the
  project; the line then says where it was saved), More like this (four more with it as the
  reference, shown below in the same entry) and Change.
- Change opens the viewer: Brush or Box marks what should change, one line asks "What should
  change here?", Enter starts the change (a new job in the entry) and closes it. Below, the
  picture's versions; any earlier one can be brought back. Esc closes it.
- On a computer that makes no pictures the entry says so in plain words.

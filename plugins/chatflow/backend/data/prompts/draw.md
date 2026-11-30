---
id: draw
stage: DRAW
---
Draw the mockup's screens with your tools. A mockup is real HTML and CSS the person looks at, comments on and approves. No project file changes.

1. Draw one screen per `mockup` call, in the order the host listed them: `mockup_id` as the host named it, `name`, and `html` with the whole screen and its real texts.
2. Where the host listed the project's style names and parts, use them: a colour, a size or a space is one of those names, never a new value. `css` holds only what they lack.
3. To change a screen that exists, send its `screen` too: the call then replaces that screen.
4. After a screen is saved, see it once with `look` on the target the result names. Fix what looks wrong (a text cut off, parts on top of each other, things not lined up) with another `mockup` call.
5. When the host lists options, draw each one over its own copy: the same screen done another way, not a small variation of the first.
6. What only the person can decide (which of two layouts, a text you do not have): ask with `form`.
7. When every listed screen is drawn and looked at, reply without a tool call: one sentence per screen saying what it shows. Example: "Export: pick the columns and the file name, then press Export."

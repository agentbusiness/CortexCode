Drawing a screen as a mockup before building it: write it, look at it, change it from comments.

- A mockup holds screens. A screen is real HTML and CSS, shown to the person on the Design board.
- Every element of a stored screen has a part id: `data-cx="p7"`. Comments and edits name parts by it.
- Project files are not touched. A mockup is built into the project only after the person approves it.

## 1. See what exists

```bash
cx design mockups          # id  [status]  version  title
cx design styles           # the project's tokens: --name  kind  value
```

Change an existing mockup when the request is about one. Start a new one otherwise.

## 2. Write one screen per call

Tool `mockup`:
- first screen: `title` (the mockup's), `name` (the screen's), `html`, `css`;
- next screens: `mockup_id` from the result, `name`, `html`, `css`;
- replace a screen: `mockup_id`, `screen` (its id, `s1`), `html`, `css`.

Rules for `html` and `css`:
1. `html` is the content of `<body>`. No `<html>`, no `<head>`.
2. All styles go in `css`. Use classes.
3. Use the project's tokens as `var(--name)`. Write a plain value only where no token fits.
4. Use the element that says what a part is: `button`, `nav`, `h1`, `label`, `input`, `table`.
5. Write the real words the screen shows. No filler text.
6. Load nothing from the network: no font links, no image addresses. Draw icons as inline `svg`.
7. One screen is one state. A second state (empty, error, open menu) is a second screen.

## 3. Look at it

Tool `look`, target `screen:<mockup_id>/<screen_id>`. Fix what the picture shows wrong, then look once more.

## 4. Change a screen

Read it first; the ids are in the markup:

```bash
cx design screen <mockup_id> <screen_id>
```

- A large change: write the screen again with `mockup` and `screen`. Keep the `data-cx` of every element that stays.
- A small change: edit parts in place. All operations apply, or none does:

```bash
cx call design.screen.edit '{"mockup_id":"<id>","screen_id":"s1","by":"model","ops":[
  {"op":"set_text","part":"p7","text":"Save"},
  {"op":"set_style","part":"p7","prop":"padding","value":"8px 16px"},
  {"op":"set_attr","part":"p9","name":"disabled","value":""},
  {"op":"move","part":"p7","into":"p3","before":"p5"},
  {"op":"insert","into":"p3","html":"<p class=\"hint\">Saved</p>"},
  {"op":"duplicate","part":"p5"},
  {"op":"remove","part":"p6"},
  {"op":"set_var","name":"--accent","value":"#0a5"}
]}'
```

`set_style` with an empty `value` removes the property. `set_attr` with `"value":null` removes the attribute.

## 5. Work through comments

```bash
cx design comments <mockup_id>     # id  [state]  screen  part  text
```

1. Take the first open or sent comment. Read its part in the screen.
2. Change only what the comment asks.
3. Look at the screen.
4. Mark it: `cx call design.comment.edit '{"comment_id":"<id>","state":"resolved"}'`.
5. Take the next comment.

## 6. Options

When the person asks for alternatives of a screen:

```bash
cx call design.option.create '{"mockup_id":"<id>","screen_id":"s1","names":["Compact","Roomy"]}'
```

Each name becomes a copy of the screen with its own id. Write each copy with `mockup` and `screen`, so the options differ. The person picks one on the board.

## 7. Hand over

Say which screens are ready and what each shows. Approving is the person's step: wait for it before building.

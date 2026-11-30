Building a page so it matches an approved mockup screen exactly, and fixing each difference found.

- The screen is the specification: same parts, same text, same sizes, same colours.
- Every part of the screen has an id: `data-cx="p7"`. The built page carries the same ids, so the host can compare part by part.
- The host measures; it does not guess. Fix what it reports, one difference at a time.

## 1. Read the screen

```bash
cx design screen <mockup_id> <screen_id>     # its HTML with data-cx ids, then its CSS
```

Tool `look`, target `screen:<mockup_id>/<screen_id>`, shows it as a picture.

## 2. Build it in the project

1. Use the project's own components and files. Do not paste the mockup as one block.
2. Keep the screen's structure: a part inside another part stays inside it.
3. Put each part's id on the element that implements it: `data-cx="p7"`. In JSX: `<button data-cx="p7">`. A component passes `data-cx` on to its root element.
4. Give no id to elements the screen does not have.
5. Take values from the screen's CSS. A `var(--name)` there is the same token in the project.
6. Write the same words, letter for letter.

## 3. Serve and compare

Start the dev server with `run`, `background:true`, a `wake.pattern` for its ready line. Then:

```bash
cx design compare <mockup_id>/<screen_id> http://localhost:5173/<route>
```

It prints `matches` or a numbered list. Each line is one difference and where the part is in the source:

```
1. The Export button sits 8 px lower than approved.  src/Export.tsx:41
```

## 4. Fix the first difference only

| The line says | Look at |
|---|---|
| is missing from the built page | add the element with that `data-cx` |
| is in the built page but is not shown | the rule that hides it: `display`, `hidden`, a width or height of 0 |
| stands inside … on the built page | move the element into the part the screen has it in |
| sits N px lower, higher, further left or right | the margin, padding or gap of what comes before it, or of its parent |
| is N px wider, narrower, taller, shorter | its width, height, padding, border, font size; then its parent's layout |
| says "…" but the approved screen says "…" | the text in the source |
| text colour, background colour, border colour, opacity | the colour or the token used |
| font, text size, text weight, line height, letter spacing, text alignment | the font rules that reach it |
| padding, margin, gap, corner radius, border width | that property on the part |
| layout, direction of the row, spreading, alignment | `display` and the flex or grid rules of the part |
| a part … that the approved screen does not have | remove its `data-cx`, or the element |
| shows on the built page; … it is hidden | hide it as the screen does |
| overflows its container | a fixed width, or text that does not wrap |
| overlaps | a position or negative margin |

A line that ends "at N px wide" shows only at that page width: look at the rules for that width (a media query, a breakpoint class). A line that ends "in the … state" is about a screen that shows a state (hover, open): the part must be in the page with the same text.

One cause often makes several lines. Fix line 1, then compare again: later lines may be gone.

## 5. Repeat until it matches

1. Edit the source for line 1.
2. Run the compare command again.
3. Stop when it prints `matches`.

A line that stays after two fixes: read the part's computed style on both sides.

```bash
cx browser eval 'getComputedStyle(document.querySelector("[data-cx=p7]")).cssText'
```

## 6. When the screen itself is wrong

Do not bend the build to a mistake in the mockup. Say what is wrong in the screen and ask the person. A changed screen needs approval again before the build is held to it.

## 7. Clean up

Stop the dev server: `cx job list`, `cx job kill <id>`. The task's other checks stay the project's build, type check and lint commands.

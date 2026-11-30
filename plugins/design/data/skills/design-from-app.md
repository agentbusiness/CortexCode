Turning a page of the running app into a mockup, to redesign an interface that already exists.

- The page is read from the built-in browser: its visible elements, their text and their computed styles.
- The result is a clean screen: one element per visible element, styles inline, project tokens as `var(--name)`, no scripts.
- The app's source is not changed by any step here.

## 1. Serve the app and open the page

Start the project's dev server with `run`, `background:true`, `wake.pattern` set to the line it prints when ready. Then:

```bash
export TAB=$(cx browser open http://localhost:5173/ | awk '{print $2}')   # prints: tab <id> <url> <title>
cx browser console
```

Fix console errors first: a page that failed to render captures as an empty screen.

## 2. Bring the page to the state to capture

- Go to the right route: `cx call browser.navigate '{"tab_id":"'$TAB'","url":"<address>"}'`.
- Open the menu, dialog or tab the request is about: `cx browser click <ref=N|selector>`, refs from `cx browser snapshot`.
- One state per capture. A second state is a second capture.

## 3. Capture

```bash
cx design capture $TAB --title "<what the page is>"
```

It prints the new mockup's id and the screen's id. The screen is as wide as the page's window and as tall as the whole page. A structure the page repeats three times or more (a card, a row) is added to the project's parts.

## 4. Check the capture

Tool `look`, target `screen:<mockup_id>/<screen_id>`. Compare with the page: tool `look`, target `tab:<id>`.

- Parts missing: they were not visible when captured. Scroll or open them, capture again.
- Pictures empty: a picture is kept by its address and shows only while its server answers. Keep the dev server up, or draw an inline `svg`.
- A frame, a canvas or a video is an empty box of the same size: the page's own script draws it. Leave the box.

## 5. Tidy before changing

```bash
cx design screen <mockup_id> <screen_id>
```

1. Remove wrappers that draw nothing: `{"op":"remove","part":"<id>"}` in `design.screen.edit`. Move their children out first with `move`.
2. Where the same inline value repeats and `cx design styles` has a token for it, set it with `set_style` to `var(--name)`.
3. Keep every `data-cx` that stays. Comments and the build check use them.

## 6. Make the requested change

Change the screen as skill `design-mockup` says, steps 4 to 7: small changes with `design.screen.edit`, a large one by writing the screen again with tool `mockup` and `screen`.

## 7. Interfaces the browser cannot read

A native window or a terminal interface has no elements to read.

1. Take its picture: the person attaches a screenshot, or `look` at it when it runs in a tab.
2. Write the screen by hand with tool `mockup` from what the picture shows: same regions, same words, the project's tokens.
3. Say plainly that it was redrawn from a picture, so sizes are approximate.

## 8. Clean up

- Close the tab: `cx call browser.close '{"tab_id":"'$TAB'"}'`.
- Stop the dev server: `cx job list`, `cx job kill <id>`.

# {{title}}

A browser extension for Chrome and Edge (Manifest V3), written in TypeScript and built with Vite.
It has a popup that opens from the toolbar and a background service worker; `npm run build` makes
the folder the browser loads, `dist/`.

## Where things go

- `public/manifest.json`: the extension's name, version, permissions and entry points; copied to `dist/` as it is.
- `index.html` and `src/main.ts`: the popup's page and script; `src/style.css`: its design tokens and styles.
- `src/background.ts`: the service worker, built to `background.js`.
- A content script (code that runs inside web pages) goes in `src/content.ts`, is added to `input` in `vite.config.ts` and to `content_scripts` in the manifest.
- Icons go in `public/icons/` and are named under `icons` in the manifest.

## Commands

- `npm run dev`: the popup page alone at http://localhost:5173, for its look; extension calls do not work there.
- `npm run build`: the extension in `dist/`.
- Load it: open `chrome://extensions`, turn on Developer mode, choose "Load unpacked" and pick `dist/`. After each build press the reload button on the extension's card.

## Rules

1. Ask for the fewest permissions; prefer `activeTab` over host permissions for all sites.
2. The service worker keeps nothing in variables between events; state goes to `chrome.storage`.
3. No code from other sites: no remote scripts and no `eval`; Manifest V3 refuses them.
4. Check a change by running `npm run build`, reloading the extension and using it on a page.

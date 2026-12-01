# First plan: a browser extension

The tasks every new extension starts with. The person's request decides what goes into each.

1. Manifest: name, description, icons and only the permissions the request needs in `public/manifest.json`.
2. Popup: the request's controls in `index.html` and `src/main.ts`, styled from the tokens in `src/style.css`.
3. Page work: a content script in `src/content.ts` when the request changes or reads web pages, listed in the manifest and `vite.config.ts`.
4. Background: events and saved settings in `src/background.ts` with `chrome.storage`.
5. Check: `npm run build` passes, and the extension loaded from `dist/` does what the request says on a real page.

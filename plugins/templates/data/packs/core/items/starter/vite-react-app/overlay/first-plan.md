# First plan: a web app

The tasks every new single-page app starts with. The person's request decides what goes into each.

1. Tokens: put the chosen style's colours, radius and fonts into `src/index.css` (`:root` and `.dark`), and the app name into `index.html`.
2. Parts: add the shadcn parts the request needs with `npx shadcn@3.3.1 add <names>`.
3. Screen: replace the sample in `src/App.tsx` with the app's main screen, built from components in `src/components/`.
4. Behaviour: the state and actions the request names, with any data kept in the browser in a helper in `src/lib/`.
5. Check: `npm run build` passes, and each action works in the preview.

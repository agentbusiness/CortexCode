# {{title}}

A web app built with Nuxt (Vue 3) in TypeScript. Pages render on the server and then run in the
browser; server routes answer API calls from the same project. Components, composables and Vue's
functions are imported automatically.

## Where things go

- `app/app.vue`: the root; once `app/pages/` exists it holds `<NuxtLayout><NuxtPage /></NuxtLayout>`.
- `app/pages/`: one `.vue` file per page; its path is the address (`pages/about.vue` is `/about`, `pages/items/[id].vue` takes a parameter).
- `app/layouts/default.vue`: the frame with header and footer; `app/components/`: shared parts.
- `app/composables/`: shared state and logic (`useCart()`); `app/assets/css/main.css`: the design tokens, listed in `css` in `nuxt.config.ts`.
- `server/api/<name>.get.ts`: a server route (`defineEventHandler`); secrets come from `runtimeConfig` in `nuxt.config.ts`.
- `public/`: files served as they are.

## Commands

- `npm run dev`: the app at http://localhost:3000, updated on every save.
- `npm run build`: the production build in `.output/`; `npm run preview`: the built app.
- `npm run generate`: a fully static site in `.output/public/`, when no server route is needed.

## Rules

1. Components use `<script setup lang="ts">`; rely on auto-imports instead of importing Vue or Nuxt functions.
2. Page data comes from `useFetch` or `useAsyncData`, never from a fetch in `onMounted`.
3. Secrets stay in `runtimeConfig` and server routes; only `runtimeConfig.public` reaches the browser.
4. Check a change by running `npm run build`, then using the page in the preview.

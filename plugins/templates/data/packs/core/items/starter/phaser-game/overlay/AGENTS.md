# {{title}}

A 2D game for the browser made with Phaser 3 and TypeScript, built with Vite. The game is a set of
scenes (title, play, game over); each scene loads its pictures and sounds, builds its objects and
updates them every frame. It builds to static files in `dist/`.

## Where things go

- `src/main.ts`: the game's settings (size, physics, scaling) and the list of scenes, first one starts.
- `src/scenes/`: one class per scene (`Play.ts`, `Title.ts`, `GameOver.ts`), each with `preload`, `create` and `update`.
- `src/objects/`: game objects with their own behaviour (a player, an enemy), as classes.
- `public/assets/`: pictures, sprite sheets, sounds and fonts, loaded as `assets/<file>`.
- `src/style.css`: the page around the game.

## Commands

- `npm run dev`: the game at http://localhost:5173, reloaded on every save.
- `npm run build`: type check and the finished game in `dist/`.
- `npm run preview`: the built game at http://localhost:4173.

## Rules

1. Movement goes through Arcade physics velocities, or is scaled by `delta` in `update(time, delta)`, so speed does not depend on frame rate.
2. Scenes talk through `this.scene.start("name", data)` and events, not shared global variables.
3. Every asset is loaded in a `preload` by key before a scene uses it.
4. Check a change by running `npm run build`, then playing the changed part in the preview.

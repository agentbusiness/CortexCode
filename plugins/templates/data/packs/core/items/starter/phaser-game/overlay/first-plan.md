# First plan: a game

The tasks every new game starts with. The person's request decides what goes into each.

1. Settings: the game's size, background and physics in `src/main.ts`, and its title in `index.html`.
2. Player: the controllable object and its controls in `src/scenes/Play.ts`, replacing the sample square.
3. Rules: what the request makes the goal (score, obstacles, enemies, levels), with collisions and a score display.
4. Flow: a title scene and a game-over scene with restart, listed in `src/main.ts`.
5. Check: `npm run build` passes, and a full round can be played from start to game over in the preview.

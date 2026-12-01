# {{title}}

A desktop app built with Tauri: the window is a React and TypeScript front made with Vite, and the
core is Rust. The front asks the core for anything outside the window (files, the system, long work)
through commands. It builds to an installer for the computer it is built on.

## Where things go

- `src/`: the front; `src/App.tsx` the main screen, `src/components/` its parts, `src/App.css` the design tokens.
- `src-tauri/src/lib.rs`: Rust commands (`#[tauri::command]`), listed in `tauri::generate_handler![...]`.
- `src-tauri/tauri.conf.json`: the app's name, identifier, window size and bundle settings.
- `src-tauri/capabilities/default.json`: what the window may do; a plugin's permission goes here.
- `src-tauri/Cargo.toml`: Rust dependencies; `package.json`: front dependencies.

## Commands

- `npm run tauri dev`: the app in its own window, reloaded on every save (the front is served at http://localhost:1420).
- `npm run dev`: the front alone in a browser at http://localhost:1420; calls to the core fail there.
- `cargo check --manifest-path src-tauri/Cargo.toml`: the Rust check; errors name the file and line.
- `npm run build`: the front's type check and build.
- `npm run tauri build`: the installer in `src-tauri/target/release/bundle/`.
- `npm run tauri add <plugin>`: add an official plugin (`fs`, `dialog`, `store`, `sql`).

## Rules

1. The front calls the core with `invoke("command_name", { arg })` from `@tauri-apps/api/core`; argument names match the Rust parameters in camelCase.
2. Commands return `Result<T, String>` so the front sees a readable error.
3. Files, dialogs and storage go through a Tauri plugin with its permission in `capabilities/default.json`.
4. Check a change by running `cargo check --manifest-path src-tauri/Cargo.toml` and `npm run build`, then using it in `npm run tauri dev`.

# First plan: a desktop app

The tasks every new desktop app starts with. The person's request decides what goes into each.

1. Identity: the app's name, identifier and window size in `src-tauri/tauri.conf.json`.
2. Front: the chosen style's tokens in `src/App.css` and the main screen in `src/App.tsx`, replacing the sample greeting.
3. Core: one Rust command in `src-tauri/src/lib.rs` per action the request needs outside the window, registered in `generate_handler!`.
4. Storage: the plugin for the data the request keeps (`store`, `sql` or `fs`), added with `npm run tauri add` and allowed in capabilities.
5. Check: `cargo check --manifest-path src-tauri/Cargo.toml` and `npm run build` pass, and each action works in `npm run tauri dev`.

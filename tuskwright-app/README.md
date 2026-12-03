# Tuskwright desktop

Tauri 2 + SvelteKit (SPA) + CodeMirror 6 shell over the `tuskwright` engine (`../tuskwright`).

```sh
npm install
npm run tauri dev     # development window
npm run tauri build   # installer
```

The Rust commands live in `src-tauri/src/lib.rs`: `compare`, `object_sql`, `script`, `deploy`,
`update_project`, `export_project`, `save_text`. The frontend (`src/routes/+page.svelte`) is
still the template; see `../docs/HANDOFF.md`.

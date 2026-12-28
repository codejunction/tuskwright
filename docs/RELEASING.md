# Releasing

Every release updates the README: its text **and** its screenshots. The release workflow refuses a
tag when `README.md` or `docs/screenshots/` did not change since the previous tag.

## Checklist

1. **Version.** Set the same version in `tuskwright/Cargo.toml`, `plugins/providers/Cargo.toml` (a
   test compares the two), `tuskwright-app/package.json`
   (then `npm install --package-lock-only`), `tuskwright-app/src-tauri/Cargo.toml`,
   `tuskwright-app/src-tauri/tauri.conf.json`, and the `TUSKWRIGHT_VERSION` example in
   `README.md`.
2. **README text.** Describe every user-facing change: features, commands, variables,
   requirements and the install notes.
3. **Screenshots.** Capture them again from the release build (below) and look at every image.
   When a feature has no picture yet and needs one, add a scene to `capture.js` and the image to
   the README.
4. **Checks.** `cargo fmt --check`, `cargo clippy --all-targets -- -D warnings` and `cargo test`
   in `tuskwright/`; `npm run check` in `tuskwright-app/`.
5. **Tag.** Commit, push `main`, then `git tag -a vX.Y.Z -m "Tuskwright X.Y.Z"` and push the tag.
   The [release workflow](../.github/workflows/release.yml) builds and publishes everything: the
   CLI, the plugins that `tuskwright install plugin` downloads, and the desktop app.
6. **Verify.** Install the release with both one-line installers (fresh and as an upgrade), check
   `tw --version` and try `tw install plugin neon`. The
   [install workflow](../.github/workflows/install.yml) does the same on every system before a
   release, with one that is not published.

## Screenshots

[`docs/screenshots/capture.js`](screenshots/capture.js) builds the demo and takes every README
image except the animation at the top, which lives in [`docs/images/`](images/) and is not captured
again for a release. It needs a PostgreSQL server with a `shop` database (the script drops and
creates the `sales` schema there, and drops and creates the `shop_new` database for the data
migration scene), [playwright-cli](https://github.com/microsoft/playwright-cli), and the `claude`
command signed in for the assistant scene (it asks one question and waits up to three minutes).

```sh
# 1. The UI, built into the CLI
(cd tuskwright-app && npm run build) && (cd tuskwright && cargo build --release)

# 2. A server with a neutral git identity, `main` as the first branch and a plain shell, so no
#    personal details or custom prompt end up in the images
export GIT_AUTHOR_NAME=Demo GIT_AUTHOR_EMAIL=demo@example.com
export GIT_COMMITTER_NAME=Demo GIT_COMMITTER_EMAIL=demo@example.com
export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=init.defaultBranch GIT_CONFIG_VALUE_0=main
export TUSKWRIGHT_SHELL=cmd.exe     # Windows; e.g. /bin/sh elsewhere
tuskwright/target/release/tuskwright serve --port 7070 --token devtoken &

# 3. From the repository root, like the server: the demo project folders must not exist yet
rm -rf /d/demo/shop /d/demo/store
playwright-cli -s=docs open "http://localhost:7070/?token=devtoken"
playwright-cli -s=docs resize 1440 900
playwright-cli -s=docs run-code --filename=docs/screenshots/capture.js
```

The database URL, the demo folders and the token are constants at the top of `capture.js`.

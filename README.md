# OpenApply

Desktop job board viewer built with Tauri 2, Rust, React, and TypeScript. It downloads public job and watchlist parquet datasets, parses them in Rust, caches them locally, and presents the existing OpenApply interface in a native window.

## Architecture

- **Frontend:** React 19, TypeScript, Vite, React Router, Tailwind CSS v4.
- **Rust workspace:** `crates/openapply-core` handles downloads, parquet parsing, data models, and the on-disk cache. `src-tauri` exposes Tauri commands and browser launching.
- **Data:** Rust fetches fixed parquet files from the `sudo-adduser-jordan/openats` repository. Parsed rows are returned to the webview through `load_jobs` and `load_watchlists` commands.
- **Cache:** downloaded parquet files and timestamps live in the OS app cache directory. Fresh cache entries are reused for 15 minutes; stale entries are refreshed, with the stale copy used as an offline fallback.
- **Local state:** saved jobs, applied jobs, and custom watchlists remain in webview local storage.
- **Previous app:** the original Next.js project is preserved unchanged in [`v1/`](v1/README.md).

## Development

Prerequisites:

- Node.js and npm
- Rust and Cargo
- Tauri 2 platform dependencies; on Linux this includes WebKitGTK 4.1 (`webkit2gtk-4.1`, `javascriptcoregtk-4.1`, and related GTK development packages)

```sh
npm install
npm run tauri dev
```

The frontend can also be built and tested without launching the desktop shell. Live data and external links require the Tauri runtime:

```sh
npm run build
npm test
npm run lint
npm run typecheck
```

Rust tests for the parser and cache do not require WebKitGTK:

```sh
cargo test -p openapply-core
```

Useful Taskfile entry points: `task dev`, `task build`, `task test`, `task test-rust`, and `task check`.

## Project layout

```
crates/openapply-core/   Rust data fetching, parquet parsing, models, cache
src-tauri/               Tauri application, commands, capabilities, icons
src/                     React frontend
  components/            Shared UI
  data/                  Startup data provider
  lib/                   Backend bridge, external links, query state
  pages/                 Route components
  utils/                 Formatting, filtering, manifest calculations
 test/                    Vitest tests
v1/                      Previous Next.js implementation
```

## External links

Job and apply links open in the system browser through the `open_external` command. The command only accepts `http` and `https` URLs.

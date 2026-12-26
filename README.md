# OpenApply

Desktop job board viewer built with Tauri 2, Rust, React, and TypeScript. The desktop app uses the local openats SQLite database as its primary data store. A static GitHub Pages build reads the public parquet datasets directly in the browser.

## Architecture

- **Frontend:** React 19, TypeScript, Vite, React Router, Tailwind CSS v4.
- **Rust workspace:** `crates/openapply-core` handles seed dataset downloads and parquet parsing. `crates/openats-core` is the Rust port of the Python `openats` collector pipeline: models, normalization, SQLite storage, parquet import/export, collectors, discovery, validation, and pipeline orchestration. `src-tauri` exposes Tauri commands and browser launching.
- **Desktop data:** `openats.db` under the app data directory is the primary database. First-run initialization imports companies, watchlists, and ATS rows from the fixed seed parquet files into SQLite. After initialization, `load_jobs`, `load_watchlists`, `load_companies`, and `load_ats` read only SQLite; desktop runtime does not fall back to remote parquet. Jobs are populated by local collection runs. Local collection, discovery, validation, and dump operations are exposed as `openats_*` Tauri commands and surfaced in the Data Manifest page.
- **Static data:** `npm run build:pages` builds the GitHub Pages variant with `VITE_DATA_SOURCE=parquet`. It skips SQLite/Tauri commands and loads `jobs_recent.parquet`, companies, ATS, and watchlists in the browser with `parquet-wasm` and `apache-arrow`.
- **Seed cache:** downloaded seed parquet files and timestamps live in the OS app cache directory. Fresh cache entries are reused for 15 minutes; stale entries are refreshed, with the stale copy used as an offline fallback during initialization.
- **Local state:** saved jobs, applied jobs, and custom watchlists remain in webview local storage.
- **Previous app:** the original Next.js project is preserved unchanged in `example/v1/`.

## Development

Prerequisites:

- Node.js and npm
- Rust and Cargo
- Tauri 2 platform dependencies; on Linux this includes WebKitGTK 4.1 (`webkit2gtk-4.1`, `javascriptcoregtk-4.1`, and related GTK development packages)

```sh
npm install
npm run tauri dev
```

The frontend can also be built and tested without launching the desktop shell. Desktop data and external links require the Tauri runtime. The static GitHub Pages build loads parquet directly:

```sh
npm run build
npm run build:pages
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
crates/openats-core/     Rust port of openats collectors, SQLite store, pipeline, discovery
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

# OpenApply

Desktop job board viewer built with Tauri 2, Rust, React, and TypeScript. The desktop app uses the local openats SQLite database as its primary data store. A static GitHub Pages build reads the public parquet datasets directly in the browser.

## Architecture

- **Frontend:** React 19, TypeScript, Vite, React Router, Tailwind CSS v4.
- **Rust workspace:** `crates/openapply-core` handles parquet parsing and remote parquet helpers. `crates/openats-core` is the Rust port of the Python `openats` collector pipeline: models, normalization, SQLite storage, parquet import/export, collectors, discovery, validation, and pipeline orchestration. `src-tauri` exposes Tauri commands and browser launching.
- **Desktop data:** `openats.db` under the app data directory is the primary database. First-run initialization imports bundled `data/companies.parquet` and `data/watchlists/*.parquet` into SQLite and derives the `ats` table from the loaded companies, with no remote database dependency. After initialization, `load_jobs`, `load_watchlists`, `load_companies`, and `load_ats` read only SQLite. Jobs are populated by local collection runs from the Data page; until jobs exist, nav routes show a start-collection prompt. Collection persists each completed company batch to SQLite and refreshes the UI as rows arrive, with a live progress bar, status counts, and pause/resume controls. Collection jobs from the Data page start immediately and run concurrently, allow adding company/watchlist/all-company work while other jobs are active, reject duplicate running targets, and support searchable company and watchlist selection.
- **Static data:** `npm run build:pages` builds the GitHub Pages variant with `VITE_DATA_SOURCE=parquet`. It skips SQLite/Tauri commands and loads `jobs_recent.parquet`, companies, and watchlists in the browser with `parquet-wasm` and `apache-arrow`; ATS rows are derived from the company data.
- **Local state:** saved jobs, applied jobs, and custom watchlists remain in webview local storage.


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

### Browser-backed collectors

Some collectors need a Chromium/CDP runtime for JavaScript-rendered pages or WAF challenges (Meta, Tesla, and optional fallbacks for Avature, InfoJobs, JazzHR, Eightfold, and Mercor). OpenApply launches Chromium headless with an isolated temporary profile when needed.

On Arch Linux:

```sh
sudo pacman -S --needed chromium
```

Runtime configuration:

- `OPENATS_CHROMIUM_BIN` overrides the Chromium executable path (default auto-detection checks `/usr/bin/chromium` and `PATH`).
- `OPENATS_CDP_URL` connects to an existing or hosted CDP endpoint (`http://127.0.0.1:9222`, `ws://...`, or `wss://...`).
- `OPENATS_DISABLE_BROWSER=1` disables browser-backed fallbacks.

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

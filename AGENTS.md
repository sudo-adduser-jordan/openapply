# Map — Agent Guide

## Overview

OpenApply is a Tauri 2 desktop app. React renders the existing OpenApply interface; the desktop app reads from the local openats SQLite database through Tauri commands. A static GitHub Pages build reads the fixed parquet datasets directly in the browser. The original Next.js app is archived in `example/v1/` and is not part of the build.

## Tech Stack

- Tauri 2, Rust, Cargo workspace
- React 19, TypeScript, Vite, React Router (hash router)
- Tailwind CSS v4, local Fontsource fonts
- Rust core crate: `arrow`, `parquet`, `reqwest`, `tokio`
- Rust openats crate: `rusqlite`, `scraper`, `quick-xml`, `arrow`, `parquet`
- Tests: Vitest + Testing Library + jsdom; Rust unit tests

## Commands

- `npm run tauri dev` — run the desktop app
- `npm run dev` — run the frontend without the Tauri runtime (data commands are unavailable)
- `npm run build` — type-check and build frontend assets
- `npm run build:pages` — build the static GitHub Pages variant with parquet data
- `npm run tauri build` — build the desktop package
- `npm test` — run frontend tests
- `npm run lint` — run ESLint
- `npm run typecheck` — run TypeScript
- `cargo test -p openapply-core` — run Rust parser and cache tests
- `cargo check --workspace` — check all Rust code
- `task check` — run all checks

## Conventions

- Routes live in `src/pages/` and are registered in `src/App.tsx`.
- Components are in `src/components/`; hooks in `src/hooks/`.
- Use the `@/` alias for `src/`.
- Desktop network access and seed parquet parsing belong in Rust (`crates/openapply-core` and `crates/openats-core`). Static GitHub Pages parquet loading lives in `src/lib/parquet-web.ts` and is enabled only with `VITE_DATA_SOURCE=parquet`.
- `crates/openats-core` ports the Python `openats/` collector pipeline (models, normalization, SQLite schema/views, parquet import/export, collectors, discovery, validation, pipeline). Desktop data lives under the Tauri app data directory (`openats.db`); first-run initialization imports bundled `data/companies.parquet` and `data/watchlists/*.parquet` into SQLite and derives `ats` rows from companies. Desktop runtime reads SQLite only.
- Tauri commands are exposed from `src-tauri/src/lib.rs`. Keep the command surface limited to known datasets and validated actions.
- Remote parquet URLs in `crates/openapply-core/src/datasets.rs` are legacy helpers; desktop initialization uses the bundled files in `data/`.
- External links are intercepted in `src/lib/external-links.ts` and opened only through the Rust `open_external` command, which permits only `http` and `https`.
- Local storage keys and hooks remain browser-side: saved jobs, applied jobs, and custom watchlists.
- `src/data/DataProvider.tsx` loads jobs, watchlists, companies, and ATS once at startup. Route components read data through `JobsGate` / `JobsAndWatchlistsGate` / `ManifestGate`.
- Query-string filters use the local `src/lib/query-state.ts` API; keep parsers compatible with existing URLs such as `#/jobs?companies=Ashby&remote=true`.
- Tests live in `test/` and run with jsdom; route-dependent components need a `MemoryRouter` wrapper.
- `v1/` is the frozen previous implementation. Do not include it in new build or lint commands.

## Data Flow

Desktop:

1. On first run, Rust imports the bundled local seed files (`data/companies.parquet`, `data/watchlists/*.parquet`) into SQLite (`openats.db`) and derives `ats` rows from companies. No remote database is used.
2. Rust records the seed version in `app_meta`; the Data page loads even when there are no jobs.
3. Frontend invokes `load_jobs`, `load_watchlists`, `load_companies`, and `load_ats`; all read SQLite only. Jobs come from the local collection button on the Data page, not parquet.
4. TypeScript filters and formats the in-memory data for each page.

Static GitHub Pages build:

1. `VITE_DATA_SOURCE=parquet` selects the browser parquet data source.
2. The frontend fetches `jobs_recent.parquet` (last 24 hours), companies, and watchlist parquet files and parses them with `parquet-wasm` and `apache-arrow`; ATS rows are derived from companies.
3. SQLite/Tauri controls are hidden; local storage behavior remains unchanged.

Source data comes from `sudo-adduser-jordan/openats` parquet files on GitHub. Job and watchlist schemas are documented in `example/v1/AGENTS.md`.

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
- `crates/openats-core` ports the Python `openats/` collector pipeline (models, normalization, SQLite schema/views, parquet import/export, collectors, discovery, validation, pipeline). Keep `example/openats/` untouched as the reference implementation. Desktop data lives under the Tauri app data directory (`openats.db`); first-run initialization imports companies, watchlists, and ATS from seed parquet into SQLite. Desktop runtime reads SQLite only.
- Tauri commands are exposed from `src-tauri/src/lib.rs`. Keep the command surface limited to known datasets and validated actions.
- Dataset files are fixed in `crates/openapply-core/src/datasets.rs`. Cache seed data under the Tauri app cache directory; keep the 15-minute freshness policy and stale-cache offline fallback during initialization.
- External links are intercepted in `src/lib/external-links.ts` and opened only through the Rust `open_external` command, which permits only `http` and `https`.
- Local storage keys and hooks remain browser-side: saved jobs, applied jobs, and custom watchlists.
- `src/data/DataProvider.tsx` loads jobs and watchlists once at startup. Route components read data through `JobsGate` / `JobsAndWatchlistsGate`.
- Query-string filters use the local `src/lib/query-state.ts` API; keep parsers compatible with existing URLs such as `#/jobs?companies=Ashby&remote=true`.
- Tests live in `test/` and run with jsdom; route-dependent components need a `MemoryRouter` wrapper.
- `v1/` is the frozen previous implementation. Do not include it in new build or lint commands.

## Data Flow

Desktop:

1. On first run, Rust downloads fixed seed parquet files (`companies.parquet`, `ats.parquet`, `watchlists/*.parquet`) into `<app-cache>/datasets/` when missing or stale.
2. Rust imports companies, watchlists, and ATS rows into SQLite (`openats.db`) once and records the seed version in `app_meta`.
3. Frontend invokes `load_jobs`, `load_watchlists`, `load_companies`, and `load_ats`; all read SQLite only. Jobs come from local collection runs, not parquet.
4. TypeScript filters and formats the in-memory data for each page.

Static GitHub Pages build:

1. `VITE_DATA_SOURCE=parquet` selects the browser parquet data source.
2. The frontend fetches `jobs_recent.parquet` (last 24 hours), companies, ATS, and watchlist parquet files and parses them with `parquet-wasm` and `apache-arrow`.
3. SQLite/Tauri controls are hidden; local storage behavior remains unchanged.

Source data comes from `sudo-adduser-jordan/openats` parquet files on GitHub. Job and watchlist schemas are documented in `example/v1/AGENTS.md`.

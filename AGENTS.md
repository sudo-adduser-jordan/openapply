# Map — Agent Guide

## Overview

OpenApply is a Tauri 2 desktop app. React renders the existing OpenApply interface; Rust downloads and parses parquet datasets and exposes them through Tauri commands. The original Next.js app is archived in `v1/` and is not part of the new desktop build.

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
- All network access and parquet parsing belong in Rust (`crates/openapply-core` and `crates/openats-core`). Do not fetch datasets from frontend code.
- `crates/openats-core` ports the Python `openats/` collector pipeline (models, normalization, SQLite schema/views, parquet import/export, collectors, discovery, validation, pipeline). Keep `openats/` untouched as the reference implementation. Data lives under the Tauri app data directory (`openats.db`), with the remote parquet cache used for seeding/fallback.
- Tauri commands are exposed from `src-tauri/src/lib.rs`. Keep the command surface limited to known datasets and validated actions.
- Dataset files are fixed in `crates/openapply-core/src/datasets.rs`. Cache data under the Tauri app cache directory; keep the 15-minute freshness policy and stale-cache offline fallback unless intentionally changing behavior.
- External links are intercepted in `src/lib/external-links.ts` and opened only through the Rust `open_external` command, which permits only `http` and `https`.
- Local storage keys and hooks remain browser-side: saved jobs, applied jobs, and custom watchlists.
- `src/data/DataProvider.tsx` loads jobs and watchlists once at startup. Route components read data through `JobsGate` / `JobsAndWatchlistsGate`.
- Query-string filters use the local `src/lib/query-state.ts` API; keep parsers compatible with existing URLs such as `#/jobs?companies=Ashby&remote=true`.
- Tests live in `test/` and run with jsdom; route-dependent components need a `MemoryRouter` wrapper.
- `v1/` is the frozen previous implementation. Do not include it in new build or lint commands.

## Data Flow

1. Frontend invokes `load_jobs` and `load_watchlists`.
2. Rust downloads the fixed parquet file into `<app-cache>/datasets/` when the cache is missing or stale.
3. Rust parses rows into `JobMarker` and `WatchlistCategory` models and serializes them to the frontend.
4. TypeScript filters and formats the in-memory data for each page.

Source data comes from `sudo-adduser-jordan/openats` parquet files on GitHub. Job and watchlist schemas are documented in `v1/AGENTS.md`.

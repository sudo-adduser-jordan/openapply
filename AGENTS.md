# Agent Instructions

## Package Manager

- Use npm (`package-lock.json`); `task install` wraps `npm install`.

## Commands

| Task                          | Command                                                  |
| ----------------------------- | -------------------------------------------------------- |
| Desktop app                   | `npm run tauri dev`                                      |
| Frontend only (no Tauri data) | `npm run dev`                                            |
| Build frontend                | `npm run build`                                          |
| Build GitHub Pages            | `npm run build:pages`                                    |
| Build desktop package         | `npm run tauri build`                                    |
| Frontend tests                | `npm test`                                               |
| Rust tests                    | `cargo test -p openapply-core -p openats-core`           |
| Lint / typecheck              | `npm run lint` / `npm run typecheck`                     |
| Format / check                | `npm run format` / `npm run format:check`                |
| Rust checks                   | `cargo check --workspace` / `cargo fmt --all -- --check` |
| All checks                    | `task check`                                             |

## Key Conventions

- Routes live in `src/pages/` and register in `src/App.tsx`; `@/` aliases `src/`.
- Components live in `src/components/`; hooks in `src/hooks/`.
- Query filters use `src/lib/query-state.ts`; preserve URLs like `#/jobs?companies=Ashby&remote=true`.
- `src/data/DataProvider.tsx` loads jobs, watchlists, companies, and ATS at startup and refreshes jobs as collection progress events report persisted rows; routes read through `JobsGate` / `JobsAndWatchlistsGate` / `ManifestGate`.
- Tauri commands live in `src-tauri/src/lib.rs`; keep the surface limited to known datasets and validated actions.
- Desktop runtime reads SQLite only (`./data/openats.db`). Parquet exports live under `./data/parquet` and logs under `./logs`. First-run seeding imports bundled `data/companies.parquet` and `data/watchlists/*.parquet`, derives `ats` rows, and records `seed_version` in `app_meta`. When jobs are empty, nav routes render the `StartCollectionPage` collection prompt; the Data page loads with no jobs and jobs come from local collection. The pipeline flushes each completed company batch to SQLite, supports pause/resume, and emits persisted-row progress so data and loading bars update during collection. The Data page collection controls queue company/watchlist/all-company jobs and run them one at a time, fetching one company at a time in random ATS group order rotated linearly, reject duplicate running or queued targets, and provide searchable company and watchlist pickers.
- Remote URLs in `crates/openapply-core/src/datasets.rs` are legacy helpers; desktop initialization uses bundled `data/`.
- `crates/openats-core` owns the collector pipeline: models, normalization, SQLite schema/views, parquet I/O, collectors, discovery, validation, pipeline.
- Static build: `.env.github-pages` sets `VITE_DATA_SOURCE=parquet`; `src/lib/parquet-web.ts` loads `jobs_recent.parquet` (24h), companies, and watchlists; ATS rows derive from companies; Tauri/SQLite controls are hidden. GitHub Pages mode also generates the PWA manifest/service worker; desktop and native builds must not register one.
- Android mobile uses the same Tauri backend/SQLite path. Desktop-only plugins and exit handling stay under `#[cfg(desktop)]`; `DataProvider` pauses running collection jobs for background/foreground transitions in the Android WebView. Native iOS is deferred.
- Mobile UI uses `dvh`, safe-area padding, bottom-sheet dialogs at phone widths, and 44px coarse-pointer targets. Check `max-sm`, `sm`, `md`, and hover-only controls when adding UI.
- External links go through `src/lib/external-links.ts`; native targets open only `http`/`https` via `open_external`, static web opens a browser tab.
- Saved jobs, applied jobs, and custom watchlists stay in browser local storage.
- Tests live in `test/` under jsdom; wrap route-dependent components in `MemoryRouter`.

## External References

| Need                       | File                          |
| -------------------------- | ----------------------------- |
| Architecture and data flow | `README.md`                   |
| Task definitions           | `Taskfile.yml`                |
| Pages deployment           | `.github/workflows/pages.yml` |

Source parquet data is published by `sudo-adduser-jordan/openats` on GitHub.

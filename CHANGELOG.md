# Changelog

All notable changes to OpenApply are documented in this file. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and versions follow [Semantic Versioning](https://semver.org/).

## [0.2.0] - 2026-12-27

### Added

- Tauri 2 desktop application with React, TypeScript, and a Rust workspace.
- Local SQLite primary database seeded from bundled companies and watchlists.
- Local openats collector pipeline with SQLite persistence, validation, discovery, and parquet import/export.
- Live collection progress, pause/resume, and per-job collection controls.
- Queued collection targets that run one at a time, fetch one company at a time in rotated ATS group order, and reject duplicate running or queued targets.
- Searchable company and watchlist pickers for collection.
- Android mobile support sharing the Tauri backend and SQLite database, with collection pause/resume across background and foreground transitions.
- Static GitHub Pages/PWA build that loads recent jobs, companies, and watchlists directly from parquet in the browser.
- Chromium/CDP browser transport for collectors that require JavaScript rendering or WAF handling.
- Structured wide-event logging.
- Windows NSIS installer release workflow with checksum generation.
- Taskfile automation, Dockerfile, and ESLint configuration.
- Runtime data and logs stored locally under `./data` and `./logs`.

### Changed

- Modernized overlays and dialogs with improved form accessibility.
- Mobile UI now uses dynamic viewport height, safe-area padding, bottom-sheet dialogs, and larger touch targets.
- Job location links now apply the matching location filter.
- Synchronized theme handling and guarded IME Enter input.
- Aligned collectors with the ats-scrapers reference, completed schema fields, and refreshed the company directory.
- Updated collection labels and controls, including removal of the separate discover flow.

### Fixed

- Hardened Tauri collection lifecycle, command validation, and external link handling.
- Fixed job page navigation loops and improved job loading performance.
- Fixed data manifest counts, empty manifest sections, and the 24h statistic on the static site.
- Fixed collection prompt and database initialization behavior when no jobs exist.
- Fixed header border and collection status column spacing.

### Removed

- Job row company checkboxes.
- Landing page pills, header, footer, and the discover button.

## [0.1.0] - 2026-07-18

### Added

- Initial Next.js job board prototype.

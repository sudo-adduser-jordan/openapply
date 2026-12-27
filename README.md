# OpenApply

Job board viewer built with Tauri 2, Rust, React, and TypeScript. Native desktop and Android builds use the local openats SQLite database as their primary data store. A static GitHub Pages build reads the public parquet datasets directly in the browser and installs as a PWA.

## Targets

| Target       | Runtime        | Data                      | Notes                                                                       |
| ------------ | -------------- | ------------------------- | --------------------------------------------------------------------------- |
| Desktop      | Tauri + Rust   | SQLite + local collection | Full feature set                                                            |
| Android      | Tauri + Rust   | SQLite + local collection | Collection pauses while the app is backgrounded and resumes when it returns |
| Web / PWA    | Browser + WASM | Remote parquet            | Recent jobs only; no collection; saved data stays on the device             |
| iOS (native) | Deferred       | —                         | Requires macOS/Xcode and Apple signing; not currently built                 |

## Architecture

- **Frontend:** React 19, TypeScript, Vite, React Router, Tailwind CSS v4.
- **Rust workspace:** `crates/openapply-core` handles parquet parsing and remote parquet helpers. `crates/openats-core` is the Rust port of the Python `openats` collector pipeline: models, normalization, SQLite storage, parquet import/export, collectors, discovery, validation, and pipeline orchestration. `src-tauri` exposes Tauri commands and browser launching.
- **Desktop data:** `openats.db` under `./data` is the primary database, parquet exports go to `./data/parquet`, and structured logs go to `./logs`. First-run initialization imports bundled `data/companies.parquet` and `data/watchlists/*.parquet` into SQLite and derives the `ats` table from the loaded companies, with no remote database dependency. After initialization, `load_jobs`, `load_watchlists`, `load_companies`, and `load_ats` read only SQLite. Jobs are populated by local collection runs from the Data page; until jobs exist, nav routes show a start-collection prompt. Collection persists each completed company batch to SQLite and refreshes the UI as rows arrive, with a live progress bar, status counts, and pause/resume controls. Collection jobs from the Data page are queued and run one at a time, rotate through randomly ordered ATS groups while fetching one company at a time, reject duplicate running or queued targets, and support searchable company and watchlist selection.
- **Static/PWA data:** `npm run build:pages` builds the GitHub Pages variant with `VITE_DATA_SOURCE=parquet` and a service worker only in that build. It skips SQLite/Tauri commands and loads `jobs_recent.parquet`, companies, and watchlists in the browser with `parquet-wasm` and `apache-arrow`; ATS rows are derived from the company data. The app shell, WASM, fonts, and icons are precached; remote parquet responses use network-first caching with cached fallback.
- **Mobile runtime:** Android builds share the Tauri backend and SQLite database. The webview pauses active collection jobs via `openats_pause_for_background` when the document becomes hidden and resumes only those jobs via `openats_resume_from_background` when it becomes visible. Desktop-only plugins and shutdown handling are gated with `#[cfg(desktop)]`.
- **Local state:** saved jobs, applied jobs, and custom watchlists remain in webview local storage. Uses lifecycle pause/resume only while the app is in the foreground on Android; there are no background collection services yet.

## Development

Prerequisites:

- Node.js and npm
- Rust and Cargo
- Tauri 2 platform dependencies; on Linux this includes WebKitGTK 4.1 (`webkit2gtk-4.1`, `javascriptcoregtk-4.1`, and related GTK development packages)

```sh
npm install
npm run tauri dev
```

The frontend can also be built and tested without launching the desktop shell. Desktop data and external links require the Tauri runtime. The static GitHub Pages/PWA build loads parquet directly:

```sh
npm run build
npm run build:pages
npm test
npm run lint
npm run typecheck
```

### Desktop release

Pushing a `v*` tag runs `.github/workflows/release.yml` on `windows-latest`, builds the NSIS installer with `--bundles nsis`, and attaches `OpenApply_<version>_x64-setup.exe` plus `SHA256SUMS.txt` to the GitHub Release. The workflow can also be run manually to produce a downloadable workflow artifact without publishing a release.

Record user-facing changes in [CHANGELOG.md](CHANGELOG.md). Before tagging, keep the version in `package.json`, `src-tauri/tauri.conf.json`, and `src-tauri/Cargo.toml` in sync:

```sh
git tag v0.2.0
git push origin v0.2.0
```

On a Windows machine, build the same installer locally with `task build-windows`. The installer is unsigned, so Windows SmartScreen may warn on first run.

### Android

Android requires JDK 17+, Android Studio/SDK, and the NDK. Set `ANDROID_HOME` (or `ANDROID_SDK_ROOT`) before running:

```sh
task mobile-android-init
task mobile-android-dev
task mobile-android-build
```

The generated host project lives under `src-tauri/gen/android`; source/config files are tracked while build outputs, local SDK paths, and signing material are ignored. A local Android diagnostic build requires the Android SDK; run `task mobile-android-dev` on a machine with the SDK and an emulator or device before publishing.

### PWA

```sh
task build-pwa
npx vite preview --mode github-pages
```

The service worker and manifest are generated only for the GitHub Pages mode, never for Tauri or desktop builds. PWA mode is read-only recent-job data: no SQLite, no collector, and no cross-device sync. Saved jobs, applications, watchlists, and theme stay local to the browser/device. The Data page labels this reduced scope.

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

Useful Taskfile entry points: `task dev`, `task build`, `task build-pwa`, `task mobile-android-dev`, `task test`, `task test-rust`, and `task check`.

## Project layout

```
crates/openapply-core/   Rust data fetching, parquet parsing, models, cache
crates/openats-core/     Rust port of openats collectors, SQLite store, pipeline, discovery
src-tauri/               Tauri application, capabilities, icons, Android config
  capabilities/          Desktop and Android permission sets
  tauri.android.conf.json Android-specific bundle settings
src/                     React frontend
  components/            Shared UI
  data/                  Startup data provider and mobile lifecycle refresh
  lib/                   Backend bridge, external links, query state
  pages/                 Route components
  utils/                 Formatting, filtering, manifest calculations
test/                    Vitest tests
.github/workflows/       GitHub Pages PWA deployment
v1/                      Previous Next.js implementation
```

## Mobile UI notes

Shared layout uses dynamic viewport units (`dvh`), safe-area padding for notches/home indicators, bottom-sheet dialogs on phone widths, measured sticky-header offsets, and 44px minimum touch targets on coarse pointers. Hover-only watchlist controls are always visible on touch and still reveal on hover/focus on desktop.

## External links

Job and apply links open in the system browser through the `open_external` command. The command only accepts `http` and `https` URLs.

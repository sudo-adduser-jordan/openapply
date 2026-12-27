# OpenApply

![Tauri](https://img.shields.io/badge/Tauri-2-24C8DB?logo=tauri&logoColor=white)
![Rust](https://img.shields.io/badge/Rust-stable-000000?logo=rust&logoColor=white)
![React](https://img.shields.io/badge/React-19-61DAFB?logo=react&logoColor=black)
![TypeScript](https://img.shields.io/badge/TypeScript-6-3178C6?logo=typescript&logoColor=white)
![Version](https://img.shields.io/badge/version-0.2.0-blue)

[![Deploy GitHub Pages](https://github.com/sudo-adduser-jordan/openapply/actions/workflows/pages.yml/badge.svg)](https://github.com/sudo-adduser-jordan/openapply/actions/workflows/pages.yml)
[![Desktop Release](https://github.com/sudo-adduser-jordan/openapply/actions/workflows/release.yml/badge.svg)](https://github.com/sudo-adduser-jordan/openapply/actions/workflows/release.yml)

Job board viewer built with Tauri 2, Rust, React, and TypeScript. Native desktop and Android builds use the local openats SQLite database as their primary data store. A static GitHub Pages build reads the public parquet datasets directly in the browser and installs as a PWA.

## Supported Platforms

| Target       | Runtime        | Data                      | Notes                                                                       |
| ------------ | -------------- | ------------------------- | --------------------------------------------------------------------------- |
| Desktop      | Tauri + Rust   | SQLite + local collection | Full feature set                                                            |
| Android      | Tauri + Rust   | SQLite + local collection | Collection pauses while the app is backgrounded and resumes when it returns |
| Web / PWA    | Browser + WASM | Remote parquet            | Recent jobs only; no collection; saved data stays on the device             |
| iOS (native) | Deferred       | —                         | Requires macOS/Xcode and Apple signing; not currently built                 |

## Install

### Windows

```sh
task mobile-android-init
task mobile-android-dev
task mobile-android-build
```

### Mac

```sh
task mobile-android-init
task mobile-android-dev
task mobile-android-build
```

### Android

```sh
task mobile-android-init
task mobile-android-dev
task mobile-android-build
```

### PWA

```sh
task mobile-android-init
task mobile-android-dev
task mobile-android-build
```

## Supported ATS

| ATS                   | Identifier           |
| --------------------- | -------------------- |
| Amazon                | `amazon`             |
| Apple                 | `apple`              |
| Arbetsförmedlingen    | `arbetsformedlingen` |
| Ashby                 | `ashby`              |
| Avature               | `avature`            |
| BambooHR              | `bamboohr`           |
| Breezy                | `breezy`             |
| Built In              | `builtin`            |
| Bundesagentur         | `bundesagentur`      |
| Comeet                | `comeet`             |
| Cornerstone           | `cornerstone`        |
| Eightfold             | `eightfold`          |
| EURES                 | `eures`              |
| Gem                   | `gem`                |
| GetOnBoard            | `getonbrd`           |
| Google                | `google`             |
| Greenhouse            | `greenhouse`         |
| HiringThing           | `hiringthing`        |
| Homerun               | `homerun`            |
| iCIMS                 | `icims`              |
| InfoJobs ES           | `infojobs_es`        |
| JazzHR                | `jazzhr`             |
| Jobs.cz               | `jobs_cz`            |
| Jobsch                | `jobsch`             |
| Jobscore              | `jobscore`           |
| Join.com              | `join_com`           |
| Lever                 | `lever`              |
| Manfred               | `manfred`            |
| Mercor                | `mercor`             |
| Meta                  | `meta`               |
| Oracle                | `oracle`             |
| Paylocity             | `paylocity`          |
| Personio              | `personio`           |
| Phenom                | `phenom`             |
| Pinpoint              | `pinpoint`           |
| Programathor          | `programathor`       |
| Recruitee             | `recruitee`          |
| Recruiterbox          | `recruiterbox`       |
| Recruiterflow         | `recruiterflow`      |
| RemoteOK              | `remoteok`           |
| Rippling              | `rippling`           |
| SmartRecruiters       | `smartrecruiters`    |
| SuccessFactors        | `successfactors`     |
| Taleo                 | `taleo`              |
| Teamtailor            | `teamtailor`         |
| Tesla                 | `tesla`              |
| The Hub               | `thehub`             |
| TikTok                | `tiktok`             |
| Uber                  | `uber`               |
| USAJOBS               | `usajobs`            |
| Wanted                | `wanted`             |
| We Work Remotely      | `weworkremotely`     |
| Welcome to the Jungle | `welcometothejungle` |
| Wellfound             | `wellfound`          |
| Workable              | `workable`           |
| Workday               | `workday`            |
| Y Combinator          | `ycombinator`        |

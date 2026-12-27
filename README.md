# OpenApply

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


### Collectors

| Target       | Runtime        | Data                      | Notes                                                                       |
| ------------ | -------------- | ------------------------- | --------------------------------------------------------------------------- |
| Desktop      | Tauri + Rust   | SQLite + local collection | Full feature set                                                            |
| Android      | Tauri + Rust   | SQLite + local collection | Collection pauses while the app is backgrounded and resumes when it returns |
| Web / PWA    | Browser + WASM | Remote parquet            | Recent jobs only; no collection; saved data stays on the device             |
| iOS (native) | Deferred       | —                         | Requires macOS/Xcode and Apple signing; not currently built                 |




# Display Switch in Rust

A rewrite of the C# tray app in the repository root, meant to behave the same for its users: Windows HDR on while a
game from the list runs, a competitive resolution and an SDR brightness per game, the flyout the tray icon opens, and
updates from this project's GitHub releases. It uses the standard library and the `windows` crate, nothing else.
`CONTRACT.md` is the interface between the engine and the flyout; `DECISIONS.md` records why things are as they are.

## Build and test

```
cargo build --release                 # target\release\HdrSwitch.exe (on Windows)
cargo test                            # the checks; they run on Linux and macOS too, with stand-ins for Windows
cargo fmt --check
cargo clippy --all-targets -- -D warnings
cargo clippy --target x86_64-pc-windows-msvc --all-targets -- -D warnings
sh tests/audit-checks.sh ..           # which C# checks have a Rust test of the same name
```

A release build takes its version from the `HDRSWITCH_VERSION` environment variable (`build.rs`); a build without
one is 0.0.0 and never looks for updates. The end-to-end scripts in `tests/e2e` run the built exe on Windows.

## Layout

| Module | What it does |
| --- | --- |
| `main.rs` | Start (one copy at a time), exit, the last-chance path on a panic |
| `engine.rs`, `engine/` | The app's state and every decision: following games, HDR, the wait, pause (`engine.rs`), the resolution (`modes.rs`), the brightness (`bright.rs`), updates (`update.rs`) |
| `tray.rs` | The icon, its notifications, the UI thread's one message loop and its timers |
| `contract.rs` | The snapshot the flyout reads and the commands it sends |
| `ui/` | The flyout: plain logic (`flyout.rs`, `layout.rs`, `live.rs`, `games.rs`, …) checked everywhere; the window, drawing and screen reader (`window.rs`, `paint.rs`, `access.rs`) on Windows only |
| `hdr.rs`, `resolution.rs`, `nvidia.rs`, `brightness.rs` | The displays: HDR, modes, NVIDIA's scaling, SDR brightness |
| `scan.rs`, `discover.rs`, `steam.rs`, `recording.rs` | Finding games: the running processes, installed games, Steam's Play, recorders |
| `games.rs`, `data.rs`, `switchlog.rs`, `guard.rs` | The files and settings: games.txt, the data folder and registry, display.log, error.log |
| `updater.rs` | Updates: the release, its signature and checksum, the swap |
| `prop.rs`, `testkit.rs`, `clock.rs` | Property checks, a temporary folder per check, the time as the logs write it |

## HDRSWITCH_DATA: test runs

With `HDRSWITCH_DATA` set to a folder, the app is in a test run. It keeps its files there instead of
`%AppData%\HdrSwitch`, and uses registry names of its own (`HDR Switch Test`), so the real settings are never
touched. Only a test run:

- reads `displays.fake` in that folder as its displays, when the file is there (`hdr.rs`, `resolution.rs`);
- answers the `HdrSwitch.TestCommand`, `HdrSwitch.TestToggle`, `HdrSwitch.TestSync` and `HdrSwitch.TestPanic`
  window messages;
- writes what the flyout shows to `flyout.trace`, and opens nothing it is asked to open;
- looks for updates only at the local address that `update.url` in that folder names (`http://127.0.0.1:port/`);
- accepts `--flyout-sample` and `--bench-scan`.

Without `HDRSWITCH_DATA`, all of these do nothing.

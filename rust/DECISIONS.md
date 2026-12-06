# Decisions: the Rust rewrite

Every entry below was **decided by Claude, to be reviewed** unless it says otherwise. A new dependency, and anything
that touches releases or signing, is not decided here: those wait for the owner.

| # | Decision | Why | Status |
| --- | --- | --- | --- |
| D-001 | The only dependency is the `windows` crate (no `windows-sys` beside it). | Named in the launch brief. One binding crate instead of two keeps a single set of types. | Approved by the owner in the launch brief |
| D-002 | Work is cut into a skeleton slice, then three tracks side by side: **engine** (core switch, Steam, discovery, recording, resolution, NVIDIA and brightness), **UI** (the flyout) and **updater**; then a join slice and the benchmark. | The tracks touch different files and meet at one contract (`rust/CONTRACT.md`): the state the flyout reads and the commands it sends. | Decided by Claude, to be reviewed |
| D-003 | Branches are `claude/rust-sN-…` (engine), `claude/rust-uN-…` (UI), `claude/rust-upd-…` (updater). Every pull request ends up in `rust`; a slice that waits on an unmerged one is stacked on it and re-pointed after the merge. | The owner's git flow, with the skill's stacked rule. | Decided by Claude, to be reviewed |
| D-004 | `rust.yml` runs on pushes to `rust`, on pull requests into `rust`, **and on pull requests into a `claude/rust-*` branch**. | The brief says "only on the `rust` branch and pull requests into it", but a stacked pull request targets the slice below it and would get no Windows build or test at all. It still never runs for `main` or the C# branches. | Decided by Claude, to be reviewed |
| D-005 | Plain logic (parsing, plans, verdicts, log lines, springs, rolling text, colours) compiles on every platform; everything that calls Windows sits behind `#[cfg(windows)]`, with the `windows` crate a Windows-only dependency. | The ports of `tests/*.cs` then run with `cargo test` on Linux as well as on the Windows runner, so every agent can run them before anything is pushed. It costs a few `cfg` lines and no abstraction. | Decided by Claude, to be reviewed |
| D-006 | `HDRSWITCH_DATA` moves the data folder, **and** while it is set the app keeps its registry settings under `HKCU\Software\HDR Switch Test` and its startup entry under the value `HDR Switch Test`. | The C# app keeps `SdrDelay` and the other switches in `HKCU\Software\HDR Switch` and the startup entry in the `Run` key. Without this a test run would change the owner's real settings, which are off limits. | Decided by Claude, to be reviewed |
| D-007 | The version is the `HDRSWITCH_VERSION` environment variable at build time (`1.2.3`), `0.0.0` without it, as `build.cmd`'s argument is today. | Same rule as the C# build: the tag is the version. | Decided by Claude, to be reviewed |
| D-008 | Until the flyout lands, a right click on the tray icon shows a one-item menu, **Exit**. The join slice removes it. | The skeleton needs a way out before the flyout exists. | Decided by Claude, to be reviewed |
| D-009 | Each slice is tested on the `windows-latest` runner by scripts in `rust/tests/e2e/`, written by the orchestrator, that drive the built exe and, where the C# app does the same thing, run the C# build (`build.cmd`, unchanged) through the same steps and compare the files and log lines. | No Windows machine is at hand, and the C# app is the reference. Runners have no HDR display, so real switching stays "not verified" until the owner tries it. | Decided by Claude, to be reviewed |

## Open, for the owner

Nothing yet.

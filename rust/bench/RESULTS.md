# Display Switch: the C# build and the Rust build, measured side by side

Written by `rust/bench/compare.ps1`. Both release builds ran on the same machine, one at a time, 3 time(s) each; the table shows the median, and every run is listed below it.

- Machine: AMD EPYC 9V74 80-Core Processor, 4 logical processors, 16 GB RAM (a GitHub Actions windows-latest runner: a shared virtual machine with no HDR display and no game)
- Windows: Microsoft Windows Server 2025 Datacenter 10.0.26100 (build 26100)
- Rust build: commit `6acfbcdb43e8435ce320c438caf2c098c36f0569`, rustc 1.100.1 (20ddd0171 2026-11-25)
- C# build: the C# sources as of commit `37cee6a5c988810928ad37e6537822ccda768e39`, built by `build.cmd` (.NET Framework 4.8)
- Idle windows: 600 s each; memory, handles and threads read 300 s in; 136 processes running on the machine

| Measure | C# | Rust | Unit | Rust compared with C# |
| --- | ---: | ---: | --- | --- |
| Size of HdrSwitch.exe | 305,152 | 1,950,208 | bytes | **worse**, 6.4x |
| Start-up (process start to tray icon registered) | 97.7 | 25.7 | ms | better, 3.8x |
| Private bytes, idle, no game (250 ms look) | 23.7 | 2.82 | MB | better, 8.4x |
| Working set, idle, no game (250 ms look) | 6.73 | 2.93 | MB | better, 2.3x |
| Handles, idle, no game (250 ms look) | 293.0 | 183.0 |  | better, 1.6x |
| Threads, idle, no game (250 ms look) | 8.00 | 6.00 |  | better, 1.3x |
| CPU, idle, no game (250 ms look) | 0.47 | 0.46 | % of one core | about the same (within 5 %) |
| CPU time, idle, no game (250 ms look) | 2,844 | 2,781 | ms per 600 s | about the same (within 5 %) |
| Detection (game start to HDR call), median of starts | 107.9 | 152.2 | ms | **worse**, 1.4x |
| Private bytes, with a game running (1 s look) | 25.0 | 2.72 | MB | better, 9.2x |
| Working set, with a game running (1 s look) | 15.1 | 3.64 | MB | better, 4.1x |
| Handles, with a game running (1 s look) | 315.0 | 185.0 |  | better, 1.7x |
| Threads, with a game running (1 s look) | 8.00 | 3.00 |  | better, 2.7x |
| CPU, with a game running (1 s look) | 0.13 | 0.14 | % of one core | **worse**, 1.1x |
| CPU time, with a game running (1 s look) | 765.6 | 859.4 | ms per 600 s | **worse**, 1.1x |
| One look at the process list (mean of 10,000) | 273.6 | 271.0 | µs | about the same (within 5 %) |

## Every run

| Measure | C# runs | Rust runs | Unit |
| --- | --- | --- | --- |
| Size of HdrSwitch.exe | 305,152 | 1,950,208 | bytes |
| Start-up (process start to tray icon registered) | 270.9 / 97.7 / 93.9 | 33.0 / 24.9 / 25.7 | ms |
| Private bytes, idle, no game (250 ms look) | 23.6 / 23.7 / 23.7 | 2.82 / 2.83 / 2.80 | MB |
| Working set, idle, no game (250 ms look) | 6.73 / 6.75 / 4.80 | 2.93 / 2.88 / 2.94 | MB |
| Handles, idle, no game (250 ms look) | 298.0 / 293.0 / 293.0 | 183.0 / 183.0 / 183.0 |  |
| Threads, idle, no game (250 ms look) | 8.00 / 9.00 / 8.00 | 6.00 / 6.00 / 6.00 |  |
| CPU, idle, no game (250 ms look) | 0.54 / 0.47 / 0.45 | 0.46 / 0.44 / 0.49 | % of one core |
| CPU time, idle, no game (250 ms look) | 3,219 / 2,844 / 2,688 | 2,781 / 2,656 / 2,922 | ms per 600 s |
| Detection (game start to HDR call), median of starts | 107.9 / 201.4 / 54.9 | 109.6 / 152.2 / 170.8 | ms |
| Private bytes, with a game running (1 s look) | 25.0 / 25.0 / 25.1 | 2.72 / 2.73 / 2.71 | MB |
| Working set, with a game running (1 s look) | 15.1 / 15.1 / 15.0 | 3.66 / 3.64 / 3.64 | MB |
| Handles, with a game running (1 s look) | 315.0 / 317.0 / 315.0 | 185.0 / 185.0 / 185.0 |  |
| Threads, with a game running (1 s look) | 8.00 / 8.00 / 8.00 | 3.00 / 3.00 / 3.00 |  |
| CPU, with a game running (1 s look) | 0.13 / 0.10 / 0.14 | 0.11 / 0.14 / 0.16 | % of one core |
| CPU time, with a game running (1 s look) | 765.6 / 609.4 / 859.4 | 640.6 / 859.4 / 937.5 | ms per 600 s |
| One look at the process list (mean of 10,000) | 262.6 / 273.6 / 283.5 | 260.2 / 271.0 / 278.4 | µs |

## The Rust build made for size (`opt-level = "z"`), for comparison

- Size: 1,346,560 bytes (the normal Rust build: 1,950,208; C#: 305,152).
- Start-up, median of 5: 22.7 ms.
- One look at the process list: 283.15 µs.

## How each figure is taken

- **Size**: the release exe on disk.
- **Start-up**: from the process's start time to the timestamp of its `start` line in `display.log`, which both builds write once the tray icon is registered. The file cache is warm (the exe was just built), so this is a warm start.
- **CPU**: the process's own processor time over the window, as a share of one core. Windows counts it in steps of 15.6 ms.
- **One look at the process list**: the Rust build's `--bench-scan`; for the C# build, its own `Proc.Snapshot(list)` called 10,000 times from compiled code after loading the unchanged exe as a library.
- **Detection**: from the stand-in game's process start time to the build's `hdr-on` line. With no HDR display that line says the switch was skipped; it is written at the moment the HDR call would be made.

## Detection, measured again with 120 starts per build

The table above has 15 game starts per build, and each one lands anywhere in the 250 ms between two looks, so 15 cannot tell 108 ms from 152 ms. `compare.ps1 -DetectOnly 120` (same runner type, commit `0c0bc9c` plus this script) took 120 starts per build in two rounds of 60:

| | C# | Rust |
| --- | ---: | ---: |
| Game start to the HDR call, mean of 120 | 129.5 ms | 138.6 ms |
| ... medians of the two rounds | 108.5 / 122.9 ms | 137.6 / 154.2 ms |
| The game's age when the look found it (the app's own `ageMs`), mean | 115.4 ms | 134.0 ms |
| From finding it to the HDR call, median | 2 ms | 2 ms |

The standard error of each mean is about 9 ms (12 ms for their difference), so the 9 ms between the two builds is inside chance (a look every 250 ms gives 125 ms on average whatever the build). Once a game is found, both builds reach the HDR call in about 2 ms. **Detection is a tie**; the look interval decides it, not the language.

## Where the Rust build loses, and why

- **Size of the exe: 1.95 MB against 305 KB (6.4 times larger).** A real loss, and it stays. The C# exe holds only its own compiled code: the .NET Framework that runs it, with WinForms, GDI+, JSON, HTTP and RSA, is part of Windows. The Rust exe carries everything it uses: its standard library, the flyout drawn by hand on Direct2D and DirectWrite, the hand-written JSON reader and update checks, and every generic function compiled for each type it is used with. Built for size instead of speed it is 1.35 MB (still 4.4 times larger) and no slower to start or to look at the process list, so that setting is worth taking if size matters; it will not get near the C# figure.
- **CPU with a game running: 0.14 % against 0.13 % of one core.** Not a real difference. Windows counts processor time in steps of 15.6 ms; over the 600 s window the medians are six such steps apart (859 ms against 766 ms), and the three runs of each build overlap (Rust 641 to 938 ms, C# 609 to 859 ms). Both builds do the same thing once a second, one look at the process list, which costs the same in both (271 µs against 274 µs).
- **Detection: 152 ms against 108 ms in the table.** Chance, as the section above shows.

## What was not measured

- A cold start (nothing in the file cache): the figures are warm starts. The first C# start of the run took 271 ms against 94 to 98 ms for the later ones; the Rust build's first took 33 ms.
- Memory after the flyout has been opened: neither build's flyout was opened during these windows. In the end-to-end run the Rust build had 9.6 MB of private bytes with the flyout opened and hidden again; the C# figure for the same state was not taken.
- Anything on a PC with an HDR display, an NVIDIA card or a real game: the runner has none, so no real switch happens in either build.


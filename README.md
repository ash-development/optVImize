# optVImize

A small Windows app that reads your PC and your game captures, then tells you in plain language what is
holding performance back and how to fix it. Built with Tauri (Rust + plain HTML).

## What it checks (v0.1)

| Area | Checks |
|---|---|
| Memory | Running speed vs rated speed (the "XMP/DOCP/EXPO is off" problem), mixed kits, single channel, odd stick counts |
| BIOS-level | Resizable BAR on or off (read from CapFrameX capture info) |
| Windows | Power plan, Game Mode, presentation mode (composed vs direct) |
| Captures | CapFrameX JSON: average fps, 1% / 0.1% lows, share of long frames, CPU/GPU load, VRAM use, GPU power/temperature, and a CPU-bound / GPU-bound / both / neither verdict |
| Games | Per-game advice from the verdict, using game profiles (VODKA included) |

Every finding is labelled **measured** (read from your PC), **likely** (well-established advice, effect varies)
or **check** (worth testing, can't be known from here).

## Trust and privacy

- Read-only by default. It collects only what is listed above.
- The app's own code makes no network requests (no telemetry, no update checks, nothing is uploaded). Tauri's dependency
  tree does contain HTTP libraries used by its tooling; this app never calls them, but that is worth verifying with a
  firewall rule or network monitor before you trust it with anything sensitive.
- The hardware query is a fixed, built-in read-only PowerShell/CIM command; no user input is ever put in it.
- "Copy report" leaves out your PC name and user name.
- Changes to a game's settings happen only when you press **Apply**. It refuses while the game is running,
  only edits files that a game profile points at, changes a single line, and makes a one-time backup
  (`settings.ini.optvimize.bak`) first. **Restore original settings** puts the backup back.
- It only offers Apply for values the profile marks as `verified`; anything else is a suggestion you make yourself.

## Run it

```
cd src-tauri
cargo run --release              # the app
.\target\debug\optvimize.exe --scan   # debug build: prints the scan as JSON, for testing
```

## Adding a game

Create `profiles/<game>.json` (see `profiles/vodka.json`) and add it to `PROFILES` in `src-tauri/src/game.rs`.

- `settings_files`: where the settings live (`%APPDATA%`, `%LOCALAPPDATA%`, `%USERPROFILE%` and one `*` folder are supported).
- `knobs`: each setting, what it costs (`gpu`, `cpu`, `vram`), its `levels` ordered from most to least expensive,
  and which of those values are `verified` as accepted by the game.

The rules engine is game-agnostic: if the capture says GPU-bound it steps down `gpu` knobs one level, if CPU-bound it
steps down `cpu` knobs, and so on.

## Ideas for next versions

- BIOS and driver facts read directly (ReBAR, Above 4G, XMP state) without needing a capture
- Built-in memory stability check and a one-click before/after capture comparison
- AMD and Intel GPU sensor support in the capture parser (NVIDIA sensors are used today)
- More game profiles, and a community profile folder loaded at startup
- Monitor and VRR detection, frame-cap advice

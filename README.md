# gi-dlss

NVIDIA DLSS for Genshin Impact (PC, D3D11): DLSS Super Resolution / DLAA in place of the game's FSR 2, and DLSS
Frame Generation through Streamline on a D3D12 presenter. Written in Rust; works on the graphics command stream and
does not patch game code.

> [!NOTE]
> This mod was created by and is maintained by Claude Code.

## Requirements

- An NVIDIA RTX GPU and a current driver; frame generation needs RTX 40/50 and Hardware-accelerated GPU scheduling.
- Anti-Aliasing = **FSR 2**, which gi-dlss replaces. With DLSS on it sets this itself the first time you open
  Settings > Graphics and hides the Anti-Aliasing row; turning DLSS off puts your previous Anti-Aliasing back
  at the next Graphics visit. A Graphics Quality preset picked while DLSS is on shows as Custom (AA stays FSR 2). The Render
  Resolution row follows the DLSS mode (1.0 = DLAA).
- Nothing else: `gi_dlss.dll` installs as the game's `Astrolabe.dll` proxy, or `gi_dlss_loader.dll` injects it.

## Build

```powershell
scripts\fetch_sdks.ps1        # DLSS SDK 310.9.16 + Streamline 2.14.16 into third_party\ (not redistributed here)
cargo build --release         # needs the Windows SDK (fxc) and MSVC
scripts\deploy.ps1            # assembles dist\
```

`dist\` then holds `gi_dlss_loader.dll`, `gi_dlss.dll`, `ngx\`, `streamline\` and `licenses\`. `config\versions.toml`
is built into `gi_dlss.dll` (see Game updates).

### Building a release

```powershell
dist\build.bat                # or dist/build.sh from Git Bash on Windows
```

Both run `cargo build --release --locked` into `target\dist\` (with paths under your user profile remapped, so the
binaries never carry your username), need `third_party\` from `fetch_sdks.ps1` and `scripts/linux/install.sh`,
and write to `dist\`: `gidlss-<version>.zip` (the release asset), `gidlss-<version>-symbols.zip` (`gi_dlss.pdb`,
`gidlss_installer.pdb`) and `SHA256SUMS.txt`. `<version>` is the workspace version in `Cargo.toml`; no git hash is
appended, so tag the release commit `v<version>`. The zip holds exactly `gidlss-installer.exe`, `Astrolabe.dll`
(`gi_dlss.dll` renamed), `ngx\`, `streamline\`, `licenses\` and `install.sh` (mode 0755); `dist\release\` is the same
content unpacked, rebuilt on every run. Everything else in `dist\` is gitignored.

## Install

Installed as the proxy, gi-dlss keeps nothing of its own in the game folder except `Astrolabe.dll` (injection also
uses `<game dir>\gi-dlss\`, see below):

- `%LOCALAPPDATA%\Genshin Impact\gidlss\` (`%LOCALAPPDATA%` is usually `C:\Users\<you>\AppData\Local`) is the data
  folder: `ngx\`, `streamline\`, `licenses\` and `logs\`.
- `%APPDATA%\Genshin Impact\gidlss\config.toml` holds the settings (see Configuration).

Both are the same for either install method. `logs\gi_dlss.log` in the data folder names the install method
(`mode proxy` or `mode injected`), the data folder (`data in`), the settings file (`config:`) and reports whether DLSS
is running.

### From a release

1. Download `gidlss-<version>.zip` from the GitHub releases page and extract it anywhere, keeping the files together.
2. With the game closed, run `gidlss-installer.exe` (it asks for administrator rights). It finds the game through
   HoYoPlay, the older launcher, Collapse Launcher or the default install folders, or asks for the folder holding
   `GenshinImpact.exe` / `YuanShen.exe`, then offers Install and Uninstall.
3. Install puts gi-dlss in `GenshinImpact_Data\Plugins\Astrolabe.dll` (the original becomes `Astrolabe.dll.orig`),
   copies `ngx\`, `streamline\` and `licenses\` to the data folder and creates the settings folder. A `gi_dlss.toml`
   from an older `<game dir>\gi-dlss\` moves to `config.toml`, and that folder's old runtime files are removed (its
   `logs\` stay). **Run it again after every game update or launcher file verification.**
4. Uninstall restores the original `Astrolabe.dll` and removes the NVIDIA files; settings and logs stay. If the
   original's backup is gone, it still removes gi-dlss, and the game files need a repair in the launcher.

On Linux (Wine or Proton), run `bash install.sh` from the extracted zip instead (`--help` lists its options); see
Linux below.

For scripts: `gidlss-installer.exe --quiet --install` (or `--uninstall`), optionally with `--game "<game dir>"`, shows
no dialogs, exits 0 when done, 1 on failure or an uninstall that found no backup, 2 on bad arguments or cancel, and logs to
`%LOCALAPPDATA%\Genshin Impact\gidlss\logs\installer.log`. The release zip has no `gi_dlss_loader.dll`: injection
(below) needs a build from source.

### Linux (Wine or Proton)

The same proxy runs in the game's Wine or Proton prefix; `install.sh` from the release zip finds the game and the
prefix (Anime Game Launcher, Steam shortcuts, Heroic, Lutris) and puts the data and settings folders in the prefix's
`drive_c/users/<user>/AppData`. DLSS Super Resolution is expected to work with Proton 9 or newer, or Wine with DXVK
and dxvk-nvapi (`DXVK_ENABLE_NVAPI=1`); frame generation is experimental and needs Proton. Nothing has been tested on
Linux hardware yet. Requirements, launch options and troubleshooting: docs/LINUX.md.

### Astrolabe.dll proxy (default)

1. With the game closed: `scripts\install.ps1 -GameDir "<game dir>"`. It copies the NVIDIA files from `dist\` to the
   data folder, renames the original `GenshinImpact_Data\Plugins\Astrolabe.dll` to `Astrolabe.dll.orig` in the same
   folder and puts a copy of `gi_dlss.dll` in its place. That copy is gi-dlss itself: it forwards every Astrolabe
   export to the original unchanged. An original already kept as `<game dir>\AstrolabeOrig.dll` or
   `<game dir>\Astrolabe.dll.orig` is also recognised, and a proxy from an earlier gi-dlss build is replaced. From an
   older install's `<game dir>\gi-dlss\` it removes the DLLs, NVIDIA files, logs and `versions.toml`, and keeps
   `gi_dlss.toml` (migrated on the next start) and `loader.txt`. Run it from an elevated PowerShell when the game is
   under `Program Files`; if scripts are blocked, use
   `powershell -ExecutionPolicy Bypass -File scripts\install.ps1 -GameDir "<game dir>"`.
2. Start the game normally. `gi_dlss.log` says `mode proxy` and names the original Astrolabe.dll it uses.
3. **Re-run `install.ps1` after every game update or launcher file verification.** Both put the original
   `Astrolabe.dll` back over the proxy; the installer keeps the new original and reinstalls the proxy. It refuses
   if the update added an Astrolabe export this build cannot forward. If an update fails to apply, run
   `install.ps1 -Uninstall`, update, then install again.
4. `loader.txt` is not read in this mode and the proxy loads no other DLLs; to chain other mods through gi-dlss, use
   injection below.

`install.ps1 -Uninstall` restores the original and removes `<game dir>\gi-dlss\` and the data folder. It leaves the
settings in `%APPDATA%\Genshin Impact\gidlss\` and says so; delete that folder to remove them too. An old
`gi_dlss.toml` that was never migrated stays in `<game dir>\gi-dlss\`.

### Injection (third-party launchers)

`install.ps1 -GameDir "<game dir>" -NoProxy` copies the NVIDIA files to the data folder, puts `gi_dlss.dll` and
`gi_dlss_loader.dll` in `<game dir>\gi-dlss\` and leaves `Astrolabe.dll` alone (with the proxy already installed, it
refuses: run `-Uninstall` first to switch methods; with both, only the first copy to load runs, `gi_dlss.log` notes
the other staying idle and that copy's C API calls go to the running one). Inject
`<game dir>\gi-dlss\gi_dlss_loader.dll` at game start with any injector, manual mappers included. It loads
`gi-dlss\gi_dlss.dll`, then any DLLs listed in the optional `gi-dlss\loader.txt` (one per line, absolute or relative
to `gi-dlss\`, `#` comments), and logs each to `gi-dlss\logs\loader.log`; `gi_dlss.log` says `mode injected`.
Injected after the game has created its swap chain, gi-dlss logs a warning and frame generation is unavailable for
that session.

### Development

After `cargo build --release`, `scripts\deploy.ps1` assembles `dist\`, syncs its NVIDIA files to the data folder and,
when the proxy is installed and the game is closed, refreshes the proxy copy (it warns otherwise).
`scripts\dev_launch.ps1` (elevated) closes the game, runs both scripts and starts the game. A `<game dir>\gi-dlss`
junction to `dist\` from older dev setups is left alone; gi-dlss only reads `gi_dlss.toml` through it to migrate.

## Configuration

Settings live in `%APPDATA%\Genshin Impact\gidlss\config.toml` (`%APPDATA%` is usually
`C:\Users\<you>\AppData\Roaming`), whichever install method loads gi-dlss, so they survive reinstalls and game
updates. The in-game DLSS tab saves there, and edits to the file are re-read while the game runs (checked about once
a second). On the first start without it, gi-dlss creates the folder and copies an older `gi_dlss.toml` from where
earlier versions kept it (`<game dir>\gi-dlss\`, or the folder holding `gi_dlss.dll` when injected), leaving that
copy unused, or writes the defaults; `gi_dlss.log` says `config migrated from ...` and always names the file in a
`config:` line.

The DLSS tab has setting rows only. What DLSS and frame generation are doing, and why one is off or unavailable, is
in `gi_dlss.log`; the Debug overlay (`-gidlss-debug`, below) shows the live state in game.

Relative paths in the file (`[paths]`) resolve against the data folder (`%LOCALAPPDATA%\Genshin Impact\gidlss`), not
the folder holding `config.toml`; logs, the NVIDIA files and trigger files live there too. `extra_dlls` from older
versions is ignored (the log says so once); gi-dlss no longer loads other DLLs itself.

| Key | Meaning |
|---|---|
| `upscaler.enabled` | DLSS in place of FSR 2; `false` gives the game's FSR 2 back |
| `general.saved_anti_aliasing` | written by gi-dlss: the game's Anti-Aliasing value from before DLSS set FSR 2, put back and removed at the next Settings > Graphics visit after DLSS is turned off (Graphics row, Upscaler Off, or DLSS unavailable); a pick made outside Settings (the quick-settings dialog) while DLSS is on is replaced at the next Settings visit and becomes this value |
| `upscaler.mode` | `auto` (from the render scale) or force `dlaa`/`quality`/`balanced`/`performance`/`ultra_performance` |
| `upscaler.preset` | DLSS render preset: `default`, `j`, `k`, `l`, `m` |
| `upscaler.skip_smaa_prepass` | skip the SMAA pass the game runs before FSR 2 |
| `upscaler.cut_distance` | camera jump (m) that resets DLSS history |
| `frame_generation.dynamic` | gi-dlss picks the lowest multiplier, from x1 up to the GPU maximum, that holds `display.target_fps` (just under the monitor's refresh rate with no target, Unlimited or VRR; the refresh rate under VSync) and caps rendering at target / multiplier through Reflex: a GPU at 120 fps on a 180 Hz VRR monitor renders 85.5 and presents 171 at x2. It upshifts within about a second of a shortfall and tries a lower multiplier after 5 s on target, backing off 10 s, 20 s ... 5 min after each failed try; it holds still in menus, loading screens, unfocused or under a client override. Above x2 never below 50 rendered fps, so x3 is the most at 171; x2 stays allowed at 60 Hz. Decisions go to `gi_dlss.log` as `fg dynamic:` lines. Works on any GPU with DLSS-G (x1-x2 without multi frame generation) |
| `frame_generation.nvidia_dynamic` | with `dynamic`: NVIDIA's own Dynamic Multi Frame Generation (eDynamic) picks the multiplier instead, up to the GPU maximum; needs driver 595.41+ reporting support (`DLSS-G dynamic multi frame generation supported: true`). eDynamic does not lower the render rate, so it stays at x1 until the base rate is under half the target |
| `frame_generation.*` | on/off, multiplier (up to what the GPU allows, up to 6 with `unlock_mfg`), Reflex mode, UI recomposition, NVIDIA indicator, `unlock_mfg` (x3-x6 on RTX 40, below) |
| `display.target_fps` | Settings > Graphics > Target FPS: displayed frames per second (generated frames count), `0` = Unlimited; absent leaves the game's own FPS setting in charge |
| `display.sync` | Target FPS's VSync and Dynamic (VRR) entries, which replace the game's V-Sync row while DLSS is on: `off`, `vsync` (tear-free at refresh, with frame generation too where DLSS-G supports it) or `vrr` (no vsync, held just under refresh so G-SYNC stays in range). Absent: the game's V-Sync, saved here the first time DLSS takes it over |
| `trace.*` | investigation mode, see docs/TRACING.md |

## Compatibility

- **Anti-cheat:** gi-dlss itself hooks D3D11/DXGI only and never writes to the game's code or memory. It does not
  hide itself or touch the protector, and the proxy passes Astrolabe's telemetry and
  crash reporting through unchanged. Use at your own risk.
- **Client mods:** can drive gi-dlss through its C API (docs/API.md): upscale cameras of their own and take over
  presentation, which suspends frame generation and the Target FPS and Render Resolution management meanwhile.
- **Overlays and other mods:** load after gi-dlss so their hooks wrap ours: `loader.txt` does that when injecting
  `gi_dlss_loader.dll`; the proxy loads nothing besides gi-dlss.

### Multi frame generation on RTX 40 (`unlock_mfg`, optional)

NVIDIA limits RTX 40 cards to x2. With `unlock_mfg = true` under `[frame_generation]`, gi-dlss applies MFG
Unlocker's RTX 40 changes itself, then `multiplier` can go up to 6:

- It patches only `sl.dlss_g.dll` and `nvngx_dlssg.dll` from its own `streamline` folder, in memory, right after
  loading them itself and before Streamline starts. The files on disk stay unmodified and are not redistributed.
  The game's code, memory and import tables are not touched, and no overlay, exception handler or extra file is
  added.
- It only runs on an Ada GPU (CUDA compute capability 8.9, asked through the driver's `nvcuda.dll`, which DLSS-G
  loads anyway) with the shipped, NVIDIA-signed `nvngx_dlssg.dll` 310.9.16. Every patch site must be found exactly
  once, and the rebuilt frame generation kernel must match a known hash. Otherwise, or if a write fails, nothing
  stays patched and DLSS-G stays at x2. gi-dlss re-checks at startup and every second or so while generating more
  than one frame; once NGX runs another `nvngx_dlssg.dll` (for example an NVIDIA app override), it drops to x2,
  possibly after a second of frozen frames. `gi_dlss.log` lists each site (`mfg:` lines) and the
  resulting `numFramesToGenerateMax`.
- NVIDIA does not support this, and MFG Unlocker's users report occasional artifacts, frozen frames or crashes.
  The first generated frame stalls once while the driver compiles the patched kernel. Higher multipliers use
  more VRAM. Off by default; use at your own risk.

Do not also load the separate MFG Unlocker DLL (for example through `loader.txt`): gi-dlss does not detect it,
and both would patch the same DLLs.

## Troubleshooting

- **Where things are:** `%LOCALAPPDATA%\Genshin Impact\gidlss\logs\gi_dlss.log`; its `data in` and `config:` lines
  name the data folder and the settings file in use.
- **Settings do not apply:** the settings file is normally `%APPDATA%\Genshin Impact\gidlss\config.toml`. A
  `gi_dlss.toml` in `<game dir>\gi-dlss\` is only read once, to migrate it when the AppData file is missing; delete
  `config.toml` to migrate it again, or both files to get the defaults back.
- **`no NVIDIA runtime in ...` warning:** the data folder lacks `streamline\`, so gi-dlss loads Streamline and NGX
  from an older install's `<game dir>\gi-dlss\` (or the folder holding `gi_dlss.dll`); logs stay in the data folder.
  Re-run `install.ps1` to move the runtime to the data folder.
- **Frame generation turned on does nothing:** it takes effect at the next game start; until then the debug
  overlay reads `FG off until the game restarts`.
- **G-SYNC inactive:** `gi_dlss.log` logs each change as a `gsync:` line. For borderless play, enable G-SYNC for
  windowed and full screen mode in NVIDIA Control Panel. Under Wine it reads unknown (docs/LINUX.md).
- **A broken edit:** a file that does not parse at startup logs `config: ...; using defaults`; while the game runs
  the previous settings stay and the log says `config reload: ...`.

### Debug overlay (`-gidlss-debug`)

Launching the game with `-gidlss-debug` (or `--gidlss-debug`, any case) adds a **Debug overlay** On/Off row at the
bottom of the DLSS tab's settings. On draws a small English-only panel in the top-left corner of the game's own
window: rendered and presented FPS, frame time, Target FPS and limiter, render and output resolution, DLSS mode and
preset (or why it is idle), frame generation, Reflex latency, G-SYNC and the gi-dlss version. The overlay row starts
Off at every launch and is never saved; without the flag it does not exist.
To pass the flag, make a shortcut to `<game dir>\GenshinImpact.exe` and append ` -gidlss-debug` after the quoted path in
its **Target** (Properties > Shortcut), then start the game from that shortcut. See docs/TRACING.md.

## Game updates

Per-version data lives in `config\versions.toml`, built into `gi_dlss.dll`: shader fingerprints for the render path
and engine signatures used to check that the client matches. Supporting a new client means editing that file and
rebuilding; a release build ignores any `versions.toml` next to it, a debug build reads `<data folder>\versions.toml`
first when present (`gi_dlss.log` names the source in a `versions.toml:` line). A new client logs a warning and
falls back to the built-in 7.2.0 fingerprints; if
DLSS stops engaging, follow docs/UPDATING.md (with docs/TRACING.md for the shader side).

## Docs

- docs/FINDINGS-7.2.md: how the 7.2.0 render path works, measured live
- docs/API.md: C API for other mods
- docs/UPDATING.md, docs/TRACING.md: updating to a new client
- docs/LINUX.md: running under Wine and Proton

## Licensing

NVIDIA DLSS and Streamline binaries are under NVIDIA's licences (shipped next to them in `dist\`); they are fetched
from NVIDIA's public repositories and are not part of this source tree.

The `unlock_mfg` logic (crates/gi_dlss/src/fg/mfg.rs) is adapted from MFG Unlocker by Michael Robles, MIT licence, see
third_party/licenses/MFG-Unlocker.LICENSE (shipped in `dist\licenses\`).

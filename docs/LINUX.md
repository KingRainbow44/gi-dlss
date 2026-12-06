# gi-dlss on Linux (Wine and Proton)

Linux is the secondary platform: the same `Astrolabe.dll` proxy runs inside the game's Wine or Proton prefix, with
DXVK and dxvk-nvapi standing in for Windows' D3D11 and NVAPI. Nothing below has been tested on a Linux NVIDIA machine
yet; it comes from reading the gi-dlss code and the DXVK, dxvk-nvapi, vkd3d-proton and Proton sources. Reports are
welcome.

| Feature | Proton 9 or newer | Wine (any launcher) |
|---|---|---|
| DLSS Super Resolution / DLAA | expected to work | expected to work once DXVK, dxvk-nvapi and NGX are set up (below) |
| Frame Generation and Reflex | experimental, untested | not without vkd3d-proton and a Proton-style Wine |
| `unlock_mfg` (x3-x6 on RTX 40) | off | off |
| G-SYNC line on the debug overlay | shows "unknown" | shows "unknown" |

## Requirements

- An NVIDIA RTX GPU (RTX 20 or newer; frame generation needs RTX 40/50) with the proprietary driver, 550 or newer.
- The game's Anti-Aliasing on **FSR 2**, which gi-dlss sets itself at the first Settings visit with DLSS on, as on Windows.
- **Proton 9 or newer** (Proton Experimental and GE-Proton too), as a Steam non-Steam shortcut or through Heroic or
  Lutris with umu. Proton brings DXVK, dxvk-nvapi and vkd3d-proton, copies the driver's `nvngx.dll` into the prefix
  and turns NVAPI on by itself.
- Or plain Wine, as the Anime Game Launcher sets it up. It installs only DXVK for Genshin, so DLSS also needs:
  - [dxvk-nvapi](https://github.com/jp7677/dxvk-nvapi): `nvapi64.dll` copied into the prefix's
    `drive_c/windows/system32`.
  - The driver's `nvngx.dll` and `_nvngx.dll` in the same `system32`. `install.sh` copies them from
    `/usr/lib/nvidia/wine`, `/usr/lib64/nvidia/wine` or `/usr/lib/x86_64-linux-gnu/nvidia/wine` when they are
    missing or differ from the driver's, so re-run it after a driver update.
  - Frame generation additionally needs vkd3d-proton's `d3d12.dll` and a Wine build that reports hardware GPU
    scheduling (Proton's does, upstream Wine and Wine-Staging do not). In practice: use Proton for frame generation.

## Install

1. Extract the release zip anywhere and close the game.
2. Run `bash install.sh` from the extracted folder as your own user (it refuses to run as root):

   ```
   install.sh [--uninstall] [--game DIR] [--prefix WINEPREFIX] [--yes]
   ```

   Without `--game` it looks in the Anime Game Launcher folder (its `config.json` too), Steam's `compatdata`
   (native and Flatpak), Bottles (native and Flatpak), `~/Games` (Heroic, Lutris) and `~/.wine`, then asks with a
   folder picker (zenity or kdialog) or in the terminal. The prefix comes from `--prefix`, the part of the game path
   before `/drive_c/`, the Anime Game Launcher's config (also for a game moved out of the launcher folder),
   `WINEPREFIX`, or a question. `--yes` never asks and fails instead of guessing.
3. It refuses while `GenshinImpact.exe` or `YuanShen.exe` runs, then:
   - renames the game's `GenshinImpact_Data/Plugins/Astrolabe.dll` to `Astrolabe.dll.orig` (only when the current
     one is not gi-dlss) and puts gi-dlss in its place. It refuses if the game's Astrolabe has an export this build
     cannot forward, or if an original is already kept and the current one is neither gi-dlss nor signed by the
     game's publisher (another mod's proxy).
   - copies `ngx/`, `streamline/` and `licenses/` over what is already in
     `<prefix>/drive_c/users/<user>/AppData/Local/Genshin Impact/gidlss/` and creates
     `.../AppData/Roaming/Genshin Impact/gidlss/` for `config.toml`. `<user>` is `steamuser` under Proton, your
     Unix user name under plain Wine.
   - on a plain Wine prefix, copies the driver's NGX files if needed and warns about a missing DXVK, dxvk-nvapi or
     vkd3d-proton.
4. **Run it again after every game update or launcher file repair**; both put the original `Astrolabe.dll` back.

Without a prefix (for example `--yes` with nothing found), the NVIDIA files go to `<game>/gi-dlss/`, which gi-dlss
also reads; the log then warns that the data folder lacks them.

`install.sh --uninstall` restores the original `Astrolabe.dll` and removes the NVIDIA files. Logs and settings stay;
it prints where. It finds the prefix the same way as the install; when it finds none it says so, and `--prefix`
removes the files left in the prefix.

No `WINEDLLOVERRIDES` entry is needed for the proxy: Unity loads `Plugins/Astrolabe.dll` by path and Wine has no
built-in DLL of that name.

## Launch options

- **Proton 9 or newer:** nothing. NVAPI is on by default. Do not set `PROTON_DISABLE_NVAPI` or
  `PROTON_USE_WINED3D`. Proton 8 and older need `PROTON_ENABLE_NVAPI=1 %command%` and can only run DLSS.
- **Plain Wine:** `DXVK_ENABLE_NVAPI=1` (without it DXVK reports the GPU as AMD and NGX does not start) and
  `WINEDLLOVERRIDES="nvapi,nvapi64=n"` so a Wine built-in NVAPI stub cannot shadow dxvk-nvapi. The Anime Game
  Launcher takes both in its game settings' environment variables. If NGX still fails, add
  `HKLM\SOFTWARE\NVIDIA Corporation\Global\NGXCore` string value `FullPath` = `C:\Windows\system32` with
  `wine regedit`.

## Where things are

Inside the prefix (`steamuser` under Proton):

- Log: `drive_c/users/<user>/AppData/Local/Genshin Impact/gidlss/logs/gi_dlss.log`
- Settings: `drive_c/users/<user>/AppData/Roaming/Genshin Impact/gidlss/config.toml`

For a Steam shortcut the prefix is `~/.local/share/Steam/steamapps/compatdata/<id>/pfx` (Flatpak Steam:
`~/.var/app/com.valvesoftware.Steam/.local/share/Steam/steamapps/compatdata/<id>/pfx`). The Anime Game Launcher
keeps its prefix in `~/.local/share/anime-game-launcher/prefix` unless its settings name another one.

## Troubleshooting

The log's first lines include `platform: Wine <version> on Linux <kernel>` (plus `(Proton)` under Proton). Without
that line gi-dlss did not notice Wine (Wine-Staging's HideWineExports hides it; the hints below are then missing,
nothing else changes). Under Wine, errors carry a likely cause in parentheses, and the DLSS tab shows it too:

- **`DLSS disabled: ... (DXVK hides the NVIDIA GPU ...)`:** DXVK reports an AMD GPU. Set `DXVK_ENABLE_NVAPI=1`, or
  use Proton 9 or newer without `PROTON_DISABLE_NVAPI`.
- **`DLSS disabled: NVSDK_NGX_D3D11_Init_with_ProjectID ... (needs nvngx.dll and _nvngx.dll ...)`:** NGX could
  not start. Check that `system32` holds `nvngx.dll`, `_nvngx.dll` and dxvk-nvapi's `nvapi64.dll`, and that the
  driver is 550 or newer.
- **`fg: frame generation unavailable: D3D12CreateDevice ...`, `fence handle`, `texture handle`,
  `OpenSharedResource1` or `OpenSharedFence` `(needs Proton 9+ ...)`:** this Wine cannot create the D3D12 device
  or share textures and fences between DXVK and vkd3d-proton. DLSS keeps working; frame generation stays off.
  Under Proton the hint reads `(update Proton ...)` instead; if a current Proton still fails, please send the log.
- **`DLSS-G not supported: eErrorOSDisabledHWS (this Wine build does not report GPU scheduling ...)`:** use
  Proton (or update it, when the hint says so).
- **`DLSS-G not supported: eErrorAdapterNotSupported (... needs an RTX 40 or 50 series GPU)`:** frame generation
  needs an RTX 40 or 50 GPU; DLSS Super Resolution is not affected.
- **`... does not have the secondary NVIDIA signature` or `... secondary signature is not NVIDIA's Streamline key`
  `(this Wine cannot verify NVIDIA's signatures ...)`:** older Wine builds cannot read Streamline's second
  signature. Use Proton 9 or newer or a current Wine.
- **`... NOT correctly signed (WinVerifyTrust 0x800b0109) (the host's CA certificates are missing ...)`:** Wine
  checks NVIDIA's signatures against the host's certificate store. Install your distribution's `ca-certificates`.
  gi-dlss never loads Streamline or NGX files whose signature fails.
- **`mfg: unlock_mfg is not supported under Wine`:** expected. The unlock identifies the GPU through CUDA, which
  Proton only stubs out, so frame generation stays at NVIDIA's limit.
- **Nothing in the log at all:** check that `Plugins/Astrolabe.dll` is gi-dlss (re-run `install.sh`) and that the
  prefix's `AppData/Local` is the one the game runs with; `install.sh` names it.

Things that only a real Linux NVIDIA machine can settle: frame pacing and throughput of the shared DXVK/vkd3d-proton
textures, presenting on the game window while it has the hidden child window gi-dlss creates, and x2 or more on
RTX 40/50.

# Porting gi-dlss to a new game version

Every game update can move engine code, change field offsets and recompile shaders. Everything version-specific
lives in one `[[version]]` entry of `config/versions.toml`. A port adds a new entry and rebuilds, since release builds
of `gi_dlss.dll` embed the file; the code rarely changes. A debug build (`scripts\deploy.ps1 -Profile debug`) reads
`%LOCALAPPDATA%\Genshin Impact\gidlss\versions.toml` first when present, so entries can be tried without rebuilding.
Recopy it when the shipped file drops a key: unknown `[version.settings_menu]` keys fail the whole parse.

If an engine hook does not resolve, gi-dlss drops that hook and runs graphics-layer-only (PLAN.md §8.4). A port
restores full quality. The game stays playable without one.

Paths below assume the repo root `B:\Projects\gi-dlss` and the metadata root `B:\Projects\GenshinImpact\<ver>`.

## 1. Identify the build

1. Read `game_version` from `<game dir>\config.ini` (for example `7.2.0`). This is the entry's `game_version`.
2. Record the size in bytes of `<game dir>\GenshinImpact.exe` as `exe_size`:
   `(Get-Item "<game dir>\GenshinImpact.exe").Length`.
3. Copy the previous `[[version]]` block to the end of `config/versions.toml` and set both values.

Detection prefers version plus size, then version alone, then size alone, so a hotfix that only changes the exe
size still picks the entry and relies on the patterns.

## 1a. Check the Astrolabe.dll exports

The update puts a new original `Astrolabe.dll` back over the proxy, so gi-dlss does not load until
`scripts\install.ps1` runs again. The installer refuses when the new original has an export `gi_dlss.dll` lacks.
To see the differences (exit code 1; fix them in `crates/gi_dlss/src/astrolabe/exports.rs` and the hash test in
`crates/gi_dlss/src/astrolabe/mod.rs`), scan the original, not the proxy, which also exports `DllMain` and the
`GiDlss_*` API:

```powershell
target\release\gi_dlss_sigscan.exe "<game dir>\GenshinImpact_Data\Plugins\Astrolabe.dll" --astrolabe
```

That path is the original only right after the update, before `install.ps1`; once installed, scan
`Astrolabe.dll.orig` beside it instead. Then rebuild if needed and re-run `scripts\install.ps1`, which moves the
new original to `Plugins\Astrolabe.dll.orig` and puts `gi_dlss.dll` back as the proxy. A launcher file verification also restores
the original and needs the same re-run.

## 2. Get the decrypted image

1. Deploy gi-dlss and start the game. Wait until the world is rendering.
2. Create an empty file named `dump.trigger` in `%LOCALAPPDATA%\Genshin Impact\gidlss`. gi-dlss polls for it every
   60 presented frames, deletes it and writes the loaded `GenshinImpact.exe` image to `logs\GenshinImpact.dump` there.
3. Check `gi_dlss.log` for `game image dumped to ...`. The dump is in memory layout (file size equals SizeOfImage)
   and pages that could not be read are zero-filled.
4. Copy the dump next to the metadata as `B:\Projects\GenshinImpact\<ver>\GenshinImpact.dump` so the next deploy
   does not overwrite it.

On 7.2.0 the on-disk exe's code sections (`.text`, `il2cpp`) were byte-identical to the running image, so the raw
exe also scans. Do not rely on that for a new build: always confirm with a dump.

## 3. Get the metadata

Generate `dump.cs` and `script.json` for the new build into `B:\Projects\GenshinImpact\<ver>\` (the `genshin-impact`
skill, `references/static-sources.md`, covers the files and how to grep them). `dump.cs` is 130+ MB: grep with a
bounded `head_limit`, anchor line ends with `\r?$`, never read it whole.

## 4. Scan

```powershell
cargo build --release -p gi_dlss_sigscan
.\target\release\gi_dlss_sigscan.exe B:\Projects\GenshinImpact\<ver>\GenshinImpact.dump --version <ver>
```

The scanner accepts memory-layout dumps (file size equals SizeOfImage) and raw PE files; `--layout file|memory`
overrides the guess. Each function prints its hit count, the RVA found and
the configured `rva`. Status values:

| Status | Meaning | Action |
| --- | --- | --- |
| `ok` | Unique match at the configured RVA | None |
| `MOVED` | Unique match elsewhere | Check the new RVA against `dump.cs` (step 5), then update `rva`; a wrong one crashes the game |
| `NOT UNIQUE` | Several matches | Regenerate the pattern (step 5) |
| `MISSING` | No match | Re-find the function (step 5) |

The exit code is 0 only when every function is `ok`.

## 5. Re-find a broken signature

1. Find the method by name in the new `dump.cs`. The comment above each entry in `config/versions.toml` gives the
   type and method, for example `UnityEngine.Rendering.PostProcessing.FFX_FSR2.Render`:
   - Grep `^// FullName: UnityEngine\.Rendering\.PostProcessing\.FFX_FSR2\r?$` to get the type's line.
   - Read about 150 lines from there. The method's `// RVA: 0x...` line sits right above its signature.
2. Names in `Assembly-CSharp-firstpass` (PostProcessing, Cinemachine, CriWare) are readable. Obfuscated game types
   change names every build: find them through a readable caller, field types or string literals instead.
3. Native bodies (the `camera_*` entries and any comment naming a thunk) have no `dump.cs` row of their own. Their icall thunk does:
   - Grep the thunk name, for example `set_useJitteredProjectionMatrixForTransparentRendering(`.
   - Run `--suggest <thunk rva>`. The first line is a `jmp`; its target is the native body.
   - Never put the thunk itself in an entry: thunks sit in runs of identical 16-byte slots, so a pattern
     over them can match one slot off and bind a neighbouring method without any error.
4. Generate a pattern:

   ```powershell
   .\target\release\gi_dlss_sigscan.exe <dump> --suggest 0x6F224E0
   ```

   It disassembles from the RVA and wildcards branch targets, RIP-relative displacements and 64-bit immediates.
   It then grows a 16-48 byte window until it is unique in the whole image. If the prologue is too common, it
   anchors later in the function and prints `offset = -N`. TOML has no negative hex, so keep that offset decimal.
   A function too short to be unique on its own (a one-line getter) gets a window that runs on into
   the code after it, or starts at earlier code and prints a positive `offset = N`; either way it covers the
   function's own bytes.
5. Sanity-check the listing it prints. A field offset you expect, such as `[rcx+48h]` for `m_ResetHistory`,
   confirms you have the right function.
6. Paste `pattern`, `offset` (if printed) and `rva` into the entry, then re-run step 4 until every row is `ok`.

Do not wildcard more than the tool does. Field offsets and frame sizes in a pattern are what make it unique.

## 6. Verify field offsets

1. Grep `^// FullName: UnityEngine\.Rendering\.PostProcessing\.FFX_FSR2\r?$` and read the `// Fields` block below it.
2. Copy each `// Offset:` into `[version.fsr2_fields]`:

| Key | Field |
| --- | --- |
| `jitter_spread` | `jitterSpread` |
| `force_jitter` | `forceJitter` |
| `downscale_ratio` | `m_DownscaleRatio` |
| `jitter` | `<jitter>k__BackingField` |
| `reset_history` | `m_ResetHistory` |
| `history_ping_pong` | `m_HistoryPingPong` |
| `frame_index` | `m_FrameIndex` |
| `jitter_phase_count` | `m_JitterPhaseCount` |
| `render_size` | `m_RenderSize` |
| `max_render_size` | `m_MaxRenderSize` |
| `display_size` | `m_DisplaySize` |

3. If a field was renamed or removed, stop: FSR 2 itself changed, and the D3D11 layer needs review before shipping.

## 7. Shader fingerprints

`[version.shaders]` holds DXBC hashes of the FSR 2 passes. It is filled by the trace workflow, see docs/TRACING.md.

## 8. Regression check

Capture the same fixed scenes on the new and the previous version, with DLSS on, and compare them:

1. A fixed camera with no input (stability, shimmer).
2. A fast camera pan (ghosting, motion vectors).
3. Particle-heavy combat (VFX smearing, reactive content).
4. A cutscene cut (history reset on the cut frame).
5. Opening and closing a menu (reset and frame-generation pause).

Also confirm in `gi_dlss.log` that every hook resolved and that no FSR 2 pass fell back to the game.

## 9. Publish

1. Run `cargo test -p gi_dlss --lib engine`. It parses the shipped `config/versions.toml`.
2. Commit the new `[[version]]` entry together with the regression captures' notes in `[version.notes]`.
3. Keep old entries. Users on an older build still need them.

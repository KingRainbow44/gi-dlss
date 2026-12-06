# Genshin 7.2.0 render-path findings (live traces, 2026-12-05)

Measured with gi-dlss's trace mode (`capture.trigger`, `trace_focus.txt`) at 1600x900, Settings > Anti-Aliasing = FSR 2,
render resolution 1.0. Shader ids are the DXBC container hash (bytes 4..20); they were identical across three launches.

## Swap chain
- Created through `IDXGIFactory2::CreateSwapChainForHwnd` after gi-dlss's hooks are in (the loader injected early):
  1600x900, `R8G8B8A8_UNORM_SRGB` (29), 1 buffer, `DXGI_SWAP_EFFECT_DISCARD`, flags `ALLOW_MODE_SWITCH`.
  The backbuffer RTV is `R8G8B8A8_UNORM` (28): the game writes gamma-encoded values.
- A second 100x100 swap chain is created through `IDXGIFactory::CreateSwapChain` (fmt 28, windowed); not the game view.
- Unity calls `SetFullscreenState(FALSE)` then `ResizeBuffers(1, w, h, 29, 0x2)` at startup and on mode changes.

## Pixel/vertex shaders carry no reflection
Unity strips RDEF from VS/PS (compute shaders keep it). Passes are identified by DXBC hash, kept per game version in
`config/versions.toml` `[version.shaders]`.

## FSR 2 (optimised single pass) at the end of the main camera
Order at `AfterEverything`, all at render size unless noted:
1. `a4465f01` writes the post-processed LDR colour (R8G8B8A8, UNORM view).
2. SMAA 1x pre-pass inside FSR 2 (`useSMAA`): clear RG8, `2a2fcb92` edges (RG8 + stencil), `25d79a0e` weights,
   `cb776749` blend, `51812ecc` writes the result back into the colour texture from step 1.
3. **`31bfa1159f86012c20cd8c7ec4dfaea9`: the FSR 2 pass.** MRT: RT0 = status (R8G8_TYPELESS, display size),
   RT1 = **history colour (R8G8B8A8_TYPELESS, display size, bind RT|SRV|UAV)** = `context.destination`.
   SRVs: t0 colour, t1 16x16 LUT, t2 depth (R32G8X24_TYPELESS viewed R32_FLOAT_X8X24, reversed Z), t3 motion vectors
   (R10G10B10A2_UNORM, encoded, see below), t4 R8 mask, t5 previous status, t6 previous history colour.
   PS cb0 (`$Globals`): c26 = (renderW, renderH, 1/renderW, 1/renderH), c27 = (displayW, displayH, 1/displayW, 1/displayH),
   c28 = (jitterU, jitterV, ?, jitterPhaseCount). Jitter is in UV units of the render size, Halton(2,3) in [0,1) px,
   not centred (matches `FFX_FSR2.<jitter>` read live).
4. `e9d4f58a`: the context's final blit, a plain `Sample` copy of RT1 into the backbuffer (so RT1 equals the pre-UI frame).
5. UI draws on the backbuffer.

## Motion vectors
- Camera motion: full-screen `Draw` with PS `e6798243e1ec2757584f4282620bdf02` into the R10G10B10A2 target; object
  motion: `7f984758` etc. with depth test. Both encode `d = uv_current - uv_previous` (top-left UV, unjittered
  matrices) as `e.xy = sign(d) * sqrt(|d|) * 0.5 + 127/255`; objects set `e.z = 1`.
  Decode: `s = 2 * (e - 127/255)`, `d = sign(s) * s * s`. DLSS wants previous minus current in pixels: `-d * renderSize`.
- PS `e6798243` cb0: c2..c5 = `_NonJitteredVP` (current, columns), c6..c9 = `_PreviousVP` (verified: frame N c6..c9 ==
  frame N-1 c2..c5); cb1 (UnityPerCamera): c5 = `_WorldSpaceCameraPos`, c6 = `_ProjectionParams` (-1, near 0.25,
  far 6000, 1/far), c7 = `_ScreenParams`, c8 = `_ZBufferParams` (reversed Z).

## Live PostProcessLayer state (runtime inspector)
`antialiasingMode` = FFX_FSR_2 (5), `m_LastFSR2Active` true, `fsr2.m_RenderSize` = `m_DisplaySize` = 1600x900 at render
scale 1, `m_JitterPhaseCount` 8, `commandBufferEvent` AfterEverything, `useOptimize`/`useSMAA` true.

## Jitter convention (measured)
- `Camera.main.projectionMatrix` m02/m12 sampled live: offsets of Halton(2,3) in [0,1) px, positive, uncentred,
  equal to c28 * renderSize. The FSR 2 shader reconstructs output position `p` from colour at `p - c28`.
- DLSS gets `-(c28 * renderSize - 0.5)` on both axes (`jitter_sign = [-1, -1]`, `center_jitter = true`).
  Method: time frozen (`Time.timeScale = 0` through a runtime inspector), config hot-reloaded per variant,
  full-res screenshots compared with FSR 2 on a static rock: phase correlation and per-axis gradient energy.
  - Uncentred variants: blurred (gradient -35%) and shifted ~0.5 px against FSR 2. Centring is required.
  - Centred: y sign +1 loses ~3% vertical gradient energy and is less stable; x -1 is marginally sharper and the
    most stable. `[-1, -1]` matches FSR 2's sharpness with zero sub-pixel shift.

## DLSS at runtime
- NGX initialises at the first Present on the game's device (`SuperSampling.Available=1`, nvngx_dlss 310.9.16 from
  `gi-dlss\ngx`); the first feature (1600x900 DLAA) takes ~40 ms to create. NGX needs its own
  `ID3DDeviceContextState`: the game's single-threaded device requires the SINGLETHREADED state flag.
- The login scene and the overworld use separate FSR 2 history targets, so they get separate DLSS instances.
- Upscaling test without the settings UI: `PostProcessLayer.set_innerResolutionScale(0.6667)` through a runtime
  inspector gives FSR 2 1066x600 -> 1600x900; DLSS (Quality hint) matched FSR 2 alignment, no ghosting on a running character.
  `FFX_FSR2.m_DownscaleRatio` is rewritten every frame, so writing it directly does nothing.
- Our GPU work must never precede a game draw we let run. With the Upscaler off, running the prepare pass and FG
  inputs between the game's FSR 2 setup and its own FSR 2 draw hung the device (`DXGI_ERROR_DEVICE_HUNG`, nvlddmkm
  153) on the first world frame, every time; a bare `SwapDeviceContextState` round trip there did not. Vanilla
  frames now do that work after the FSR 2 draw. Only an evaluate with an existing feature runs before it; DLSS
  feature creation waits until after, and a failed evaluate skips the game's draw for that frame.

## Frame generation in game (measured)
- The game's D3D11 swap chain moves to a hidden `WS_CHILD` of the game window; Streamline's D3D12 flip chain
  presents on the real window. Measured 2 presented frames per rendered frame (RTX 4070 SUPER, 60 fps cap, vsync 1).
- With `unlock_mfg` on the RTX 4070 SUPER, `sl.log` reports `Dynamic MFG is supported`, so
  `bIsDynamicMFGSupported` follows the unlocked multi frame support, not the GPU generation.
- DLSS-G generates nothing while the game window isn't the foreground window
  (`shouldInterpolate: window not focused`) yet still reports eOk. Test with the game focused.
- Overlays hook the WndProc of the swap chain's `OutputWindow`, so `GetDesc`/`GetHwnd` on the
  redirected chain report the real game window; otherwise their input goes to the hidden child.
- HUD: every draw after `FinalBlit` (PS `e9d4f58a`) targets the backbuffer view (trace-1: ~100 draws, #519-#620).
  The stamina wheel `GameInfo/SPBarV2/SpBarV4(Clone)` sits on a `ScreenSpaceCamera` canvas drawn by `UICamera`
  and follows the avatar via `MonoAttachToPointV2`, so it is in the final colour but not in hudless. Reported with
  hudless alone: artifacts behind the ring while moving, as DLSS-G gets no alpha for translucent HUD.
  `[frame_generation] ui_buffer` replays those draws into a UI colour+alpha target (`fg/ui.rs`).

## FG input orientation (measured)
- Probe in game, camera level, sky in the top 10% of rows, grass at the camera in the bottom 10%:
  `frame 15990 1600x900, depth top 0.07081 bottom 0.00063, mv.y top 0.001 bottom 0.001 px`. Reversed-Z, so the
  render-size depth/MV (FSR 2 inputs, flipped projection) are stored bottom-up, mirrored against colour/hudless.
- Fix: `shaders/fg_flip.hlsl` writes `dst[x, H-1-y] = src[x, y]` into the shared DLSS-G textures and negates mv.y;
  `fg/camera.rs` negates clip row 1 of both matrices when they are y-flipped. The probe reads the flipped textures,
  so the same pose should now log depth top ~0 and bottom > top.
- Depth/MV are flipped only when the current view-projection tests y-flipped, otherwise copied as is (logged once
  as `fg: depth and motion ...`); jitter y is negated with the flip. The probe runs only on `probe.trigger`.

## Settings page (static analysis plus live reads)
- The world stops rendering while the Settings page is open: no FSR 2 pass runs, DLSS-G goes `eOff` for lack of inputs
  and idle DLSS instances expire; on close the log shows `DLSS evaluate #1` again. The Paimon menu keeps rendering.
- The Settings page is destroyed on close and rebuilt on open (new `MonoSettingPage`, new `MonoTabGroup`).
- `Menu/Content` (the tab column) has an enabled `VerticalLayoutGroup`; `_buttons` is Control, PressKey, Graphic,
  Sound, Message, Language, Account, Resource, Other (Graphics = 2).
- Graphics tab build: `ABOBEFKCDJB.EPBMOKFNMCO` 0xD48A240 runs `ClearGraphicSettingGroups`, clears the navigation list
  (`+0x4A8`), then `JLBDDODPFGO` (group "Graphics": Graphics Quality, Display Mode, Brightness), then `CKJDADKGHMN`
  ("Custom") or `NPOKIHHNDEB`. It has one caller, `MMGBFOJDIEO` (tab switch, `OnEnable`, `OnNotify`). Every row builder
  appends its row to `+0x4A8`, which is the pad Up/Down order. `LEICDCJODLN` (after each value change) only refills
  the one row the context caches at `+0x308`.
- `OLGAOPDJCBM.CFBADDFNEEC` (the game's dropdown listener registration) clears the event's runtime calls before adding
  its own, so a pooled row whose listeners a mod removed gets its game listener back on reuse.

## Text language (static analysis plus live reads)

- The client's text language is the enum `DCIIBLHGNIN` (1 en, 2 zh-cn, 3 zh-tw, 4 fr, 5 de, 6 es, 7 pt, 8 ru, 9 ja, 10 ko, 11 th, 12 vi, 13 id, 14 tr, 15 it; 0 none). It lives in the static `PBNJKAMEJAI.GKJCGMHJLHM`, image data at RVA 0x5870BE0 (not the dump's field offset). The getter `NIFNMEIFODG.GHCJCEEBLHP`, the code switch `PBNJKAMEJAI.GBDODLNEDJE` and the setter `KNCPDJEHCMD` all use that address. The setter writes the static before reloading text, so a poll can see the new value one frame before the game's labels change.
- Row texts carry `MihoyoText` with `useMutiFont`; the font map gives `Default_JP` to Japanese and `Default_SC` to every other language. `Font.HasCharacter` returns true for any script and can't test coverage.

## Frame rate cap (static analysis)

- `Application.set_targetFrameRate` ends in the engine setter at 0x16BA230, `mov [rip+X], ecx; ret`, storing the int at 0x55B0764; the getter at 0x16BA220 reads the same int. Past startup and a debug widget, only `CNIOMGKAIJM.BLIEMGIAAJE` (settings apply, scene re-apply `NMFLCANDMFP`) calls it.
- The Graphics > Custom rows are filled by `ABOBEFKCDJB.OHLIIIAOFJD(row, type, list)`, called from `CKJDADKGHMN` (tab build) and from `LEICDCJODLN`, which only refills type 9 at `ctx+0x308`. The FPS row (type 1) is never refilled after a pick.
- Picks reach `ABOBEFKCDJB.INPPOCDMDLO(index, type)` through closure `BECNCCLKANL.EKBOLDEHPNC`; it looks up `MOOPOPLEJMA[type][index]` and throws `KeyNotFoundException` for an index the game doesn't know. `KGFCMMHMMLP` has a byte-identical copy at 0x84F7010, so the pattern resolves by RVA among two matches.

## V-Sync (static analysis)

- `OJBCBBBGDMN.VSync` = 7. `MAEPPPPNGJD.OJNOEONDIGH(type)` 0x9EA88C0, the per-setting apply (from both `INPPOCDMDLO` copies, `JFLFPNEAJFM` and `ALGDKGJJEGA.DHNFMINFEFJ(byte[])`), sets `vSyncCount = (stored V-Sync == 2)` through a direct call to the native setter. `CNIOMGKAIJM.CBCJOLDNCLG` (tail-called from the scene re-apply `NMFLCANDMFP`) and the SDK web view's `CapHostGameFPS`/`RestoreHostGameFPS` are the other writers.
- The icall thunks `QualitySettings.get/set_vSyncCount` 0x1A277C70/80 are bare jmps; managed callers call the natives directly: getter 0x98AB80 reads `GetQualitySettings()` (0x17BB0E0, manager slot 0xB) `[+0x40][+0x5C * 0x1B0] + 0x6C`, setter 0x98ABB0 tail-jumps to `QualitySettings::SetVSyncCount` 0x17B9C90, which returns early on an equal value, else stores and notifies two engine objects through virtuals. The getter has no side effects, so gi-dlss reads it on the present thread.
- `MonoBaseSettingItem.IsSkipped` 0xB7C6350 is `!ADHFKEKHBBJ`, so a row with `SetSettingActive(false)` is skipped by pad navigation.

## Render Resolution (static analysis plus live reads)

- The scale is read only through `MAEPPPPNGJD.AOCMNBHCEGE` 0x9EAF730 (IFixable, static `() -> float`) and written to `PostProcessLayer +0x88` only through `CNIOMGKAIJM.FICEFMMIEKA` 0x11D3F820. Callers of the getter: `CNIOMGKAIJM.BCBLMHLOOFF` 0x11D3F720 (`Camera.main` re-apply), `OJIFNBMGEAE(Camera)` (settings apply cases 2/3/5, quality presets, scene `OnEnable`, camera swap, Lua binding) and Serenitea Pot edit mode. Nothing re-applies per frame.
- The getter's 0.6 floor (below it becomes 1.0) and 2.0 cap live in the original body; `FICEFMMIEKA` only caps at 1.0 above 2560x1440. `UpdateInnerTarget` renders at `2*trunc(round(screen*scale)/2)`, no minimum, so Quality at 2560x1440 is 1706x960 against NGX's 1707x960.
- Stored values: `DMLIPKCKBNL.KEKDFKOAMGF(OJBCBBBGDMN)` 0x8C23F90 (RenderResolution 2, AntiAliasing 8) returns the `globalPerfData.saveItems[].index` the registry keeps. Render Resolution 1 rendered 2048x1152 at 2560x1440 (0.8, stored order `0.6, 0.8, 1.0, ..., 0.9`); Anti-Aliasing was saved as 1 in the same session while DLSS replaced FSR 2, so `aa_fsr2_value = 1` (live confirmation pending, see the `render resolution: anti-aliasing value` log line).
- `KEKDFKOAMGF` takes an error path when its static table at `+0xFE80` is still null, so gi-dlss only calls it from the settings context (the game reads the same value there) and caches the answer for the getter.

## Anti-Aliasing pick (static analysis)

- `ABOBEFKCDJB.INPPOCDMDLO(index, type)` 0xD4A06F0: `value = MOOPOPLEJMA[type][index]` (the index itself when the type has no table), then `DMLIPKCKBNL.EFFAMAECGHF(type, value, true, true)` 0x8C240D0 (save item, dependent settings, save), `MAEPPPPNGJD.JFLFPNEAJFM(type, value + 1, true, false)`, `MAEPPPPNGJD.OJNOEONDIGH(type)` (apply), then UI only: `KLBHOGDMOPN` (Graphics Quality dropdown at `ctx+0x358` to Custom with its listener swapped out), `IJHOOJDJLGA` (a toast for type 6 only), `ONNIJCOKCLL`, `ctx+0x500 = 1`, `LEICDCJODLN` (refills `ctx+0x308`). Both UI helpers null-check and alive-check their rows.
- The table is `CNIOMGKAIJM.KMFKHGLKGHC`'s static `Dictionary<OJBCBBBGDMN, Dictionary<int,int>>` (index to value). `KMFKHGLKGHC.AFOGBJCGKNM(value, type)` 0x1439A600 walks it the other way and returns the value itself when nothing matches; `OHLIIIAOFJD` calls it on `KEKDFKOAMGF(type)` to pick the shown index. It initialises the table first (`DHIFLGIEAHH`).
- So gi-dlss picks a stored value by `AFOGBJCGKNM` then `INPPOCDMDLO` on the live settings context, exactly a user's pick; there is no context outside Settings. The handler throws on an unknown index before it writes, but its UI helpers refresh `ctx+0x308`/`ctx+0x358` with only alive checks, so it is called only while the Graphics tab is selected (`ctx+0x54C == 2`).
- Row parts: `MonoBaseSettingItem.ADHFKEKHBBJ` +0x30 is the active flag `SetSettingActive` writes (CanvasGroup alpha 0.5 and `interactable`); `MonoDropdownSetting._description` +0x38 is the label Text. `Dropdown.captionText` can be written without touching `m_Value` or `onValueChanged`.

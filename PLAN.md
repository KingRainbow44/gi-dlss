# Real DLSS in Genshin Impact: Feasibility, Limits, and How to Get Past Them

*Recap of a design discussion, 2026-12-04. No code has been written. This document explains what is possible, what stands in the way, and how each obstacle can be overcome. Windows is the main platform. Linux is covered as a secondary target.*

---

## 1. Short answer

**Yes. Real DLSS is possible in Genshin Impact.**

"Real DLSS" here means NVIDIA's actual DLSS model, run through NVIDIA's own DLSS library (NGX), with the same inputs an official integration provides:

| DLSS input | Where it comes from in Genshin |
|---|---|
| Color at render resolution | The game's FSR 2 mode already renders at a lower internal resolution |
| Depth buffer | Present (FSR 2 needs it too) |
| Motion vectors | Present (`_CameraMotionVectorsTexture`, `MotionVectorGbuffer` exist in the binary) |
| Camera jitter offsets | Present (FSR 2 needs them too, and they are readable from FSR 2's settings buffer) |
| Render and display resolution | Present (also in FSR 2's settings buffer) |
| Exposure | Readable from FSR 2's settings (`fPreExposure`), or DLSS can calculate it automatically |

Since version 3.2, Genshin has computed every input DLSS needs, because it ships **AMD FSR 2**. That was the hard part of any DLSS integration, and the game already does it. The rest of the work is:

1. getting our code into the process,
2. finding FSR 2's GPU work and running DLSS in its place,
3. **improving the game's inputs** so DLSS performs better than the game's own FSR 2,
4. **hooking the game's own code** for context the graphics layer can't provide,
5. **re-finding those hooks every game version**,
6. **frame generation and multi frame generation (a priority):** a Direct3D 12 device running alongside the game hosts NVIDIA's frame generation through Streamline, NVIDIA's SDK that games use to integrate DLSS. MFG Unlocker can sit on top of that to extend multi frame generation to older RTX cards (§7.3).

With all six, the result can match or beat a native integration, including DLSS frame generation and multi frame generation.

---

## 2. What was found on the actual install

These come from inspecting a real Genshin install (game version 7.2):

| Finding | Meaning |
|---|---|
| Engine: **Unity 2017.4.30f1** (heavily customised by HoYoverse) | Old Unity. It predates Unity's own built-in DLSS support (2021.2+), so there is no hidden DLSS to switch on. |
| `GenshinImpact.exe` is **451 MB** and ships with **`mhypbase.dll`** | The engine is built into the exe, and the exe is protected: code is encrypted and decrypted at runtime, with integrity checks. |
| **No separate FSR 2 library** (no `ffx_fsr2_api_x64.dll` or similar) in the game folder or `Plugins/` | FSR 2 is built into the protected exe. |
| Strings: `_CameraMotionVectorsTexture`, `MotionVectorGbuffer`, `_MotionVectorGbufferOut`, `MOTIONVECTORS`, `avatarMotionVectorThresh` | The game produces motion vectors, with special handling for characters. |
| String: `HalfResMotionVector` | Suggests that at least some motion vectors are rendered at half resolution. This is a likely quality limit for both FSR 2 and DLSS. |
| Graphics API: **Direct3D 11** | DLSS upscaling supports D3D11 directly. DLSS Frame Generation does not (see §7). |
| XXMI (3DMigoto for Genshin) and an FPS unlocker are installed and work | Code can already be loaded into the process and hook D3D11, and game memory is already patched every version by community tools. |

Public history: FSR 2 arrived with **version 3.2 (Nov 2022)**, which replaced SMAA and TAA on PC. After complaints, HoYoverse said it would restore SMAA. The current anti-aliasing menu still needs checking in-game.

---

## 3. Why existing tools don't already do this

**OptiScaler** is the standard tool for swapping one upscaler for another. It works by intercepting the game's calls to a separate FSR 2, XeSS or DLSS library and redirecting them. Genshin has no such library because FSR 2 is built into the protected exe, so there are no calls to intercept. No public report of OptiScaler working with Genshin was found.

**NVIDIA's DLSS override in the NVIDIA App** only upgrades DLSS in games that already have it. Genshin doesn't.

So a dedicated tool is needed.

---

## 4. Architecture overview

The tool has five layers. Only the first one depends on the platform.

```
┌──────────────────────────────────────────────────────────────┐
│ 1. Loader          gets our DLL into GenshinImpact.exe       │
├──────────────────────────────────────────────────────────────┤
│ 2. Graphics layer  hooks D3D11: sees every draw, dispatch,   │
│                    resource, shader and sampler              │
├──────────────────────────────────────────────────────────────┤
│ 3. Engine layer    hooks game/Unity functions in the exe:    │
│                    camera, jitter, render stages, UI pass,   │
│                    cuts, menus                               │
├──────────────────────────────────────────────────────────────┤
│ 4. DLSS backend    NGX on D3D11 (upscaling/DLAA), D3D12      │
│                    side device + Streamline for FG/MFG,      │
│                    Reflex; optional MFG Unlocker layer       │
├──────────────────────────────────────────────────────────────┤
│ 5. Version layer   per-version signature database, version   │
│                    detection, graceful fallback              │
└──────────────────────────────────────────────────────────────┘
```

The graphics layer handles everything that can be inferred from the D3D11 command stream. The engine layer adds what can only be known from the game itself. Each is useful alone: the graphics layer alone already gives working DLSS, and the engine layer improves it.

---

## 5. Limits, and how to get past each one

### 5.1 "There's no upscaler library to replace"

**Get past it by recognising FSR 2's GPU passes directly.**

FSR 2 is a fixed sequence of roughly 6–8 compute passes, depending on its version (luminance pyramid, reconstruct and dilate, depth clip, lock, accumulate, sharpen). In D3D11 these show up as compute shaders created once and run every frame.

- **Identify them** when the game creates compute shaders: by bytecode hash, and more robustly by **the layout of FSR 2's settings buffer**. That layout is fixed by the FSR 2 version, not by Genshin, so it survives game patches.
- **Read the inputs** from that settings buffer: render size, display size, jitter offset, motion vector scale, pre-exposure, frame time, field of view, and the depth conversion values. The textures bound to the passes give color, depth, motion vectors and the output target.
- **Replace the work:** skip FSR 2's passes and run DLSS once, writing to FSR 2's output texture. Everything after it (post-processing, UI) carries on unchanged.

Result: **DLSS upscaling, and DLAA at render scale 1.0**, with no engine knowledge needed.

### 5.2 "DLSS is only as good as the game's inputs"

**Get past it by changing the game's rendering through the graphics layer.**

Controlling every D3D11 call means we can change what the game renders, not only read it:

| Input flaw | Fix |
|---|---|
| Half-res motion vectors | Replace the motion-vector shader with a full-res version, or upscale motion vectors using depth before DLSS reads them. |
| Particles, water, foliage and VFX write no motion vectors (main cause of ghosting) | Add motion-vector output to those shaders. Fill any remaining gaps with camera motion worked out from depth and the camera matrices. |
| No reactive or transparency mask | Draws with blending on are almost always effects. Mark them into a mask and pass it to DLSS as `BiasCurrentColor`, so DLSS trusts the current frame more there. |
| Textures blurry at lower render resolution | Apply NVIDIA's recommended texture LOD bias, `log2(renderWidth / displayWidth) − 1.0`, when samplers are created (`CreateSamplerState`). |
| Short jitter pattern | Replace it with a Halton sequence of NVIDIA's recommended length, about `8 × (display/render)²` phases. Write it into the projection matrix (graphics layer) or set it directly (engine layer, §6). |
| DLSS sits after some post-processing | Move DLSS earlier, onto linear HDR color before bloom and tone-mapping, which is where it works best. |
| No clean frame for frame generation | Copy the frame just before the UI pass starts. |

Result: **better inputs than the game's own FSR 2**, roughly matching a careful native integration.

### 5.3 "The graphics layer sees draw calls, not meaning"

**Get past it by hooking the game's own code (§6).**

Fingerprints and heuristics work, but they guess. Engine hooks give the actual answers: what the camera is, when a cut happens, where the UI starts, which objects are particles.

### 5.4 "Hooks break every patch"

**Get past it with a per-version update process (§8).**

Genshin ships a major version roughly every 6 weeks, plus hotfixes. The FPS unlocker already shows that updating each version is sustainable. The tool is built around that from the start: pattern-based signatures, a per-version database, automatic detection, and a safe fallback.

### 5.5 "Direct3D 11 can't do DLSS Frame Generation"

**Get past it with a hidden Direct3D 12 device running a standard Streamline frame-generation setup (§7.2).** This is now core to the project, not optional.

### 5.5b "Frame generation is limited to newer GPUs"

NVIDIA limits DLSS frame generation to RTX 40 and newer, and multi frame generation to RTX 50. **Get past it with MFG Unlocker (§7.3)**, which extends multi frame generation to RTX 20, 30 and 40 cards in games that use Streamline's frame generation. GI_DLSS provides exactly that kind of setup.

### 5.6 "Anti-cheat may block loading"

**Get past it using existing community loaders. This is a deliberate boundary.**

On Windows the game's anti-cheat includes a kernel driver and is much more aggressive than under Wine. Even with ban risk ignored, it can stop an injected DLL from loading, or crash the game when it finds one.

- The tool **loads through an existing community loader** (XXMI's injector, or the same route the FPS unlocker uses). These already get past the protection and are maintained every version by their own communities.
- **Out of scope for this project:** building components whose purpose is to disable, avoid or hide from the anti-cheat (integrity-check bypasses, hiding hooks from scans, driver-level workarounds). Such components work the same for a cheat as for a graphics mod. If a needed hook can't survive the game's integrity checks, that hook is dropped and the graphics layer covers the gap.
- Engine hooks are installed **after** the game has decrypted its code, through the same entry point the loader already provides.

---

## 6. Engine-layer hooking

### 6.1 What it adds over the graphics layer

| Engine knowledge | What it improves |
|---|---|
| Exact view and projection matrices for the current and previous frame | Exact camera motion for filling motion-vector gaps; no matrix guessing from buffers |
| Control of the jitter at its source | Our Halton sequence goes in directly, consistent with every pass that uses it |
| **Camera cuts**, cutscene starts, teleports, menu open/close | Tell DLSS to reset its history (`Reset` flag), which prevents ghosting across cuts. This is the biggest gain from engine hooks. |
| Render-stage boundaries (opaque done, transparents, post, UI start) | Exact placement of DLSS and of the pre-UI copy; no pass fingerprinting needed |
| Which renderers are particles, VFX or transparent | An exact reactive and transparency mask instead of a blend-state guess |
| The game's render-scale and quality settings | Keeping DLSS quality modes and the game's render scale in sync; reading or setting the mip bias where the engine stores it |
| Auto-exposure value | Exact exposure for DLSS |
| Pause, loading screens, minimised window | Skip DLSS and frame generation when nothing useful is on screen |

### 6.2 What gets hooked

Two kinds of code live inside the exe:

- **Unity engine code** (C++, built into the exe). Camera setup, the render loop, command buffers and render-target management. Unity 2017.4's structure is publicly understood, which helps find the hooks even in a customised build.
- **Game code** (C# compiled to native code by Unity's IL2CPP). Gameplay-side camera control, cutscene and menu state, graphics settings. Its metadata is encrypted and its names are obfuscated.

Preferred targets are in **engine code**, which changes less between versions than game code.

### 6.3 How hooks are found

- **Byte-pattern signatures** instead of fixed addresses. Each hook is a byte pattern with wildcards around stable instruction sequences, so small code shifts don't break it.
- **Anchors that survive obfuscation:** shader property names (`_CameraMotionVectorsTexture`, `MotionVectorGbuffer`, etc.), log and assert strings, D3D11 call sites, and known Unity 2017 code structure.
- **Cross-checking with the graphics layer.** For example, a candidate camera hook is confirmed if its matrices match the constant buffers the D3D11 layer sees in the same frame.
- **Work on the decrypted code in memory**, since the file on disk is encrypted. Reverse-engineering uses a memory snapshot of the running game, taken through the same loader entry point.

---

## 7. DLSS feature set

### 7.1 Feature matrix

| Feature | Possible? | How |
|---|---|---|
| **Super Resolution** (upscaling) | **Yes** | NGX on D3D11, in FSR 2's place |
| **DLAA** | **Yes** | Same, at render scale 1.0. Likely the biggest visible gain, because Genshin is light for an RTX 5060 and FSR 2 and SMAA shimmer. |
| **Latest model and presets** (transformer model, quality modes) | **Yes** | Chosen when DLSS is created. A newer DLSS library can be dropped in. |
| **Frame Generation (2x)** | **Yes, priority** | Hidden D3D12 device + Streamline (§7.2), needs the pre-UI frame copy. Officially RTX 40 and newer. |
| **Multi Frame Generation (3x/4x)** | **Yes, priority** | Same setup. Officially RTX 50. |
| **FG/MFG on older RTX (20/30/40)** | **Yes, through MFG Unlocker** | Placed on top of GI_DLSS's Streamline setup (§7.3) |
| **Reflex** | **Yes** | NVIDIA's NVAPI sleep and latency markers on D3D11. Needed once frame generation is on. |
| **Ray Reconstruction** | **No** | Genshin has no ray tracing, and adding ray tracing to a shader-based D3D11 game the way RTX Remix does for D3D8/9 games is not realistic. |
| **NVIDIA Smooth Motion** | **Yes, no modding** | Driver-level frame generation for D3D11 and D3D12 on RTX 50, enabled per game in the NVIDIA App. Lower quality (no motion vectors), but a free baseline to compare against. |

### 7.2 Frame Generation on Direct3D 11

DLSS Frame Generation officially requires D3D12 or Vulkan. The workaround is the one OptiScaler uses to offer FSR 3 Frame Generation in D3D11 games:

1. Create a **hidden D3D12 device** on the same GPU.
2. Share the needed textures between D3D11 and D3D12: the final frame, the **pre-UI copy**, depth and motion vectors. Synchronise with shared fences.
3. Set up **Streamline** with its frame-generation plugin on the D3D12 side, the same way a native D3D12 game would: Streamline-wrapped swap chain, per-frame tagging of the depth, motion-vector, hudless-color and UI-color textures, camera constants, Reflex markers.
4. Present from that D3D12 swap chain, which replaces the game's.
5. Use the engine layer's cut and menu signals to reset frame generation, and pause it on loading screens.

**Why a standard Streamline setup matters:** a normal Streamline frame-generation setup is exactly what other tools look for. It gets NVIDIA's own 2x frame generation on RTX 40 and multi frame generation on RTX 50 directly, and it gives MFG Unlocker (§7.3) the setup it needs for older RTX cards.

OptiScaler shows the D3D11 → D3D12 bridge works for FSR 3 frame generation. **Doing the same for DLSS frame generation through Streamline hasn't been shown publicly.** Since frame generation is a priority, this is the first thing to prove (§10).

**Inputs that matter more for FG than for upscaling:**
- **The pre-UI frame and a separate UI layer.** Without them, damage numbers, the minimap and dialogue text smear in generated frames. The graphics layer can find where the UI starts. Engine hooks make it exact.
- **Motion vectors for everything.** Particles and VFX without motion vectors produce visible tearing in generated frames, so the motion-vector fixes in §5.2 become important.
- **Cut and menu resets.** Frame generation across a camera cut produces one badly wrong frame. Engine-layer cut detection (§6.1) matters most here.

**Frame rate:** Genshin caps at 60 fps unless unlocked. Frame generation works on top of the cap (60 rendered → 120/180/240 shown), but responsiveness follows the rendered frame rate. Unlocking the base frame rate (the FPS unlocker already does this) gives better latency and fewer artifacts. Reflex is required.

### 7.3 MFG Unlocker (older-GPU frame generation)

[MFG Unlocker](https://github.com/dashdogy/MFG-Unlocker) (MIT for its own code, v1.7.x at the time of writing) is a Windows x64 proxy DLL that:

- **unlocks DLSS multi frame generation (up to 6x, plus a dynamic mode that follows a target frame rate) on RTX 20, 30 and 40 cards.** On RTX 50 it only adds controls. On RTX 30 it uses the driver's frame-pacing (flip metering) path. **It needs the game to already use Streamline's frame generation**,
- **offers a vendor-neutral mode, "XeMFG":** Intel's XeSS multi-frame model ported to run on any GPU, including AMD. Standalone it needs D3D12 or Vulkan plus DLSS, XeSS or FSR 3.1+ upscaling inputs. It also requires the user to supply Intel's XeSS frame-generation libraries,
- does **not** support D3D11 frame generation by itself (that normally goes through OptiScaler).

**How it fits:** Genshin (D3D11) → GI_DLSS (DLSS upscaling + D3D12 side device + Streamline frame generation) → **MFG Unlocker** sees a standard Streamline frame-generation setup and unlocks multi frame generation on older RTX cards. The XeMFG mode is a possible fallback for non-NVIDIA GPUs, fed by GI_DLSS's DLSS inputs.

**Depend on it, or bake it in?** Depend on it first, as a separately loaded, optional module. Consider a vendored fork later.

| | Depend (separate module) | Bake in (vendored fork) |
|---|---|---|
| Licence | No issue | MIT allows it, but the embedded Intel XeSS data carries Intel's licence, and its runtime patching of NVIDIA's DLLs must stay runtime-only (no redistributed modified NVIDIA files) |
| Upkeep | Its authors track NVIDIA DLL and driver changes; we track Genshin versions. Two separate update cycles, each maintained by its own owners. | We take on both update cycles: Genshin every ~6 weeks **and** NVIDIA DLSS/driver releases. |
| Loading | Its usual install is a proxy DLL in the game folder, which Genshin's protection may reject | Its code loads through GI_DLSS's loader, avoiding the proxy-DLL step |
| Maturity | A young project (≈47 commits, 3k+ stars, frequent releases), with stated crashes and black screens in some games; antivirus false positives in v1.7.1 | Same code, plus our changes |

**Known risks before relying on it:**
- **Anti-cheat:** its docs say it is *not supported in games with anti-cheat* and list reported problems in **Zenless Zone Zero**, which uses the same HoYoverse protection family as Genshin. This is the biggest open question. Loading its code through GI_DLSS's existing loader (the main reason to consider baking it in) might avoid it, but that is unproven. This doesn't change the boundary in §5.6: we don't build anti-cheat workarounds to make it fit.
- **Streamline setup from a plugin:** MFG Unlocker expects the game to set up Streamline. Here a DLL inside a D3D11 game does it, which is unusual and must be tested.
- **Quality on older cards:** frame generation runs on tensor cores, and older generations have much less tensor throughput, so each generated frame costs more. Higher multipliers on older cards may cost more than they gain. Expect lower practical multipliers there.
- **Platform:** Windows only. Under Wine/Proton it is mentioned only in passing.

---

## 8. Per-version updates

### 8.1 Update cadence

- Major versions roughly **every 6 weeks**, with occasional hotfixes in between.
- Each update can move engine and game code (breaking engine hooks) and can recompile shaders (changing shader hashes).
- The FSR 2 settings-buffer layout only changes if HoYoverse upgrades FSR itself, so graphics-layer detection is expected to survive most patches.

### 8.2 Version detection

On startup the tool identifies the game build from:
- the version string the game writes (e.g. `OSRELWin7.2.0` in its saved settings), and
- a hash of the exe or key code regions after decryption.

It then loads the matching entry from the **signature database**.

### 8.3 Signature database

One entry per game version, containing:
- byte patterns (or resolved offsets) for each engine hook,
- shader fingerprints for passes modified at the graphics layer (motion vectors, particles, UI start),
- any version-specific notes (moved settings fields, changed render order).

### 8.4 Graceful fallback

If any engine hook fails to resolve on a new version, the tool **drops to graphics-layer-only mode** instead of failing:

| State | What still works |
|---|---|
| All hooks resolved | Everything: exact cuts, exact masks, exact pre-UI copy, Frame Generation |
| Engine hooks missing | DLSS/DLAA via FSR 2 detection, heuristic masks, cut detection from camera-matrix jumps |
| FSR 2 detection fails too (e.g. FSR upgraded) | DLSS disabled; the game runs unmodified |

A patch can lower quality until it is updated, but it should never leave the game unplayable.

### 8.5 Update workflow per version

1. Take a memory snapshot of the decrypted new build.
2. Run the offline signature scanner against it. Most patterns should still match.
3. Re-find any failures from the anchors in §6.3.
4. Re-check shader fingerprints. Rebuild any modified shaders whose originals changed.
5. **Regression check:** compare frame captures of fixed test scenes (a fixed camera, a fast pan, particle-heavy combat, a cutscene cut, a menu transition) against the previous version.
6. Publish the new database entry. The tool binary itself rarely needs to change.

---

## 9. Platforms

### 9.1 Windows (main platform)

- **Loading:** an existing community loader (§5.6).
- **Graphics layer:** D3D11 hooks set up through the loader. This is the same level 3DMigoto/XXMI already hooks at.
- **DLSS:** NGX on D3D11 directly against NVIDIA's driver. Updates and presets work immediately.
- **Frame Generation:** the D3D12 side device (§7.2).
- **Tools:** Nsight Graphics, PIX and RenderDoc for capturing a whole frame, if the protection allows them. Otherwise 3DMigoto's frame dump. This is the main reason reverse-engineering happens on Windows.

### 9.2 Linux (secondary)

The same tool runs under Wine/Proton with two possible ways in:

- **Same DLL, same loader.** XXMI already works under Wine, and the game's protection is weaker there (the kernel driver doesn't load).
- **Modified DXVK.** DXVK *is* the game's `d3d11.dll` under Proton and already sits inside the process, so the graphics layer could live inside a custom DXVK build with no injection. Engine hooks still need the loader.

Linux-specific notes:
- DLSS on D3D11 depends on **dxvk-nvapi** and Wine's NGX bridge (Proton's NVAPI support must be on). It works, but there are more layers to break than on Windows.
- Frame Generation through a D3D12 side device would run through vkd3d-proton. This is untested and the least certain part on Linux.
- Debugging tools are weaker, so per-version reverse-engineering should be done on Windows and the results reused.

---

## 10. Suggested order of work

Not a fixed plan, but the order that reduces risk soonest:

Frame generation and multi frame generation are priorities, so the riskiest frame-generation pieces come right after the basic DLSS swap.

1. **Investigation.** Log compute shader creation and dispatches. Confirm FSR 2's passes, read its settings buffer, record texture formats and sizes. Also find where the UI pass starts. *If this fails, everything after it is blocked.*
2. **DLSS / DLAA swap.** Replace FSR 2's passes with DLSS. Graphics layer only.
3. **Frame-generation bridge.** Hidden D3D12 device, shared textures, Streamline frame generation and Reflex, presenting through the D3D12 swap chain. Prove 2x on RTX 40 and multi frame generation on RTX 50. *This is the most experimental step, so it comes this early.*
4. **MFG Unlocker check.** Confirm it loads in the Genshin process and recognises GI_DLSS's Streamline setup on an RTX 20/30/40 card. Load it as a separate module first (§7.3).
5. **Pre-UI capture and UI separation** for clean generated frames.
6. **Assess.** Play and list the remaining artifacts in both upscaling and generated frames.
7. **Input fixes at the graphics layer,** in order of how visible they are: particle and VFX motion vectors (most important for frame generation), reactive mask, mip bias, jitter sequence.
8. **Engine hooks:** camera cuts and resets for DLSS and frame generation first, then exact render stages and the UI start, then exact masks.
9. **Version layer:** signature database, version detection, fallback, the regression check (including frame-generation test scenes). Ideally built before the first patch arrives.
10. **Linux port** (DXVK build or the same DLL under Wine). Frame generation there is the least certain part.
    *Status: the same DLL under Wine/Proton, with `scripts/linux/install.sh` and Wine-specific error messages; not yet
    tested on Linux hardware (docs/LINUX.md).*

---

## 11. What stays impossible or out of scope

| Item | Reason |
|---|---|
| Ray Reconstruction | No ray tracing in the game to clean up |
| Zero upkeep | Every version can break engine hooks and shader fingerprints. This is managed (§8), not removed. |
| Fixing everything at the source | We can rewrite shaders and steer the renderer, but not rebuild the engine. Some artifacts may only be reduced, not removed. |
| Anti-cheat circumvention | Deliberately out of scope (§5.6). Loading relies on existing community loaders. |
| Guaranteed MFG Unlocker compatibility | Its docs exclude anti-cheat games and report HoYoverse (ZZZ) trouble. Older-GPU multi frame generation depends on it working in Genshin's process. |
| Guaranteed loading on Windows | Depends on those loaders keeping up with each version |
| Account safety | Any third-party tool breaks HoYoverse's terms of service. This was set aside for this discussion, but it doesn't go away. |

---

## 12. Glossary

- **DLSS SR:** DLSS Super Resolution. AI upscaling from a lower internal resolution.
- **DLAA:** DLSS at native resolution. AI anti-aliasing with no upscaling.
- **NGX:** NVIDIA's runtime that loads and runs DLSS.
- **Frame Generation / MFG:** DLSS inserting AI-generated frames between rendered ones (Multi Frame Generation inserts several, RTX 50 only).
- **Reflex:** NVIDIA's latency-reduction API.
- **Jitter:** a tiny per-frame camera offset that lets a temporal upscaler rebuild detail over several frames.
- **Motion vectors:** a per-pixel record of how far each point moved since the last frame.
- **Reactive / transparency mask:** marks pixels (particles, effects) where the upscaler should trust the current frame over its history.
- **Mip bias:** a texture sharpness setting. A negative bias keeps textures sharp at lower render resolutions.
- **Signature:** a byte pattern used to find a function in a changed binary without fixed addresses.
- **IL2CPP:** Unity's system for compiling C# game code to native code.
- **DXVK / dxvk-nvapi:** Linux translation layers: D3D11 to Vulkan, and NVIDIA's NVAPI (needed for DLSS) under Wine.

---

## Sources

- [MFG Unlocker (GitHub)](https://github.com/dashdogy/MFG-Unlocker): README, docs/xemfg.md, docs/compatibility.md, docs/troubleshooting.md
- [OptiScaler (GitHub)](https://github.com/cdozdil/optiscaler) and [manual installation wiki](https://github.com/optiscaler/OptiScaler/wiki/Manual-Installation)
- [GamesRadar: Genshin 3.2 anti-aliasing changes](https://www.gamesradar.com/genshin-impact-32-made-the-game-look-and-run-worse-for-some-players)
- [NME: Genshin to restore AA options on PC](https://www.nme.com/news/genshin-impact-to-restore-anti-aliasing-options-on-pc-after-player-backlash-3342175)
- [Siliconera: SMAA returning on PC](https://www.siliconera.com/genshin-impact-smaa-anti-aliasing-will-return-on-pcs/)
- Local inspection of the installed game (version 7.2): binary strings, Unity version, bundled DLLs, saved graphics settings.

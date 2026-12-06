# gi_dlss.dll C API (version 2)

Other mods in the process ("clients") find gi-dlss with `GetModuleHandleW(L"gi_dlss.dll")` and resolve these exports
with `GetProcAddress`. Installed as the game's proxy, the module is named `Astrolabe.dll`: when `gi_dlss.dll` is not
loaded, try `GetModuleHandleW(L"Astrolabe.dll")` and use it only if it exports `GiDlss_GetApiVersion`. With both
loaded, either works: the copy that stays idle forwards every call to the one running. All functions are `extern "C"`
(`__cdecl` = the x64 calling convention), thread-safe unless noted. A client never links against gi-dlss, so either
DLL can load first: poll until the module shows up, and use it only when `GiDlss_GetApiVersion()` returns 2.

```c
// 2 for this document. Bump on any incompatible change.
uint32_t GiDlss_GetApiVersion(void);

// Bit flags, read at any time.
#define GIDLSS_CAP_SR_AVAILABLE   0x1  // NGX initialised and DLSS SR usable on this GPU/driver
#define GIDLSS_CAP_FG_AVAILABLE   0x2  // Streamline DLSS-G loaded and supported
#define GIDLSS_CAP_FG_ACTIVE      0x4  // DLSS-G generated frames within the last second (paused while unfocused)
#define GIDLSS_CAP_SR_ACTIVE      0x8  // at least one FSR 2 instance was replaced by DLSS in the last second
#define GIDLSS_CAP_FG_PRESENTING  0x10 // gi-dlss presents the game through its own D3D12 swap chain
uint32_t GiDlss_GetCapabilities(void);

// A client mod takes over presentation, frame pacing and render sizes. While on, gi-dlss suspends frame
// generation, the Target FPS limiter/VSync management, Render Resolution management and the display-resolution
// world UI layer. DLSS SR keeps replacing every FSR 2 instance. Each change resets every DLSS history.
void GiDlss_SetClientOverride(int32_t active);

// Render size NGX recommends for an output size. quality: 0 DLAA, 1 Quality, 2 Balanced, 3 Performance,
// 4 Ultra Performance, -1 = gi-dlss's configured mode (Quality for an unknown or legacy "auto" mode).
// Returns 0 on success, -2 for a null render_width/render_height, -1 if SR is unavailable (DLAA included),
// gi-dlss is disabled in its config, or quality is outside -1..4.
int32_t GiDlss_GetOptimalRenderSize(uint32_t output_width, uint32_t output_height, int32_t quality,
                                    uint32_t* render_width, uint32_t* render_height);

// Overrides the quality mode used for instances whose output size matches; same numbering as above, -1 clears it,
// other values are ignored. A mode that doesn't fit the game's render size falls back to the one its ratio implies.
void GiDlss_SetQualityForOutputSize(uint32_t output_width, uint32_t output_height, int32_t quality);

// Forces a history reset on every DLSS instance at its next evaluate (camera cut, teleport, camera rebuild).
void GiDlss_RequestReset(void);
```

Version 2 introduced `GiDlss_SetClientOverride` in place of version 1's narrower switch; a client written for
version 1 sees 2 and stays away, so it never sets the override and gi-dlss keeps managing presentation: ship a client
update together with gi-dlss version 2.

## Contract with the game's FSR 2 path

gi-dlss replaces the game's FSR 2 passes on the D3D11 command stream. A camera opts in by running FSR 2: PostProcessLayer
`antialiasingMode = 5` with its render size set. For the main camera the game does this from Settings > Graphics >
Anti-Aliasing = FSR 2 (which gi-dlss picks in Settings while DLSS is on and restores when it goes off) plus the render
scale; a client can do it for cameras of its own. The DLSS output lands in the
texture FSR 2 would have written, so everything after it (the context's final blit, UI, a client's own blits) is
unchanged.

While gi-dlss manages it (on, Upscaler DLSS, SR available, Anti-Aliasing FSR 2, no client override), the main camera's
render scale comes from the DLSS mode, not the user's Render Resolution pick: gi-dlss answers the game's own scale
getter with the mode's NGX ratio and never writes the stored setting. Under a client override the scale is the game's
again. Quality overrides from `GiDlss_SetQualityForOutputSize` apply with or without a client override.

## What a client may do

- **Take over.** Call `GiDlss_SetClientOverride(1)` when the client starts driving presentation (or on its first
  frame after gi-dlss shows up) and `GiDlss_SetClientOverride(0)` when it stops.
- **Put its own cameras into FSR 2.** Set a camera's `PostProcessLayer` to `antialiasingMode` 5 with its inner
  resolution from `GiDlss_GetOptimalRenderSize(output size, mode)`, and gi-dlss replaces that camera's FSR 2 pass with
  DLSS. Only offer this once `GIDLSS_CAP_SR_AVAILABLE` is set; until then, run the game's TAA.
- **Pick the quality per output.** `GiDlss_SetQualityForOutputSize(width, height, mode)` evaluates every instance of
  that output size with that mode, whatever the main camera uses. Pass `-1` for the size when leaving DLSS.
- **Reset history** with `GiDlss_RequestReset()` on a switch into DLSS, a new render size or mode, a rebuild of its
  cameras, and view jumps such as teleports.
- **Fall back** to TAA when the game rewrites mode 5 (it does when the inner sizes differ), when gi-dlss drops
  `GIDLSS_CAP_SR_AVAILABLE`, or when `GiDlss_GetOptimalRenderSize` fails.
- **Draw an overlay on D3D11.** With gi-dlss and `d3d11.dll` loaded, hook the game's D3D11 Present rather than
  attaching to D3D12: `GIDLSS_CAP_FG_PRESENTING` (0x10) means gi-dlss presents through its own D3D12 queue and
  Streamline swap chain, which belong to gi-dlss.

## What gi-dlss guarantees

1. `GIDLSS_CAP_SR_AVAILABLE` is set as soon as NGX is initialised, before any FSR 2 instance exists, so a client
   waiting for the bit before switching its cameras into FSR 2 sees it even while the main camera runs SMAA.
2. `GiDlss_SetQualityForOutputSize` and `GiDlss_GetOptimalRenderSize` share one numbering: `-1` clears the override
   (or picks gi-dlss's configured mode), `0` is DLAA, `1`-`4` Quality to Ultra Performance.
3. Several FSR 2 instances per frame, of the same or different output sizes, each get their own NGX feature, history
   and jitter, keyed by output texture. Jitter, sizes and resets are read from each instance's own FSR 2 settings
   buffer.
4. A feature is recreated when its render size, output size or quality mode changes, and dropped when its output
   texture has not been seen for a while. Output textures may be destroyed and recreated at any time, and the same
   pointer may come back as a different texture.
5. The output texture needs no `D3D11_BIND_UNORDERED_ACCESS`: DLSS evaluates into its own UAV texture and copies
   into it, in the same typeless family (for example `R8G8B8A8_TYPELESS` with `_SRGB` views) and with the encoding
   FSR 2 would write.
6. Odd render sizes work (the game passes them through in mode 5); the optimal render size is at most the output
   size.
7. Mip bias and any other state derived from a render/display ratio is per instance, so outputs with a ratio other
   than the main camera's get their own.
8. `GiDlss_SetClientOverride` is a level: `0` without a `1` in effect is fine, and `1` may repeat.
9. A client may inline-hook `ID3D11DeviceContext` slots 33, 34, 36, 50 and the draw slots. gi-dlss's hooks on the
   same functions chain, and if gi-dlss rewrites vtable entries, each slot still points at a distinct function.
10. gi-dlss stays loaded for the life of the process, so cached function pointers stay valid.
11. Loaded before the game's first frame, gi-dlss is visible to a client that picks its overlay backend once at
    that frame. A client that sees `d3d12.dll` first without gi-dlss may otherwise pick D3D12.
12. The hidden window the game's D3D11 swap chain moves to while frame generation runs is a child of the game
    window, so an overlay that only draws on swap chains whose `OutputWindow` is the game window or has it as its
    `GA_ROOT` ancestor keeps drawing. gi-dlss presents the D3D11 back buffer after the hooks on the game's Present
    have drawn into it.

A client that empties the main camera during its override (a culling mask that renders nothing, for example) still
gets that camera upscaled if the game is set to FSR 2.

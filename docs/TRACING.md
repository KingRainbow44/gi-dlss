# Tracing the render path

Used to find the shader hashes and bindings in `[version.shaders]` when a game update changes them.
Everything here is off unless `[trace] enabled = true` in `%APPDATA%\Genshin Impact\gidlss\config.toml`.

## Switches (all files live in the data folder `%LOCALAPPDATA%\Genshin Impact\gidlss`)

| What | How | Output |
|---|---|---|
| Shader catalogue | `[trace] enabled = true` | `logs/shaders.log`: one line per created shader (kind, DXBC hash, cbuffer/binding names when reflection survives) |
| Shader bytecode | `[trace] dump_shaders = true` | `logs/shaders/<hash>.dxbc`, disassemble with `fxc /dumpbin <file> > out.asm` |
| Frame trace | create an empty `capture.trigger` | `logs/trace-N.log`: every draw/dispatch/copy/clear for `frames` frames with shaders, SRVs, RTVs, viewports |
| Constant dumps | list hash prefixes in `trace_focus.txt` (one per line, optional `frames=N`), then trigger a capture | raw VS/PS cbuffer floats for draws using those shaders |
| Game image | create `dump.trigger` | `logs/GenshinImpact.dump`, the decrypted in-memory image for `gi_dlss_sigscan` |

The trigger files are polled every 60 frames and deleted when picked up.

## Finding the passes after an update

Unity strips reflection from vertex and pixel shaders, so passes are recognised by the DXBC container hash
(bytes 4..20), which is stable across launches and changes only when the shader source changes.

1. Set FSR 2 in the game's graphics settings, enter the world, trigger a capture.
2. In the trace, find the draw with two display-size render targets where RT1 is `R8G8B8A8_TYPELESS` with
   RT|SRV|UAV bind flags and seven SRVs: that pixel shader is `fsr2_pass`. Check the slots against
   docs/FINDINGS-7.2.md (colour, LUT, depth, motion, mask, previous status, previous history).
3. The draw right after it, sampling RT1 into the backbuffer, is `final_blit`.
4. The four draws before it at render size that end by writing into the colour SRV are the SMAA pre-pass.
5. The full-screen draw into the `R10G10B10A2` target before the opaque pass is `camera_motion`.
6. Put the shader hashes in trace_focus.txt and capture again to confirm the cbuffer offsets
   (render size, display size and jitter for FSR 2; view-projection matrices for camera motion).
7. Write the results into a new `[[version]]` block in `config/versions.toml`; see docs/UPDATING.md.

## Debug overlay

Start the game with `-gidlss-debug` (or `--gidlss-debug`, any case; parsed once from the process command line), then
turn on **Debug overlay** at the bottom of the DLSS tab. The state lives in memory only and starts Off each launch;
there is no config key or hotkey. The overlay is English only and refreshes four times a second:

- `FPS`: rendered frames from the game's D3D11 Presents, averaged per refresh (`--` until the first full window),
  plus presented FPS (rendered times frames shown per rendered frame) while gi-dlss presents more than one frame per
  rendered frame. Under Dynamic the multiplier is the current frame's, so that product moves between refreshes.
- `Target FPS` (`dynamic N` under Dynamic MFG), then the limiter actually holding it: a Reflex frame limit in
  microseconds with the presented rate it allows, Unity's `targetFrameRate` as gi-dlss wrote it, or none.
- `Render WxH -> WxH`, the scale and the DLSS mode and preset of the desktop's DLSS instance (`other instance` when
  none matches the backbuffer, `paused: no 3D frame` while Settings or a loading screen stops rendering), or
  `DLSS idle:` with the reason; a yellow line when the managed render scale has not applied. Lines too long for the
  screen end in `~`.
- `FG`: off, failed, paused (focus, client override, or menu/no 3D frame), fixed xN or Dynamic with the current multiplier, the
  highest multiplier DLSS-G reports and whether `unlock_mfg` is on.
- `Reflex`: the configured mode and Reflex's sim start to GPU end latency (D3D12 presentation only), then G-SYNC.

It is drawn into the game's backbuffer at Present, after the hudless copy, through gi-dlss's own device context
state. With frame generation on, it also goes into the UI buffer DLSS-G reads, so generated frames keep it sharp
like the HUD; on a frame where none of the game's HUD was mirrored, DLSS-G gets no UI buffer and the panel may
smear on generated frames. Only the game's desktop swap chain gets it, never a client mod's own render targets. HDR
backbuffers are not handled: the panel assumes an SDR target.

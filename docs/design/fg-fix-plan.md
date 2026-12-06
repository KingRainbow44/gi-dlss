# Fix plan: gi-dlss FG artifacts, latency, overlay crash

## What I checked in the code

**Confirmed:**
- **Third-party overlays.** An injected ImGui overlay that picks DX12 whenever `d3d12.dll` is loaded, or lets Streamline's D3D12 chain evict its D3D11 renderer, re-initializes on the pacer thread every frame and can crash in `ImGui_ImplDX11_NewFrame`. The fix belongs to those tools: docs/API.md (guarantees 11 and 12) says what they can rely on.
- **Camera matrices.** `fg/camera.rs:111-114` applies `to_reversed_depth_clip` to matrices that are already reversed-Z D3D. I checked the math on trace-1 cb0 (c2-c5, frame 484). Row2 ≈ -4.17e-5·row3 + 0.2492, so z/w = 0.25/d - 4.17e-5: 1 at near, 0 at far. The current remap rebuilds depth b as 1-2b. Row1/p11 = (-0.009, -0.994, -0.113), and fwd×right = (+0.009, +0.994, +0.113), so `cameraUp` is negated.
- **Present sync.** `bridge.rs:848-852` passes the game's sync, and sl.log shows `SyncInterval=1`. The window is composed: SL init reports `fullscreen iFlip is 0`.
- **Reflex placement.** `slReflexSleep` and `eSimulationStart` run on the render thread at the end of `finish_frame`. `start_frame(true)` is the last call.
- **Frames in flight.** `FRAMES_IN_FLIGHT = 3` (`bridge.rs:27`).
- **Pacer stalls.** sl.log has `Pacer flush has timed out` on frames 28041-28043 (16:51:56), during a third-party overlay's DX12 churn. That overlay is a big confounder for both the artifacts and the latency complaint.
- **Measurement tool.** `C:\Program Files\NVIDIA Corporation\FrameViewSDK\bin\PresentMon_x64.exe` is installed. It is PresentMon 2.x (`--process_name`, `--track_frame_type`, input-to-photon tracking).

**New finding: possible vertical mirror between FG inputs. This blocks the camera fix.**
- `_ProjectionParams.x = -1` means Unity renders the scene RTs with a flipped projection. That stores them bottom-up in memory, and the `FinalBlit` *draw* flips the image upright into the backbuffer.
- The camera-motion shader computes `v = 1 - (y*0.5+0.5)` from the flipped matrix, so the MV and depth textures are probably bottom-up.
- `bridge.rs:682-683` copies depth/MV with `CopyResource`, while hudless and the final frame are the upright backbuffer (`capture_hudless` runs after `FinalBlit`, `sr/mod.rs:190-199`).
- If so, DLSS-G gets depth/MV mirrored against the colour. That alone would give clear bad generated frames.
- The flipped matrices are currently *consistent* with the mirrored textures. Un-flipping only the matrix (the report's fix 2) would be wrong in that case.
- Not proven. Step A0 checks it live.

**Dropped or deferred (not confirmed, or not worth it yet):**
- The UI-alpha buffer, recomputing MVs to undo quantisation, and double-buffering the FG inputs. All are optional and need DLSS-G debug or GPU traces first.
- The exact `0x28` = `pVertexShader` offset claim (no imgui source on disk). It doesn't change the fix.

---

## WP-A: gi-dlss, `crates/gi_dlss/src/fg/**` (+ `crates/gi_dlss/shaders/` if A2b)

Does not touch `sr/mod.rs`, `config.rs`, `dev.rs`, `menu/**`, `engine/**` or `il2cpp.rs`.

### A0. Orientation probe (do first, temporary)
- **Change:** in `Bridge` input copy (`bridge.rs` around `:682`), add a one-shot debug readback. Copy depth to a staging texture, then log the mean of the top 10% of rows and the bottom 10% (reversed-Z: sky ≈ 0, ground near the camera > 0).
- **Reading it:** sky at the top with the camera pitched level means the textures are upright. Large depth at the top means they are mirrored. Also log the mean MV y over a few frames while pitching the mouse up.
- **Verify:** live in game, with the result in `gi_dlss.log`. Remove the probe after.

### A1. Delete the depth remap (confirmed, high impact)
- **Change:** in `fg/camera.rs`, remove `to_reversed_depth_clip` and build `clipToPrevClip`/`prevClipToClip` from the raw matrices.
- **Comments:** fix the `CameraConstants` doc in `fg/mod.rs:24` ("GL clip space" is wrong) and the comment at `camera.rs:128`.
- **Effect:** correct camera reprojection during orbit. Less smearing and warping around the character and on edges.
- **Risk:** low.

### A2. Y orientation (confirmed matrix flip; texture fix depends on A0)
- **Detect the flip inside `camera.rs`.** The flip can be read from the matrix, so `sr/mod.rs` needs no change:
  `flipped = dot(cross(fwd, right), row1) < 0`
  When it is true, negate row 1 of both the current and previous matrices. That also corrects `cameraUp`.
- **A2a: A0 says upright.** A2 alone is the fix.
- **A2b: A0 says mirrored.**
  - Replace the two `CopyResource` calls at `bridge.rs:682-683` with a small D3D11 compute pass (new `shaders/fg_flip.hlsl`). It writes `dst[x, H-1-y] = src[x, y]` for depth, and the same for MV with `mv.y = -mv.y`.
  - The shared depth/MV textures (`create_shared_texture`, `bridge.rs:227`, created at `:712-713`) need `D3D11_BIND_UNORDERED_ACCESS`.
  - Leave `prepare.hlsl` alone: SR needs its inputs in the game's own orientation.
- **Effect:** the biggest artifact fix if A2b applies. Pitch from the mouse reprojects with the right sign.
- **Risk:** medium for A2b (a new shader and bind flags; shared-texture creation can fail if flags mismatch on the D3D12 side).
- **Verify:**
  - Static: add a `#[cfg(test)]` test in `camera.rs` that uses the trace frame 484 values (c2-c9). Assert `cameraUp.y > 0` and `up ≈ fwd×right`, that `clipToPrevClip` maps a projected static world point onto its previous-frame projection, and that identity matrices keep b in [0,1].
  - Harness: change `gl_view_proj` in `fg_harness/src/main.rs` to emit a Unity-GPU-style reversed-Z, y-flipped matrix, then run it. It should keep caps `0x16` and no `slSetConstants` warnings.
  - Live: orbit and pitch the camera with FG at 2x. Check edges and the character outline. If the dev `sl.dlss_g` is available, use the DLSS-G debug "Clip to Previous Clip Matrix Test Mode": the static scene should go quiet.

### A3. Present with sync 0 while generating (confirmed, high latency impact)
- **Change:** `bridge.rs:848-852`. When `is_generating()`, use `sync = 0` and add `DXGI_PRESENT_ALLOW_TEARING` if `self.tearing`. Keep the game's sync otherwise.
- **Effect:** about 1-3 refreshes less (6-17 ms), and DLSS-G stops queueing behind DWM.
- **Risk:** low. Borderless fullscreen without VRR may tear (NVCP vsync still wins).
- **Verify:** sl.log should show `SyncInterval=0` on the next "interpolation state changed" line.
- **Measure:** PresentMon, before and after, in game, 30 s of steady mouse panning:
  ```
  "C:\Program Files\NVIDIA Corporation\FrameViewSDK\bin\PresentMon_x64.exe" --process_name GenshinImpact.exe --track_frame_type --timed 30 --terminate_after_timed --output_file <scratch>\pm_before.csv
  ```
  - Compare `PresentMode`, `MsBetweenDisplayChange`, `MsUntilDisplayed` and `MsAllInputToPhotonLatency` (when present).
  - It needs an elevated prompt or membership in Performance Log Users.

### A4. Cap render-thread run-ahead (confirmed, medium)
- **Change:** `bridge.rs:27`, `FRAMES_IN_FLIGHT = 2`.
- **Effect:** up to about 1 frame less latency when GPU-bound, about 0 when the 60 fps cap binds.
- **Risk:** low to medium, possible fps loss when CPU and GPU are balanced. Check the fps log line.
- **Verify:** harness fps stays in range. Live, PresentMon as in A3.

### A5. Reflex telemetry (low risk, enables measurement)
- **Change:** every `STATS_LOG_INTERVAL` frames, call the already resolved `slReflexGetState` (`ffi/sl.rs:983`). Log `simStartTime→gpuRenderEndTime`, `presentStart→presentEnd` and `osRenderQueueStart→gpuRenderStart`.
- **Verify:** values appear in `gi_dlss.log`. Use them as the baseline for phase 2.

### Phase 2 (only if A3/A4 measurements still show excess latency)
- Move the Reflex sleep and `eSimulationStart` to a main-thread `PeekMessageW` hook. This is a Win32 hook, so it is allowed under the user's rule.
- Hand frame ids to the render thread through a FIFO, and remove the render-thread sleep (`bridge.rs` `start_frame(true)` → `false`). Don't take `BRIDGE` on the main thread.
- Medium effort and medium risk (nested peeks, frame-id drift). Verify live that the pump runs once per frame first.

---

## gi-dlss outside fg/**
- No change to the `d3d11/mod.rs` detours. Keep the `GetDesc`/`GetHwnd` spoof.
- No `sr/mod.rs` follow-up is needed: the flip is detected from the matrix (A2). If phase 2 later wants a "first game draw after present" marker, that hook point is in `sr/mod.rs` and becomes a small follow-up after the settings-tab workflow lands.

## User-side settings (no code)
- In-game V-Sync off.
- Borderless fullscreen instead of the 1600x900 window, for iFlip.
- Check G-Sync in NVCP. sl.log only says `GSYNC FS OFF is 1`, which is ambiguous.
- Without VRR, 60→120 on 179 Hz judders. Use a base cap of about 90, or keep the output rate at refresh/2 multiples.

## Order
1. WP-A steps A0/A1/A3/A4/A5 in parallel (disjoint files), with no third-party overlay injected while judging the FG feel.
2. A2 after A0's live result.
3. Retest live with PresentMon.
4. Phase 2 only if latency is still high.

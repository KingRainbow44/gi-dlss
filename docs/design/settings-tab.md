# gi-dlss "DLSS" settings tab: implementation spec

Assumes: a mouse-only v1, the game's Other content borrowed for the tab, and no new crates beyond `toml_edit` (already in Cargo.lock). The `GiDlss_*` C API (docs/API.md) stays as it is.

## A. Architecture

**New and changed modules (crate `crates/gi_dlss`):**

| File | Role |
|---|---|
| `src/il2cpp.rs` (new, ~400 lines) | Native calls into managed methods by resolved address, hand-rolled `List<T>` edits, strings, raw fields |
| `src/menu/mod.rs` (new, ~400) | Tab lifecycle, hooks, foreign-tab handshake |
| `src/menu/rows.rs` (new, ~250) | Row table and option mapping (string ids, see B4) |
| `src/menu/graphics.rs` | The DLSS On/Off row in the Graphics tab (`[general] enabled`) |
| `src/menu/aa_row.rs` | Anti-Aliasing picked as FSR 2 and its row hidden while DLSS runs (B7) |
| `src/engine/{mod,versions}.rs` | `SettingsMenu` struct and `bind_settings_menu()` |
| `src/config.rs` | `save()` through `toml_edit` |
| `src/sr/mod.rs` | `SrStatus` snapshot, auto_exposure made live |
| `src/fg/mod.rs` | One read-only `status()` accessor |
| `src/dev.rs` | Spawns `menu::install` at frame 600 |
| `src/gsync.rs` | Read-only NVAPI G-SYNC state for Target FPS and the debug overlay (B6) |

**Calling the game's methods on 7.2.** The exe has no exports. Every managed method the tab calls is a `[version.functions]` entry (RVA from `dump.cs` plus a pattern), resolved like the hooks into `engine::Methods`. One-line getters can't be unique alone, so their patterns span neighbouring code and may carry an `offset`. A bare `jmp` thunk is replaced by its native body, since a run of identical thunk slots can match one slot off.

- Calls are native, at the resolved address, with a null MethodInfo, as Genshin's own virtual calls pass it (vtable: 8-byte method pointers at `klass+0xD0`).
- Virtual methods are called at their declared body. `dump.cs` shows no override on the classes the settings page uses (`MonoUGCEditingDropdownSetting.get_dropdown` is the only one, UGC editor only).
- Shared generic code reads its rgctx through `MethodInfo->klass`, so `List<T>` methods are never called: `il2cpp.rs` edits `_items` (0x10), `_size` (0x18) and `_version` (0x1C) itself and grows with `Array.CreateInstance(T, n)`.
- Nothing catches a managed throw here (no SEH, anti-cheat), so every wrapper checks what would throw first: a Unity receiver must pass `op_Implicit`, indices are bounds-checked, arguments are non-null.

**`il2cpp.rs` public API:** `init(methods)`, `Obj`, `alive`, one typed wrapper per method (`text`, `set_value`, `add_dropdown_setting`, ...), `list_items`/`list_clear`/`list_push`/`list_remove_at`/`list_extend`, `string`/`read_string` (`String.FastAllocateString`, UTF-16 at +0x14), `field`/`set_field`.

**GC rule:** keep only MonoBehaviour pointers across ticks (Button, MonoSettingGroup, MonoDropdownSetting, Text). Unity roots those itself. GameObject and Transform wrappers are fetched fresh every tick, so GCHandles aren't needed. Saved strings (the old title) are kept as Rust `String`.

**Tick: no PeekMessage hook, no UIManager walk.** Two entry hooks on the settings context `ABOBEFKCDJB` (`hooks::install`, detour 0.11):
- `UpdateView()`: the game calls it every frame while Settings is open. The detour calls the original, then `menu::tick(this)`. `this` is the context, so `SingletonManager`/`inputPages`/`Tick` aren't needed.
- `ClosePage()`: the detour runs `menu::close(this)`, then the original.
- Both run on the main thread and are wrapped in `catch_unwind`.
- Other mods are expected to hook neither function, so no two hook engines share a prologue.
- A third, optional hook on `EPBMOKFNMCO()` (the Graphics tab build) adds the DLSS row; see B2.

**Install time:** the image is decrypted late, so `dev.rs` spawns `menu::install()` at frame 600 next to `verify_running_image`. `install` does this:
1. `engine::bind_settings_menu()`: resolve the function entries, copying sections only when exe size doesn't match.
2. `il2cpp::init`.
3. Install the two hooks.

**Threads and status handoff:**
- The menu runs on the main thread. SR/FG run on UnityGfxDeviceWorker and Streamline's pacer.
- The menu never takes `UPSCALER` or `BRIDGE` and never makes D3D calls.
- Settings go out through `config::save`, which swaps `CONFIG: RwLock<Arc>` (a short write lock). Render code already reads `config::get()` each frame, so changes land the next frame.
- SR status: at the end of `sr::on_present`, while `guard` is already held, build `SrStatus` every 30 frames:
  - `{ entries: Vec<{render,display,quality:i32,preset:String}>, overridden: bool }`
  - store it in `static SR_STATUS: Mutex<Option<Arc<SrStatus>>>`
  - `pub fn sr::status() -> Option<Arc<SrStatus>>` clones the Arc
  - NGX init and setup errors go into `static SR_ERROR: OnceLock<String>`, set where they are logged today
- FG status: `pub fn fg::status() -> FgStatus { swap_chain_redirected, generating, failed, client_override }`. It only reads existing atomics: `capabilities()`, `FAILED`, `CLIENT_OVERRIDE`, `GENERATING`. This is the only edit in `fg/**`.

## B. The tab

**State:** `enum Tab { Off, Idle{btn}, Entering{btn, deadline}, Bouncing{btn}, Shown{btn, rec} }` plus `ctx, view, failures`, all in `static MENU: Mutex<Option<Menu>>` (main thread only).

**Every `tick(ctx)`:**

1. **Context churn.** If `ctx` or `*(ctx+context_view)` changed, forget all state without touching old objects (they may be dead), then create the button.

2. **Create the button.**
   1. Read `tabs = *(view+page_tabs)` and `buttons = *(tabs+tabs_buttons)` (List: `_items` +0x10, `_size` +0x18).
   2. Take `BtnOther = buttons[other_tab_index]`.
   3. `Object.Instantiate(BtnOther.gameObject)` (1-arg, non-generic).
   4. Then `transform.SetParent(column, false)`, where column = `BtnOther.transform.parent` (`Menu/Content`).
   5. `name = "BtnDlss"`, `interactable = true`.
   6. The copy is never added to `_buttons`.
   7. Label: `GetComponentsInChildren(TextType, true)`, where `TextType = Object.GetType()` of `*(view+page_title)` (a real `Text`). Set `text="DLSS"` on each.
   8. `MonoLocalizedText` is not stripped in v1. Each tick, re-write the label only if `get_text != "DLSS"`. This avoids resolving an obfuscated-assembly Type. If live testing shows flicker, add a `Type.GetType("MoleMole.MonoLocalizedText, Assembly-CSharp")` + `DestroyImmediate`.

3. **Show or hide it.** `[general] enabled = false`: `SetActive(false)` on the button; a shown or pending DLSS tab leaves (B.8) and does a rebuilt select of Graphics. Nothing else runs that tick.

4. **Place it (see C).**

5. **Click.** Detect a falling edge of `get_isPointerDown` (private property, called by RVA) while `get_isPointerInside && interactable`. Then set `interactable=false` and go to `Entering{deadline=now+250ms}`.

6. **Entering.**
   - If no foreign tab is shown (C), enter now.
   - Past the deadline with a foreign tab still shown (one that never yields): do a rebuilt select of tab 0 and go to `Bouncing`. Next tick, enter; the foreign tab is expected to leave by itself once Other is hidden.

7. **Enter.**
   1. Rebuilt select: write `*(ctx+context_selected_tab) = -1`, then `tabs.UpdateSelect(other_tab_index)`.
   2. If `_otherSetting.gameObject.activeInHierarchy` is false (unsaved-change prompt): set `btn.interactable=true`, go back to Idle.
   3. Hide every item in `*(other+list_shown_rows)` whose gameObject is `activeSelf` (`SetActive(false)`) and record it.
   4. Save the `navigationRows` (`ctx+context_navigation_rows`) items, then `Clear()`. Pad Up/Down then can't edit hidden game rows.
   5. Build the DLSS Settings group below with `view.AddOtherSettingGroup()` and `set_title`. If a returned group has `onSliderSettingPreprocess` non-null, return it untouched and take another.
   6. Save the old title (`read_string`), then `title.text = "DLSS"`.
   7. Looks: `BtnOther.interactable=true`, `btn.interactable=false`.

8. **Shown.** Leave when any of these holds:
   - `_otherSetting` is not `activeInHierarchy` (another tab was picked)
   - `BtnOther.interactable==false` (Other clicked: leave, then do a rebuilt select of Other)
   - a foreign tab is shown (C; it took over: forget without touching groups or title)
   - a recorded group is `!alive` or missing from `shownRows` (Other was rebuilt under us)

   On the last case, rebuild once. After more than 5 drops in 10 s, leave and log.

   Otherwise, poll the rows.

9. **Leave (normal).**
   1. `Hide()` any of our dropdowns with `isShow`.
   2. For each of our groups: `ClearAll()`, `_otherSetting.Remove(group)`.
   3. Un-hide recorded game groups still in `shownRows`.
   4. Restore `navigationRows` (`Clear` + `Add` each).
   5. Restore the title only if it still reads "DLSS".
   6. `btn.interactable=true`.

10. **`close(ctx)` (ClosePage).** Run Leave without the reselect.

11. **Errors.** An `Err` in a tick does a best-effort Leave and `failures+=1`. At 3 failures: `Destroy(btn)`, go to `Off` for the session, log once. DLSS/FG are never touched.

**Rows: group "DLSS Settings".** All are native `MonoDropdownSetting` via `AddDropdownSetting(false,false)`. For each pooled row:
1. `onValueChanged.RemoveAllListeners()`.
2. `ClearOptions()`.
3. `AddOptions(List<string>)`. The list comes from `Activator.CreateInstance(Type.GetType("System.Collections.Generic.List`1[System.String]"))` + `Add`.
4. `set_value`, `RefreshShownValue`, `set_description`.

| Label | Options | Key | Live |
|---|---|---|---|
| Upscaler | DLSS / Off (Game FSR 2) | `upscaler.enabled` | yes |
| DLSS Mode | DLAA / Quality / Balanced / Performance / Ultra Performance | `upscaler.mode` (`dlaa`, `quality`, `balanced`, `performance`, `ultra_performance`; an unknown or legacy `auto` shows and runs as Quality) | yes, ~40 ms hitch; also sets the render scale (B5) |
| Preset | Default / J / K / L / M | `upscaler.preset` | yes, recreates |
| Auto Exposure | Off / On | `upscaler.auto_exposure` | yes, once added to `sr::Settings` (WP2) |
| Frame Generation | On / Off | `frame_generation.enabled` | On->Off live; Off->On after restart |
| Generated Frames | x2 ... x6, only up to the GPU max, then Dynamic when supported | `frame_generation.multiplier`; Dynamic writes `frame_generation.dynamic = true`, an xN pick writes the multiplier and `dynamic = false` | yes |
| NVIDIA Reflex Low Latency | Off / On / Boost | `frame_generation.reflex` | yes, the bridge re-applies `slReflexSetOptions` when it changes |

**Generated Frames:** `fg::status().max_multiplier` is `numFramesToGenerateMax + 1` from `slDLSSGGetState` (RTX 40: x2, RTX 50: up to x4), 0 until DLSS-G reports it (then all three show). A configured multiplier above it shows the last offered option and isn't written back.

**Dynamic:** `Row::switch` adds a last entry with its own bool key, offered only while `fg::status().dynamic_available`: once DLSS-G has reported its state for gi-dlss's own Dynamic (`fg/dynamic.rs`, which needs no eDynamic support), or with `nvidia_dynamic` while eDynamic is usable (`DLSSGState::bIsDynamicMFGSupported`, multi frame not capped at x2, not refused twice). Unavailable, `dynamic = true` shows the fixed multiplier, which is what runs. `Row::offer()` is snapshotted when the dropdown is built, and `Row::labels`/`index`/`edits(index, offer)` map against that snapshot, so a cap or support change while Settings shows can't turn an xN pick into Dynamic or push the value past the list. `edits` returns every key a pick writes; `dynamic = false` only when Dynamic was in the list.

**Reflex:** `sl_reflex.h` documents `slReflexSetOptions` as the call "to turn Reflex on/off, change mode etc." (not thread safe), and the Reflex guide's test plan cycles the modes in game. The bridge calls it from its present when the configured mode differs from the applied one.

Left out on purpose (file-only debug knobs): skip_smaa_prepass, center_jitter, jitter_sign, cut_distance, trace.*, paths.*.

An unknown config value (e.g. `reflex="x"`; for `mode`, Quality) shows the first option and isn't written back until the user changes the row.

**Polling (no delegates):** each tick, read `dropdown.get_value`.
- If it differs from the last value written: `config::save(&[(table, key, value)])`, then remember it.
- Else, if the config value differs (file edited) and the dropdown isn't `isShow`: `set_value` + `RefreshShownValue`.

**No status rows.** The settings group holds only the setting rows, then, behind `-gidlss-debug`, the Debug overlay row. What DLSS and frame generation are doing, and why not, is in `gi_dlss.log` and on the debug overlay.

## B2. `[general] enabled` and the Graphics row

**Semantics.** `[general] enabled` (default true) switches gi-dlss off at runtime without uninstalling:
- SR: `replace_fsr2` returns early, the SMAA pre-pass and the hudless copy run as the game's own, NGX isn't started, `GiDlss_GetOptimalRenderSize` returns -1. The game's FSR 2 output is untouched.
- FG: the bridge keeps presenting (the swap chain stays redirected) with DLSS-G `eOff`; Reflex stays as configured.
- The DLSS tab button is hidden (B.3). On restores everything live; the first DLSS frame recreates the feature (~40 ms).

**The row.** "DLSS", Off / On, at the end of the Graphics tab's first group ("Graphics": Graphics Quality, Display Mode, Brightness).
- Hook `ABOBEFKCDJB.EPBMOKFNMCO()` (0xD48A240), run after the original. It is the only caller of `ClearGraphicSettingGroups` and of `JLBDDODPFGO` (the "Graphics" group), reached from `MMGBFOJDIEO` on tab switch, `OnEnable` and `OnNotify`. `LEICDCJODLN` (after every value change) only refills the one row the context caches at `+0x308`, so it never touches ours.
- Group = item 0 of `_graphicSetting.shownRows` (`page_graphics_list`, `list_shown_rows`). `add_dropdown` takes a pooled row like the DLSS tab does, `RemoveAllListeners` keeps picks away from `INPPOCDMDLO`; the game's own registration (`CFBADDFNEEC`) clears runtime listeners before adding its own, so a pooled row recovers when the game reuses it.
- `SetAsLastSibling` puts it after Brightness; its sibling index before the move is kept and put back at the start of the next build and on `ClosePage`, so a pooled row the game reuses keeps the game's order. It stays out of `navigationRows` (mouse only): a pooled row keeps its last owner's `SetupJoyPad` region and callback.
- Each build bumps a counter; the stored row is used only while its build is current, its context and view match and it is alive (checked in that order). `ClosePage` drops it. `UpdateView` polls it with the DLSS tab's `SettingRow::sync` (save on a pick, follow outside edits).
- Three errors turn the row off for the session; the DLSS tab is unaffected. Without the binding the row is missing and the tab works.

**Input scope:**
- **v1:** mouse only. With navigationRows cleared, pad Up/Down on the DLSS tab does nothing. B closes. Tab-switch buttons pick a game tab, which triggers Leave.
- **Deferred to v2:** reaching the tab with pad or keyboard. It needs `HandleInputActionEvent` interception, and other mods may inline-hook that same function and detach at runtime. A detour and SafetyHook stacked on one prologue crash on unhook. The safe route (patching `SettingsPage`'s klass vtable slot) is unverified.

## B3. Target FPS

**Semantics.** `[display] target_fps` is the displayed frame rate (generated frames count), 0 = Unlimited. Absent means gi-dlss doesn't manage the frame rate and the game's own FPS setting stays in charge; any pick in the row writes the key. It is independent of `[general] enabled`.

**The row.** The game's own FPS row (Graphics > Custom, `OJBCBBBGDMN.TargetFrameRate` = `fps_setting_type`) becomes "Target FPS":
- Hook `ABOBEFKCDJB.OHLIIIAOFJD(row, type, list)` (0xD47FCC0), run after the original. Its only callers are `CKJDADKGHMN` (the Custom group build inside `EPBMOKFNMCO`, so tab switch, `OnEnable`, `OnNotify` and language change) and `LEICDCJODLN`, which only refills type 9 (`ctx+0x308`). The FPS row is therefore filled once per Graphics build and never refilled after a pick.
- For type 1 it parses the native options (30/45/60 on 7.2), appends the higher rates of `fps::options` (90, 120, 144, 165, the refresh rate of the monitor showing the game (foreground window of this process, else the primary), 240, a hand-edited value not in the list, then Unlimited), sets the description and, when the key is set, selects it with `OWN_SET` raised. The native options keep their indices, so only appending ever happens.
- Hook `ABOBEFKCDJB.INPPOCDMDLO(index, type)` (0xD4A06F0), the handler the row's closure tail-calls. For type 1: swallowed while `OWN_SET` or inside a Graphics build (`REBUILDING` spans the fill and, when `settings_graphics_build` is hooked, the whole `EPBMOKFNMCO`; the fill's `set_value(native)` re-fires a stale value). Otherwise a user pick: `target_fps` is saved, a native index goes on to the game (registry, apply), an appended index stops here because `MOOPOPLEJMA[type][index]` throws `KeyNotFoundException`.
- `onValueChanged` and the game's option tables are never modified. Three errors leave the row native; the cap still holds.

**The cap** (`src/fps.rs`, every Present, no game call):
- `unity_set_target_frame_rate` is the engine setter, `mov [rip+X], ecx; ret`; bind checks it and the getter 16 bytes before name the same int and stores its address.
- Unity value: none while the key is absent, a client override is on or another tool fights; -1 while the D3D12 bridge presents or for Unlimited; else the target. A differing value is stored, and the game's last value is put back when gi-dlss stops managing.
- gi-dlss Dynamic (`dynamic = true`): fixed eOn at the controller's multiplier m, Reflex `1e6 / T` on presented frames so rendering holds T / m (unfocused: scaled by the frames DLSS-G still shows), T = Target FPS, else the VRR cap below, refresh under VSync (Reflex unlimited there). The limit stays the same in menus, so it never flips to 0.
- DLSS-G in eDynamic (`nvidia_dynamic = true`): always `ReflexPresented` (`1e6 / target`, Unity -1), whatever `reflex` says. NVIDIA's DLSS-G guide 6.3: "Dynamic MFG is designed to work with the Reflex frame rate limiter ... Other frame rate limiting techniques may not work". The same target goes to `DLSSGOptions::dynamicTargetFrameRate`; with no target (absent, Unlimited, Target FPS unavailable or backed off) both use Reflex's VRR cap of the game monitor's refresh, `3600r / (r + 3600)` (144 Hz -> 138), since DLSS-G can't drop below x2 and an unlimited base frame rate would overshoot refresh. 0 (DLSS-G's own refresh detection, Reflex unlimited) only when Windows reports no refresh rate. The rate is re-read once a second while the game is foreground. In eDynamic the multiplier setting is no ceiling: DLSS-G picks up to `numFramesToGenerateMax`, which `unlock_mfg` raises. Under VSync (below) DLSS-G ignores the target, so both are 0 then.
- Bridge presenting with `reflex = "off"` and DLSS-G not generating: Unity holds the cap (`Limiter::Unity`), since nothing says Reflex `eOff` honours `frameLimitUs`.
- Bridge presenting otherwise: Reflex `frameLimitUs` is the only limiter, re-applied with the mode whenever it changes (`sl_reflex.h`: every `slReflexSetOptions` call carries it). `fps::LIMITER` picks the formula until E1 settles it: `ReflexRendered` = `1e6 * m / target` (default), `ReflexPresented` = `1e6 / target`, `Unity` = no Reflex limit and Unity at `target / m`. `m` is the measured presented-per-rendered, or the configured multiplier (capped to the GPU's) while DLSS-G is paused for focus.
- Fight guard: more than 20 foreign writes in 10 s logs once and stops both limits for the session.

**VSync and Dynamic (VRR).** While `[general] enabled` is on, Target FPS also lists "VSync" after Unlimited, and "Dynamic (VRR)" when `gsync::vrr_capable()` (`gsync::state()` active or available, so the two never disagree) or when it is the saved pick. They write `[display] sync = "vsync" | "vrr"` and leave `target_fps` alone; a rate pick writes `sync = "off"` too. `sync` absent means the game's own V-Sync as vSyncCount last showed it, saved the first time `vsync::mode()` is Some (`vsync: display.sync = ... from the game's V-Sync`), so a first run with DLSS off saves nothing. An unknown value logs `vsync: unknown display.sync` once and means off. DLSS off, client override, or no Target FPS row: `vsync::mode()` is None, the game's row and vSyncCount are its own again. Turning the DLSS row on or off with Graphics open swaps the two entries in or out on the next UpdateView (`fps row: VSync entries offered|withdrawn`) with `List.RemoveAt` and the usual append; the dropdown then shows the saved pick, else the game's own fill value.
- The game's V-Sync row (`OJBCBBBGDMN.VSync` = `vsync_setting_type` 7) is hidden in the same `OHLIIIAOFJD` hook as the FPS row (`menu/vsync_row.rs`): `SetSettingActive(false)` (so `IsSkipped` keeps the pad off it) and `SetActive(false)`; shown again, with its own active flag, on Graphics build and ClosePage, when its label changes, and when the mode turns None (followed every UpdateView); when the bind hook refills it as another type only `SetActive(true)`, since that fill set its own flag (and render_row may have greyed it). Its saved value is never written.
- vSyncCount (`src/vsync.rs`): `unity_get_vsync_count`/`unity_set_vsync_count` are the native `QualitySettings` accessors the game's `MAEPPPPNGJD.OJNOEONDIGH` calls directly (`vSyncCount = stored == 2`). The getter's bytes give `GetQualitySettings` and the level offsets, and the setter's 24 bytes are checked even on an exact version match. Every Present stores the mode's value back after any game write (like targetFrameRate), and once unmanaged (DLSS off, client override, config edit) stores the game's value back, all without the engine's notify. The main thread (UpdateView, ClosePage) calls the real setter whenever the engine's last notified value differs; `SetVSyncCount` returns early on an equal value, so when the field already holds it the opposite value is stored first. Game writes go through the setter, so they count as notified. Until the setter runs, the D3D11 Present (and the bridge's unmanaged path) gets the mode's, or the handed-back game value's, interval directly.
- VSync = vSyncCount 1, Unity and Reflex unlimited, Present interval 1 without tearing. Under DLSS-G the bridge presents with interval 1 too, per NVIDIA's DLSS-G guide 22.2 ("SyncInterval = 1: VSync enabled"), only while `DLSSGState::bIsVsyncSupportAvailable` (22.1, logged as `vsync: DLSS-G VSync supported`); without it interval 0, no tearing flag, and Reflex holds the refresh rate itself (a cap under refresh at a fixed rate repeats a frame every few vblanks). Whether a frame is generating comes from the bridge's own Present (`vsync::generating`), so fps caps exactly the frames presented without vsync. Dynamic MFG gets `dynamicTargetFrameRate` 0, which the guide (6.3) says VSync overrides with the refresh rate anyway. 22.6/22.7: VSync with FG wants Independent Flip, and above x4 at 60 Hz or x5 at 75 Hz (`multiplier > refresh / 15`) frames queue: logged once per entry as `target fps: VSync with this many generated frames queues them`.
- Dynamic (VRR) = vSyncCount 0, interval 0, held at Reflex's VRR cap `3600r / (r + 3600)`: Reflex `frameLimitUs` while the bridge presents (also the Dynamic MFG target), Unity's targetFrameRate otherwise. The bridge adds `ALLOW_TEARING` where its swap chain allows it; the game's own D3D11 chain has no tearing flag, so windowed it is composed and G-SYNC's windowed mode (or full screen) does the syncing.
- Rates and Unlimited = vSyncCount 0, as before.

## B4. Localization

**Catalogue.** `crates/gi_dlss/locale/strings.toml`, embedded with `include_str!`, one table per game language code (`en, zh-cn, zh-tw, fr, de, es, pt, ru, ja, ko, th, vi, id, tr, it`), flat snake_case ids. `en` is the id list. Each table's header comment names its source (NVIDIA RTX localization strings where a term exists) and a `# review:` line for what needs a native speaker. Never translated, kept as `Label::Raw` in code: DLSS (button, title, Upscaler option, Graphics row label), DLAA, preset letters, x2/x3/x4, FPS numbers. So the `get_text != "DLSS"` label check and the title restore stay language independent.

**API** (`src/locale.rs`): `tr(id)` (current table, then `en`, then the id with one warning), `fmt(id, &[(name, &dyn Display)])` replaces `{name}` in one pass, so a value containing braces is never expanded again. `rows.rs` holds `Label::{Tr(id), Raw(text)}` for row labels and options; `fmt` fills the Render Resolution caption's `{scale}`.

**Detection.** `[version.settings_menu] text_language` is the data RVA of `PBNJKAMEJAI.GKJCGMHJLHM` (i32 `DCIIBLHGNIN`, 1..=15; anything else reads as English). `locale::poll` is one volatile load, run at the top of `UpdateView`, after the Graphics build and before the FPS row fill, so whichever runs first after a change sees the new language; it logs `settings menu: text language <code>`. A missing key, or a client matched by anything but version and exe size (the RVA can't be confirmed), keeps everything English and logs nothing extra.

**Refresh:**
- DLSS tab shown: `Shown.lang` records the language it was built in. On a mismatch, once no settings dropdown has its list open, the tab clears its saved title (the old-language "Other"), runs `leave` and `show` again. It does not count toward the 5-in-10 s rebuild bail-out. The game's next tab select or the next open sets the right title.
- Graphics row and Target FPS row: the game rebuilds the Graphics tab on a language change (`OnNotify`) and on every tab switch, so both are rebuilt with the new strings.
- Other states build fresh on entry.

**Tests:** every language has exactly the `en` ids, placeholder sets match English, no value is empty, out-of-range languages and unknown ids fall back, `fmt` leaves no placeholder. A source scan of `menu/*.rs` checks that the `tr`/`fmt`/`Tr` ids used equal the catalogue and that no `Arg::Str` literal reaches the game.

**Fonts:** our rows keep `MihoyoText`, so they get the game's per-language font swap (`Default_JP` for Japanese, `Default_SC` otherwise). Strings use only ASCII apostrophes, CJK full-width punctuation as Genshin does, and spaces as Thai break points.

## B5. Render Resolution under DLSS

**Managed** while `general.enabled`, `upscaler.enabled`, `sr::is_available()`, no client override and Anti-Aliasing is FSR 2. Then the game's Render Resolution row is greyed with a caption like "0.67 (DLSS)" and the scale follows the DLSS mode; otherwise the game behaves as vanilla. The user's stored scale is never written, so it comes back as soon as DLSS stops managing or gi-dlss is gone. Under a client override the scale is the game's; a client's `SetQualityForOutputSize` overrides apply either way.

**Scale** (`src/render_scale.rs`):
- Hook `MAEPPPPNGJD.AOCMNBHCEGE()` (0x9EAF730, IFixable). The detour calls the original first, then returns the managed scale or the original. Every game re-apply (settings apply, quality preset, camera swap, scene `OnEnable`, display change, Pot edit mode) reads it, so there is no per-frame write. Returning before the original's clamp bypasses its 0.6 floor.
- Scale = DLAA 1.0, else NGX optimal height / display height for the largest display of the last DLSS status (so the game's even rounding lands within a pixel of NGX optimal), else the table 0.6667 / 0.58 / 0.5 / 0.3333. An unknown or legacy mode is Quality.
- Anti-Aliasing: `DMLIPKCKBNL.KEKDFKOAMGF(8)` is called natively only in the settings context (every `UpdateView` and the Render Resolution fill) and compared to `aa_fsr2_value`; the getter uses that cached answer. Before the first read "DLSS replaced an FSR 2 pass this session" stands in; without the binding (or without both B3 dropdown hooks) the feature stays off, since an SMAA switch would otherwise keep the DLSS scale with no upscaler.
- `reconcile()` runs every `UpdateView`: when the wanted scale differs from what the getter last returned (mode, Upscaler or master toggle, AA, client override, or the first visit after injection), it calls the game's own `CNIOMGKAIJM.BCBLMHLOOFF()` (0x11D3F720) once, which re-reads the getter and marks the camera buffer dirty. It applies at most once per visit, plus once more right after `ClosePage`'s original returns, since Settings can leave no `Camera.main`; an apply that never reached the getter logs `render resolution: the game's apply did not read the scale (no Camera.main)`. NGX comes up on the next present when DLSS is turned on after launch, so the first visit can already manage the scale. Known gap: a scale that becomes managed outside Settings (NGX up only after the login getter call) waits for the next game re-apply or Settings visit. An outside edit of `config.toml` lands at the next game re-apply or Settings visit.
- Drift guard (present thread, every replaced FSR 2 pass whose output has the shape of the display the scale was computed for, so a resize keeps checking): a render height more than 2 px off `2*trunc(round(display*s)/2)` for 120 passes in a row sets `DRIFT` and logs `render scale: game renders WxH for managed s` once; a match clears it and the forced-visit count; leaving management or a client override clears it too. While set, `reconcile` forces one re-apply per Settings visit; after 3 such visits it logs `render scale: something else sets it; leaving it` and stops forcing until a match.

**The row** (`src/menu/render_row.rs`, called from the B3 detours):
- `OHLIIIAOFJD` post-hook, type `render_resolution_type`: remember the row and its label, refresh AA, and if managed (the same wanted state `UpdateView` and the pick filter use) `SetSettingActive(false)`, `dropdown.set_interactable(false)`, `captionText` = `render_scale_managed`. Never `set_value`, `m_Value` or `onValueChanged`. A row the game disabled itself is left alone; a refill that re-enables our greyed row is greyed again.
- Same hook, any other type, on the row we greyed: `SetSettingActive(true)` and `set_interactable(true)` (rows are pooled). The Graphics build hook and `ClosePage` do the same; a row whose label no longer matches went to another tab and is no longer synced.
- `UpdateView` keeps the row's greyed state and caption equal to the wanted state (an AA or master-toggle change refills only the changed row); un-greying calls `RefreshShownValue` to bring the user's caption back.
- `INPPOCDMDLO`, type 2 while managed: dropped. The quick-settings dialog (`KGFCMMHMMLP`, its own copies of the bind and handler) is not hooked; a pick there only changes the stored index and the getter still wins.

**Failure:** missing setting types or a getter/apply binding logs `render resolution: off (<reason>)` and installs nothing; three row errors leave the row native. DLSS keeps running on whatever scale the game renders, `quality_for` falling back to the ratio's mode.

## B6. G-SYNC status

**Read-only NVAPI** (`src/gsync.rs`). `nvapi64.dll` from System32, `nvapi_QueryInterface` with the ids from NVIDIA's public `nvapi_interface.h` (github.com/NVIDIA/nvapi): `NvAPI_Initialize` 0x0150E828, `NvAPI_D3D_GetObjectHandleForResource` 0xFCEAC864, `NvAPI_D3D_IsGSyncCapable` 0x9C1EED78, `NvAPI_D3D_IsGSyncActive` 0xE942B0FF, `NvAPI_DISP_GetDisplayIdByDisplayName` 0xAE457190, `NvAPI_Disp_GetVRRInfo` 0xDF8FDA57. Never `NvAPI_Unload`, no DRS or other setter.

**What is asked:**
- The game's own D3D11 chain presents (FG not presenting since launch; once the bridge took the chain it keeps presenting, even after an FG fallback): `IsGSyncCapable`/`IsGSyncActive(game device, handle of backbuffer 0)`. In `nvapi.h` they take a D3D9/10/11 device and an `NVDX_ObjectHandle` from `GetObjectHandleForResource`, not the backbuffer itself.
- The D3D12 bridge presents: those two are declared for D3D9/10/11 only, so the display decides: `NV_GET_VRR_INFO` of the monitor holding the real window (`GetDesc().OutputWindow`, `\\.\DISPLAYn`), active = `bIsDisplayInVRRMode`.
- Either way, `bIsVRRPossible` on that display turns "not supported" into "available, not active" (e.g. G-SYNC set to full screen only while the game is borderless).
- Display in VRR mode wins over a surface that reads not active. NVAPI missing or `NvAPI_Initialize` failing: unknown; every query failing with NVAPI up: not supported or not detected; before the first answer: checking.

**When:** on the game's Present thread, never per frame: one query a second after the first present (NVIDIA: reliable only after a present completed), then only on `gsync::request` (Target FPS row fill, debug overlay), at most once a second. The result sits in an atomic; readers never call NVAPI. Each state change logs `gsync: <State> (swap chain ..., display VRR bits 0x..)`.

## B7. Anti-Aliasing under DLSS

**Owned** while `general.enabled`, `upscaler.enabled` and `sr::is_available()` (client override or not: DLSS replaces the FSR 2 pass either way). Then the game's Anti-Aliasing is FSR 2 and its row is gone; otherwise the row and the value are the user's.

**Switch** (`src/menu/aa_row.rs`, every `UpdateView` after the DLSS tab and the Graphics row saved their picks, before `render_row::tick` so the managed scale follows in the same tick):
- `render_scale::read_aa()` reads the stored value (`KEKDFKOAMGF(8)`, B5) and refreshes the cached FSR 2 answer. Then `step(owned, current, aa_fsr2_value, [general] saved_anti_aliasing)`:
  - owned, current not FSR 2: write `saved_anti_aliasing = current` first (a value that never reached the file could not be put back), then pick FSR 2. A saved value is overwritten, so a pick made where gi-dlss can't stop it (quick-settings dialog) becomes the value restored later.
  - owned, current FSR 2: nothing (FSR 2 with no saved key was the user's own choice and stays on Off).
  - not owned, saved value, current FSR 2: pick the saved value, then remove the key.
  - not owned, saved value, current not FSR 2 (changed elsewhere), or saved FSR 2: remove the key, keep the current value.
- A pick goes through the game's own path, the same one a click takes. The value becomes a dropdown index with `CNIOMGKAIJM.KMFKHGLKGHC.AFOGBJCGKNM(value, type)` (0x1439A600, `graphic_setting_index`, pinned, called natively like the getter), the inverse of the `MOOPOPLEJMA[type][index]` lookup in the handler, as the fill uses it. `ABOBEFKCDJB.INPPOCDMDLO(index, 8)` is entered at its hooked address first, once the index is known to lie within `KJCHMOPHGDK(8)` (the row's labels, `graphic_setting_labels`): the handler looks the index up before writing anything and throws on an unknown one, which nothing could catch here (a `Dropdown.set_value` would clamp it into another mode instead). The value read back must equal the pick, else it is an error. Then, if the Anti-Aliasing row is filled, alive and still carries the label it was filled with, `dropdown.set_value(index)` makes it show the value (its listener re-runs the handler with the same index). That handler runs `DMLIPKCKBNL.EFFAMAECGHF` (store and save), `MAEPPPPNGJD.JFLFPNEAJFM` and `OJNOEONDIGH(8)` (apply), `KLBHOGDMOPN` (Graphics Quality to Custom, listener swapped out), `ONNIJCOKCLL` and `LEICDCJODLN` (refills only the `ctx+0x308` row); `KLBHOGDMOPN` and `LEICDCJODLN` only null- and alive-check their rows, and off Graphics those can be pooled rows another tab (the DLSS tab included) took, so a pick runs only while `ctx+context_selected_tab == graphics_tab_index`. Elsewhere it waits for the next Graphics visit.
- **Settings only.** `INPPOCDMDLO` is an instance method of the settings context, and no context exists outside Settings; the static half (`EFFAMAECGHF` + `OJNOEONDIGH`) would run the game's apply from gameplay frames, which gi-dlss doesn't do. So a first run with DLSS on and another Anti-Aliasing switches at the first `UpdateView` on the Graphics tab of the first Settings visit (login screen or in game); until then the game renders its own AA and DLSS has no FSR 2 pass to replace.
- Errors (an unknown value, a value that did not stick, a config write that failed) pause it until the next Graphics build or `ClosePage`, so one count per visit; three turn it off for the session with `anti-aliasing: the game's own after 3 errors` and the row comes back. A failed switch removes the key again when the value is unchanged; a failed restore removes it (the game does not know that value). Row errors (hide/show) count apart and only stop the hiding.
- **Graphics Quality presets** while DLSS is on: a preset writes its own Anti-Aliasing, which is switched back to FSR 2 on the next tick, so the preset shows as Custom with every other value it set; the preset's AA becomes the saved value.

**The row** (same `OHLIIIAOFJD` hook, pool restore like the V-Sync row, B3): type `anti_aliasing_type` while owned and the last read is FSR 2: `SetSettingActive(false)` (pad navigation skips it) and `SetActive(false)`; shown again with its own active flag on Graphics build, `ClosePage`, a label change, and when ownership ends (followed every `UpdateView`); refilled as another type, only `SetActive(true)`. A language change rebuilds the tab (`OnNotify`), which shows the row and hides it again on the refill.

**Master toggle off** (Graphics row, DLSS tab Upscaler Off, config edit, NGX failing): the next `UpdateView` on the Graphics tab restores the saved value and shows the row with it. Off outside Settings (config edit in game, NGX failing at launch), the game keeps rendering its own FSR 2 until that Graphics visit. Uninstalling while DLSS is on leaves FSR 2 and the key; reinstalling picks up from there.

**Failure:** without the FPS row hooks, `graphic_setting_index` or the B5 AA read (`anti-aliasing: off (<reason>)`), the row and value stay the game's.

## C. Foreign tabs

Another mod may add its own tab button to the same column and borrow Other's content the same way. gi-dlss names no such mod.

**Placement:**
- `BtnDlss` sits right below the game's Graphics tab (`_buttons[graphics_tab_index]`): each tick, `SetSiblingIndex(graphics.GetSiblingIndex()+1)` if it differs. No position writes and game tabs never move.
- `Menu/Content` has an enabled `VerticalLayoutGroup` (read live on 7.2), so the sibling index alone decides the layout and an inactive button leaves no gap. A foreign tab that only sets its own sibling index never fights over positions.
- Pad and keyboard: tab switching (LB/RB, `ToPrev/NextTabEvent`) walks `_buttons` indices, so it goes Graphics -> Audio and never lands on BtnDlss, wherever it sits; the tab stays mouse-only (B, Input scope).
- gi-dlss never touches any non-`_buttons` sibling other than `BtnDlss`.

**Detection:** a foreign tab is shown when an active direct child of the column carries the game's tab button component, is not in `_buttons`, is not named `BtnDlss` and reads `!interactable`. Checked each tick while entering or shown.

**Protocol:** whichever tab reads `interactable==false` owns Other's content.
- DLSS clicked while a foreign tab shows: `BtnDlss.interactable=false`, wait until it leaves (its button interactable again), then enter (B.5–6). If it doesn't leave within 250 ms, bounce through tab 0.
- A foreign tab clicked while DLSS shows: it sets its button `interactable=false` and rebuilds Other. gi-dlss forgets its record, sets `BtnDlss.interactable=true`, and touches no groups or title.
- A foreign tab is expected to run the same check the other way: leave when a non-`_buttons` sibling other than its own reads `interactable==false`.

## D. versions.toml additions

Under the 7.2.0 entry. All `required = false`. Patterns follow the existing IDA style (WP1 fills them from the decrypted dump); the `rva` doubles as the exact-match path.

```toml
[version.functions.settings_update_view]        # ABOBEFKCDJB.UpdateView() (settings context)
rva = 0xD4821B0
[version.functions.settings_close_page]         # ABOBEFKCDJB.ClosePage()
rva = 0xD47CC20

[version.functions.settings_graphics_build]   # ABOBEFKCDJB.EPBMOKFNMCO(), optional (B2)
rva = 0xD48A240

[version.functions.settings_dropdown_bind]     # ABOBEFKCDJB.OHLIIIAOFJD, optional (B3)
rva = 0xD47FCC0
[version.functions.settings_value_changed]     # ABOBEFKCDJB.INPPOCDMDLO, optional (B3); pattern hits twice, both FPS hooks pinned to their rva
rva = 0xD4A06F0
[version.functions.unity_set_target_frame_rate] # engine setter, optional (B3); pattern on the getter, offset 16
rva = 0x16BA230
[version.functions.unity_get_vsync_count]       # native QualitySettings getter, optional with the next (B3), pinned
rva = 0x98AB80
[version.functions.unity_set_vsync_count]       # native setter, 0x30 after the getter; pattern on both, offset 48
rva = 0x98ABB0
[version.functions.render_scale_get]           # MAEPPPPNGJD.AOCMNBHCEGE, optional (B5), pinned
rva = 0x9EAF730
[version.functions.render_scale_apply]         # CNIOMGKAIJM.BCBLMHLOOFF, optional (B5), pinned
rva = 0x11D3F720
[version.functions.graphic_setting_get]        # DMLIPKCKBNL.KEKDFKOAMGF, optional (B5), pinned
rva = 0x8C23F90
[version.functions.graphic_setting_index]      # CNIOMGKAIJM.KMFKHGLKGHC.AFOGBJCGKNM, optional (B7), pinned
rva = 0x1439A600

[version.settings_menu]
context_view = 0x2E8            # ABOBEFKCDJB.EIBHHLHHNHC (MonoSettingPage)
context_selected_tab = 0x54C    # HJEHIFBDBPB
context_navigation_rows = 0x4A8 # FJEGKMEIFCL
page_title = 0x50               # MonoSettingPage._settingTabTitle
page_tabs = 0x58                # _settingCategoryTabs
page_other_list = 0xA0          # _otherSetting
page_graphics_list = 0x78       # _graphicSetting
tabs_buttons = 0x18             # MonoTabGroup._buttons
list_shown_rows = 0x40          # MonoReusableList.KKKINNPEKLL
group_slider_preprocess = 0xA0  # MonoSettingGroup.onSliderSettingPreprocess
other_tab_index = 8
graphics_tab_index = 2
fps_setting_type = 1            # OJBCBBBGDMN.TargetFrameRate
text_language = 0x5870BE0       # PBNJKAMEJAI.GKJCGMHJLHM, data RVA, optional (B4)
render_resolution_type = 2      # optional (B5), with the next two
anti_aliasing_type = 8
aa_fsr2_value = 1
setting_active = 0x30           # MonoBaseSettingItem active flag, optional (B5)
setting_description = 0x38      # MonoDropdownSetting._description, optional (B5)
vsync_setting_type = 7          # OJBCBBBGDMN.VSync, optional (B3); without it the V-Sync row stays

[version.functions.text_get_text]   # UI.Text.get_text(); one entry per method the tab calls
pattern = "..."
rva = 0x1A33FE50
```

`engine/versions.rs` gets `pub settings_menu: Option<SettingsMenu>` (`deny_unknown_fields`).

**Failure behaviour:** the menu stays off, with one log line (`settings menu: off (<reason>)`), and no hooks are installed if any of these happens:
- the section is missing
- a function doesn't resolve

A wrapper's check that fails at runtime (a destroyed row, an index out of range) counts as a tick failure, and three failures turn the menu off. DLSS, FG and the C API are unaffected either way. Updating to a new client means editing config only.

## E. Risks and live test plan

**Risks, highest first:**

1. A wrong method RVA or a missed throw path crashes the game instead of failing a tick. Take every RVA from the exact build's `dump.cs`, and check a `MOVED` method against it before updating `rva`.
2. `UpdateView` may not run every frame in every sub-state. Fallback: a PeekMessage tick.
3. `MonoLocalizedText` may re-assert "Other" every frame (label fight). Fix: destroy it via its Type.
4. The `VerticalLayoutGroup` column may squeeze or overflow with 11 buttons when another mod adds a tab.
5. A dropdown list left open may leave an invisible blocker. If seen, destroy the dropdown list instantly on leave.
6. Close paths that skip `ClosePage` (scene load, disconnect) are covered by forgetting on context churn, but hidden pooled groups could stay hidden. Test it.
7. Hooking game `.text` at frame 600 while the main thread could be inside the prologue. Small window; Settings is normally closed then.
8. Config written while an editor has the file open: last writer wins.

**Live tests (a runtime inspector: hierarchy and field reads, screenshots, clicks).** Before coding:
1. Confirm in IDA that `UpdateView` and `ClosePage` sit at the given RVAs.
2. Confirm `UpdateView` fires every frame, with a counting trace.

Test cases:
1. **gi-dlss alone.** Open Settings and screenshot: DLSS button under Other, correct pitch, label "DLSS". Click it and check that Other's game groups are hidden, the DLSS Settings group shows, and the title reads "DLSS".
2. **Change each row.** Diff `%APPDATA%\Genshin Impact\gidlss\config.toml`: values change and comments survive. Check the log for the recreate.
3. Click Graphics, then Other, then DLSS, then press Esc and reopen. Other must look identical to a fresh game, with no hidden groups and the correct title.
4. Change the language while the DLSS tab shows; the label stays "DLSS" and the rows come back in the new language within a tick of any open list closing (B4).
5. **With a foreign tab** (another mod's button in the column):
   - both buttons visible, no drift over 60 s (sample `localPosition`)
   - DLSS -> foreign -> DLSS -> Other with no rebuild loop
6. A foreign tab that never yields: the bounce path works.
7. **Pad on the DLSS tab:** Up/Down change nothing, B closes, LB/RB switch tabs and leave cleanly.
8. Break one RVA in `versions.toml`, restart: log says menu off, no button, DLSS still active.
9. Leave an open dropdown and press Esc; clicks still work afterwards.
10. **Placement:** BtnDlss right under Graphics, with and without a foreign tab in the column; no overlap, no drift.
11. **Graphics row:** "DLSS" after Brightness. Switch tabs (Graphics, Audio, Graphics, three times), Esc and reopen, change Graphics Quality (and Anti-Aliasing with DLSS off): the row comes back each time with the config's value, the game's rows keep their order, and the game log has no `KeyNotFoundException`. Pad Down from Brightness skips it (mouse only).
12. **Off:** pick Off. `config.toml` gets `[general] enabled = false`, BtnDlss disappears, the log shows `fg: DLSS-G eOff` and no new `DLSS evaluate`, the image matches the game's FSR 2. Pick On: DLSS and FG come back without a restart. Edit the file to false while the DLSS tab shows: the page goes to Graphics.
13. **Generated Frames on RTX 40:** only x2 offered (x2-x4 before DLSS-G reports its maximum, x2-x6 with `unlock_mfg`; a pick past the maximum snaps back unsaved); `multiplier = 4` in the file shows x2.
14. **Reflex live:** switch Off/On/Boost while playing; the log shows `fg: Reflex eOff/eLowLatency/eLowLatencyWithBoost` each time.
15. **E1, Reflex semantics.** FG x2, `target_fps = 120`: the log shows `frame limit 16667 us` and `target fps: Unity targetFrameRate -1`. About 120 presents/s means rendered semantics (keep `ReflexRendered`); about 60 means presented semantics (`ReflexPresented`); no limiting at all means `Unity`.
16. **Target FPS row:** "Target FPS" with 30/45/60/90/120/144/165/180/240/Unlimited/VSync/Dynamic (VRR) at 180 Hz on a G-SYNC display (no Dynamic (VRR) otherwise), and no V-Sync row. Switch tabs, Esc and reopen, change language: label and value stay. Each pick writes `[display] target_fps`; native picks also change the game's saved value, appended ones don't; no `KeyNotFoundException` in the game log.
17. **Live changes:** multiplier x2/x3/x4 and FG on/off at runtime: the limit line follows. Fallback (no bridge): Unity int equals the target. Client override on, Unlimited, or the key removed by hand: the game's value comes back.
18. **Re-assert:** change the quality preset, teleport, enter a domain: each game write is corrected on the next frame, no fight-guard line.
19. **Languages:** with en, zh-cn and ja, the DLSS tab, the Graphics "DLSS" row options and "Target FPS"/Unlimited read in that language; the log shows `settings menu: text language <code>` once per change. After switching to ja, kana and kanji render once `Default_JP` loads. Leaving to Other after a switch shows Other's title in the new language.
20. **No binding:** remove `text_language` from `versions.toml`: everything shows in English, no extra log line.
21. **VSync:** pick VSync with FG off: `vsync: vSyncCount 1 for vsync`, `target fps: Unity targetFrameRate -1`, no tearing, fps at refresh. With FG x2: `vsync: DLSS-G VSync supported: true`, presents at refresh, no `eVSyncOffRequired`. Dynamic (VRR): `vSyncCount 0 for vrr` and `frame limit 7246 us` at 144 Hz. DLSS row Off: the V-Sync row is back (`vsync row: the game's V-Sync row is back`, `vsync: vSyncCount back to the game's ...`). Restart with the game's V-Sync On and Target FPS 60: fps holds 60 before Settings is opened (`vsync: kept vSyncCount 0 over the game's 1` or `vSyncCount 0 for off`).
22. **Anti-Aliasing (B7).** DLSS Off, AA = SMAA, then DLSS On in the Graphics row: within a frame the AA row is gone, `config.toml` gets `[general] saved_anti_aliasing = <SMAA value>`, the log shows `anti-aliasing: FSR 2 for DLSS, the game's N kept ...` and `render resolution: anti-aliasing value 1`, Render Resolution greys with the DLSS caption, Graphics Quality goes to Custom as on a manual pick. Close Settings: DLSS active. DLSS Off: the AA row is back showing SMAA, the key is gone, `anti-aliasing: back to the game's N`. Switch tabs, change language and Esc/reopen with DLSS on: the row stays hidden, other rows keep their order, no `KeyNotFoundException`. Restart with DLSS on and AA set to SMAA while gi-dlss was off: the first Settings open switches it. AA already FSR 2 then DLSS Off: AA stays FSR 2, no key written.

## F. Work packages (in order, disjoint files)

**WP1: Rust IL2CPP core and bindings**
- Files: `src/il2cpp.rs` (new), `src/engine/mod.rs`, `src/engine/versions.rs`, `config/versions.toml`, `src/lib.rs` (`pub mod il2cpp;` only).
- Provides:
  - the `il2cpp` API in A
  - `pub struct SettingsMenuBindings { functions: {update_view, close_page: usize}, offsets: SettingsMenu }`
  - `pub fn engine::bind_settings_menu() -> Result<SettingsMenuBindings, String>`, which resolves functions, shares section copying with `verify_running_image`, and runs `il2cpp::init`
- Done when: a unit test parses the toml; a temporary call from `verify_running_image`, removed before handoff, logs a string round-trip on 7.2.

**WP2: Tab UI and persistence**
- Files: `src/menu/mod.rs`, `src/menu/rows.rs` (new), `src/config.rs`, `crates/gi_dlss/Cargo.toml` (`toml_edit = "0.22"`), `src/sr/mod.rs`, `src/dev.rs`, `src/lib.rs` (`pub mod menu;`), and `src/fg/mod.rs` (only the read-only `status()` accessor; coordinate with the fg agent).
- Provides:
  - `menu::install()`
  - `config::save(&[(&str, &str, toml_edit::Value)]) -> Result<(), String>`: parse `DocumentMut`, keep value decor, insert missing tables/keys, write temp + rename, reparse with `toml::from_str`, set `MODIFIED`, swap `CONFIG`
  - `sr::status()`
  - auto_exposure added to `sr::Settings`
  - `fg::status()`
- Depends on WP1's interface only.

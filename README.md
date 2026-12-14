# Absinth

**Absinth** is a Windows x64 fork of [VODKA](https://github.com/skuza-oss/vodka) (originally by **skuza**, based on `larp`), an Xbox Series compatibility layer that runs the title from a copy you supply. Building on VODKA v0.7.1's performance and rendering work, Absinth adds offline console achievements, Discord Rich Presence, an in-launcher Photos gallery with automatic export and lossless `F12` screenshots, one-click graphics profiles, Quick-Launch modes (`Standard` / `Co-op` / `Photo Studio`), session performance history with interactive graphs and CSV/JSON export, rolling auto-save backups, live Console search/error jump with a one-click crash analyzer & anonymized support bundle exporter, a drag-and-drop Mod Manager with conflict detection and mod profiles, customizable F9 overlays with live temperatures and location, in-game F10 World controls with 6-DoF Free-Cam & Clean HUD (`F11`), experimental direct-UDP Free-Roam Co-op (Stage 2), and extra launcher quality-of-life and hardware tools.

- **Releases & Updates:** [github.com/Astrr00/absinth/releases](https://github.com/Astrr00/absinth/releases) *(the launcher checks only this repository for updates)*
- **Upstream Base:** [skuza-oss/vodka](https://github.com/skuza-oss/vodka)

> **Disclaimer:** This repository and its release archives contain **no** original game files, game code, game assets, saves, caches, or proprietary SDK binaries. Supply your own copy of the Xbox Series title. Absinth is an independent community fork, unaffiliated with the game's developer or publisher. Replacement HLSL shaders are written by hand or adapted from the layer's own shader translation output (see `shaders/replace/README.md`).

## What's new in Absinth

Compared to upstream VODKA v0.7.1, Absinth adds:

- **Offline Console Achievements (`Achievements` tab + in-game toast & chime):** Evaluates and tracks all 55 Xbox Series X|S achievements (1,000 Gamerscore) completely offline using the title's own achievement logic — preserving console cheat-blocking, catching up progress from existing saves, auto-unlocking Platinum when all 54 regular achievements are earned, showing a 5-second in-game unlock toast with an optional Xbox-style **Unlock sound** chime (**Test sound** preview, `LARP_ACHIEVEMENT_SOUND=0` to mute), presenting a full **Achievements** tab with Gamerscore/tier overview, filters, live search, spoiler hiding/reveal, and English/German descriptions, plus **Export backup** / **Restore backup** JSON tools with schema validation and automatic `.json.bak` safety backup.
- **Discord Rich Presence v2:** Built-in zero-dependency Windows Named Pipe Discord IPC client displaying your live district & region (in the active game language), live **in-game time of day** (`Morning` / `Afternoon` / `Evening` / `Night` + `HH:MM`, localized EN/DE) and **live weather** (localized EN/DE), active mission/chapter/activity, playable character (Jason / Lucia), wanted level (1–6 stars), travel mode, live **Co-op** session status when active, and session timer. Enabled by default and toggleable under **Settings → Game & Paths**.
- **Photos Gallery v2 + Automatic Export, `F12` Lossless Screenshots & Ultrawide Fix:** Automatically exports Phone Camera and Photo Mode shots losslessly as `.jpg` files into `<data_dir>\7952987A\Photos` (including existing saved photos), saves full-resolution **`F12`** lossless PNG screenshots (`absinth-YYYYMMDD-HHMMSS-mmm.png`, cleanly before Absinth overlays with automatic HDR10 tone mapping) into the same folder, and tags newly captured shots with the active in-game district in `photos-meta.json`. Inside the launcher's **Photos** tab, browse the thumbnail grid (resolution badges, district tags, file size, date), filter by **All** / **Favorites** or **District**, star favorites on cards or in the fullscreen lightbox (`ArrowLeft` / `ArrowRight` / `Escape`), one-click **Copy** to clipboard (PNG image with Win32 `CF_HDROP` file fallback), toggle **Select** mode for multi-select **Export ZIP** (`absinth-photos.zip`, lossless stored ZIP) and batch **Delete** (two-step confirmation), or **Open Folder** — plus an unfiltered ultrawide phone-photo aspect fix.
- **In-Game F10 `World` Controls, Photo-Studio Pro (`Free-Cam` + `F12`) & Clean HUD (`F11`):** Open **F10 → World** in Singleplayer or Co-op on retail build **1.0.2.1** (zero per-frame overhead when idle; gameplay tools are strictly user-triggered) for live **Weather override** (`Auto`, `Sunny`, `Clear`, `Overcast`, `Rain`, `Thunder`, `Foggy`), **Time of day** (`Auto`, `Dawn (06:00)`, `Noon (12:00)`, `Golden (18:30)`, `Night (23:00)`), **Freeze time** (`Off` / `On`), **Free-Cam** (`Off` / `On`, full 6-DoF `W/A/S/D`, `Space`/`Ctrl`, `Shift` `3×`, `Alt` `0.25×`, `Q`/`E` roll, `R` reset roll, Arrow keys + mouse look) with live **Free-Cam speed** (`0.5x`–`4.0x`) and **Free-Cam FOV** (`35`–`95` vertical degrees), **Teleport to waypoint** (bringing your current vehicle along with collision-checked ground Z probing), **Location preset** teleports to 8 verified Leonida landmarks (`Ocean Beach`, `Vice Beach`, `Downtown Vice City`, `VCIA (Airport)`, `VC Oceanarium`, `Leonida Keys`, `Port Gellhorn`, `Mount Kalaga`), **Repair & clean vehicle**, and **Clear wanted level** — plus build-independent **`F11`** Clean HUD (hiding the in-game HUD/radar while keeping Pause, Map, Main Menu, and F10 visible) and **`F12`** / **Take screenshot (F12)** lossless full-resolution PNG capture directly into the Photos gallery. See [Photo-Studio Pro (Free-Cam & F12 Screenshots)](#photo-studio-pro-free-cam--f12-screenshots).
- **Free-Roam Co-op Stage 2 (Beta — Retail 1.0.2.1):** Strictly opt-in direct-UDP Free-Roam Co-op for up to **8 players** over LAN or mesh VPN (**Tailscale** / **ZeroTier**) with a 30-second **Solo Loopback Test**, pre-launch **Test Connection** ping check, one-click **Allow in Firewall** helper, Play-tab active banner, color-coded minimap blips, **Map Waypoint Sync**, shared-vehicle **Passenger Seats (`seat_index`)**, smoothed ped/vehicle sync, **Weapon/Aim status** sync & HUD indicators (`drv`/`pax`/`foot`, `aim`/`aim!`/`rld`/`wpn`), a rolling **Live Event Feed** in the Co-op HUD, live **F10 → Co-op** controls (HUD toggle, World Sync toggle, **Teleport to Peer**), and Discord Rich Presence integration — while keeping Xbox Live & Rockstar servers 100% blocked. See [Free-Roam Co-op (Beta)](#free-roam-co-op-beta).
- **Customizable F9 Performance Overlay + Live Temperatures & Location Row:** Place the F9 HUD in any of the **4 screen corners**, adjust background **opacity (25%–100%)** with crisp text and bars, display an optional **Overlay Location** row showing your live district or district + world coordinates (`LARP_PERF_OVERLAY_LOC=off|district|coords`, configurable in **Settings → Graphics** and live in **F10 → Picture → `F9 location`** with zero shader cache impact), and view live non-admin **GPU/CPU temperatures**.
- **Launcher Quality of Life:**
  - **All-in-One Settings & Keybinds Backup** under **Settings → Game & Paths → Settings & Keybinds Backup**: **Export all settings** packs `launcher-config.json` (omitting machine-specific folder paths for cross-PC sharing), `settings.ini`, and `bindings.ini` into a single portable JSON bundle (`absinth-settings-backup.json`), and **Restore settings** validates and applies it atomically after creating `.bak` safety backups (`launcher-config.json.bak`, `settings.ini.bak`, `bindings.ini.bak`).
  - **Auto-Save Backups** under **Settings → Game & Paths → Auto-Save Backups**: Enabled by default, automatically creates rolling timestamped ZIP snapshots of your active save files (`<data_dir>\auto-backups\autosave-*.zip`, strictly excluding `Photos/`, `settings.ini`, `achievements.json`, and `*.bak`, keeping the latest 5 by default) right before launching **Play** (never shader prep), plus one-click **Create backup now**, **Restore** (taking a pre-restore safety backup first), and **Delete**.
  - **Session Performance History v2 (`Last session` card on Play):** Records up to the last **100 sessions** independently of the F9 overlay (`<data_dir>\7952987A\session-history.json`) with **Avg FPS** (and average frame time in `ms`), **1% Low**, **0.1% Low**, **p95** / **p99**, **Hitches**, **VRAM Peak MB**, active settings tags, an interactive inline **SVG Performance Graph** switching between **FPS**, **Frame time**, and **VRAM** (backed by bounded `<= 120`-point timeline sampling every ~5 s in `session-latest.json`, with multi-session trend fallback for older runs), **Export CSV** / **Export JSON** buttons, and a side-by-side **Compare sessions** (**Baseline (A)** vs. **Target (B)**) delta table.
  - **Live Console Search, Error Jump, Crash Analyzer & Anonymized Support Bundle (Console tab):** Filter live output with case-insensitive search (`Ctrl+F`, match count badge, clear `×` / `Escape`) alongside `Auto-scroll` and `All`/`Game`/`Shaders` pills, spot `WARN`/`ERROR` highlights cleanly in dark and light themes, and step directly through errors with the error-count pill and **Previous error** / **Next error** jump buttons (`Enter` / `Shift+Enter` in search steps next/previous error). Click **Analyze Last Crash** to scan `launcher.log` and `crashes.log` for common D3D12 device-removed/VRAM, pagefile (`os error 1455`), Agility SDK/Enhanced Barriers, NVIDIA driver (`nvwgf2umx.dll`), corrupt `.rpf`, missing DLL, native mod, or foreign `shader-replace` faults with evidence excerpts, fixes, and quick-jump buttons; click **Export Support Bundle** to save a privacy-redacted `absinth-support-bundle.zip` (scrubbing Windows usernames and `C:\Users\<name>` paths).
  - **Mod Manager v2 (Mods tab):** Drag and drop `.zip`, `.asi`, `.dll`, or `.luau` files directly onto the **Install mods** dropzone (or use **Install mod…**) with safe archive extraction that rejects executables and path traversal, view explicit **Mod conflicts detected** warnings with exact duplicate file paths, and switch between built-in **Mod Profiles** (**Vanilla — All Mods Off**, **Co-op Safe**) or save/delete your own custom loadouts.
  - **One-Click Graphics Profiles:** Switch between 3 built-in starter presets (**8 GB Smooth**, **Max Visual Quality**, **Balanced VRR + FG** — preserving your resolution & ultrawide settings) or **Save current** (optionally including resolution & ultrawide), **Rename**, and **Delete** custom presets from **Play** or **Settings → Graphics**.
  - **Run as `larp.exe` for Clip Recorders:** Opt-in toggle under **Settings → Game & Paths** (default off) that launches via an auto-synced `larp.exe` hard link beside `absinth.exe` so clip recorders such as **Medal** recognize the game automatically.
  - **Pre-Flight Background VRAM Check** on the Play page showing apps currently holding GPU memory with safe `WM_CLOSE` buttons.
  - **Total Playtime Tracker** persisting cumulative hours and sessions across launches.
  - **Save Profiles** under **Settings → Game & Paths** to create, clone, rename, switch (with atomic rollback), and manage separate save sets safely.
  - **Quick-Launch Modes & Per-Mode Desktop Shortcuts:** Pick **Standard**, **Co-op**, or **Photo Studio** right on the **Play** tab (**Photo Studio** enables Photo Export and hides the F9 overlay for that launch without changing your saved settings; **Co-op** launches your configured Co-op session or opens Co-op setup if off), and click **Create Shortcut** to generate per-mode Desktop shortcuts (`Absinth.lnk` with `--play`, `Absinth (Co-op).lnk` with `--play-coop`, or `Absinth (Photo Studio).lnk` with `--play-photo`).
  - **Display Monitor Selection** (`LARP_MONITOR`) for multi-monitor setups, remembered maximized window state, **Play after preparing shaders**, **Custom environment variables**, and a purple default theme.
- **Display Sync, Image Quality, HDR10 Calibration, Ultrawide & Weather Fixes:** Live **Display sync** (`No tearing`, `VRR (FreeSync / G-SYNC)`, `VSync`, `Allow tearing`) in **Settings → Graphics** and **F10 → Picture** (with F9 `Sync` and `Present CPU` readouts), custom upscaler scales (**33%–100%** with Series S safety clamping above `77%`), opt-in **DLSS-G HUD recomposition** (`LARP_FRAME_GENERATION_UI=1`) for sharper HUD text and subtitles on separate UI planes, **Automatic mip bias (`auto-soft`)**, **Minimum anisotropic filtering** (`2×`–`16×`), live **HDR10 calibration** (**HDR peak brightness** `400–4000` nits, **HDR black level** `0–100`, **HDR brightness** `0–100`, and **HDR UI brightness** `80–500` nits, plus an automatic one-frame startup HDR apply nudge), **water-edge color-fringe reduction** (zeroing discarded RT+UAV targets), **shadow-pipeline wait** (`LARP_SHADOW_WAIT`, enabled by default so far shadow casters aren't dropped on first draw), **Ultrawide pause map & minimap aspect fix** (`21:9` / `32:9` / `16:10`), a live **Lens Flares** toggle (`build 1.0.2.1`), and **Rain Fix** / **Dynamic Weather Fix**.
- **Hardware Checks, 8 GB VRAM, Shader Translator FPS & Stability:** Live non-admin WDDM HAGS driver detection, **missing title DLL startup & PC Setup diagnostics** (`XboxBvhBuilder.dll`, `amd_fidelityfx_loader_xbox.dll`, `libHttpClient.GDK.dll`, `Bink2Scarlett.dll`), separate RivaTuner overlay vs. MSI Afterburner warnings, StarDesk virtual GPU deduplication, primary monitor refresh-rate check, MMCSS audio service check, FPS-cap × Frame Generation & 8 GB VRAM/ultrawide warnings, streaming VRAM headroom tracking & idle fixed-tile heap trimming, sharded texture-event worker pool & adaptive DirectStorage staging, **faster 3D volume texture copies** (`Rows2x8` paired rows), **bounded shadow-merge scratch memory** (streaming SWAR merge reducing peak scratch from `512 KiB` to `8 KiB`), **strict 6-hex-digit color & hex-text validation** (preventing UTF-8 boundary panics in overlay themes, DualSense lightbar colors, keybinds, and manifests), 16-thread CPU priority capping + idle-priority thread floor above driver background compilation, first-bind NVIDIA pipeline crash serialization, and **Shader Translator FPS & safety upgrades** (safe lane-table bounds guard preventing `0xC0000409` panics, DXR 1.1 committed-hit-gated ray-query reads, single-pass DXIL container packaging, `FAST_MUL_LEGACY` kept enabled on `±Inf`-only class checks, non-strict `1.0 / x` `arcp` `fdiv` lowering to single-instruction `MUFU.RCP`, and chunk-by-4 vectorized `s_buffer_load_dwordx{2,4,8,16}` loads).

## Requirements

- **NVIDIA GeForce RTX** is the tested Windows configuration. **AMD Radeon RDNA 2 and newer** support is experimental. Start with FSR and leave NVIDIA features off. GPUs without mesh shaders may show missing objects. Intel graphics remain unverified.
- Selected Radeon RX 7000 cards enable the car glass shader by default. RX 6000, RX 9000 and unrecognized Radeon devices skip it because some drivers hang or crash during compilation. Car windows may appear dark or flicker when it is skipped. Set `LARP_AMD_GLASS_PREPASS=0` before starting the launcher to disable the shader on other Radeon cards.
- Windows 10 or 11 x64 and an x86-64-v3 CPU with AVX2. For experimental Linux support, see the [Linux guide](linux/README.md).
- A Direct3D 12 GPU and driver with enhanced barriers, Shader Model 6.6, Resource Binding Tier 3 for direct descriptor indexing, and support for 32-lane waves. Hardware ray tracing requires DXR. The benchmark below used an RTX 3070 and the Series S preset. Other GPUs, drivers, and the Series X preset may behave differently. [Direct3D 12 descriptor indexing requirements](https://microsoft.github.io/DirectX-Specs/d3d/HLSL_SM_6_6_DynamicResources.html#device-capability).
- On Windows, Microsoft Direct3D 12 Agility SDK 1.620.2 beside the executable. The downloader also offers DLSS, FidelityFX, Streamline, and SDL3 for the features you use.

## Quick start

For a per-user Windows installation, download `Absinth-Setup.exe` and `SHA256SUMS.txt` from the same release. Compare the installer hash using `Get-FileHash -Algorithm SHA256 .\Absinth-Setup.exe` before running it. Choose a dedicated Absinth folder.

For a portable installation, download `absinth-win64.zip` and `SHA256SUMS.txt` from the same release. Compare the listed hash with the output of `Get-FileHash -Algorithm SHA256 .\absinth-win64.zip`, then extract the ZIP to a writable folder outside your game directory.

To keep launcher settings beside the executable, create an empty file named `absinth-portable.txt` next to `absinth-launcher.exe` before first launch. Existing saves and settings stay where they are.

New installations follow the Windows display language. Choose **Settings → Game & Paths → Launcher Language** to switch languages or return to **System Default**. This setting only changes the launcher. The game has its own text and subtitle setting.

With multiple controllers connected, Auto checks for duplicate input from remapping software. This can delay PlayStation buttons and triggers by about 16 ms. Two simultaneous button presses on different controllers can look like a duplicate.

If a PlayStation controller does not respond, install **SDL3** under **Runtimes** and choose **SDL** under **Settings → Controls → DualSense Controller → PlayStation input**. Restart the game. **Native** gives the controller priority and pauses other controllers while it reports input. **Auto** respects your existing environment overrides. Switching input modes keeps your saved trigger and vibration preferences.

If the mouse pointer stays visible while you use a controller, try setting `LARP_HIDE_PAD_CURSOR=1`. You can also edit `bindings.ini` during play. The game reloads saved changes automatically.

### GUI launcher

Keep `absinth-launcher.exe` beside `absinth.exe`. Start on **Play**, choose your game folder and install the recommended files under **Runtimes**. Use **Repair** for files that fail verification. Set graphics options on **Play** and remap keys in **Settings → Controls**. Changes save automatically. If the launcher reports a missing Microsoft Edge WebView2 Runtime, install or repair the Evergreen Runtime and reopen the launcher. The `absinth.exe` command line works without WebView2.

To watch the opening videos, turn off **Settings → Game & Paths → Skip Intro Movies** before starting the game. If a clip recorder such as **Medal** expects the original `larp.exe` process name, enable **Settings → Game & Paths → Run as larp.exe for Clip Recorders** (off by default); the launcher maintains an up-to-date `larp.exe` hard link (or copy fallback) beside `absinth.exe`.

On **Play**, pick a **Quick-Launch Mode** (**Standard**, **Co-op**, or **Photo Studio**, with per-mode **Create Shortcut** supporting `--play`, `--play-coop`, and `--play-photo`), switch **Graphics Profiles** (**8 GB Smooth**, **Max Visual Quality**, **Balanced VRR + FG**, or your own custom presets saved under **Settings → Graphics**) in one click, and review your **Last session** performance card (Avg FPS, 1%/0.1% Lows, p95/p99, Hitches, VRAM Peak MB, interactive **FPS / Frame time / VRAM** SVG graph, **Export CSV** / **Export JSON**, and A/B **Compare sessions** across the last 100 sessions). Use the **Photos** tab to browse both exported phone/photo-mode `.jpg` shots and **`F12`** lossless `.png` screenshots, filter by **Favorites** or **District**, star favorites, view fullscreen, copy to clipboard, or toggle **Select** mode for lossless **Export ZIP** (`absinth-photos.zip`) and batch delete; use **Settings → Game & Paths** for **Auto-Save Backups** (rolling pre-launch save snapshots with one-click restore) and **Settings & Keybinds Backup** (portable JSON export/restore with `.bak` safety backups); use the **Console** tab's live search (`Ctrl+F`), `WARN`/`ERROR` highlighting, **Previous error** / **Next error** jump controls, **Crash Analyzer**, and privacy-redacted **Support Bundle** ZIP exporter; and use the **Achievements** tab to preview/toggle the unlock chime or export/restore `achievements.json` backups (automatic `.json.bak` safety backup before restore).

**Go back to an older version** in **Settings → Game & Paths → Previous versions**. Select an eligible stable Absinth release from `v0.1.0` onward, then confirm **Install and restart**. This changes the Absinth launcher and runtime together. Game files, saves and caches stay in place. Older launchers may ignore newer settings, so keep a copy of custom settings and shaders. Use **Check updates** to return to the latest release.

### First-person camera

First-person FOV requires the supported 1.0.2.1 game executable. Open **Settings → Graphics → First-person FOV** or use **F10 → Picture** in the game. Select **Default** to keep the original camera, or choose 70° to 120°. The number is the base horizontal angle on a 16:9 screen. Zoom and camera effects can change the visible angle. **F7** switches camera mode on supported builds.

### HDR

Turn on HDR in Windows, then turn on **HDR10** in **Settings → Graphics** and restart the game. The calibration sliders below it adjust the HDR picture live in **Settings → Graphics** or **F10 → Picture** (**Default** / **Auto** keeps the default value):

- **HDR peak brightness** (`hdr_peak_brightness`, `400`–`4000` nits): brightest highlights. Set it to your display's peak brightness (game default: `1000`).
- **HDR black level** (`hdr_black_level`, `0`–`100` in steps of `5`): lower values give deeper blacks (game default: `50`).
- **HDR brightness** (`hdr_brightness`, `0`–`100` in steps of `5`): overall HDR picture brightness while highlights stay under peak brightness (game default: `50`).
- **HDR UI brightness** (`hdr_paper_white`, `80`–`500` nits, or `LARP_HDR_PAPER_WHITE`): paper white for the separate HUD plane, menus, and F9/F10 overlays (default: `150`).

Two seconds after the world starts drawing under HDR10, Absinth automatically nudges the black level by one step for a single frame and restores it so the title consistently applies its HDR picture settings at startup (safely yielding to any manual edit).

### Photo-Studio Pro (Free-Cam & F12 Screenshots)

Absinth pairs live world staging (**F10 → World**: Weather override, Time of day, Freeze time, and Clean HUD `F11`) with a 6-DoF **Free-Cam** and lossless full-resolution **`F12`** screenshot capture (you can also launch directly in **Photo Studio** Quick-Launch mode or via `--play-photo` to enable Photo Export and hide the F9 overlay for that session):

- **In-Game Free-Cam (`F10 → World`, retail build 1.0.2.1):** Toggle **`Free-Cam`** to **On** to detach a script camera at your current gameplay viewpoint while safely freezing your character (and seated vehicle). Camera input is active whenever the game window is focused and F10 is closed, and toggling **Off** (or exiting) cleanly restores the gameplay camera and unfreezes your character:
  - **Move:** `W/A/S/D` forward/strafe · `Space` / `Ctrl` up/down · hold `Shift` for `3×` fast movement or `Alt` for `0.25×` precision slow movement.
  - **Look & Roll:** **Mouse** or **Arrow keys** to pan/tilt (`±89°` pitch clamp) · `Q` / `E` to roll · `R` to reset roll to level.
  - **Live Framing (`F10 → World`):** Adjust **`Free-Cam speed`** (`0.5x`, `1.0x`, `2.0x`, `4.0x`) and **`Free-Cam FOV`** (`35`, `50`, `65`, `80`, `95` vertical degrees) live without restarting.
- **Lossless Full-Resolution Screenshots (`F12` or `F10 → World → Take screenshot (F12)`):** Works on any build. Captures the full-resolution swap-chain backbuffer asynchronously on a background worker thread (no render stall) strictly **before** Absinth's F9/F10/Co-op/toast overlays paint — combine with **`F11` Clean HUD** for a 100% spotless frame. Handles SDR (`R8G8B8A8`, `B8G8R8A8`, `R10G10B10A2`) and HDR10 PQ swap chains (automatic PQ-to-sRGB tone mapping), writes an atomic lossless PNG to `<data_dir>\7952987A\Photos\absinth-YYYYMMDD-HHMMSS-mmm.png`, records your live in-game district in `photos-meta.json` so it appears immediately in the launcher's **Photos** tab, and shows a brief 1.5 s `"Screenshot saved"` toast.

### Linux launcher

For releases with `absinth-linux-x86_64.tar.gz`, extract the archive on a Linux filesystem and run `./absinth-launcher` from the extracted `absinth` directory. The desktop launcher uses Python 3.10+ and Tk. It can check your setup, prepare shaders and launch the Windows runtime through Proton with umu or an initialized Wine prefix. The Windows portable ZIP also includes the command-line helpers. See the [Linux guide](linux/README.md) for dependencies and known limitations. Linux support is experimental.

### Command line

Open PowerShell in the extracted folder. This example downloads the Direct3D runtime, DLSS, Streamline, MFG-Unlocker (for RTX 20/30/40 DLSS Frame Generation), FidelityFX, and SDL3. Use `-Components D3D12` for the Direct3D runtime alone. The downloader verifies pinned SHA-256 digests and saves upstream license terms beside them.

```powershell
.\scripts\get-runtimes.ps1 -Components D3D12,DLSS,Streamline,MFG,FSR,SDL3
$env:LARP_DLSS_PATH = Join-Path $PWD.Path 'dlss'
$env:LARP_STREAMLINE_DIR = Join-Path $PWD.Path 'streamline'
$env:LARP_MFG_UNLOCKER = Join-Path $PWD.Path 'mfg\MFGUnlocker.dll'
$env:LARP_FSR_PATH = Join-Path $PWD.Path 'fsr'
$env:LARP_RESOLUTION = '1920x1080'
$env:LARP_FRAME_RATE = '60'
.\absinth.exe run 'F:\Games\Xbox Series Title\game_scarlett_master.exe' --execute --console series-s
```

Run `.\absinth.exe config` to see the active data and cache paths. On Windows they default to `%LOCALAPPDATA%\larp\data` and `%LOCALAPPDATA%\larp\cache`. If a `data` or `cache` folder already exists beside `absinth.exe`, as in a portable installation, that folder is used instead, and the launcher picks it up on first run too. Set `LARP_DATA_DIR` and `LARP_CACHE_DIR` to use other locations outside the source checkout.

### Native DLSS Frame Generation on RTX 20/30/40/50 (Built-in MFG-Unlocker)

On NVIDIA RTX GPUs (including RTX 20/30/40 series), the launcher integrates [Universal MFG-Unlocker v1.7.3](https://github.com/dashdogy/MFG-Unlocker) directly alongside NVIDIA Streamline so you get **native DLSS Frame Generation (2×–4×) + NVIDIA Reflex** with much higher visual quality than FSR Frame Generation:

```ini
upscaler = dlss
upscaler_mode = quality
frame_generator = dlss
frame_generation = 2x
reflex = on
```

Game Default (TAAU) uses the game’s own upscaler. At 1920×1080 it renders at 1280×720. Existing `upscaler = off` settings keep this behavior.

`upscaler_mode` takes `native` (DLAA with DLSS), `ultra quality`, `quality`, `balanced`, `performance`, `ultra performance`, or a custom percentage from `33%` to `100%` (for example `42%` or `85%`, or `LARP_UPSCALER_SCALE=42%`).

For Series S DLAA or custom scales above `77%`, select an output resolution up to 2560×1440, then choose DLSS. Auto works if it selects DLSS. Native mode is experimental on Series S and falls back to Quality if memory checks fail, and custom scales above `77%` clamp to `77%` (or Quality at `98%`–`100%`) when native eligibility is unavailable.

On either profile, DLSS at 1920×1080 uses 1920×1080 for DLAA, 1280×720 for Quality and 960×544 for Performance. Scaled modes round to whole 16-pixel tiles to keep reflection buffers aligned. The launcher shows the expected input size beside each mode and beside the custom percentage slider. Press F9 to see the game’s actual render and output sizes. The separate DLSS model preset changes how DLSS processes the image.

**DLSS-G HUD recomposition (opt-in)** — Enable **Settings → Upscaling & Frame Gen → DLSS-G HUD recomposition** (or set `LARP_FRAME_GENERATION_UI=1`) to keep HUD text and subtitles sharper during DLSS Frame Generation on separate UI planes (Series S and ultrawide). Off by default.

**Display sync (FreeSync / G-SYNC)** — Choose **Settings → Graphics → Display sync** or switch live in **F10 → Picture** (or set `LARP_DISPLAY_SYNC=vrr|vsync|tearing`). **Auto (No tearing)** keeps default flip presentation without tearing; **VRR (FreeSync / G-SYNC)** paces presents below the active monitor's refresh rate, including generated frames; **VSync** locks to display refresh; **Allow tearing** presents immediately. Enable FreeSync or G-SYNC on your monitor and in your graphics driver first.

Customize the **F9 performance overlay** from **Settings → Graphics** or live in **F10 → Picture**: resize it from 75% to 200% (`LARP_PANEL_SCALE`), move it to any of the four screen corners (`LARP_PERF_OVERLAY_POS`), adjust background opacity from 25% to 100% while keeping text and frametime graphs crisp (`LARP_PERF_OVERLAY_OPACITY`), enable the optional **Overlay Location** / **`F9 location`** row (`off`, `district`, or `coords` via `LARP_PERF_OVERLAY_LOC`, zero shader cache impact), and monitor live GPU/CPU temperatures alongside FPS, frametimes, VRAM, active `Sync` mode, and `Present CPU`.

**XeSS frame generation** — Install **Intel XeSS** under **Runtimes**, set **Frame generation** to **2x**, then select **XeSS** as the **Frame generator** on NVIDIA or AMD. Restart the game. You can keep DLSS as your upscaler. This selects Intel’s swap chain and skips MFG Unlocker. It does not load a separate XeSS engine from an external SM86 pack.

FSR is also available for both upscaler and frame generator (`frame_generator = fsr`, `frame_generation = 2x`). The benchmark figures below count native rendered frames with frame generation disabled.

**Graphics**, **Upscaling & Frame Gen** and the quick settings on **Play** warn when frame generation outputs more frames than your main display's refresh rate (FPS cap × factor; Auto counts as 30). The factor counts only frames that will be generated: it follows the frame generator, your card and the runtimes whose files **Runtimes** finds, even with a hash mismatch, because the game loads those too (without Streamline, for example, Auto falls back to FSR at 2×). The warning offers the largest factor that fits, else an FPS cap of 30, 40 or 60, else turning frame generation off. When your display supports a faster refresh rate at its resolution, the warning names it, and **Open display settings** opens the Windows page where you choose it. Presets that turn on 2× frame generation also lower the FPS cap to 40 or 30 where that keeps the frames within your display's refresh rate.

Separately, whenever frame generation is on with less than 9 GB of video memory at an output of 3440×1440 pixels or more (about 5 megapixels; it is a pixel count, so 3840×1080 does not count), these pages warn that it can overflow video memory and recommend frame generation off, Ultra Performance and a 30 FPS cap. That warning replaces the refresh rate one. When frame generation also outputs more frames than your display's refresh rate and the display supports a faster one, the warning still names it, with **Open display settings**. With that little video memory at such an output, the launcher also stops suggesting presets that turn frame generation on, even while it is off. Nothing changes until you select a button.

### PC Setup

The launcher's **PC Setup** page checks the usual causes of crashes and low frame rates: pagefile, NVIDIA shader cache profile, which GPU runs `absinth.exe` on PCs with two GPUs (deduplicating virtual display adapters such as StarDesk), live hardware-accelerated GPU scheduling queried directly from the graphics driver, your main display's refresh rate, the Windows MMCSS audio service, driver version, game files (including the required title DLLs `XboxBvhBuilder.dll`, `amd_fidelityfx_loader_xbox.dll`, `libHttpClient.GDK.dll`, and `Bink2Scarlett.dll`), controller remappers, overlays (separating RivaTuner Statistics Server from MSI Afterburner alone), RAM and disk space, plus settings for your card's VRAM. **Apply all recommended** fixes them in one go (pagefile, MMCSS and GPU scheduling ask for administrator approval and a restart). When your main display runs below a clearly faster refresh rate it supports at its resolution, **Open display settings** opens the Windows display settings so you can choose it there; **Apply all recommended** leaves that change to you. Coming from LarpCity or VODKA? The same page finds your existing saves and imports them, backing up Absinth's own saves first.

### Mods

Open **Mods** in the launcher and drag and drop trusted `.zip`, `.asi`, `.dll`, or `.luau` files onto the **Install mods** dropzone (or click **Install mod…**), or select **Open folder** to copy files manually into the `mods` folder beside `absinth.exe`. The installer rejects executables (`.exe`, `.bat`, `.ps1`, etc.) and ZIP path traversal, and extracts VISE `plugins/` / `scripts/` archives cleanly. Return to the launcher or click **Refresh** to rescan. Mods can access your files and run code on your PC.

Use **Mod Profiles** to switch in one click between built-in presets (**Vanilla — All Mods Off** and **Co-op Safe**, which disables native mods and VISE for clean Co-op sessions) or save and manage your own custom mod loadouts. When duplicate filenames exist across native or VISE folders, the **Mod conflicts detected** banner lists every colliding file and its exact locations.

Close the game before switching mods or applying profiles. The next launch uses the enabled files. Check **Console** (and **Crash Analyzer**) for load errors. The optional extra folder is searched first. Duplicate names can be skipped, and ViceHook manages nearby ASI files.

**Native mods** and **VISE** are separate. Disabling native mods leaves VISE active. If VISE is installed, manage its loader, plugins and scripts in its own section. Luau scripts need `vise-luau.asi`. The launcher leaves conflicting files alone.

For command-line use, `LARP_MODS_DIR` adds a search folder and `LARP_NO_MODS=1` disables native mods. Native loading is based on LarpCity.

### Ultrawide (built-in VI-Ultrawide)

Turn on **Ultrawide** in the launcher's Graphics page (or set `LARP_ULTRAWIDE=1`) to play at your monitor's own resolution: 21:9, 32:9 or any other shape, with the HUD, menus, pause map, and minimap laid out aspect-correctly and the loading art fitted. Built-in pause map fixes keep the 3D map, cursor ring, minimap, and pause submenus aligned with the active HUD scale on 21:9, 32:9, and 16:10 displays without affecting 16:9 outputs. It is [VI-Ultrawide](https://github.com/outcome/VI-Ultrawide) by **outcome**, built into `absinth.exe` (no `dxgi.dll` needed). Its options (a fixed `res_x`/`res_y` instead of the monitor's, `fov_scale`, `hud_scale`, `disable_upscaling`, ...) are in `ultrawide\uw-options.ini` beside `absinth.exe`, created on the first start with it on. Off by default; 16:9 players need nothing.

**Ultrawide and 16:10 monitors** — Choose **3440×1440** or a 16:10 size under **Resolution**, or set `LARP_RESOLUTION` to a preset such as `3440x1440`. These presets use VI-Ultrawide’s resolution, aspect ratio and UI fixes automatically, even with the Ultrawide toggle off. They ignore `uw-options.ini`. To return to a standard mode, turn off Ultrawide and choose Default or a 16:9 resolution.

### Native PC Keyboard & Mouse Controls

Absinth ships with native 1:1 raw mouse aiming, context-aware per-seat driving/boat/aircraft controls, surgical native RAGE actions (`H` headlights, `G` quick throw/detonate, `X` swap camera shoulder, `Ctrl` underwater dive, `RMB` drive-by aim without braking, scroll-wheel weapon switching, 0 ms minigame right-stick detection), PC keyboard key-cap / PlayStation button prompts, and a live in-game **`F10 → Controls`** editor (ported from `CNF-Mouse-Keyboard`, `Night6767/NativeKeyboardandMouse`, `Darner`, and `larpcity/larp`, GPL-3.0-or-later).

Keep your current controller scheme. With the default keyboard bindings, use **Shift** to run, **Space** to jump or use the handbrake, **Ctrl** to crouch or lean, **N** for the horn, and **Enter** to confirm menus. For automatic repeated taps, assign **Shift** to **Auto-Sprint Key** and choose **Tap A** under **Sprint Mode**. To mute controller vibration, set **Vibration & Haptics Strength** to **0** in the game's controller settings. Trigger resistance has its own launcher setting, **DualSense Adaptive Triggers**.

**Partial trigger pressure** — For a minigame that needs a steady trigger, hold **U** for LT or **O** for RT. Each starts at 50%. For a single-trigger prompt, a vehicle interaction, or a minigame that doesn't detect these keys, hold **Alt** as well (the default **RightStickMouse** modifier).

| Hold | Decrease | Increase |
| --- | --- | --- |
| **U** for LT | **7** | **8** |
| **O** for RT | **9** | **0** |

Use the top row of number keys. Release the number to keep that pressure, then release **U** or **O** to let go of the trigger. You can hold both triggers at different levels. For example, to steady engine RPM, hold **Alt + O**, tap **9** or **0** until the gauge is in range, then keep holding **Alt + O**. Existing key assignments take priority. In detected two-trigger minigames, the mouse buttons also raise pressure gradually while held and lower it on release.

**Aircraft** — With keyboard driving enabled, pilots use **W/S** for throttle, **Shift/Ctrl** for pitch, **Q/E** for yaw and **G** for landing gear. Throttle follows the forward and back bindings. Choose two non-conflicting pitch keys under **Vehicles & Aircraft** to keep those keys on throttle. If either direction has no usable key, forward and back control pitch instead.

For an optional GTA V PC-style keyboard layout, edit the active `bindings.ini`, use **F10 → Controls**, or open **Settings → Controls → Vehicles & Aircraft** in the launcher:

```ini
AircraftYawLeft = A
AircraftYawRight = D
AircraftPitchForward = Num8
AircraftPitchBack = Num5
AircraftRollLeft = Num4
AircraftRollRight = Num6
AircraftFire = Space
AircraftGear = G
```

These are editable file values, not a fixed preset. Save the file to reload valid changes during play. `Num4` means the numeric keypad, while `4` means the top number row; enable Num Lock for the keypad. Throttle continues to follow `MoveUp` / `MoveDown` (W/S by default), so changing those shared bindings also changes movement and ground-vehicle controls.

`AircraftRollLeft`, `AircraftRollRight`, and `AircraftFire` are unbound by default in the launcher. Roll directions accept multiple keys; `AircraftFire` accepts one key. Clear the bindings to keep the original shared roll axis and fire mapping.

Set both roll directions to usable, non-conflicting keys to replace the shared left/right movement axis **only while piloting**. A/D can then supply yaw without also banking. `AircraftFire` sends aircraft weapon fire independently of the yaw keys. On foot, in ground vehicles, as a passenger and in menus, the ordinary bindings remain active. Quick Navigation keeps its menu buttons, and manual right-stick / forced on-foot modes keep their existing behavior.

With **NativeActions** enabled on supported retail build 1.0.2.1, yaw uses dedicated native flight inputs once both directions are connected. Holding the yaw key then no longer sends the virtual X/B buttons shared with phone actions; the explicit cancel binding still works. Until those routes are available, or with native actions disabled, yaw keeps the virtual-pad fallback and can still overlap phone actions.

Leaving the optional roll/fire bindings unassigned preserves the shared roll axis and fire fallback. An incomplete or conflicting roll pair falls back to the shared movement axis. Existing files and the default layout are not rewritten. Keyboard driving must be enabled; some aircraft do not have weapons or retractable landing gear.

- **Live hotkeys:** `F5` Force On-Foot toggle · `F6` cursor lock/unlock · `F7` First-Person View · `F8` cycle vehicle camera auto-center (`auto` 1.5 s / `off` / `on`) · `[` / `]` live AimSensitivity · `F9` performance HUD · `F10` settings, live Controls, World & Co-op (when active) · `F11` Clean HUD toggle · `F12` lossless full-resolution PNG screenshot (saved to Photos) · `Alt+Enter` borderless fullscreen toggle.

**Xbox-compatible aircraft yaw** — Enable **Aircraft bumper yaw** in **F10 → Controls** or **Settings → Controls → Vehicles & Aircraft** in the launcher. It defaults to off and saves as `AircraftBumperYaw = 1` in `bindings.ini`. With **Native PC Actions** enabled and both native yaw routes available on supported build 1.0.2.1, **LB** and **RB** turn the nose left and right while piloting. Hold **A** before pressing a bumper to use its original action, including **RB** weapon fire where available. X/B keep their original game actions, including B for phone cancel. The option yields to Quick Navigation and menus, and stock bumper behavior applies in other seats and when the native paths are unavailable.

### Post-Processing & Screen Effects

In **Settings → Graphics → Post-Processing & Screen Effects** (also in `settings.ini` and the in-game `F10` menu), you can toggle:

- **Motion Blur** (`motion_blur`) — camera and object motion blur.
- **Depth of Field** (`depth_of_field` / `LARP_DEPTH_OF_FIELD=0`) — *experimental*; disables depth-of-field blur so everything stays in focus.
- **Vignette** (`vignette` / `LARP_VIGNETTE=0`) — *experimental*; disables final-pass corner darkening (re-translates only the ~13 composite shaders on next launch).
- **Aim & Speed Vignette** (`aim_vignette` / `LARP_AIM_VIGNETTE=0`) — *experimental, build 1.0.2.1*; disables the extra dark vignette and exposure shift while aiming or driving fast.
- **Dark Screen Edges** (`dark_edges` / `LARP_DARK_EDGES=0`) — *experimental, partial*; disables the dark top/bottom/side screen gradients in both the composite and local-exposure grid.
- **Heat Haze** (`heat_haze` / `LARP_HEAT_HAZE=0`) — *experimental*; takes the built-in zero-heat-haze skip path in `PS_EarlyComposite_HeatHaze_*` and `CS_*ApplyDiffusionInScattering_HeatHaze`, removing heat shimmer distortion while keeping sky and atmospheric scattering intact.
- **Lens Flares** (`lens_flares` / `LARP_LENS_FLARES=0`) — *experimental, build 1.0.2.1*; hides bright light and sun lens flares live without touching the shader cache.

All six shader/hook toggles default to **On** (leaving the title's look and full shader cache untouched until toggled off).

## Free-Roam Co-op (Beta)

Absinth includes an experimental **Free-Roam Co-op** mode (Stage 2) targeting retail Xbox Series build **1.0.2.1**, letting up to **8 players** (1 host + up to 7 peers) explore together over direct UDP on a LAN or a mesh VPN such as **Tailscale** or **ZeroTier**. It synchronizes player positions, smoothed velocity/dead-reckoning, headings, ped models, vehicles (including headlights, running engines, and shared-vehicle passenger seats), pause-map waypoints, active weapon/aim state, and optional host clock & weather — with automatic distance culling (`300 m` spawn / `350 m` despawn) to protect 8 GB VRAM and entity pools.

> **Safety & Zero Overhead:** Co-op is strictly opt-in (**Singleplayer** / `LARP_COOP_MODE=off` by default). When off, Absinth installs **zero** Co-op hooks, creates **zero** sockets or background threads, leaves the F10 menu and Play tab unchanged, and causes **zero shader or pipeline cache invalidation**. Its standalone Windows UDP socket is completely isolated from the game's HLE networking layer, so **Xbox Live and Rockstar servers remain 100% blocked**. Because Co-op is an experimental beta, clone a Save Profile under **Settings → Game & Paths** or use a backup save before testing.

### 30-second Solo Loopback Test

Verify Co-op end-to-end on a single PC before inviting friends:

1. Open the **Co-op** tab in `absinth-launcher.exe`.
2. Select **Solo Loopback Test** (`Self-Test`).
3. Click **Play Co-op** (or switch back to **Play**, where the purple Co-op banner shows `Co-op active: Solo Loopback Test (UDP 27060)` with **Configure** and **Turn off** buttons).
4. Load into free-roam — within ~2 seconds, a real localhost UDP host and virtual **Ghost (Test)** client connect and mirror your movement 250 ms later ~3.5–5.5 m beside you, complete with a minimap blip, live top-right Co-op HUD & Event Feed, synced map waypoint mirror (`+18 m` offset when you set a pause-map waypoint), and vehicle sync. Open **F10 → Co-op** to try **Teleport to Peer** and live toggles.

### LAN & Tailscale / ZeroTier Setup (Host & Join)

Host and joining players must use the same UDP port (default **`27060`**, valid range `1–65535`). Over the internet, a mesh VPN like **Tailscale** or **ZeroTier** avoids router port forwarding; otherwise forward UDP `27060` on the host's router.

- **Host a session:**
  1. Open **Co-op** and choose **Host Session** (`UDP Host`).
  2. Set your **Player name** (up to 24 characters) and **UDP port** (`27060` by default).
  3. Click **Allow in Firewall** next to **Your LAN address** and approve the UAC prompt to create/update the inbound Windows Defender Firewall rule `Absinth Co-op UDP <port>`.
  4. Click **Copy** to share your LAN `IP:port` with players on your network (or share your Tailscale / ZeroTier IPv4 address + port over the internet), then click **Play Co-op**.
- **Join a session:**
  1. Open **Co-op** and choose **Join Session** (`UDP Client`).
  2. Enter the host's LAN or Tailscale / ZeroTier **Host IP address** and matching **UDP port**, plus your **Player name**.
  3. Once the host is running in Host mode, click **Test Connection** to send a pre-launch UDP ping — the inline badge reports `Host reachable · <N> ms` or a clear firewall/timeout hint before you launch.
  4. Click **Play Co-op**.
- **Play-tab Co-op indicator:** Whenever Co-op is armed (`Host`, `Join`, or `Loopback`), the **Play** tab displays a compact Co-op status banner with **Configure** and **Turn off** buttons so you always know before launching (hidden in Singleplayer).

### In-Game Co-op Features

- **In-game Co-op HUD & Live Event Feed:** Compact top-right overlay showing the active mode, your peer slot (`#0`–`#7`), live ping (`ms`), connection status, each remote peer's name, distance (`m`), seat/state (`drv` / `pax` / `foot`), and weapon/aim indicator (`aim`, `aim!` when shooting, `rld` when reloading, `wpn` when armed), plus a bounded rolling **Event Feed** (last 3 events, dimming at 5 s and fading out after 8 s) for peer joins (`+ <name> joined`), leaves (`- <name> left`), synced waypoints (`* <name> set waypoint`), and teleports (`* Teleported to <name>`).
- **Minimap Blips & Map Waypoint Sync:** Each connected peer gets a distinct color-coded minimap blip (`0.85` scale on foot, `1.0` in a vehicle) that smoothly tracks ped ↔ vehicle transitions and is cleanly removed on despawn, disconnect, or exit. Placing or clearing a pause-map waypoint automatically broadcasts it across connected peers (including late joiners) as a distinct per-peer map/minimap waypoint blip, cleanly removed when cleared or on disconnect/shutdown.
- **Shared-Vehicle Passenger Seats (`seat_index`):** Tracks driver (`-1`) and passenger (`0..=6`) seats. When a remote peer is within `4.5 m` in the same vehicle model on a distinct valid seat, Absinth seats the remote ped directly inside your vehicle rather than spawning a colliding duplicate car — and cleanly detaches and respawns their own car if they exit or separate beyond `8 m`.
- **Weapon & Aim Status Sync:** Synchronizes active weapon (`weapon_hash`) and aiming/shooting/reloading flags (`aim`, `aim!`, `rld`, `wpn`) to the Co-op HUD and equips verified held weapons on remote peds when owned.
- **Live `F10 → Co-op` Controls:** When Co-op is active, `F10` adds a 5th **Co-op** tab (`Picture`, `Untested`, `Controls`, `World`, **`Co-op`**) with live controls that take effect immediately without restarting (the Co-op tab is hidden when Co-op is off):
  - **Co-op HUD** (`on` / `off`) — toggles the top-right Co-op overlay immediately.
  - **Co-op World Sync** (`on` / `off`) — toggles host clock/weather broadcast and client sync live.
  - **Teleport to Peer** (`press Enter`) — queues a safe one-shot teleport beside the closest connected peer (`+2.5 m` lateral on foot / `+3.5 m` in a vehicle, `+0.5 m` vertical clearance).
- **Discord Rich Presence × Co-op:** When Co-op is active, Discord Rich Presence automatically adds your live Co-op state (e.g., `Co-op Host (2/8)`, `Co-op (3/8)`, `Co-op Connecting`, or `Co-op Loopback`, plus German equivalents) alongside your current district and activity.

### Co-op Environment Variables (CLI)

When launching `absinth.exe` from the command line, configure Co-op with these environment variables:

| Variable | Default | Effect |
| --- | --- | --- |
| `LARP_COOP_MODE` | `off` | Co-op mode: `off`, `host`, `join` (alias `client`), or `loopback` (aliases `ghost`, `test`). |
| `LARP_COOP_ADDR` | `127.0.0.1` | Host IPv4 address or hostname to connect to in `join` mode. |
| `LARP_COOP_PORT` | `27060` | UDP port (`1–65535`) used for hosting or joining. |
| `LARP_COOP_NAME` | `Player` | Display name shown to peers in the Co-op HUD (up to 24 UTF-8 bytes). |
| `LARP_COOP_SYNC_WORLD` | `1` | Sync host in-game clock and weather (`0`, `off`, `false`, or `no` to disable). |
| `LARP_COOP_HUD` | `1` | Show the top-right Co-op HUD overlay (`0`, `off`, `false`, or `no` to hide initially). |

```powershell
# Example: host a Co-op session on UDP 27060 from PowerShell
$env:LARP_COOP_MODE = 'host'
$env:LARP_COOP_PORT = '27060'
$env:LARP_COOP_NAME = 'Alex'
.\absinth.exe run 'F:\Games\Xbox Series Title\game_scarlett_master.exe' --execute --console series-s
```

## Performance

Measured on an **RTX 3070 8 GB** + **Ryzen 5 7600 (6C/12T)**, Xbox Series S preset, **1920×1080**, **DLSS Quality (Preset K)**, **Hardware Ray Tracing ON**, **Native / Frame Generation OFF**, 8 subrender workers, warm caches:

### VODKA v0.4.0 vs LarpCity `v1.2.6-rc.2` (Back-to-Back Warm Runs, `-NoCardTimes`)

| Benchmark | **VODKA v0.4.0** | LarpCity `v1.2.6-rc.2` (`06c7b857`) | Gain |
| --- | ---: | ---: | ---: |
| **City — Median (120 s open world)** | **`30.4 fps`** (`33.0 ms`) | `25.4 fps` (`39.4 ms`) | **+19.7%** (`+5.0 fps` / `-6.4 ms`) |
| **City — Matched Draws (`8.4k–9.1k`)** | **`29.8 fps`** | `26.0 fps` | **+14.6%** (`+3.8 fps`) |
| **City — 1% Low (p99 frametime)** | **`23.4 fps`** (`42.8 ms`) | `20.4 fps` (`49.1 ms`) | **+14.7%** (`+3.0 fps`) |
| **City — CPU Frame Prep** | **`3.9 ms`** | `6.3 ms` | **-38.1%** (`-2.4 ms`) |
| **Prologue — Median (best of 2 `rc.2`)** | **`47.0 fps`** | `43.2 fps` | **+8.8%** (`+3.8 fps`) |
| **Prologue — 1% Low (p99 frametime)** | **`36.2 fps`** | `33.0 fps` | **+9.7%** (`+3.2 fps`) |
| **Prologue — Peak VRAM** | **`6,122 MB`** | `6,414 MB` | **-292 MB** |

### Deterministic Prologue Cutscene (Historical Progression, `-NoCardTimes`)

| Metric / Draw Band | Original `cnf` v2 (`ce75e9b`) | **VODKA v0.2.2** | **VODKA v0.3.0 (Fat LTO + PGO)** | Gain vs `cnf` v2 |
| --- | --- | --- | --- | --- |
| **Overall Median FPS** | `40.20 fps` (`25.60 ms`) | `49.70 fps` (`20.10 ms`) | **`49.70 fps`** (`20.10 ms`) | **+23.6%** (`-5.50 ms`) |
| **Overall Mean FPS** | `36.34 fps` | `45.59 fps` | **`47.11 fps`** | **+29.6%** |
| **500–2000 draws** (interior / close-ups) | `43.80 fps` (`23.90 ms`) | `52.50 fps` (`19.10 ms`) | **`55.20 fps`** (`18.10 ms`) | **+26.0%** (`-5.80 ms`) |
| **3000–4500 draws** (heavy outdoor / water) | `27.60 fps` (`36.20 ms`) | `35.90 fps` (`27.80 ms`) | **`38.60 fps`** | **+39.9%** |
| **4500–7000 draws** (peak complexity) | `31.50 fps` (`31.70 ms`) | `35.90 fps` (`27.80 ms`) | **`36.90 fps`** | **+17.1%** |
| **Time to World Entry** | `60.5 s` | `52.4 s` | **`42.4 s`** | **-29.9%** (`-18.1 s`) |
| **Peak VRAM** | `7511 MB` | `7428 MB` | **`6415 MB`** | **-1096 MB** |

### Apples-to-Apples Same-Path `v0.2.2` → `v0.3.0` Progression (`LARP_CARD_TIMES=1`, `-Fast`)

| Build (same binary path & warm cache) | Overall Median | Mean | 1% Low | CPU Prep Median | `500–2000` draws | `3000–4500` draws |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| **VODKA v0.2.2** baseline | `38.70 fps` (`26.00 ms`) | `39.67 fps` | `25.40 fps` | `6.20 ms` | `49.50 fps` (`22.00 ms`) | `30.20 fps` |
| **VODKA v0.3.0 (Fat LTO + PGO)** | **`50.00 fps`** (`20.00 ms`) | **`47.14 fps`** | **`33.40 fps`** | **`3.00 ms`** | **`55.70 fps`** (`18.40 ms`) | **`37.60 fps`** |
| **Net `v0.3.0` Gain vs `v0.2.2`** | **+11.30 FPS (+29.2%)** | **+7.47 FPS** | **+8.00 FPS (+31.5%)** | **-3.20 ms (>2×)** | **+6.20 FPS (-3.60 ms)** | **+7.40 FPS (+24.5%)** |

### Open-World City Stress Test (`v0.3.0`, 15 s warmup + 120 s measurement, `-NoCardTimes`, 7000+ draws)

- **Overall:** **`33.00 fps` median** (`30.30 ms`), **`32.96 fps` mean**, **`48.4 s` world entry**, **`5867 MB` peak VRAM** (with NVIDIA DXCache trimmer reclaiming up to **~3.0 GB** of system RAM working set and `sendprep` gaining up to **1.29 ms/frame** of CPU/GPU overlap).
- **By draw band:** `3000–4500`: **`37.70 fps`** · `4500–7000`: **`33.10 fps`** · `7000+`: **`32.00 fps`** (`31.30 ms`).

In addition to Sprints 1–8 (which cut D3D12 command-list submissions from **152.5 to 78 lists/frame** and stripped >28,000 static DXIL instructions while keeping bit-exact unfused `SV_Position` invariance), `v0.3.0` adds Fat LTO + Prologue/City PGO (`x86-64-v3`), `RaytraceVBuffer` release-counter removal & `RAY_FLAG_SKIP_PROCEDURAL_PRIMITIVES` across 81 compute RT shaders, VRAM `LiveSlab` + `PREFER_FAST_TRACE` DXR acceleration, lock-free descriptor & region hot paths, 8 GB VRAM size-segregated heaps + `ownedslab` + `placeline`, split `sendprep` submissions, the complete **Gimzzy v3.0.0** audio-crackling and RAM/VRAM leak fix pack, and `larp-shader` exact mesh output counts & native f16/interp fixes. See the [changelog](CHANGELOG.md) for full details.

### Offline shader prewarming

To pre-translate shaders into the active `LARP_CACHE_DIR\shaders` cache before launching (also integrated into the GUI launcher):

```powershell
.\absinth.exe prepare-shaders 'F:\Games\Xbox Series Title' --pipelines
```

Choose **Settings → Advanced → Shader preparation**. **Full** is the launcher default. **Balanced** prepares compute shaders and graphics shaders used in previous draws. **Fast** translates shaders without preparing pipelines. On the command line, use `--prepare-mode full`, `--prepare-mode balanced` or `--prepare-mode fast`. The CLI defaults to Fast. The existing `--pipelines` flag selects Full and cannot be combined with `--prepare-mode`.

Turn on **Play after preparing shaders** below it, or in the shader progress box, to start the game as soon as a preparation started in the launcher finishes without errors. A cancelled or failed preparation never starts the game. Neither does a preparation during which a PC Setup action is used, an update installs, or **Minimum anisotropic filtering** is changed (since anisotropy affects pipeline cache identity).

## Diagnosing long frames

For a repeatable GPU crash, enable **Settings → Advanced → GPU crash details** before launching again. This adds diagnostic overhead. Turn it off after collecting the log. Command-line users can set `LARP_D3D12_DRED=hw` for hardware breadcrumbs on supported devices.

Keep the shader cache when updating. The first launch can take longer while Absinth refreshes the pipeline manifest. It loads previously used pipelines and shadow casters while there is enough free RAM and Windows commit space.

The log reports frame intervals of 65 ms or more after startup. Search for `hitch: frame interval` and `DLSS frame generation: paused`. Times are in milliseconds. The preparation, wait and presentation counters can overlap, so adding them can overstate the delay.

Each hitch report shows the time and volume of data copied from the game's memory during preparation (`copies_ms`, `copies_mb`). `copyback_ms` measures time spent comparing and copying results back, and `copyback_mb` counts the data that changed. Both pairs measure activity between consecutive presents. Worker activity can cross frame boundaries, so compare several reports from the same view before attributing a slowdown to copying or streaming.

Optional environment variables for troubleshooting are listed below. Restart the game after changing one. In the launcher, enter them in **Settings → Advanced → Environment variables**, one `KEY=VALUE` per line (lines starting with `#` are ignored). They apply to Play and Prepare Shaders and override the launcher's own settings. `LARP_LOG` and `NO_COLOR` are reserved for the launcher. So are `LARP_GAME_DIR`, `LARP_DATA_DIR`, `LARP_CACHE_DIR`, `LARP_SHADER_REPLACE`, `LARP_MNK_BINDINGS` and `LARP_MODS_DIR`, which it sets from its own folder and file settings.

| Variable | Effect |
| --- | --- |
| `LARP_HITCH_MS=100` | Log frames of 100 ms or longer. Set to `0` to disable these reports. |
| `LARP_HOST_RAM_FLOOR_MB=768` | Skip new optional GPU copies when free system memory drops below 768 MiB. Off by default. Host copies may take more memory and run slower. |
| `LARP_THIN_PRIORITY=normal` | Restore the previous translator thread priority and Windows power policy. |
| `LARP_BG_ECORES=0` | Disable background efficiency-core placement on hybrid CPUs. |
| `LARP_TITLE_PRIORITY_MAX=off` | Leave the game's thread priority requests unclamped. By default, they are capped at above normal on CPUs with up to 16 threads, and on any CPU when the game's threads are limited to 12 or fewer processors. Time-critical requests are never capped. |
| `LARP_TITLE_PRIORITY_MIN=off` | Disable the idle-priority thread floor. By default, the game's idle-priority threads are raised to lowest (`-2`) so they stay above the driver's background shader compiler without starving foreground work (capped by `LARP_TITLE_PRIORITY_MAX`). |
| `LARP_STREAM_PRESSURE_MARGIN_PCT=12` | Opt into earlier texture-streaming thinning when DXGI VRAM usage comes within this percentage of the effective budget (0 / off by default; does not change placement or pool budgets). |
| `LARP_TEXEVENT_THREADS=4` | Override the sharded texture-event worker pool thread count. |
| `LARP_DSTORAGE_STAGING_MB=64` | Override the adaptive DirectStorage staging buffer cap (in MiB). |
| `LARP_DISPLAY_SYNC=vrr` | Override the `display_sync` presentation policy (`vrr`, `vsync`, `tearing`, or default no-tearing). Live-adjustable in **F10 → Picture** when unset. |
| `LARP_UPSCALER_SCALE=42%` | Override `upscaler_mode` with a custom percentage (`33%`–`100%`) or factor (`0.33`–`1.00`). |
| `LARP_FRAME_GENERATION_UI=1` | Opt-in DLSS-G HUD and subtitle recomposition on separate UI planes (Series S and ultrawide). Also under **Settings → Upscaling & Frame Gen**. Off by default. |
| `LARP_ANISOTROPY=8` | Optional minimum anisotropic filtering for repeating, mip-filtered textures (`2`, `4`, `8`, or `16`). Also under **Settings → Graphics**. Preserves stronger game filtering and existing LOD bias. Restart required (affects pipeline cache identity). Unset by default. |
| `LARP_MIP_BIAS=auto-soft` | Under **Advanced**, **Automatic mip bias (auto-soft)** uses log₂(render width / display width) for eligible dynamic samplers when created. It replaces the saved manual launcher offset and adds to the game's own bias. May sharpen details or increase shimmer. Off by default. |
| `LARP_LENS_FLARES=0` | Hide bright light and sun lens flares live on build 1.0.2.1 (also in **Settings → Graphics** and **F10 → Picture**). |
| `LARP_IN_WORLD_PIPELINE_WORKERS=2` | Limit pipeline workers after startup to two, capped by the startup worker count. |
| `LARP_LAZY_PIPELINES=1` | Skip replay of the full pipeline list. Compute, bake, cull and previously used graphics pipelines still load at startup. Leave Lazy Pipeline Compilation off for the smoothest first visit to a scene. |
| `LARP_SHADOW_WAIT=0` | Do not wait when an uncached `*Shadow*` pipeline is still compiling. Enabled by default so far shadow cascades are not dropped on first draw (runtime-only; does not affect the pipeline manifest or shader cache). |
| `LARP_PIPELINE_BANNER=startup` | Show compilation progress only during startup. The launcher's hide option still takes precedence. |
| `LARP_KEEP_GRAPHICS_PIPELINES=base` | Keep extra base pipelines in RAM. `all` adds quad variants. Both can increase startup time and memory use. Extra retention stops below 4 GiB of physical or commit headroom. Leave unset for selective preloading. |
| `LARP_PSO_FIRST_BIND_GATE=0` | Let translator threads bind a new pipeline at the same time instead of one after another. By default, one thread binds a pipeline the first time while the others wait, which avoids a crash in NVIDIA's driver at a pipeline's first use. |
| `LARP_RR_PREWARM_SR=0` | Skip early creation of the fallback upscaler on high-memory GPUs. |
| `LARP_DLSS_KEEP_SR=0` | Release Super Resolution while Ray Reconstruction is active to conserve VRAM. A transition can take longer. |
| `LARP_ACHIEVEMENTS=0` | Disable offline console achievement tracking and unlock toasts. Enabled by default. |
| `LARP_ACHIEVEMENT_SOUND=0` | Mute the Xbox-style achievement unlock chime without disabling toasts or tracking (also toggleable via **Achievements → Unlock sound**). Enabled by default. |
| `LARP_DISCORD_RPC=0` | Disable Discord Rich Presence. Enabled by default (also toggleable in **Settings → Game & Paths**). |
| `LARP_DISCORD_APP_ID=...` | Override the default Discord Application ID (`1576319461319774308`) used for Rich Presence. |
| `LARP_MONITOR=\\.\DISPLAY2` | Launch the game window on a specific monitor instead of the primary display (`auto`). |
| `LARP_PERF_OVERLAY_POS=top-right` | Set the F9 overlay corner (`top-left`, `top-right`, `bottom-left`, `bottom-right`). |
| `LARP_PERF_OVERLAY_OPACITY=85` | Set F9 overlay background opacity from `25` to `100` percent. |
| `LARP_PERF_OVERLAY_LOC=district` | Show live location in the F9 performance overlay (`off` default, `district`, or `coords` for district + world coordinates). Also under **Settings → Graphics → Overlay Location** and live in **F10 → Picture → `F9 location`** (zero shader cache impact). |
| `LARP_PHOTO_EXPORT=0` | Disable automatic local `.jpg` export of in-game Phone Camera / Photo Mode photos. Enabled by default. |
| `LARP_RAIN_FIX=1` | Enable the experimental Rain Fix so wet weather types produce falling rain while keeping mission/cutscene rain intact (also under **Settings → Game & Paths**). Off by default. |
| `LARP_WEATHER_FIX=1` | Enable the experimental Dynamic Weather Fix if weather stops cycling (also under **Settings → Game & Paths**). Off by default. |

For direct-UDP Free-Roam Co-op environment variables (`LARP_COOP_*`), see [Co-op Environment Variables (CLI)](#co-op-environment-variables-cli).

Scheduling, pipeline retention and long-frame diagnostics incorporate work from [recompdev/Tequila v0.1.0](https://github.com/recompdev/tequila/tree/b1bafc74a939a183e36f98b175cb277c15a50b1f) under the GNU GPL.

## Build from source

Install Rust via rustup, Visual Studio Build Tools with the C++ x64 workload and Windows SDK, and an x64 DirectX Shader Compiler. This checkout specifies its Rust toolchain in `rust-toolchain.toml`. Set `DXC` to select a specific compiler. The launcher also needs Node.js 24, pnpm 11 and WebView2. Install NSIS for the Windows installer.

Run checks from the repository root in PowerShell. The launcher check installs the locked dependencies and builds the web UI before compiling the Tauri tests. These checks do not require game files.

```powershell
.\scripts\check.ps1                   # Runtime and launcher
.\scripts\check.ps1 -Scope Runtime    # Runtime only
.\scripts\check.ps1 -Scope Launcher   # Launcher only
.\scripts\tests\build-release.ps1     # Temporary packaging fixtures
```

Keep `shader-replace` beside `absinth.exe` when moving a build. If you use a custom Cargo target directory, build with that directory selected to stage the matching shaders. You can also point `LARP_SHADER_REPLACE` to an existing compiled shader folder.

Keep Cargo build outputs separate for each checkout. Sharing a target directory between checkouts can reuse stale binaries. Cargo's registry cache can still be shared. Replacement shaders compile with up to four DXC workers. Use `cargo build -j 1` to compile them serially.

To package a clean checkout, run the release script. For a local test build with uncommitted changes, pass `-AllowDirty`.

```powershell
.\scripts\build-release.ps1
```

The script builds `absinth.exe` with `-C target-cpu=x86-64-v3` and bundles it with `absinth-launcher.exe` and the replacement shaders. It writes the portable folder, ZIP, installer and checksums under `dist\`. Use `-SkipInstaller` for a portable build. This also removes any previous installer from `dist\`. Use `-TargetDir` for a dedicated Cargo output directory or `-SkipBuild` to repackage an existing compatible release build. Extract the resulting ZIP outside the checkout and follow the quick start.

## License and credits

Absinth, like VODKA, is licensed under **GPL-3.0-or-later**. Third-party source retains its upstream notices. Publish each binary release alongside equivalent access to the complete corresponding source for that exact build at no additional charge, including its build scripts, shader sources, and launcher sources when applicable. See [LICENSE](LICENSE) and [GPLv3 section 6](https://www.gnu.org/licenses/gpl-3.0.html#section6).

- **VODKA**, by skuza, is the direct upstream project that Absinth is forked from (launcher, runtime, shaders and performance foundation). [skuza-oss/vodka](https://github.com/skuza-oss/vodka) · [Support VODKA on Ko-fi](https://ko-fi.com/skuza).
- **VIctory**, by Marvisak and contributors, provides the original Xbox Series compatibility layer. [VIctory](https://github.com/Marvisak/VIctory).
- **XCL**, by ivall and contributors, served as a reference for title behavior. The resulting fixes were written in VIctory's code. [XCL](https://github.com/ivall/xcl).
- **[@frizzynero](https://github.com/nerofrizzy)** (GitHub nerofrizzy) contributed the ideas and implementation behind the shader cache write fallback and opt-in sun-shadow tile packing adapted from [Whiskey v0.1.1](https://github.com/nerofrizzy/Whiskey/releases/tag/v0.1.1).
- **[oVolkra](https://github.com/skuza-oss/vodka/pull/991)** corrected the layout of 3D texture mip levels across depth blocks in VODKA and [LarpCity](https://github.com/larpcity/larp/pull/4123).
- **[wh0am-i](https://github.com/skuza-oss/vodka/pull/1314)** contributed the design for retaining warm pipeline lists across configurations.
- **[borxR](https://github.com/skuza-oss/vodka/pull/1324)** contributed save read size checks.
- **[YCX81](https://github.com/skuza-oss/vodka/pull/1327)** contributed launcher diagnostics for fatal missing imports.
- **[CreativeNa](https://github.com/skuza-oss/vodka/issues/1323)** reported a compiler compatibility problem in two replacement shaders.
- **[VGLALALA](https://github.com/VGLALALA/vodka-rdna/pull/63)** identified five pixel shaders for the optional Radeon discard workaround.
- **[geektechniquestudios](https://github.com/larpcity/larp/pull/2998)** developed the fog tile bounds fix, ported to VODKA by **[rinsrevenge](https://github.com/skuza-oss/vodka/pull/404)**.
- **Darner**, by TrustNo1 and contributors, provided mouse and keyboard bindings, 1:1 mouse look, map and menu hooks, and post-processing shader/hook strips (`depth_of_field`, `vignette`, `aim_vignette`, `dark_edges`, originally by way of VIda and ZiZc3's VI-Patch) ported from `v2026.12.04.01`. Darner also provided the benchmark baseline. [Darner](https://git.gtahub.st/TrustNo1/Darner).
- **larp (CNF build)** and its contributors provided the direct source base for this fork. [CNF-larp-GTA-6](https://github.com/roystonfernz21/CNF-larp-GTA-6).
- **Community Enhanced larp** (`gamingwithhomie/larp`) and its contributors provided several ported correctness, stability, performance, and screen-effect toggles (save recovery, indirect-record validation, BC7 dictionary decoding, GPU buffer sync/readback, `Wait32BitValueX` mask, Chapter 1 hang fix, upload deduplication, VRAM/RT/query optimizations, and PR #591 screen-effect wiring). [gamingwithhomie/larp](https://github.com/gamingwithhomie/larp).
- **VI-Ultrawide**, by outcome, provides ultrawide and any-resolution support with a scaled HUD (v0.1.9, built in as `crates/larp-ultrawide`). [outcome/VI-Ultrawide](https://github.com/outcome/VI-Ultrawide).
- **Universal MFG-Unlocker** (`dashdogy/MFG-Unlocker`), downloaded on demand with pinned SHA-256 verification by the launcher and `scripts/get-runtimes.ps1`, unlocks native Streamline DLSS Frame Generation on RTX 20/30/40 GPUs. [dashdogy/MFG-Unlocker](https://github.com/dashdogy/MFG-Unlocker).
- **OceanDrive**, by SpaYco and contributors (GPL-3.0), provided async depth-tested geometry / depth-only / shadow / quad-mask PSO compilation, slow PSO stall diagnostics, Series S native TAAU upscaler fallback, and automatic NVIDIA shader-heap profile setup. [OceanDrive](https://oceanport.site/SpaYco/OceanDrive).
- **Upstream `larpcity/larp`** contributors (GPL-3.0-or-later) provided dozens of ported CPU/GPU/DXR/shader/correctness improvements integrated across `v0.3.0`–`v0.4.0` (including `#930`, `#1017`, `#1092`, `#1127`, `#1140`, `#1400`, `#1403`, `#1418`, `#1432`, `#1436`, `#1437`, `#1444`, `#1447`, `#1459`, `#1465`, `#1477`, `#1526`, `#1549`, `#1585`, `#1640`, `#1679`, `#1684`, `#1700`, `#1712`, `#1713`, `#1716`, `#1717`, `#1719`, `#1735`, `#1755`, `#1769`, `#1774`, `#1818`, `#1820`, `#1837`, `#1860`, `#1864`, `#1874`, `#1965`, `#2458`, `#3096`, `#3121`, `#3145`, `#3251`, `#3531`). [larpcity/larp](https://github.com/larpcity/larp).
- **GIMZZY** (`GimzzyLarpSrcV3.0.0`, GPL-3.0-or-later) provided the audio crackling fix suite (MMCSS `"Pro Audio"` + `THREAD_PRIORITY_TIME_CRITICAL`, x86_64 MXCSR FTZ+DAZ denormal flushing, 60 ms XMA decoded-ahead lead buffer, pooled XMA/Opus buffers, non-blocking refill, 50 ms dry-hold), RAM/VRAM leak & settle-hitch cures (`drivercache` NVIDIA DXCache working-set trimmer, `sweepfree`, `cardwait`, placed-view shape ring & descriptor normalization), GPU overlap/RT improvements (`sendprep`, `placeline`, `cullfirst`, `LARP_RT_FAST_TRACE`), and `larp-shader` passes (`meshexact`, `interphigh`, `f16native`).
- **DropItLikeItsHot** (`RicerBoy/DropItLikeItsHot`, GPL-3.0-or-later), **MiniXS** (`Androtim/MiniXS`, GPL-3.0-or-later), and **Boxon** (`CaullenOmdahl/Boxon`, GPL-3.0-or-later) provided `LARP_FILLED_LEVELS` (`#764`), the `descriptor::remake` / `with_host_or_pending` fixes (`#469`/`#471`), 64-way address-striped `watch.rs` + 4 KiB dirty tracking + 2 MiB `cold_skip` + hybrid `frame.rs` spin-sleep + dynamic MMCSS `"Games"` worker boost (`MiniXS #482`).

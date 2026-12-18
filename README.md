<div align="center">

<img src="assets/banner.png" alt="BDO Optimizer for Black Desert Online. More FPS, one click: 116 to 164 average FPS on the test PC. Before 116, CPU cores on 142, everything on 164." width="100%">

# BDO Optimizer

**More FPS in Black Desert Online, in one click. Free and open source.**

[![Download](https://img.shields.io/badge/Download-for_Windows-2BE37C?style=for-the-badge)](https://github.com/CarlosJunioor/bdo-optimizer/releases/latest)

![License](https://img.shields.io/badge/license-MIT-blue)
![Platform](https://img.shields.io/badge/Windows-10_%2F_11-0078D4)
![Rust](https://img.shields.io/badge/Rust-2021-orange)

</div>

## What you get

- **More FPS.** On the test PC, average FPS went from 116 to 164 (+42%), and the 1% low,
  which is what you feel in heavy fights, went from 61 to 89 (+46%).
- **One click.** Press **Fix all** and the app turns on the settings that suit your hardware.
- **It stays on.** If a game patch or a driver update switches something off, the app shows it in red.
- **Proof on your own PC.** The built-in FPS test records a run with and without, and shows the difference.
- **Easy to undo.** Every change has an **Undo** button.

The CPU cores setting alone gave +11% to +24% on the test PC. The rest of the gain also
includes a PC restart and a closed background app, so your number will be different.
[See how it was measured](#-results).

## Three steps

1. [Download](https://github.com/CarlosJunioor/bdo-optimizer/releases/latest) the zip, extract it and run `bdo-optimizer.exe`.
2. Press **Fix all**.
3. Press **Play**.

<div align="center">

<img src="assets/screenshot.png" alt="BDO Optimizer Home screen with all four settings on: CPU cores, Game graphics, Windowed mode and NVIDIA profile" width="720">

<br><br>

Works with Intel and AMD processors, and NVIDIA, AMD Radeon and Intel graphics cards.

The settings follow
[ACanadianDude's Ultimate BDO Performance Guide](https://docs.google.com/document/d/1cyLaDiPL_B6nOZw_qPE_wOGuoeRT-qddTjevTFoFBkg).

[**Download**](#-download) · [**Results**](#-results) · [**What it does**](#-what-it-does) · [**Supported hardware**](#-supported-hardware) · [**Security**](#-security-notes) · [**Troubleshooting**](#-troubleshooting)

</div>

---

## 📑 Table of contents

- [Results](#-results)
- [What it does](#-what-it-does)
- [Supported hardware](#-supported-hardware)
- [Download](#-download)
- [Requirements](#-requirements)
- [Safe first run](#-safe-first-run)
- [NVIDIA driver profile (optional)](#-nvidia-driver-profile-optional)
- [Game config files (optional)](#-game-config-files-optional)
- [Repeatable benchmark method](#-repeatable-benchmark-method)
- [Permissions and anti-cheat behavior](#-permissions-and-anti-cheat-behavior)
- [Saved data](#-saved-data)
- [Platform support](#-platform-support)
- [Security notes](#-security-notes)
- [Troubleshooting](#-troubleshooting)
- [Contributing](#-contributing)
- [License](#-license)

---

## 📈 Results

Real grinding with a stream playing in the browser, not an empty benchmark scene.
Ryzen 7 9800X3D, RTX 5080, DirectX 12, 2560 pixels wide, DLSS Ultra Quality, December 2026.

| | Before | CPU cores only | Everything on | Gain |
|---|---:|---:|---:|---:|
| **Average FPS** | 116 | 142 | **164** | **+42%** |
| **1% low** | 61 | 75 | **89** | **+46%** |
| **0.1% low** | 35 | 53 | **55** | **+57%** |

<img src="assets/fps-test.png" alt="FPS test screen comparing a run without the CPU cores setting, 118 FPS, with a run using it, 148 FPS" width="720">

**What to expect on your PC:** it depends on your hardware. The CPU cores setting helps
when the processor is what holds your FPS back, which is common in Black Desert. If your
graphics card is the limit, expect less. The FPS test in the app gives you your own number.

<details>
<summary><b>How it was measured, and what it does not prove</b></summary>
<br>

- One PC and one 10-minute recording per column, with PresentMon. The table uses the same
  stretch of each recording, from 1:00 to 8:20, to leave out loading in and stopping.
  The screenshot shows the full recordings, so its numbers are slightly different.
- Real fights are never identical. Runs on this PC vary by about 10%.
- The PC was in light use by another program during part of the "Before" run. Over the
  cleanest part of both runs, CPU cores alone gave +11%, so +11% to +24% is the fair range.
- Windowed mode was already on in the "Before" run.
- Before the "Everything on" run the PC was also restarted and a loot tracker was closed, so
  not all of the last step comes from the app. A later run with the tracker open had a 1% low of 87.
- Not yet measured on Intel processors or AMD graphics cards. If you have one,
  [share your result](https://github.com/CarlosJunioor/bdo-optimizer/issues).

</details>

---

## ✨ What it does

| Feature | Details |
|---|---|
| 🔍 **Explains the relevant hardware** | CPU model and topology, L1/L2/L3 cache, AMD X3D V-Cache CCDs, RAM, GPU and driver details, and local storage. |
| 🧠 **Recommends an affinity mask for any CPU** | The guide's published masks for the CPUs it names, and a mask derived from live topology for everything else — hybrid parts with six or more performance cores run on those (by reported efficiency class), laptops with fewer are left alone, X3D parts on the V-Cache CCD, multi-CCD parts on one CCD, SMT parts on one thread per physical core. Alternate masks worth A/B testing come with it. |
| 🛡️ **Applies affinity without touching the running game** | BDO inherits the mask from `BlackDesertLauncher.exe`. |
| ✅ **Verifies before measuring** | The app reads the running process affinity and blocks an optimized capture until it matches the selected mask. |
| 📊 **Compares against a real baseline** | Saved runs contain raw frame times and locally calculated average FPS, P1 low, and time-weighted low metrics. |
| 🟩 **Applies the guide's NVIDIA driver-profile tweaks** *(optional)* | Merge-imports the per-game "Black Desert" profile through the bundled NVIDIA Profile Inspector and verifies the result against the driver database. Nothing global changes, and one click restores the previous profile. |
| 🟥 **Guides AMD Radeon users through the guide's driver settings** | On AMD GPUs the app shows the exact Adrenalin steps (Enhanced Sync on, Wait for Vertical Refresh off, per-game). Manual by design — AMD offers no safe way for an external app to write per-game driver profiles. |
| 📝 **Applies the guide's config-file tweaks** *(optional)* | Sets five guide settings ([listed below](#-game-config-files-optional)) in `GameOption.txt` and every UserCache `gamevariable.xml`, backing each file up first, with a one-click restore. |
| ⚡ **Turns everything on in one click** | **Fix all** covers CPU cores, game graphics, Windows' "Optimizations for windowed games" and, on NVIDIA cards, the driver profile. It asks for admin only when the driver profile needs it. **Options → Undo everything** puts the old values back. Delete the desktop shortcut to stop using the CPU cores setting. |
| 🆕 **Tracks your NVIDIA driver** | Shows the installed driver, tells you when a newer one is out and whether NVIDIA lists Black Desert changes for it, and records the driver with every FPS run. |
| 🏷️ **Shows its version** | The current package version appears in the app header. |

---

## 🧩 Supported hardware

| | CPU cores | Game graphics | Windowed mode | Driver settings |
|---|---|---|---|---|
| **NVIDIA GeForce** | ✅ | ✅ | ✅ | ✅ One click |
| **AMD Radeon** | ✅ | ✅ | ✅ | Two switches you set yourself. **Options → AMD Radeon** shows where |
| **Intel graphics** | ✅ | ✅ | ✅ | None needed |

**CPU cores** works on AMD Ryzen and Intel Core, including Intel chips with performance and
efficiency cores. Some processors are better left alone, such as a 6-core without
Hyper-Threading or a laptop with only two or four performance cores. The app then hides that
setting.

Intel and Radeon were checked with automated tests and simulated hardware, not on real PCs
yet. [Tell us](https://github.com/CarlosJunioor/bdo-optimizer/issues) if
something looks wrong.

---

## ⬇️ Download

1. Grab the latest `bdo-optimizer-*-windows-x64.zip` from
   [**Releases**](https://github.com/CarlosJunioor/bdo-optimizer/releases).
2. Extract the folder anywhere and run `bdo-optimizer.exe`.
3. **Keep the bundled files together** — FPS capture and the NVIDIA tweaks look
   for their tools beside the exe.

> [!NOTE]
> Windows SmartScreen will warn on first run because the build is unsigned:
> *More info* → *Run anyway*. Each release ships a `.sha256` you can check first.

---

## 📋 Requirements

### To use the BDO workflow

- 64-bit Windows supported by BDO and PresentMon.
- An installed copy of Black Desert Online.
- `PresentMon.exe` beside `bdo-optimizer.exe` for FPS capture. Official packaged
  builds should ship both files together.
- `nvidiaProfileInspector.exe` (plus its `.exe.config`) beside
  `bdo-optimizer.exe` for the optional NVIDIA driver-profile tweaks. Packaged
  builds ship it; the feature is hidden on machines without an NVIDIA GPU.
- Administrator permission for benchmarking. Windows ETW will not start the
  PresentMon trace from a non-elevated process.

Hardware inspection and saved-session viewing can run on other supported desktop
platforms, but applying and measuring BDO affinity are Windows-only.

### To build from source

- Stable Rust with Cargo.
- On Windows, the `x86_64-pc-windows-msvc` Rust toolchain and Microsoft C++
  build tools.
- Git.

**Run the development build:**

```powershell
git clone https://github.com/CarlosJunioor/bdo-optimizer.git
cd bdo-optimizer
cargo run -p bdo-optimizer
```

Debug builds find the checked-in `vendor/presentmon/PresentMon.exe`.

**Create a runnable release layout:**

```powershell
cargo build --release
Copy-Item vendor\presentmon\PresentMon.exe target\release\PresentMon.exe
.\target\release\bdo-optimizer.exe
```

The standalone release executable does not search arbitrary parent folders for
PresentMon; keep the two executables together.

---

## 🚀 Safe first run

### Step 1 — Home

**Home** reads your real settings and shows each one as **ON**, **OFF** or
**READY**, with the day it was last on. **Fix** turns one on, **Undo** puts the old
value back, **Fix all** does every one that is off. If something resets a setting
later, its tile turns red and the taskbar button flashes.

### Step 2 — Start with the CPU cores setting

In **Options → Game folder** and **Options → CPU cores**:

1. Confirm the detected BDO install, or browse to `BlackDesertLauncher.exe`.
2. Enable the Steam option only for a Steam installation.
3. Keep the recommended mask unless you intentionally want to test an alternate.
4. Choose **Launch Now with Affinity** or **Create Optimized Shortcut**.
5. Start BDO. The CPU cores tile turns **ON** once the running game has the mask.

> [!NOTE]
> The app may show a UAC prompt because the BDO launcher itself requires
> elevation. Verification is read-only.

### Step 3 — Restore the normal launch

Affinity is applied only to that launch chain. To restore the default:

1. Close BDO and its launcher.
2. Start BDO from its normal launcher or Steam entry.
3. Delete the optional optimized desktop shortcut if you no longer want it.

> [!IMPORTANT]
> There is no background service. BDO Optimizer never writes to the running game.
> Everything **Fix all** changes:
>
> - a desktop shortcut that starts the launcher as administrator on the chosen cores;
> - five values in your Black Desert settings files, with a backup;
> - "Optimizations for windowed games" for your Windows user, which applies to all your
>   DirectX games, not only Black Desert;
> - on NVIDIA cards, the "Black Desert" driver profile only. This sets power management
>   to Adaptive for the game, even if your global setting is "Prefer maximum performance".
>
> **Undo** reverses each one, except the shortcut, which you delete yourself.

---

## 🟩 NVIDIA driver profile (optional)

On Windows machines with an NVIDIA GPU, **Options** shows an extra section that
applies the performance guide's driver-profile recommendations to the game's
own "Black Desert" profile:

| Setting | Value |
|---|---|
| **Threaded optimization** | On for 6+ physical cores, Off for older quad-cores (the guide's rule) |
| **Ansel** | Off |
| **Power management mode** | Adaptive |
| **Ultra Low Latency** | Opt-in checkbox; the guide advises testing whether your CPU handles the overhead |

**How it works and why it is safe:**

- The change is a **merge** import through the bundled, hash-pinned
  [NVIDIA Profile Inspector](https://github.com/Orbmu2k/nvidiaProfileInspector)
  CLI. Only the listed settings are written; anything else on the profile
  (G-Sync preferences, for example) and all global driver settings are left
  alone.
- Every apply is **verified**: the app exports the driver database afterwards
  and confirms the profile really carries the expected values.
- **Restore previous settings** replace-imports the complete Black Desert
  profile snapshot saved before apply, including settings that previously
  inherited a global value rather than carrying an explicit override.
- Profile Inspector requires administrator rights, so the section offers the
  same **Restart as admin** button the FPS test uses.

> [!TIP]
> **AMD users:** the equivalent tweaks (Radeon Enhanced Sync on, Wait for
> Vertical Refresh off) have no safe automation API — set them in AMD Software
> manually.

---

## 📝 Game config files (optional)

**Options → Game graphics** also offers the guide's config-file edits. Five settings are written,
in `Documents\Black Desert\GameOption.txt` and in every UserCache
`gamevariable.xml`:

| Setting | Value | Why |
| --- | --- | --- |
| `postFilter` | off | Removes the forced post-process sharpening. |
| `Tessellation` | off | The FPS gain the guide notes on High presets and above. |
| `autoOptimization` | off | The guide says Auto Frame Optimization cancels out the settings below it. |
| `sleepModeEnable` | off | Low power mode — the guide calls this one a big deal. |
| `useNearestEffectOnly` | on | Culls distant particle effects. |

The XML files use `true`/`false` where the text file uses `1`/`0`; each is
written in its own format. The same list is shown in the app before you apply.

**Notes:**

- The first time a file is changed, its original is copied to
  `<name>.bdo-optimizer.bak` next to it; **Restore from backup** copies the
  originals back. Later applies never overwrite the backup. After a restore the
  backup is set aside as `.bak.previous`, and the next apply takes a fresh one, so the restore
  point is always the state just before the app's latest changes.
- Only those specific values change — every other byte of the files is
  preserved.
- The buttons refuse to run while BDO is open, because the game rewrites these
  files on exit and would undo (or race) the edit. Close the game, apply, then
  launch.

> [!WARNING]
> **Turning on the in-game Display Filter setting undoes these edits.** The
> guide is explicit about this. If sharpening comes back, check that setting
> before re-applying.

---

## 📊 Repeatable benchmark method

Use the same graphics settings, resolution, scene, camera path, character, and
capture length for every run. Close unnecessary background work and let the
system reach a similar temperature before each pass.

### Capture the baseline

1. Close any optimized BDO launch.
2. In **FPS test**, select **Without**.
3. Launch BDO normally.
4. Wait for **Game is ready**. Recording stays disabled while a restricted mask is
   detected.
5. Enter the test scene, select **Record**, and perform the route.
6. Select **Stop and save**, or exit the game to end and save the run.

### Capture the optimized run

1. Close BDO completely.
2. Launch it with **Play** on Home, or from the optimized shortcut.
3. In **FPS test**, select **With**.
4. Wait for **Game is ready**. Unverified or mismatched runs cannot start.
5. Repeat the same route and duration, then stop or exit.

### Compare

The top of **FPS test** compares the newest run of each kind. Changes under 6% count
as **No clear difference**, and runs more than a day apart are not compared.

For other pairs, open **All runs** and pick one **Off** run and one **On** run. The comparison always
uses Off as A and On as B, so the displayed delta is `B − A`.

> [!TIP]
> Aim for at least **1,000 captured frames**; shorter runs are marked low
> confidence. For a result you can trust, repeat each mode at least three times
> and compare representative pairs rather than relying on one unusually good run.

> [!WARNING]
> **Known limitation:** baseline readiness currently derives the full affinity
> mask from the detected logical-processor count. Unusual Windows processor-group
> or offline-CPU layouts may not unlock baseline capture correctly.

---

## 🔐 Permissions and anti-cheat behavior

| Action | Permission | Game-process behavior |
|---|---|---|
| Inspect hardware | Standard user | No game access |
| Create/launch optimized shortcut | UAC may appear | Sets affinity on the launcher before it runs |
| Verify affinity | Read-only process query | Reads the current mask; never sets it |
| Capture FPS | Administrator | PresentMon uses external Windows ETW tracing |
| Apply/restore NVIDIA profile | Administrator | Profile Inspector writes only the per-game driver profile; no game access |
| Apply/restore game config files | Standard user | Edits `Documents\Black Desert` files with backups; refuses while BDO runs |
| Show overlay | Same app session | Separate always-on-top native window; no injection or graphics hook |

The FPS overlay can appear over windowed and borderless-windowed BDO. It cannot
appear over exclusive fullscreen because it is an external desktop window. The
overlay polls affinity read-only and shows live capture statistics; it does not
modify or inject into the game.

---

## 💾 Saved data

Each completed run is saved locally as one JSON file containing:

- timestamp and label;
- CPU and GPU model;
- baseline/optimized role plus expected and read-only observed affinity masks;
- PresentMon version;
- raw frame times.

Metrics are recalculated from the raw frame times when loaded, so formula fixes
can improve existing sessions. The per-user session directory is shown at the
bottom of **FPS test** and is resolved with the operating system's standard
application-data location. Runs are newest-first and can be deleted from the
session table.

During capture, PresentMon CSV output is written to the operating system's
temporary directory and deleted when the capture worker finishes, on every exit
path including errors. The saved session JSON keeps the raw frame times.
**No benchmark data is uploaded.**

### Network access

When it starts, the app asks GitHub whether a newer version exists. On PCs with a recent
NVIDIA card (RTX or GTX 16) it also reads NVIDIA's public driver list. Both are plain downloads: nothing about your
PC, your settings or your runs is sent. Updates are downloaded only when you click **Update**.

---

## 🖥️ Platform support

| Capability | Windows | Linux | macOS |
|---|:---:|:---:|:---:|
| Hardware inspection | ✅ | ✅ | ⚠️ Partial |
| View saved sessions | ✅ | ✅ | ✅ |
| Apply/verify BDO affinity in the app | ✅ | ❌ | ❌ |
| Live BDO capture with PresentMon | ✅ | ❌ | ❌ |
| External FPS overlay during capture | ✅ | ❌ No BDO workflow | ❌ No BDO workflow |

BDO itself is not supported through this app on Linux or macOS. The launch
library contains generic non-Windows helpers, but the desktop BDO Apply and
Measure flow intentionally exposes only supported Windows behavior.

---

## 🛡️ Security notes

The code was reviewed for security before v0.6.1. Two limits remain, and both need a harmful
program to already be running on your PC:

- **The build is not code-signed.** Windows shows an "unknown publisher" warning. When the app
  restarts as administrator, Windows loads it from the folder you unzipped it into, so keep
  that folder somewhere other programs do not write to. A folder under `C:\Program Files` is the
  safest place.
- **Updates are trusted because they come from this GitHub repository.** The app checks the
  download against the published checksum and only accepts files from this repository's
  releases. It does not verify a separate signature.

If your game folder is somewhere any program can change, the app warns you before it starts
the launcher as administrator. Found a problem? Please
[open an issue](https://github.com/CarlosJunioor/bdo-optimizer/issues).

---

## 🔧 Troubleshooting

<details>
<summary><b><code>PresentMon.exe not found</code></b></summary>
<br>

Place `PresentMon.exe` next to the running `bdo-optimizer.exe`. For a debug build,
the checked-in `vendor/presentmon/PresentMon.exe` is also accepted.

</details>

<details>
<summary><b>Benchmarking requires administrator rights</b></summary>
<br>

Use **Restart as admin** in **FPS test** and accept the UAC prompt.
Hardware inspection does not require elevation.

</details>

<details>
<summary><b>Baseline capture stays disabled</b></summary>
<br>

Close BDO and its launcher, then start BDO normally. Wait for the read-only
affinity check to report full CPU affinity. See the processor-group limitation
in the benchmark section if this PC has an unusual CPU layout.

</details>

<details>
<summary><b>Optimized capture stays pending or reports a mismatch</b></summary>
<br>

Close BDO completely, confirm the selected mask, and relaunch with **Play** on Home or
the optimized shortcut. Do not switch to a normal launcher between verification
and capture.

</details>

<details>
<summary><b>The NVIDIA profile apply fails or the section is missing</b></summary>
<br>

The section only appears on Windows with a detected NVIDIA GPU. Applying needs
`nvidiaProfileInspector.exe` (and its `.exe.config`) next to `bdo-optimizer.exe`
and administrator rights. If verification reports that the driver database does
not show the expected values, open NVIDIA Profile Inspector manually — a driver
update may have renamed the "Black Desert" profile.

</details>

<details>
<summary><b>The BDO install was not detected</b></summary>
<br>

Use **Browse** and select `BlackDesertLauncher.exe`. Confirm the Steam option
matches the installation.

</details>

<details>
<summary><b>The overlay is not visible</b></summary>
<br>

Use borderless-windowed or windowed mode, enable **Show overlay**, and begin a
capture. Exclusive fullscreen cannot display a separate desktop window above the
game.

</details>

<details>
<summary><b>The capture saved no usable frames</b></summary>
<br>

Confirm BDO reached the 3D scene, run long enough to produce frames, and stop the
capture normally. If the app reports ETW or access-denied errors, restart it as
administrator.

</details>

---

## 🤝 Contributing

Keep changes focused and preserve the core safety rule: **never write to
`BlackDesert64.exe`.**

```powershell
cargo fmt --all --check
cargo test --workspace
cargo build --workspace
```

**The workspace contains:**

| Crate / folder | Purpose |
|---|---|
| `crates/app` | egui desktop application |
| `crates/hw` | Hardware detection and recommendation engine |
| `crates/launch` | Safe launch inheritance, shortcuts, and read-only verification |
| `crates/bench` | PresentMon capture, metrics, and local session storage |
| `vendor/presentmon` | Pinned PresentMon executable and MIT license |
| `vendor/nvidiaProfileInspector` | Pinned NVIDIA Profile Inspector executable and MIT license |

---

## 📄 License

BDO Optimizer is licensed under the [MIT License](LICENSE).

- Bundled **PresentMon** is licensed by Intel under MIT; see
  [`vendor/presentmon/LICENSE.txt`](vendor/presentmon/LICENSE.txt).
- Bundled **NVIDIA Profile Inspector** is licensed by Orbmu2k under MIT; see
  [`vendor/nvidiaProfileInspector/LICENSE.txt`](vendor/nvidiaProfileInspector/LICENSE.txt).

---

<div align="center">

Made for the BDO community · Not affiliated with Pearl Abyss or NVIDIA · [Report an issue](https://github.com/CarlosJunioor/bdo-optimizer/issues)

</div>

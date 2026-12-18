# Before / after FPS test: design spec

Status: design only, nothing implemented. Written 2026-12-17 against `main` at
`ffea27d` plus the uncommitted working tree. It reuses the existing PresentMon
benchmark (`crates/bench`, `crates/app/src/{capture,benchmark}.rs`) and the
one-click apply/undo paths (`crates/app/src/optimize.rs`).

The owner's request, in plain terms: *"Show me my FPS now, without the
settings. Then I press the button and it applies them. Then show me how much
FPS those settings gained, so I know whether they're worth using."*

---

## 0. Prerequisites (fix these first)

The benchmark audit found three problems that would make this test
untrustworthy. They are being fixed separately, and the test should not ship
until they are:

1. **The saved-CSV parser ignores `SwapChainAddress`.** If BDO (or a launcher or
   overlay in the same process) presents on more than one swap chain, frames
   from both are mixed together. The test also needs the per-pass summary in
   §5.3 to use only the main swap chain (the one with the most presents).
2. **PresentMon is killed, and its ETW session may be left running.** Back-to-back
   passes (§4) start PresentMon several times a minute, so a leaked session
   would break pass 2. Stopping has to go through a clean shutdown, or at
   least a guaranteed `--stop_existing_session` before the next start, with a
   test that runs two captures in a row.
3. **Full process scans run several times a second during capture.**
   `is_process_running` refreshes every process on each 500 ms poll, plus the
   verification poll. That load lands on the machine being measured and could
   wash out a CPU-side gain. The test runs with a pid-only liveness check, and
   it adds no new scans of its own (the foreground check in §5.4 is one
   `GetForegroundWindow` call).

---

## 1. When each setting takes effect

| Setting (what Apply does) | How the real state is read | Takes effect | Can change while BDO runs? |
|---|---|---|---|
| CPU affinity: Apply only **creates a shortcut**. The mask exists only if BDO was started through that shortcut or `launch_with_affinity` | `read_process_affinity_with_pid` on the running game: `process_mask` vs `system_mask` (`ProcessAffinity::is_unrestricted`) | At launch | No. Needs a relaunch through the shortcut |
| Game config files (`GameOption.txt`, `gamevariable.xml`: postFilter, Tessellation, autoOptimization, sleepModeEnable, useNearestEffectOnly, useFarPlayerOptimization) | Read the **raw values** from the files (new read-only helper next to `gameconfig::check_files`). Example: `postFilter` is `2` in the real file, not 0/1, so it is recorded as written | At game start. BDO rewrites the files on exit | No. `apply_files` refuses while the game runs, and the game would overwrite the change anyway |
| Optimizations for windowed games (`SwapEffectUpgradeEnable` in `HKCU\…\DirectXUserGlobalSettings`) | `winsettings::windowed_optimizations_enabled()` | When the swap chain is created, so at game start | Applied immediately, but BDO only sees it after a relaunch. Only matters for DX11; DX12 already uses flip model |
| NVIDIA "Black Desert" driver profile (threaded optimization, Ansel, power mode, optional ULL trio) | **Driver export**: a new read-only `probe` job in `video::worker` that runs the existing `export_profile` and reads each guide id with `profile_setting_value`. Needs administrator, which the test needs anyway | When the D3D device is created, so at game start | No in practice. Needs a relaunch |

**Every setting needs a game restart.** So the flow is always: measure with BDO
running → close BDO → apply → relaunch BDO **through the optimized shortcut** →
measure again. Apply never happens while the game is open (the config step
already refuses). The flow waits for the game process to exit before it offers
Apply.

**About the NVIDIA "applied" bug.** The idle screen calls the profile applied
because `has_restore_record()` is true. That record proves only that an apply
started once, not what the driver holds now. The test never uses it as state.
It always uses the export probe. If the probe can't run (no NVIDIA GPU, not
elevated, inspector missing), the state is `Unknown(reason)`, never "on".

### Context that must match between runs

Added on 2026-12-17. BDO added DX12 and FSR 3.1 on 2026-10-29, and DLSS 4 and
FSR 4.1 on 2026-12-03. The DirectX version is picked in the launcher. Every
pass records, without interpreting them:

- `directxVersion` from `Documents\Black Desert\GameOptionLauncher.txt`, as a
  raw string (it is `1` on the owner's PC; whether 1 means DX11 or DX12 is
  **unconfirmed**, so the app must not label it);
- `UpscalerType` and `UpscaleQuality`, raw, from whichever config file holds
  them. The key names and locations must be checked against a real install;
- `other_graphics_hash`: SHA-256 (`sha2` is already a `bdo-bench` dependency) of
  every `key=value` line in `GameOption.txt`, **excluding the six keys this app
  manages**, sorted. Also store the key list, so a mismatch can name the key
  that differs;
- GPU name and CPU name (already stored), and the NVIDIA driver version when the
  export reports it.

**Rule:** if any of these differ between the before and after runs, the app
**won't credit the settings with the change**. The verdict becomes
"Can't compare: *Upscaler changed from X to Y between runs*", with
"Measure again" and "Start over" buttons. Owner decision D3: some
`GameOption.txt` keys may change on every exit and never matter (window
position, last channel, and so on). These go on an ignore list, built from a
real before/after diff of the owner's files.

---

## 2. What "without the settings" means

At the start the app takes a **SettingsSnapshot**: the real state of each
setting from the table above, read at that moment. Later it takes another one
for each pass.

```
SettingState = On | Off | Partial(detail) | Unknown(reason) | NotApplicable
```

- Affinity is read from the running game only. Before the game runs it is
  `Unknown("game not running")`, and it is filled in at the first pass.
- Config: `On` if every managed value equals the guide value, `Off` if none do,
  and `Partial` otherwise. The raw values are always stored.
- Windowed optimizations: `On` or `Off` from the registry.
- NVIDIA: `On`, `Off` or `Partial` from the export probe; `NotApplicable` when
  there's no NVIDIA GPU.

**Case A: everything is Off (a clean machine).** Measure as-is.

**Case B: some settings are already On, and this app can undo them.** That
means a config backup with a `.bdo-optimizer.bak`, a windowed undo record, or
an NVIDIA restore record, *and* the probe confirms the setting is on. The
screen offers two choices:

1. **"Turn them off for the test, then put them back"** (recommended). This runs
   the existing `undo_one_click` path. Config restore merges values: it rewrites
   only the six managed keys, so other in-game changes survive. The windowed
   setting and the driver profile restore exactly. The game must be closed
   first. The state file sets `temporary_undo = true` **before** the undo runs,
   so a crash still leads to a "put your settings back" prompt. Affinity needs
   no undo: the user just launches BDO normally.
2. **"Compare as they are now."** No undo. The result names exactly what
   differed between the two runs (for example, "Only CPU affinity and the NVIDIA
   profile changed; config files were already optimized in both runs").

**Case C: a setting is already at the guide value, and this app has no undo
record for it.** For example, the user turned Tessellation off in-game, or
Windows has the windowed setting on by default. The app can't turn it off, and
it shouldn't. It is labeled *"Already on before this test; not part of this
comparison."*

The comparison label is always built from the snapshots, never from what the
app thinks it applied. If B's snapshot shows a setting that was meant to be On
but reads Off (the apply failed, or the game was launched without the
shortcut), the result says so. An after run with full affinity is refused,
exactly as the current Optimized capture refuses an unverified mask.

---

## 3. The guided flow

All of it runs elevated (PresentMon and the driver probe need it). Step 0
handles elevation first, so the app restarts *before* any measurement.

```
0 Prepare ──► 1 Check settings ──► 2 Measure BEFORE ──► 3 Close BDO ──► 4 Apply
     ▲                                                                       │
     │ (resume from state file at any arrow)                                 ▼
 9 Keep / Undo ◄── 8 Verdict ◄── 7 Measure AFTER ◄── 6 Settle ◄── 5 Relaunch via shortcut
```

| # | Step | Waits for | Auto-advances when |
|---|---|---|---|
| 0 | **Prepare.** Explains the test (time, what to do in-game). Elevation check. Wrong-account check (`relaunch::elevated_into_another_account`). Mode choice: Quick (default) or Thorough. Scene guidance (§4.1) | User clicks "Start" (it offers "Restart as administrator" when needed; the state file is written before the relaunch) | Elevated, and the user clicked Start |
| 1 | **Check settings.** Shows the SettingsSnapshot as a checklist. Offers Case B's choice | User choice | Choice made, and any temporary undo has finished |
| 2 | **Measure BEFORE.** If BDO isn't running: "Launch Black Desert normally (not the optimized shortcut) and stand at your test spot." The affinity must read unrestricted (reuses `is_full_affinity`). Then "Start measuring": a 10 s countdown to switch to the game, then passes run back-to-back on their own (§4) | Game running with full affinity, and the user clicks Start measuring | All passes are valid |
| 3 | **Close BDO.** "Log out at the same spot, then close the game" (BDO logs you back in where you logged out) | Game process gone | Process gone |
| 4 | **Apply.** Runs `run_one_click` (or re-applies after a temporary undo). Shows the existing step results | Apply finished, including the async driver job | All steps OK. A failed step lets the user retry, continue with that step labeled "not applied", or cancel |
| 5 | **Relaunch.** "Launch through the optimized shortcut" button (calls the existing `win_actions::launch`; the desktop shortcut also works) | Game running, verified mask matches (`VerifyOutcome::Match`) | Match. A mismatch shows the existing "launched without the shortcut" message |
| 6 | **Settle.** "Get back to your spot and wait about a minute." Shows a live FPS readout and a "Start measuring" button | User clicks Start measuring | n/a |
| 7 | **Measure AFTER.** Same as step 2 | n/a | All passes are valid |
| 8 | **Verdict** (§5, §6) | n/a | n/a |
| 9 | **Keep / Undo.** "Keep settings", or "Undo settings" (the existing undo path; the game must be closed). If step 1 did a temporary undo, then "Keep" is the re-applied state and "Undo" leaves them off | User | Done. The state file is marked finished |

The **Thorough** mode repeats steps 3–7 with the settings swapped: A-B-A-B,
which means three restarts. Each switch back to A runs the undo path and
launches normally. Each switch to B re-applies and launches through the
shortcut.

---

## 4. Measurement protocol

### 4.1 Scene guidance (shown in step 0, short)

- Default: **stand still.** Pick a spot you can come back to: a storage keeper
  or an NPC in a town you know. Point the camera at the same thing each time.
  Don't touch the mouse or keyboard during a pass. A standing pass is far more
  repeatable than a route, and BDO puts you back at the same spot after a
  relaunch.
- Avoid world bosses, node/siege times, and the in-game day/night switch. Run
  the whole test within ~15 minutes.
- A busy town shows CPU-side effects better but changes more with player count.
  A quiet spot is steadier but may show nothing. Owner decision D1 picks the
  wording; the app can't detect the scene.
- Optional "route" mode, for players who want to move: passes don't chain on
  their own. The user presses Start for each pass (alt-tab, 10 s countdown).

### 4.2 Pass structure

| Parameter | Quick (default) | Thorough |
|---|---|---|
| Passes per session | 2 | 2 |
| Sessions | A, B (1 restart) | A, B, A, B (3 restarts) |
| Counted length per pass | 60 s | 60 s |
| Warm-up discarded | first pass of a session: 30 s; later passes: 10 s | same |
| Verdict floor (avg FPS / 1% low) | 5 % / 8 % | 3 % / 5 % |

- The discard also covers the alt-tab into the game, so the user starts from the
  app and has time to switch.
- Passes in one session chain automatically: each pass is one capture
  (`CaptureWorker` with a new `max_duration`) that saves a `Session`. The
  controller starts the next pass when it gets `Saved`. Per-pass captures reuse
  the whole existing save, provenance and cleanup path without changes.
- At ≥30 FPS a 60 s pass gives ≥1,800 frames, which is above
  `LOW_CONFIDENCE_FRAMES = 1000`. A pass under 1,000 frames is invalid.
- The overlay (if enabled) shows "Before · pass 1/2 · 42 s left · don't move".
  When the session ends it shows "Done, return to the app".

### 4.3 Validity checks per pass (a pass that fails one is redone, not counted)

1. **Foreground share ≥ 95 %.** Each 500 ms poll, the worker checks whether
   `GetForegroundWindow` → `GetWindowThreadProcessId` equals the verified game
   pid. That call opens no handle to the game, so it is safe for the
   anti-cheat. It catches alt-tabbing, minimizing, and tray mode. Message:
   *"BDO wasn't in front for 18 % of this pass (alt-tab or minimized). Redo it."*
2. The same verified pid for the whole pass (already enforced by `verified_pid`).
3. ≥1,000 counted frames, and the full counted length reached. A pass stopped
   early (app closing, user pressing Stop) is kept in history but not counted.
4. No frame longer than 2 s (a loading screen or teleport). That pass is flagged
   "loading screen detected", and the user can redo it.

---

## 5. Metrics and the verdict rule

### 5.1 Per-pass numbers (all from the existing `Metrics`, so formulas already in use)

- **Average FPS:** `avg_fps`.
- **1% low:** `one_percent_low_integral_fps`. This is the time-weighted
  CapFrameX method; the Measure tab already shows it.
- **Stutter:** new, one small pure function in `metrics.rs`. It is the share of
  the pass's time spent in frames longer than 2.5× the pass's median frame time,
  shown as "x % of the time in hitches" plus "n hitches per minute". 2.5× is the
  CapFrameX default for its stutter threshold.

### 5.2 Rule, per metric

For each metric `m` with passes A₁..Aₙ (before) and B₁..Bₙ (after). In Thorough
mode, A and B are **session means** (each session's two passes averaged), so
the unit includes the restart:

```
Δ%      = (mean(B) − mean(A)) / mean(A) × 100        (stutter: absolute pp, sign flipped)
spread  = largest (max − min)/mean within any group   (Quick: within each session's passes;
                                                       Thorough: also within each session and
                                                       between the two A sessions / two B sessions)
N       = max(floor_m, spread)
Better  ⇔ Δ% >  N  and  min(B) > max(A)
Worse   ⇔ Δ% < −N  and  max(B) < min(A)
else    "No measurable difference"
```

Stutter uses the same rule with an absolute floor of 0.5 percentage points of
time (lower is better).

**Overall verdict** (the headline):

- **Worth keeping:** average or 1% low is Better, and nothing is Worse.
- **Made it worse:** any metric is Worse and none is Better.
- **Mixed:** one metric is Better and another is Worse. Each is shown, and the
  user decides.
- **Not worth it (no measurable difference):** everything else. This is a
  normal, expected result, especially for affinity on DX12. The guide's author
  reports neither gain nor loss from SMT-avoiding affinity there, and warns it
  may hurt.
- **Can't compare:** a context mismatch (§1), or an FPS cap that holds in both
  runs (§5.3) for the average-FPS line.

### 5.3 Caps, V-Sync, GPU-bound

The worker keeps the CSV only until it parses it. Extend the one parse to also
summarize these PresentMon 2.5.1 columns (names confirmed in the bundled
binary's strings, including both header styles it can emit):
`SyncInterval`, `PresentMode`, `AllowsTearing`, `MsGPUBusy`/`GPUBusy`,
`MsCPUBusy`/`CPUBusy`, `MsBetweenDisplayChange`/`DisplayedTime`.
**Which header set 2.5.1 writes by default must be confirmed from one real
capture**, and the tests cover both. Store a small `PresentSummary`, not
per-frame columns.

- **FPS cap:** `p5(frame time) ≥ 0.95 × median(frame time)`. This means almost
  no frame is faster than the typical frame, so a limiter is the ceiling. The
  cap is shown as `1000/median`. When both runs are capped at the same value,
  the average-FPS line becomes *"Capped at ~X FPS in both runs. Raise or remove
  the in-game FPS limit to measure average FPS."* The 1% low and stutter are
  still judged.
- **V-Sync:** the most common `SyncInterval ≥ 1` → "V-Sync on". Same treatment
  as a cap. Driver-forced V-Sync may not show up here, and the cap test still
  catches it.
- **GPU-bound:** median `GPUBusy / FrameTime ≥ 0.90` → note *"Your graphics card
  was the limit in this run. CPU-side settings (affinity, threaded
  optimization) can't show a gain here. The config-file settings
  (Tessellation, effects) still can."* This is a note, not a verdict override:
  the bundle has both CPU-side and GPU-side settings.
- **Present mode** is shown in the detail view ("Composed: Copy" → "Independent
  Flip"). It is direct evidence that windowed optimizations took effect on DX11.
- **Not displayed / minimized:** the foreground check (§4.3) is the main guard.
  The displayed-time column is only reported.

### 5.4 Worked example (made-up numbers; they illustrate the rule, they are not BDO data)

Quick mode, average FPS:

- Before passes 92.0, 95.0 → mean 93.5, spread 3.2 %.
- After passes 99.0, 101.0 → mean 100.0, spread 2.0 %.
- Δ = +6.5 FPS = +7.0 %; N = max(5 %, 3.2 %) = 5 %.
- 7.0 % > 5 %, and 99 > 95 → **Better: +6.5 FPS (+7 %)**.

Same, but before = 92.0, 99.0 (spread 7.3 %) and after = 98.0, 101.0. Then
Δ = +4.2 % and N = 7.3 %, and the ranges overlap → **No measurable
difference**: *"Your FPS moved 7 % between two identical before-passes, so a
4 % change can't be separated from that."*

### 5.5 Why this rule, and its limits

- **Overlap test.** "Every after-pass beats every before-pass" is the exact
  Mann–Whitney extreme. If the settings did nothing, the chance of this
  happening by luck is 1/6 with 2 vs 2 and 1/20 with 3 vs 3. On its own that is
  too weak for 2 vs 2, so the magnitude test is added.
- **The floor handles what the passes can't see.** Two passes in the *same* game
  session don't measure how much a **restart** shifts FPS (memory layout, cache,
  server population). Quick mode has exactly one restart, and it lines up with
  the change. A simulation (Python, normal noise; scratch script, not shipped)
  gave the following:

  | Noise assumed | Rule | False "Better" (no real effect) | Catches a +5 % gain | Catches +8 % |
  |---|---|---|---|---|
  | pass SD 2 %, restart SD 2 % | Quick, 3 % floor | 16 % | 63 % | 87 % |
  | same | **Quick, 5 % floor** | **7 %** | 48 % | 77 % |
  | pass SD 2 %, restart SD 3 % | Quick, 5 % floor | 14 % | 49 % | 71 % |
  | pass SD 2 %, restart SD 2 % | **Thorough A-B-A-B, 3 % floor** | **4 %** | 50 % | 83 % |
  | pass SD 2 %, restart SD 3 % | Thorough, 3 % floor | 6 % | 41 % | 68 % |

  Hence the 5 % floor for Quick and 3 % for Thorough. The trade-off is
  deliberate: the test rarely calls a gain that isn't there, and it usually
  **misses gains under ~5 %**. "No measurable difference" therefore always
  says *"less than about 5 %, or hidden by normal variation"*, never "zero".
- **BDO's real restart noise is unknown.** Thorough mode measures it (A₁ vs A₂),
  and the result screen shows it: "Your FPS shifts about x % from restarts
  alone." If the owner runs Thorough a few times, the Quick floor can be set
  from real data (D2).
- **Limits nothing fixes:** time-of-day lighting, player count, server lag,
  background apps and thermal state. The guidance reduces these but can't
  remove them. The A-B-A-B order of Thorough cancels slow drift. Quick mode
  can't.

---

## 6. Result wording

Headline, then one row per metric, then notes, then the choice. The numbers
always come from the passes, never from estimates.

```
Worth keeping                                    (Quick test · 2 + 2 passes · 1 restart)
Average FPS     93.5 → 100.0     +6.5 FPS (+7 %)     Better
1% low          51.2 → 55.0      +3.8 FPS (+7 %)     No measurable difference (needed > 8 %)
Hitches         1.9 % → 1.1 %    of the time         Better
Compared: config files, windowed optimizations, NVIDIA profile and CPU affinity: all off before, all on after.
Same DirectX, upscaler and other graphics settings in both runs.
[ Keep settings ]   [ Undo settings ]   [ Run the thorough test ]   [ Details ]
```

(The numbers above are illustrative, and the code has no sample data.)

Fixed phrasings:

- Not worth it: *"No measurable difference. Any change was smaller than about
  5 %, or hidden by normal variation. These settings aren't buying you FPS in
  this scene. Undoing them costs nothing."*
- Worse: *"Your FPS was lower with the settings: −x FPS (−y %). We recommend
  Undo."* The Undo button is the primary action.
- Mixed: *"Higher average FPS (+x %) but more hitches (+y pp). Choose whichever
  you notice more."*
- A small Quick win (between the floor and 8 %): it adds *"Small gain. Run the
  thorough test to confirm it isn't from the restart."*
- Never "X gained Y FPS" for one setting unless that setting was tested on its
  own (§7).
- Details: per-pass table (each pass's avg, 1% low, hitches, frames,
  foreground %, cap/V-Sync/GPU-bound flags, present mode), the two
  SettingsSnapshots side by side, and the raw context values (directxVersion
  etc.).

---

## 7. Per-setting contribution (optional)

The default always reports the **combined** effect.

**First breakdown: CPU affinity on its own** (offered under the verdict, and
encouraged given the DX12 guidance). It's cheap because affinity is only *which
way BDO is launched*: no files are written, and no undo is needed.

- Add session **C**: settings applied, BDO launched **normally** (full mask).
  Then A → C is "everything except affinity", and C → B is "affinity, on top of
  the rest".
- Quick: one more restart + 2 passes, about **+5–7 min**. The C → B result says
  it was measured later than B.
- Thorough affinity: C-B-C-B (normal launch, shortcut, normal, shortcut). Three
  restarts, about **+15 min**, with no undo/apply churn.
- "Affinity: no measurable difference" or "worse" is shown as an ordinary
  outcome. The Keep / Undo choice gets a third option: "Keep the rest, launch
  normally (stop using the shortcut)".

**Further breakdown** (config / windowed / NVIDIA, one at a time): each one
needs an undo or apply of that group + a restart + 2 passes, which is
**~5–7 min per group, ~20 min for all three**, and noisier steps.
**Not built in v1.** If ever built, it should use the same session/verdict
code with a per-group apply. The six config tweaks stay one group.

---

## 8. Persisted state, resume, stale, cancel

**File:** `<ProjectDirs data_dir>/before-after.json`, as a sibling of
`sessions/`. Use the same `ProjectDirs("io","bdo-optimizer","bdo-optimizer")` as
`SessionStore::default_store`, so elevated and unelevated instances of the same
account share it. Write it atomically with `gameconfig::write_atomic_bytes`
(rewriting the same name is intended here; `write_atomic_bytes` doesn't follow
a planted link, which matters because the app runs elevated).

```jsonc
{
  "version": 1,
  "test_id": "2026-12-17T20-15-03Z",
  "account": "domain\\user",            // relaunch::current_account()
  "mode": "quick",                      // quick | thorough
  "plan": ["A","B"],                    // or ["A","B","A","B"], + "C" for affinity breakdown
  "stage": "measure_after",             // prepare|check|measure|close|apply|relaunch|settle|verdict|done|cancelled
  "session_index": 1,                   // index into plan
  "temporary_undo": false,              // settings turned off for A and must be put back
  "comparison_basis": "clean",          // clean | as_is (Case B option 2)
  "before_snapshot": { /* SettingsSnapshot */ },
  "mask": "555", "launcher": "C:\\…", "steam": false,
  "pass_stems": [["<stem>","<stem>"], []],   // SessionStore stems per plan entry
  "created_at": "…", "updated_at": "…"
}
```

The passes themselves are ordinary `Session` files. The state file only points
at them, so nothing is measured twice and history stays in the Measure tab.

**On startup:** load the file. If `stage ∉ {done, cancelled}`, show a resume
card on the Apply and Measure screens: *"You're in the middle of a before/after
test (step: Measure after). Continue · Start over · Cancel."* Resuming does the
following:

- **Re-derives everything live.** Whether BDO is running, the affinity, and the
  current SettingsSnapshot. If the current state contradicts the stage (for
  example, stage is `relaunch` but the settings read Off), go back to `check`
  and say why.
- **App restarted elevated mid-flow:** the stage was written before
  `relaunch_as_admin`, so the new instance lands on the same step.
- **Game closed mid-pass:** that pass is incomplete and not counted. The flow
  stays on its measure step and asks for a relaunch of the same kind (normal for
  A/C, shortcut for B).
- **App closed mid-pass:** `stop_and_join` saves the partial run. It doesn't
  count (§4.3), and the user redoes that pass.

**Stale when any of these hold:** more than **6 h** since the last counted pass
(time of day, patches); CPU/GPU name changed; NVIDIA driver version changed;
the account differs; any referenced session file is missing. A stale test
can't produce a verdict. The card says *"This test is too old to compare
fairly (last pass 9 h ago). Start over."* The old passes stay in history.

**Cancel / Start over:** if `temporary_undo` is true, then **first** offer
*"Put your settings back"* (runs `run_one_click`; needs the game closed). Then
it records `cancelled`. Cancel never silently leaves the machine in a state
the user didn't choose. If the user declines re-applying, the card states
plainly that the settings are now off.

---

## 9. Screens and states (for `design/ui-2026-spec.md`)

No visual style is set here. These are the screens and the states each one
must show, with exact strings where wording matters.

**Entry points.** (1) On the Apply screen, a secondary action beside the main
button: "Test the difference first". It starts at step 0, and the main Apply
button is then folded into step 4. (2) On the Apply results screen: "Measure
the gain". It starts with `comparison_basis = as_is`, from Case B. (3) The
Measure screen gets a "Before / after test" card at the top. The existing
manual capture and session table move below it, as "Advanced".

| Screen | States it must show |
|---|---|
| **Test intro (step 0)** | mode picker (Quick ~10 min / Thorough ~25 min); scene tips (§4.1, at most 4 lines); blockers: not elevated → "Restart as administrator" (one click), wrong account, PresentMon missing, no launcher selected |
| **Current settings (step 1)** | one row per setting: name · state (On / Off / Partial / Unknown + reason / N/A) · "this app can turn it off" yes/no; the context values (DirectX, upscaler, raw); Case B choice; progress while the temporary undo runs (reuse the step list) |
| **Measure (steps 2, 7, and C)** | header "Before" / "After" / "After, normal launch"; precondition line (game not running / wrong launch type / affinity not verified / ready); big "Start measuring"; countdown 10 → 0 "switch to the game now"; pass k of n with seconds left and live FPS (reuse `LiveSnapshot`); per-pass result chip: counted · redo (reason) · incomplete; "Redo pass"; "Stop" |
| **Close game (step 3)** | "Log out at your test spot, then close Black Desert"; spinner until the process is gone |
| **Apply (step 4)** | the existing running/done step list; retry a failed step; continue with "not applied" |
| **Relaunch (step 5–6)** | "Launch with optimized settings" button + "or use the desktop shortcut"; verified mask (match / mismatch with fix text); settle hint; "Start measuring" |
| **Verdict (step 8)** | headline (Worth keeping / Not worth it / Made it worse / Mixed / Can't compare); 3 metric rows before → after, with difference and per-metric verdict; notes (capped, V-Sync, GPU-bound, small-gain, restart noise in Thorough); "Compared:" line built from the snapshots; actions Keep / Undo / Run thorough / Test affinity separately / Details |
| **Details** | per-pass table; snapshots side by side; raw context; links to the saved runs in the session list |
| **Resume card** | stage name, age, Continue / Start over / Cancel; stale variant; "settings are currently off for this test" warning when `temporary_undo` |
| **Done** | which choice was made, and when ("Kept on 17 Dec, 20:41"). The Apply screen's status list then shows "Last measured: +x % (Quick test, date)" or "Last measured: no measurable difference" |

The overlay gets one extra line during a guided pass: phase · pass k/n ·
seconds left. When a session's passes finish, it shows "Done, return to the
app".

---

## 10. Implementation plan (smallest change; no new dependencies)

**`crates/bench`**

- `session.rs`: add `#[serde(default)] pub run: Option<RunContext>` to
  `Session`. `RunContext { test_id, plan_index, phase: String, pass: u8,
  warmup_discarded_s: f64, foreground_share: f64, settings: SettingsSnapshot,
  present: PresentSummary }`. All new fields default, so old files load
  unchanged, and old app versions ignore the field (`Session` doesn't use
  `deny_unknown_fields`). `role` keeps working: A → `Baseline`, B → `Optimized`,
  C → `Baseline` with label "after, normal launch". The existing Measure-tab
  comparison still works on them.
- `SettingsSnapshot` and `SettingState` live here as plain data (serde only), so
  the session can carry them. Reading them stays in the app crate.
- `metrics.rs`: `stutter(frames) -> (time_share, per_minute)`;
  `cap_detected(frames) -> Option<f64>`; and the verdict:
  `fn compare_passes(a: &[f64], b: &[f64], floor_pct: f64, higher_is_better: bool) -> Verdict`
  plus `fn overall(...)`. These are pure functions. The existing
  `gain_verdict` stays for the manual compare.
- `csv_parse.rs`: an optional-column summary (`PresentSummary`) computed in the
  same pass as the frame times, on the main swap chain (prerequisite 1).

**`crates/app`**

- `capture.rs`: `CaptureParams` gets `max_duration: Option<Duration>`,
  `warmup: Duration` and `run: Option<RunContext>`. The worker trims warm-up
  frames, stops at `max_duration`, samples the foreground share, and stores
  `run`. That's about 40 lines; the save and cleanup paths are unchanged.
- New `beforeafter.rs` (about 400 lines): the state file (load/save/stale), the
  stage machine, the snapshot readers (affinity, config raw values plus the
  hash, launcher file, windowed, NVIDIA via probe), and the UI for §9. It calls
  the existing `run_one_click`, `undo_one_click`, `win_actions::launch`,
  `refresh_verification` and `CaptureWorker`.
- `video.rs`: add a `"probe"` label to `worker::run_job` (export only, then
  `profile_setting_value` per guide id). Also stop `probe_apply_status`
  treating `has_restore_record` as "applied". The separate bug fix may land
  this.
- `gameconfig.rs`: a read-only `read_managed_values(paths)` (the parser for
  this already exists as `managed_values`) and `graphics_context(root)` (the
  launcher file, the upscaler keys, and the hash of non-managed keys).
- `app.rs` / `optimize.rs` / `benchmark.rs`: hold `BeforeAfterState`, add the
  entry points, and add the resume card.

**Tests that matter**

1. `compare_passes`: the two worked examples in §5.4 (Better; no measurable
   difference from spread), an overlap case, a Worse case, a floor-only case,
   and a capped-in-both case → average FPS "Can't compare".
2. Stutter and cap detection on synthetic series (a uniform series capped at
   16.67 ms → capped; a normal spread → not capped).
3. State file: round-trip; stale after 6 h; stale on account, CPU or GPU
   change; a missing pass stem → stale; resume to the right stage;
   `temporary_undo = true` + cancel → "put back" required first.
4. Context mismatch: a different `directxVersion`, upscaler or other-graphics
   hash → "Can't compare", naming the key.
5. Back-compat: a legacy session JSON (the existing fixture) still loads with
   `run = None`, and a session with `run` round-trips.
6. CSV summary: both PresentMon header styles; two swap chains → only the main
   one counts.

---

## 11. Owner decisions

- **D1 Scene default:** a stand-still spot in a town (realistic, noisier) vs. a
  quiet spot (steadier, may hide CPU effects). Proposed: town, slightly away
  from the crowd.
- **D2 Floors:** Quick 5 % / Thorough 3 % for average FPS (8 % / 5 % for the
  1% low). These rest on assumed noise. Revisit after a few Thorough runs
  report real restart noise.
- **D3 Ignore list** for `GameOption.txt` keys that change on their own, built
  from a real before/after diff.
- **D4** Whether "Test the difference first" should be the *main* path on the
  Apply screen for first-time users, or a secondary action.
- **D5** The meaning of `directxVersion` values (1 = DX11 or DX12?) and where
  `UpscalerType`/`UpscaleQuality` live: confirm on a real install before any
  label shows "DX11"/"DX12".
- **D6** Whether to keep offering the affinity shortcut by default on DX12, if
  the breakdown keeps showing no gain.

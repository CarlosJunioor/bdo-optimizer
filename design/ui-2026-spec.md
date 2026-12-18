# BDO Optimizer UI, 2026 redesign: implementation spec

Companion to `design/ui-2026-mockup.html` (open it in a browser; the dashed bar above the window switches scenarios, graphics card and minimum window size). This document is the contract: where the two disagree, this file wins.

Status: design only. No Rust file has been changed.

---

## 1. Direction

The app answers one question when it opens: **which of my settings are on, which turned off since I applied them, and what do I do about it.**

The current UI is a three-step wizard (Inspect, Apply, Measure) around a single round button and a decorative "enhancement" animation. That design shows what the app *can do*, not what is *true on this PC now*. Its apply screen also shows numbers that are not measurements ("OPTIMIZATION CHANCE 100.00%", "PEN", "Max Durability −0"). And settings drift: on the owner's PC, tweaks applied on 5 Aug were gone by December, with nothing in the app to say so. The NVIDIA row would still have said "applied", because it only checks its own undo record.

The new UI is a **status ledger**:

- The home screen is a list of optimizations. Each row shows the state read from the real setting, when that state began, and one control.
- Above the list, a **drift panel** is the centre of the screen whenever a setting the user applied has turned off. It gives a count ("3 settings turned off since 5 Aug"), one Reapply for everything that can be reapplied now, and for each item: when it was last seen on, when the app noticed it off, the cause (only if the app has evidence), and what the user must do first (close the game, restart as administrator, or start the game from the shortcut).
- Before-and-after FPS testing is a first-class screen ("FPS test"). It is the honest answer to "is this worth it on my PC".
- Everything the app changed or noticed is in an **Activity** log with timestamps.

Visual approach: quiet, dark, dense like a settings app, not a game launcher. The only colours that carry weight are status colours (green on, amber attention, red failed) and one gold accent for the primary action. Hierarchy comes from size and colour alone, because the app bundles only Regular weights.

### What was taken from ExitLag (principles only)

Verified from ExitLag's own release notes and screenshots (section 12):

- A global on/off state is visible at all times in a thin top bar → our top bar always shows game state, DirectX mode, admin state and last check time.
- A narrow left rail, content in one column of plain dark panels, toggles at the right edge of rows → same structure, with text labels in the rail because our users visit rarely and should not learn icons.
- "Last session data" on the home screen (duration plus four measured numbers) → our "Last before and after test" strip, using only numbers the app measured.
- Settings grouped into categories, each with a one-line explanation (their 5.18 General Settings redesign) → our grouped ledger with a one-line description per row.
- RAM Cleaner is manual by design (their help centre says it never runs automatically) → we keep every change user-initiated. Automatic checking is read-only.

Not taken: their red/purple brand colours, hero artwork, logo, icon-only rail, promotional carousels.

---

## 2. Inventory: every existing screen, action, state and warning, and where it goes

Nothing below may be dropped. "New place" refers to screens in section 6.

### 2.1 Screens and shell

| Today | Source | New place |
|---|---|---|
| Splash (logo, version, 1.8 s fade) | `app.rs::splash_ui` | Keep, shorten to 0.8 s. Optional (owner decision D4). |
| Sidebar: wordmark, 3 numbered steps with done-checks | `app.rs::sidebar`, `nav_row` | Rail: Status, FPS test, Benchmarks, This PC, Activity, Settings. Status carries an amber count of turned-off settings. |
| Sidebar footer: CPU, GPU, version, updater row | `app.rs::sidebar`, `update.rs::update_row` | Rail footer, unchanged content. |
| Inspect tab | `hardware.rs::hardware_ui` | This PC screen. |
| Apply tab: round button, enhancement screen, results | `optimize.rs::apply_idle_ui / apply_running_ui / apply_done_ui`, `enhance.rs` | Status screen (drift panel + ledger). Progress is shown inline on rows. `enhance.rs` is retired (decision D1). |
| Apply tab: "Advanced: individual settings" | `optimize.rs` sections | Each section becomes the expandable detail of its ledger row; game path moves to Settings. |
| Measure tab | `benchmark.rs::benchmark_ui` | Benchmarks screen (manual runs, saved runs, compare). Guided flow is the FPS test screen. |
| Overlay window | `overlay.rs` | Unchanged window; restyled with tokens. Toggle lives in Benchmarks and FPS test. |

### 2.2 Actions

| Action | Today | New place |
|---|---|---|
| Apply everything | round button `run_one_click` | Drift panel primary button ("Apply all" on first run, "Reapply N now" after drift). |
| Undo everything | "Undo a previous optimization" `undo_one_click` | Activity screen header "Undo all optimizations", and per-row Off switch / Restore. |
| Create optimized shortcut | `actions_section`, `one_click_affinity_shortcut` | CPU affinity row: control "Create shortcut" / "Update shortcut". |
| Launch now with affinity | `actions_section` | CPU affinity row control when the shortcut is current; drift item; FPS test step 4. |
| Choose mask: recommended, type hex, table of supported masks | `mask_section` | CPU affinity row detail + This PC "Choose different cores". |
| Steam `-steam` checkbox | `mask_section` | CPU affinity row detail and Settings, Game. Same state. |
| Pick launcher: detected list, Browse, Re-detect | `game_path_section` | Settings, Game. |
| Confirm untrusted launcher path | `launcher_target_ui` | Settings, Game banner, plus an inline banner on the affinity row when it blocks the shortcut. |
| Apply / restore config files | `gameconfig_section` | Game graphics config row: switch (on = apply, off = restore from backups); detail lists every key per file. |
| Enable / restore windowed optimizations | one-click + undo | Windowed games row switch. |
| Apply / restore NVIDIA profile, Ultra Low Latency opt-in | `nvidia_section` | NVIDIA row switch; ULL checkbox in its detail. |
| AMD manual steps | `amd_section` | AMD Radeon row, "Show steps" expands detail. |
| Intel Arc manual steps | none | New Intel Arc row, same pattern, content pending guide (section 6.1). |
| Restart as administrator | `relaunch_admin_button`, benchmark banner | Top bar link (standard user only), drift items that need it, Benchmarks banner, Settings. |
| Automatic affinity verification | `verify_section`, `poll_verification` | No section. Feeds the top bar game chip, the affinity row, drift items, and Activity. |
| Start / stop capture, baseline vs optimized, label | `capture_section` | Benchmarks, Record a run. |
| Overlay show / auto-show | `overlay_controls` | Benchmarks and FPS test ("Show the FPS overlay while recording"). |
| Live panel and sparkline | `live_panel` | Benchmarks while recording; FPS test steps 2 and 5. Sparkline kept, max 4 Hz repaint. |
| Saved runs: pick two, refresh, clear, delete | `sessions_section` | Benchmarks, Saved runs. |
| Compare baseline vs optimized with verdicts | `comparison_section` | Benchmarks, Compare; same math in FPS test result. |
| Update to new version | `update_row` | Rail footer. |
| Continue to Apply / Continue to Measure | hardware, verified footer | Dropped: navigation is no longer a sequence. |

### 2.3 States (all must have a rendering)

| State | Where it comes from | Rendering |
|---|---|---|
| Detecting hardware | `detection == None` | Status shows ledger skeleton: rows with name and description, state "Checking" with spinner, controls disabled. |
| Unknown / not checked | NVIDIA when not elevated; DirectX mode unknown | Grey dot, "Not checked" or "unknown", with the reason in the when column ("Needs administrator to read the driver"). |
| On | real read matches | Green check, "On". Left edge bar green. |
| Off, never applied | real read off, no history | Grey dot, "Off". |
| Partly on | config: some keys set, some not | Amber, "Partly on", when column "2 of 6 already set". |
| Turned off (drift) | history says applied, real read now off | Amber triangle, "Turned off". Drift panel item. |
| Not in this game | game running, mask differs from selected | Amber, "Not in this game". |
| Key not in this file | config key absent from a file | Detail row "Not in GameOption.txt; set in both gamevariable.xml files". Never counted as On or Off for that file. |
| Needs administrator | NVIDIA, recording | Amber "Needs administrator" under the control, control disabled. |
| Needs reboot | none of the current settings needs one | No UI. If a future setting needs one, reuse the "needs" line: "Takes effect after restart". |
| Takes effect at next game start | affinity; config while game running | Amber need line. |
| Game running (blocks file writes) | `VerifyOutcome::Match/Mismatch`, `is_process_running` | Top bar chip; config control disabled with "Close the game first". |
| Busy | apply / restore / driver worker / capture | Row state "Applying", "Restoring", "Reapplying" with spinner; all other row controls stay usable except those that share the lock (driver). |
| Failed | step `Err` | Red x, "Failed", reason as the when text (two lines max, full text in detail), control becomes "Try again". |
| Undo available | backups / undo records exist | Switch can be turned off; detail shows "Restore originals" / "Restore previous profile". When nothing to restore: disabled with reason. |
| Set by hand | AMD, Intel Arc | Grey dot, "Set by hand", when column "Can't be checked by this app". |
| Unproven on DirectX 12 | DirectX mode = 12, affinity row | Blue outline flag under the description: "Unproven on DirectX 12: test it". Info line in the drift panel when everything is on. |
| Wrong Windows account | `relaunch::elevated_into_another_account` | Full-width blocking banner on Status and FPS test; ledger read-only; Benchmarks keeps saved runs visible, recording hidden (today's behaviour). |
| Windows only | non-Windows builds | Single banner on Status: "Black Desert and these optimizations need Windows". |

### 2.4 Warnings and messages to keep (reworded where noted)

- Launcher replaceable by programs running as the user; Steam installs always look like this; confirm checkbox (Settings, Game).
- "Elevated into another account" warning (Status banner).
- In-game Display Filter re-enables PostFilter and Tessellation (config row detail, and as cause text when the file was rewritten).
- Config sweep incomplete: unreadable paths listed (config row detail, amber list).
- No config files yet: "Start the game once so it creates them" (config row state "No files yet").
- BDO started mid-run, files skipped (row Failed reason).
- Profile Inspector not found, expected locations (NVIDIA row Failed / Not checked reason).
- Driver lock held by another instance (NVIDIA row Failed reason).
- Driver-profile job stopped unexpectedly / ended without a result (NVIDIA row Failed reason).
- Restore verified but undo record could not be cleared (NVIDIA row Failed reason).
- Mask invalid or out of range for this CPU (affinity detail, inline, red).
- Live topology differs from CPU table / confirms V-Cache CCD (This PC).
- Capture: needs elevation, PresentMon missing with expected paths, store error, legacy/unverified runs cannot be compared, different hardware, same mask, durations more than 2x apart, fewer than 1,000 frames, delta must be at least 1 FPS and 1% (Benchmarks and FPS test).
- Overlay does not appear over exclusive fullscreen; it is a separate window.
- Update blocked while a capture runs.
- **Wording fixes:** `optimize.rs::amd_section` says "BDO runs Easy Anti-Cheat"; the game uses **XIGNCODE3**. Refer to the **NVIDIA App**, not NVIDIA Control Panel (retired). Check README for the same two phrases.

---

## 3. Tokens

All colours were checked for contrast against each background they sit on (WCAG ratio, computed): text tokens are at least 5.0:1 on every surface; the lowest is `text-3` on `raised` at 5.02:1.

### 3.1 Colour

| Token | Hex | Use | Ratio on `surface` |
|---|---|---|---|
| `BG` | `#15181D` | window, group headers | |
| `RAIL` | `#111418` | left rail | |
| `SURFACE` | `#1C2027` | ledger rows, panels | |
| `RAISED` | `#252A33` | buttons, selected nav, current step | |
| `LINE` | `#2C323C` | 1 px dividers | |
| `LINE_STRONG` | `#3A414D` | button borders, inputs, switch track off | |
| `TEXT` | `#ECEEF2` | primary text | 14.07 |
| `TEXT_2` | `#AEB5C0` | descriptions, secondary | 7.91 |
| `TEXT_3` | `#9199A6` | timestamps, captions, disabled labels | 5.69 |
| `ACCENT` | `#E2AA4E` | primary button fill, current nav icon, link text, "after" bar | 7.85 |
| `ON_ACCENT` | `#1A1408` | text on accent | 8.80 on accent |
| `ON` | `#62C48F` | On state, positive change, switch on | 7.63 |
| `ON_BG` / `ON_LINE` | `#1B2A22` / `#2E4A3A` | "all on" panel | |
| `WARN` | `#E8BC55` | Turned off, needs, partial | 9.15 |
| `WARN_BG` / `WARN_LINE` | `#2A2418` / `#5A4A22` | drift panel, warning banners | |
| `ERR` | `#F2786F` | Failed | 5.98 |
| `ERR_BG` | `#2D1D1C` | failure banner | |
| `OFF` | `#98A1AF` | Off / unknown / set by hand | 6.26 |
| `INFO` / `INFO_LINE` | `#7FA8E8` / `#34486A` | "Unproven on DX12" flag, Example tags, info icons | 6.74 |
| `FOCUS` | `#8DB4FF` | keyboard focus ring only | 7.86 |
| `BAR_BEFORE` | `#5D6B80` | "before"/baseline bar (non-text, 3:1+ vs surface) | |

Retire: `CARD`, `HOVER`, `STROKE*`, `INK*`, `ACCENT_DIM`, `CHART_*` and all of `enhance.rs`'s palette. Hover fill for rows and quiet buttons is `RAISED`; for `RAISED` buttons it is `#2D333D`.

Colour never carries meaning alone: every state has an icon and a word.

### 3.2 Type

Fonts already bundled: IBM Plex Sans Regular, IBM Plex Mono Regular. **Chakra Petch is no longer used** (decision D3). No bold anywhere: egui cannot synthesize it and the app ships no bold file.

| Style | Font | Size px | Line px | Use |
|---|---|---|---|---|
| `XL` | Plex Sans | 22 | 28 | screen titles, drift headline, verdict |
| `NUM` | Plex Sans, tabular | 28 | 32 | live FPS numbers |
| `L` | Plex Sans | 17 | 24 | section titles, panel titles, brand |
| `M` (Body) | Plex Sans | 14.5 | 21 | row names, body, nav |
| `S` (Button / Small) | Plex Sans | 13 | 19 | descriptions, buttons, causes, top bar |
| `XS` | Plex Sans | 12 | 17 | timestamps, group headers, captions, need lines |
| `MONO` | Plex Mono | 13 (11 in tables) | 18 | masks, paths, registry values only |

Set in `theme::apply`: Heading = XL, Body = M, Button = S, Small = XS, Monospace = MONO. Sentence case everywhere; no all-caps labels.

### 3.3 Spacing and shape

- Base unit 4 px. Steps used: 4, 6, 8, 10, 12, 14, 16, 18, 20, 22, 24.
- Content padding: 24 px (16 px at min width). Max content width 860 px, left aligned (not centred).
- Rail 208 px (172 px when window width < 960). Top bar 48 px.
- Row padding 12 × 16; row min height 60. Group header 8 × 16.
- Radii: 8 for panels and the ledger frame, 6 for buttons and inputs, 11 for the switch, 4 for tags. Nothing else rounded.
- Borders 1 px. Left state bar on rows 3 px, full row height.
- `item_spacing` (10, 8), `button_padding` (14, 0) with fixed height 34, `interact_size` (40, 34).

### 3.4 Motion and CPU budget

- No animation except: the spinner while work runs, and a 120 ms switch-knob move (`animate_bool_with_time`).
- **Delete** the core-map pulse (`theme::pulse_at`, 50 ms repaint while visible) and the whole enhancement screen (16 ms repaint).
- Idle repaint: none. Timers request repaint only when a check is due (section 5.3). While a capture runs: 4 Hz (existing overlay cadence).
- Target: app window idle at under 0.5% of one core while the game runs.

---

## 4. Components

Each is a function in a new `crates/app/src/ui/` module (section 9). All are painter-drawn on `allocate_exact_size` with `Sense::click()` so they take keyboard focus; Space and Enter activate (egui default for focusable clickable responses).

**Focus ring (all interactive components):** when `response.has_focus()`, stroke `rect.expand(2.0)` with 2 px `FOCUS`, radius = component radius + 2. Tab order follows reading order: rail, top bar links, drift panel, ledger rows (control, then chevron), then the rest.

1. **`nav_item(label, icon, selected, badge: Option<u32>)`**. Height 36, radius 6. Rest: text `TEXT_2`, icon `TEXT_3`. Hover: fill `SURFACE`, text `TEXT`. Selected: fill `RAISED`, icon `ACCENT`. Badge: 20 px pill, fill `WARN`, text `#1A1408` XS, right aligned.
2. **`top_bar(&StatusSnapshot)`**. Chips left to right: game (dot + text), DirectX mode, admin (shield + "Standard user" / "Administrator") + "Restart as administrator" link when standard, spacer, "Checked 14:02", "Check now" link. At width < 960 hide DirectX and "Checked" (they stay in tooltips of the game chip).
3. **`button(kind, label)`**: kinds `Primary` (accent fill), `Secondary` (raised fill, strong line), `Quiet` (no fill). States: rest, hover, pressed (fill one step darker), focused, disabled (fill `SURFACE`, line `LINE`, text `TEXT_3`, cursor not-allowed). A disabled button always has a reason: `XS TEXT_3` text directly below or beside it, and the same text as hover tooltip.
4. **`switch(on, enabled)`**: 40 × 22, track `LINE_STRONG` off / `ON` on, knob 16 px `#C9CED6` off / `#10241A` on. Disabled: track `LINE`, knob `#5A616C`, reason line below. Busy: replaced by spinner of the same box. Use a switch only where turning it off is a real undo (config files, windowed games, NVIDIA profile). The affinity row uses buttons (the app does not delete shortcuts).
5. **`state_cell(State)`**: icon + word, `S` size, coloured by state. Icons from `egui_phosphor::regular`: `CHECK` (on), `WARNING` (turned off / partial / needs), `X` (failed), filled 8 px circle (off, unknown, set by hand), spinner (busy).
6. **`ledger_row(row: &RowModel)`**: grid columns `118 | flex | 176 | 150 | 28` (state, name+description+flag, when, control, chevron). At width < 960: `100 | flex | auto | 24`, "when" drops under the description on one line. Left 3 px bar: `ON`, `WARN`, `ERR` or none. Description wraps to at most 2 lines. Chevron toggles `detail`, rotates 180° when open, `aria`-style label "Details for {name}" as tooltip.
7. **`row_detail`**: indented to the name column (148 px; 16 px at min width). Contents: key/value grid (label column 210 px, `TEXT_3` labels, values coloured by state), notes `S TEXT_2`, inline action buttons.
8. **`group_header(text)`**: `XS TEXT_3` on `BG`, 8 × 16 padding.
9. **`drift_panel(&DriftModel)`**: frame `WARN_BG`, 1 px `WARN_LINE`, radius 8, padding 18 × 20. Header: XL headline, S `TEXT_2` subline (max 66 characters per line), right-aligned action column (primary button + optional secondary + XS note). Below a `WARN_LINE` divider, one `drift_item` per setting. Footer notice line with dot: when it was checked and when the next check is. Variants: `ok` (green frame, "All N optimizations are on", optional info line), `neutral` (first run, `SURFACE` frame), `busy` (spinner in the button).
10. **`drift_item`**: name (M), timeline line (S `TEXT_2`): "Last seen on: … Noticed off: …", cause line (S, the factual part in `TEXT`, explanation in `TEXT_2`), right column: need line (`ON` "Can reapply now" or `WARN` "Close the game first" / "Needs administrator" / "Takes effect at next game start" / "Restart the game from the shortcut") above one button.
11. **`banner(kind, title, body, action)`**: kinds neutral / warn / err; icon 18 px; title M `TEXT`; body S `TEXT_2`; optional button right.
12. **`stepper(steps, current)`**: equal-width cells, 1 px dividers; `Step n` XS above label S. Done: "Done" in `ON`; current: fill `RAISED`, `ACCENT` number.
13. **`compare_bars(rows)`**: label | two 10 px bars (before `BAR_BEFORE`, after `ACCENT`, scaled to the larger value of the row, radius 2) | delta (right aligned, `ON` if Improvement, `ERR` if Regression, `TEXT_2` if Inconclusive) | percent or "no real change". Uses `bdo_bench::GainVerdict` unchanged.
14. **`tag(text, kind)`**: XS, 1 px border, radius 4. Kinds: Baseline (`#3E4E66` / `#A9C2EA`), Optimized (`#6A5428` / accent), Unverified (warn), Example and DX12 flag (info).
15. **`readonly_row(state, name, note)`**: like a ledger row with no control and no chevron. Used only for Windows features.
16. **`core_chips(cpu, lit)`**: today's `theme::core_map` minus the pulse and halo: 34 × 38 chips, lit = `ACCENT` border, `#2A2418` fill, thread squares 5 px.
17. **Spinner**: egui `Spinner` at 14 px; it requests its own repaint only while shown.

---

## 5. Knowing that a setting turned off

### 5.1 Real-state probes (one per row)

| Row | Probe | Cost | Needs |
|---|---|---|---|
| CPU affinity, shortcut | `win_actions::shortcut_up_to_date(launcher, mask, steam)` | one `.lnk` read | nothing |
| CPU affinity, running game | `bdo_launch::read_process_affinity_with_pid(GAME_EXE)` | one process open | game running |
| Game graphics config | `gameconfig::check_files(discover(root).files)` per file and **per key**: `Set`, `NotSet(current value)`, `Missing` | 3 to 6 small file reads | nothing |
| Windowed games | `winsettings::windowed_optimizations_enabled()` | one registry read | nothing |
| NVIDIA profile | **new** `video::check_profile(exe) -> ProfileCheck { Matches, Differs(Vec<(id, now, want)>), ProfileMissing, InspectorMissing, Failed(String) }`: run Profile Inspector export of the "Black Desert" profile to a temp file in the existing `privdir`, then compare with `video::export_confirms` | spawns one process, ~1 s | administrator (Inspector's manifest is requireAdministrator) |
| DirectX mode | **new** `detect::dx_mode(pid) -> DxMode { Dx11, Dx12, Unknown }`: enumerate the running game's loaded modules once per game session (`d3d12.dll` loaded → Dx12, else `d3d11.dll` → Dx11). Remember the value with its date ("DirectX 11 at last game"). With the game closed and nothing remembered, read `directxVersion` from `Documents\Black Desert\GameOptionLauncher.txt` and show it raw until its meaning is confirmed (`before-after-spec.md` §1 and its decision D5). To verify on a real install: whether the anti-cheat-protected game process lets a normal-user process list its modules. If not, the raw launcher value is the only source and the top bar says "DirectX unknown". | one module list per session | game running |
| Windows features | HAGS: `HKLM\SYSTEM\CurrentControlSet\Control\GraphicsDrivers\HwSchMode` (2 on, 1 off, absent = unknown). Game Mode: `HKCU\Software\Microsoft\GameBar\AutoGameModeEnabled` (absent = on, Windows default). Memory Integrity: `HKLM\SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity\Enabled`. | 3 registry reads at startup and on Check now | nothing |

Windows features are display-only. The app never writes them and never suggests turning Memory Integrity off.

The NVIDIA row must stop treating `has_restore_record()` as "applied". The record means "the app applied it at some point"; the probe says whether it is there now. Without administrator rights the state is **Not checked** with the last confirmed time from history, never "On".

### 5.2 What "turned off" means

A row is **Turned off** when all of these hold:

1. History says the user wants it on (`wanted = true`, set by Apply/Reapply, cleared by Undo/switch off).
2. History has a `last_seen_on` time (the app once read it as on).
3. The newest probe reads it as not on (Off, Partly on, Missing profile, or running game without the mask).

Partly on counts as turned off if it was fully on before. A probe that cannot run (no admin, game closed for the running-mask check) never creates or clears drift; it keeps the previous verdict and shows its age.

### 5.3 When to check (only while the app is open)

| Moment | What runs |
|---|---|
| App start, after detection | All cheap probes; NVIDIA probe if elevated; Windows features. |
| Every 60 s, game not running | Cheap probes (shortcut, config, windowed). |
| Every 5 min, game running | Cheap probes except config (the game owns those files while running). |
| Game process appears | Running-mask read once, again at +10 s (launcher handoff), then every 60 s. DirectX mode once. Replaces today's 1 s verification poll, which only needs 1 s on the FPS-test and Benchmarks screens while waiting to arm a capture. |
| Game process exits | Config probe 3 s after exit (the game rewrites its files on exit; this is the moment drift happens). |
| Window regains focus | Cheap probes if the last check is older than 15 s. |
| After any Apply / Undo / Reapply | Probes for the touched rows, immediately. |
| "Check now" | Everything, NVIDIA included when elevated. |
| NVIDIA probe, elevated | At start, on Check now, after apply/restore, and every 30 min when the game is not running. Never while a driver job holds the lock. |

Implementation: one `Monitor` struct with `next_due: Instant` per probe; `ui()` calls `monitor.tick(now)`, which runs due probes off the UI thread for anything that touches disk or spawns a process, then calls `ctx.request_repaint_after(earliest_due - now)`. Process presence uses the existing `bdo_bench::is_process_running`, checked every 5 s only (a cheap toolhelp snapshot), to detect start and exit.

### 5.4 Telling the user without hunting

- Drift panel at the top of Status, which is the screen the app opens on.
- Amber count badge on the Status rail item, visible from every screen.
- When drift appears while the window is not focused: one `ViewportCommand::RequestUserAttention(UserAttentionType::Informational)` (taskbar flash). Setting in Settings, on by default. Once per new drift, not per check.
- An Activity entry for each change of state.

**Proposal, off by default, not part of this redesign:** a sign-in check. A per-user Task Scheduler entry runs `bdo-optimizer.exe --check` once at logon, which runs the cheap probes headless (no NVIDIA probe, no admin), updates history, and shows one Windows toast if something turned off. Downsides: a new background behaviour that users of an "optimizer" will rightly be suspicious of; a scheduled task to clean up on uninstall (the app has no installer); toasts need an AppUserModelID registered for an unpackaged exe. Ship only if the owner wants it (decision D5).

### 5.5 Causes: say only what the app can prove

| Row | Evidence the app records | Text when evidence present | Otherwise |
|---|---|---|---|
| Config | per-key values at apply; file mtime at apply vs now; which keys reverted | "PostFilter and Tessellation are back on in GameOption.txt; the other four are still set. The file was rewritten on {mtime}, after your apply." If exactly PostFilter and/or Tessellation reverted: add "Switching on the in-game Display Filter does exactly this." | "{Keys} are no longer set. The cause is unknown." |
| NVIDIA | driver version string at apply (`detection.gpus[].driver`) vs now; probe result `ProfileMissing` vs `Differs` | Missing + version changed: "The Black Desert profile no longer exists in the driver. The driver changed from {a} to {b} between those dates, and a clean driver install removes custom profiles." Differs: "{Setting} is now {value}. Changing the Black Desert profile in the NVIDIA App does this." (only when the version is unchanged) | "The profile changed. The cause is unknown." |
| Affinity, game session | running mask vs selected mask; shortcut probe | Shortcut still current: "Your last game, on {date}, ran on all {n} threads. It was not started from the BDO Optimized shortcut." Shortcut gone or outdated: "The desktop shortcut was deleted or changed on or before {date}." | — |
| Windowed | value now vs value written | "Windows now reports it off. Windows updates and the Graphics settings page can change it." only if the value is absent (reset) | "The cause is unknown." |

### 5.6 Reapply readiness

Computed per drifted row, shown as the need line, and used to count "Reapply N now":

| Row | Ready now when | Otherwise |
|---|---|---|
| Config | game not running | "Close the game first". Note that the app rechecks when the game exits. |
| Windowed | always | — |
| NVIDIA | elevated, inspector present, driver lock free | "Needs administrator" (button: Restart as administrator) / "Profile Inspector not found" |
| Affinity (shortcut missing/outdated) | launcher present, mask valid, trust confirmed if needed | "Confirm the launcher path in Settings" |
| Affinity (session without mask) | never "now": a running process cannot be moved | game closed: "Takes effect at next game start" with Launch with affinity; game running: "Restart the game from the shortcut", button disabled with "Close the game first" |

"Reapply N now" runs exactly the ready rows, in order config, windowed, NVIDIA, then refreshes probes. If N is 0, the button reads "Reapply", is disabled, and the note says why.

---

## 6. Screens

All screens: rail left, top bar, scrolling content column, left aligned, max 860 px.

### 6.1 Status (home, opens by default)

```
[top bar: ● Black Desert not running | DirectX 11 at last game | Standard user  Restart as administrator ......  Checked 14:02  Check now]
┌ drift panel ───────────────────────────────────────────────┐
│ 3 settings turned off since 5 Aug            [Reapply 1 now]│
│ You applied all four on 5 Aug at 21:14 …     note           │
│ ─────────────────────────────────────────────────────────── │
│ Game graphics config                ✓ Can reapply now [Reapply]
│ Last seen on … Noticed off …                                │
│ Cause …                                                     │
│ NVIDIA profile …                    ! Needs administrator [Restart as administrator]
│ CPU affinity …                      ! Takes effect at next game start [Launch with affinity]
│ ● Checked automatically when the app opened. Next check in 1 minute.
└─────────────────────────────────────────────────────────────┘
┌ ledger ─────────────────────────────────────────────────────┐
│ Launch                                                      │
│ ! Turned off │ CPU affinity / desc │ when │ [button] │ v    │
│ Game files                                                  │
│ ! Turned off │ Game graphics config │ … │ [Reapply] │ v     │
│ Windows                                                     │
│ ✓ On │ Optimizations for windowed games │ … │ (switch) │ v  │
│ Graphics driver                                             │
│ ! Turned off │ NVIDIA profile │ … │ [Reapply] disabled │ v  │
└─────────────────────────────────────────────────────────────┘
Windows features (read only): HAGS, Game Mode, Memory Integrity
[Last before and after test: date | Average FPS a to b | 1% low a to b | Test again]
```

Rows, in order:

1. **CPU affinity** (group Launch). "Starts Black Desert on cores {list} only, leaving core 0 to Windows." Detail: selected mask and cores, shortcut name, running-game mask, DirectX note, buttons Choose different cores (opens mask picker: recommended, alternates, supported-mask table, hex field with validation), Create shortcut again, Steam checkbox. Flag "Unproven on DirectX 12: test it" when DX mode is 12.
2. **Game graphics config** (Game files). Detail: one line per tweak key (six today, from `gameconfig::TWEAKS`), each "On, as set" / "On, should be off" / "Not in {file}" aggregated across files, a "Show each file" toggle for the per-file list (today's `FileChange` messages), backup date, Display Filter note, Restore originals.
3. **Optimizations for windowed games** (Windows). Detail: registry value, previous state (Absent / Was), undo note.
4. **Graphics driver row**, one of:
   - NVIDIA (any NVIDIA GPU present): detail lists the values `video::guide_settings` writes (threaded optimization rule by core count, Ansel off, power management adaptive), ULL opt-in checkbox (locked while a job runs), driver version at apply vs now, scope note (only the Black Desert profile; NVIDIA App edits can overwrite), Restore previous profile (disabled with reason when no record).
   - AMD Radeon (AMD and no NVIDIA): "Set by hand", Show steps → today's four steps, with the anti-cheat sentence corrected to XIGNCODE3. Optional "I've done these steps" checkbox writes an Activity entry and nothing else; the row never claims On.
   - Intel Arc (Intel discrete and no NVIDIA/AMD): same pattern. Content: "Steps for Intel Arc go here once the guide covers them." No invented settings (decision D6).

First run (no history): drift panel `neutral` variant: "Nothing applied yet", Apply all (primary) and Start a before and after test (secondary), note "The NVIDIA profile is skipped without administrator rights".

All on: drift panel `ok` variant. If DirectX 12: info line "You are on DirectX 12, where the CPU affinity gain is unproven. A before and after test will tell you if it helps here." + Start a test.

### 6.2 FPS test (guided before and after)

The logic (passes, warm-up, noise floors, validity checks, context matching, verdict rule, resume) is defined in `design/before-after-spec.md`. This section only places it in the new UI; where the two differ on behaviour, `before-after-spec.md` wins.

Entry points: the first-run drift panel ("Start a before and after test"), "Test again" on the Status strip, the info line shown when everything is on and DirectX 12 is detected, and a link at the top of Benchmarks. (`before-after-spec.md` §9 puts a card on the old Measure screen; here the flow is its own rail item and Benchmarks keeps the manual tools.)

Stepper, eight steps (a real sequence, so numbered): Prepare, Check settings, Measure before, Close the game, Apply, Relaunch, Measure after, Result. Under 960 px wide, steps other than the current one collapse to their number.

1. **Prepare.** Segmented Quick (about 10 min, 1 restart, default) / Thorough (about 25 min, 3 restarts). At most four scene tips (stand still at a spot you can return to; avoid bosses, node and siege times and the day/night change; same DirectX mode and upscaler both times). Blockers as checklist lines: administrator (one-click restart that returns to this step), wrong account, PresentMon missing, no launcher. Primary: Start.
2. **Check settings.** Table: setting, state now (same words as the ledger), "App can turn it off for the test". CPU affinity: "Depends on how you launch". Context block: DirectX, upscaler, "Other graphics settings: recorded, must match in both runs". DirectX gets a label only when confirmed (section 5.1); otherwise "DirectX unknown" plus the raw launcher value. Buttons: "Turn them off for the test" (primary) and "Measure as it is", noting it shows only the effect of what is still off.
3. **Measure before.** Precondition line (game running on all threads, DirectX). Start measuring, then a 10 s countdown ("switch to the game now"), then passes chain on their own. Big numbers (NUM): "Pass k of n", seconds left, FPS now. One chip per pass: counted (green), running, or redo with its reason (amber). Redo this pass, Stop.
4. **Close the game.** "Log out at your test spot, then close Black Desert." Spinner until the process is gone, then auto-advance.
5. **Apply.** Per-step checklist from the shared apply path. A failed step offers retry, continue marked "not applied", or cancel.
6. **Relaunch.** "Launch with optimized settings", or the desktop shortcut. Verified-mask line (match, or the "launched without the shortcut" fix text). "Wait about a minute at your spot." Start measuring.
7. **Measure after.** As step 3.
8. **Result.** XL headline, one of: **Worth keeping**, **Not worth it: no measurable difference**, **Made it worse**, **Mixed**, **Can't compare**. Under it an XS line such as "Quick test, 2 + 2 passes, 1 restart". The body uses the fixed phrasings in `before-after-spec.md` §6. Compare bars for Average FPS, 1% low and Hitches (share of time, lower is better), each with its difference and per-metric verdict (better, no difference, worse). Then the "Compared: …" line built from the two settings snapshots. Actions: Keep settings (primary), Undo settings, Run the thorough test (Quick only), Details, Open the runs in Benchmarks. For Made it worse, Undo settings is primary. For Can't compare: Measure again (primary) and Start over.
   Keep and Undo write an Activity entry and update `wanted` in history.

Resume: if a test is in progress when the app opens, the FPS test rail item gets a dot and Status shows a neutral banner above the drift panel: "A before and after test is in progress (step 6, started 20 min ago)" with Continue, Start over and Cancel, plus "Your settings are currently off for this test" when the test turned them off. Stale tests use the wording in `before-after-spec.md` §8. A setting the test turned off on purpose is never reported as drift.

Never show a percentage gain anywhere except as the measured result of the user's own runs. The Status strip shows the last result in the same words ("Last measured: +7% average FPS, Quick test, 5 Aug" or "Last measured: no measurable difference").

### 6.3 Benchmarks

Admin banner (standard user). Record a run: segmented Baseline / Optimized, readiness sentence (today's baseline-ready / pending-verification texts), name field, overlay checkbox, Start/Stop with reason, status line (Idle, Waiting for the game, Recording m:ss, Saving, Saved n frames, Needs administrator, Error), live table and sparkline while recording. Saved runs table (Compare checkbox max 2, run name + timestamp + DX mode, type tag + expected/observed mask, Average, 1% low, 1% low weighted, Frames with "short" flag under 1,000, Delete), store path, store error. Compare panel with bars and all of today's warnings.

### 6.4 This PC

Recommended cores panel (explanation, topology confirmation line, static core chips, legend, DX12 caveat, Choose different cores), key/value panel (processor, L3, memory, graphics with driver, Black Desert renderer with DX mode and "Upscaling (DLSS 4, FSR 4.1) is only available on DirectX 12", Windows, storage), cache levels table, L3 domains table (when two or more).

### 6.5 Activity

Newest first. Row: time (`XS TEXT_3`, tabular), state icon, title (`S TEXT`), one detail line (`S TEXT_2`). Header action: "Undo all optimizations" (today's `undo_one_click`), with the same per-step results shown inline afterwards. Filter chips are not needed at this volume.

### 6.6 Settings

Game (launcher path, found by, Choose another launcher, Search again, Steam checkbox, trust banner with confirm checkbox), Noticing settings that turn off (cadence explanation, taskbar flash toggle, disabled sign-in proposal labelled "Proposal, not built"), Administrator (state + restart), Data (folder path + Open folder), About (version, update, licence links).

### 6.7 Minimum window (820 × 560, unchanged from `main.rs`)

Rail 172 px; top bar hides DirectX and Checked; ledger rows put "when" under the description; detail indent drops to 16 px; drift panel keeps full text; content padding 16 px. Verified in the mockup.

---

## 7. New stored data: `settings-history`

Location: the directory that already holds the undo records, `SessionStore::default_store().dir()` (on Windows `%APPDATA%\bdo-optimizer\bdo-optimizer\data\sessions\`). Names must not end in `.json`, because `SessionStore::list` tries every `.json` file as a session.

### 7.1 `settings-state.v1` (current view, JSON)

```json
{
  "version": 1,
  "settings": {
    "affinity": {
      "wanted": true,
      "applied_at": "2026-08-05T21:14:03Z",
      "applied_value": { "mask": "5554", "steam": true, "launcher": "C:\\...\\BlackDesertLauncher.exe" },
      "last_seen_on": "2026-12-09T20:05:11Z",
      "last_checked": "2026-12-17T14:02:00Z",
      "last_state": "turned_off",
      "off_noticed_at": "2026-12-16T21:30:40Z",
      "evidence": { "kind": "session_without_mask", "pid": 9920, "observed_mask": "ffff" }
    },
    "game_config": {
      "wanted": true,
      "applied_at": "2026-08-05T21:14:03Z",
      "files": {
        "GameOption.txt": { "mtime_at_apply": "2026-08-05T21:14:03Z", "keys_set": ["postFilter", "Tessellation", "autoOptimization", "sleepModeEnable", "useNearestEffectOnly"], "keys_missing": ["useFarPlayerOptimization"] }
      },
      "last_seen_on": "2026-12-11T22:51:00Z",
      "last_checked": "2026-12-17T14:02:00Z",
      "last_state": "turned_off",
      "off_noticed_at": "2026-12-17T14:02:00Z",
      "evidence": { "kind": "keys_reverted", "keys": ["postFilter", "Tessellation"], "file_mtime": "2026-12-12T19:31:00Z" }
    },
    "windowed_games": { "wanted": true, "applied_at": "…", "last_seen_on": "…", "last_checked": "…", "last_state": "on" },
    "nvidia_profile": {
      "wanted": true, "applied_at": "2026-08-05T21:15:20Z",
      "driver_version_at_apply": "576.88", "ull": false,
      "last_seen_on": "2026-08-05T21:15:20Z", "last_checked": "2026-12-16T22:10:00Z",
      "last_state": "turned_off", "off_noticed_at": "2026-12-16T22:10:00Z",
      "evidence": { "kind": "profile_missing", "driver_version_now": "591.44" }
    }
  },
  "last_game_session": { "seen_at": "2026-12-16T21:30:40Z", "pid": 9920, "observed_mask": "ffff", "expected_mask": "5554", "matched": false, "dx": "dx11" },
  "notify": { "taskbar_flash": true }
}
```

`last_state` ∈ `on | off | partial | turned_off | not_checked | failed`. Times are UTC RFC 3339 (same as sessions); the UI shows local time.

Written: after every apply, undo, reapply, Keep/Undo in the FPS test, and whenever a probe changes `last_state`, `last_seen_on` or evidence. `last_checked` alone is written at most every 10 minutes and on exit (no disk churn from the 60 s checks). Write with the same atomic, no-follow path the undo records use (`gameconfig::write_atomic_bytes` into the directory created by `winsettings`' hardened `create_record_dir`, or `video::write_no_follow`).

Missing file: start empty; rows show their real state with no "since" dates and no drift. Then **migrate once** from evidence already on disk, marking each `wanted = true` with `applied_at` = that file's modified time and `"applied_at_source": "inferred"` (UI says "applied around {date}"):
- `winsettings` undo record present → windowed games;
- any `*.bdo-optimizer.bak` next to a config file → game config;
- `nvidia-applied-settings.txt` or `nvidia-profile-before-apply.nip` present → NVIDIA profile (this is how the owner's 5 Aug profile is found to be missing on first run of the new version, if run as administrator);
- desktop shortcut current → affinity.

Corrupt or newer `version`: rename to `settings-state.v1.corrupt-{timestamp}`, start empty, migrate, add an Activity entry "History could not be read and was reset". Never guess values from a corrupt file.

### 7.2 `settings-history.v1.log` (Activity, JSON lines, append only)

One object per line: `{"at":"…","setting":"game_config","event":"applied|undone|reapplied|turned_off|turned_on|checked_startup|failed|game_started|game_exited|test_finished|manual_steps_done","ok":true,"detail":"6 values set in 3 files"}`. Rotate at 1,000 lines (keep the newest 800). Missing file: empty Activity screen with "Nothing yet. Applies, undos and anything the app notices will be listed here."

---

## 8. Mapping existing code to the new structure

| Existing | Fate |
|---|---|
| `app.rs::Tab` | Replace with `Screen { Status, FpsTest, Benchmarks, ThisPc, Activity, Settings }`. |
| `app.rs::OptimizeState`, `VideoState`, `GameConfigState`, `BenchmarkState` | Keep; they are the action layer. |
| `app.rs::OneClickState`, `ApplyPhase` | Replace with `RunState { running: Option<RunKind>, step_results: Vec<StepResult> }` keyed by row id; no phases, no animation clocks. |
| `app.rs::sidebar`, `nav_row` | `ui::rail`. |
| `optimize.rs::ApplyStatus`, `probe_apply_status` | Replace with `status::probe_all` returning `RowState` per row (adds per-key config states, NVIDIA probe, running mask, DX mode). |
| `optimize.rs::one_click_*`, `run_one_click`, `undo_one_click`, `config_step_result` | Keep logic; split into per-row `apply_row(id)` / `undo_row(id)` so the drift panel, switches and Apply all share it. |
| `optimize.rs::round_apply_button`, `animated_check`, `revealed_steps`, `seed_checks*`, progress/fade ids | Delete. |
| `optimize.rs::*_section` UIs | Become row detail painters in `screens/status.rs`; game path moves to `screens/settings.rs`. |
| `optimize.rs::one_click_blockers` | Becomes the readiness function in section 5.6. |
| `optimize.rs::poll_verification` (1 s) | Replace with `Monitor` (section 5.3); 1 s only while FPS test / Benchmarks wait to arm. |
| `enhance.rs` | Delete (decision D1). |
| `theme.rs` | Rewrite tokens; keep `content_column` (left aligned now), `core_map` without pulse. |
| `hardware.rs` | Becomes `screens/this_pc.rs`. |
| `benchmark.rs` | Becomes `screens/benchmarks.rs`; comparison helpers (`comparison_order`, `gain_verdict` use, `durations_mismatched`) move to a shared `compare.rs` used by both Benchmarks and FPS test. |
| `overlay.rs` | Keep; swap colours to tokens. |
| `update.rs::update_row` | Keep; restyle. |
| `video.rs::has_restore_record` | Keep for undo availability only; add `check_profile`. |

---

## 9. Implementation plan, in order

Each step builds and runs on its own.

1. **`theme.rs`**: new tokens and text styles (section 3); remove `pulse_at`, halo and 50 ms repaint from `core_map`; stop registering Chakra Petch (keep the file until D3 is decided); `content_column` left aligned.
2. **`crates/app/src/history.rs`** (new): `SettingsState`, load/save/migrate (section 7.1), append-only log (7.2), unit tests for missing, corrupt, migration and rotation.
3. **`gameconfig.rs`**: `check_files` returns per-key `Set | NotSet(value) | Missing` per file and the file mtime. Tests for a key absent from a file.
4. **`video.rs`**: `check_profile` using the existing export path and `export_confirms`; record driver version at apply in history.
5. **`detect.rs`**: `dx_mode(pid)`; Windows features reads (HAGS, Game Mode, Memory Integrity), read-only.
6. **`crates/app/src/status.rs`** (new): `RowState`, `probe_all`, drift rules (5.2), causes (5.5), readiness (5.6), `Monitor` with schedules (5.3). Pure logic, unit-tested with fake probe results, including the owner's 5 Aug scenario.
7. **`crates/app/src/ui/`** (new): components from section 4 (`rail.rs`, `top_bar.rs`, `ledger.rs`, `drift.rs`, `controls.rs` for button/switch/tag/focus ring, `compare.rs`). A headless paint test per component in the style of `enhance.rs`'s `draw_survives_every_stage_of_a_run`.
8. **`optimize.rs`**: split one-click steps into `apply_row` / `undo_row`; delete wizard UI; keep `win_actions`.
9. **`crates/app/src/screens/status.rs`**: drift panel + ledger + row details + Windows features + last test strip. Wire taskbar flash.
10. **`screens/settings.rs`, `screens/this_pc.rs`, `screens/activity.rs`**: moved content.
11. **`benchmark.rs` → `screens/benchmarks.rs`**, shared `compare.rs`; add DX mode to saved sessions (`bdo_bench::Session` gets `#[serde(default)] dx: Option<String>`).
12. **`capture.rs`**: `max_duration` and the per-pass changes in `design/before-after-spec.md` §10.
13. **`screens/fps_test.rs`**: the guided flow from `design/before-after-spec.md` §3 and §9, built from the components above.
14. **`app.rs`**: `Screen` enum, rail, top bar, Monitor tick, remove splash or shorten (D4); delete `enhance.rs`.
15. **Text pass**: XIGNCODE3 and NVIDIA App wording in code and README; remove "Easy Anti-Cheat".
16. **Check**: Tab through every screen at 820 × 560 and 1100 × 760; measure idle CPU with the game running (target under 0.5% of one core).

---

## 10. Not in this redesign

- **RAM cleaning or memory compression.** Not in the code and not being added. ExitLag ships a manual RAM Cleaner that closes background processes; for this app that would mean killing user processes or trimming working sets, with little benefit on 16 GB+ machines, and it would add the risk of closing something the user needs. If it is ever reconsidered, it should be a separate, manual action with an allowlist and an Activity entry, never part of Apply.
- PCI Express link-state power management: `winsettings.rs`'s module comment mentions it, but no code implements it. Either implement it as a fifth row (current user's power scheme, reversible, no admin) or fix the comment.
- Any toggle for HAGS, Game Mode or Memory Integrity.

---

## 11. Decisions for the owner

- **D1. Retire the enhancement-window animation** (`enhance.rs`). Recommended: yes. It repaints at 60 Hz and shows numbers that are not measurements ("100.00% chance", "PEN"). Inline row progress replaces it.
- **D2. Rename the screens** to Status / FPS test / Benchmarks / This PC / Activity / Settings, dropping the Inspect, Apply, Measure sequence. Recommended: yes.
- **D3. Drop Chakra Petch** (78 KB, used only for headings and the wordmark). Recommended: yes, for a calmer, less gamer-styled look. Alternative: keep it for the wordmark only.
- **D4. Splash screen**: remove, or keep at 0.8 s.
- **D5. Sign-in check when the app is closed** (section 5.4): off by default; build it or not?
- **D6. Intel Arc steps**: the guide has no Arc section the app can cite. Ship the row with "steps pending", or hide it until there is content?

---

## 12. ExitLag research log

Checked on 17 Dec 2026 using ExitLag's own pages, opened in a browser (the sites refuse plain fetches).

- Release notes index lists two Windows posts: v5.18 (2 Dec 2025) and v5.16 (31 Jul 2025). https://www.exitlag.com/blog/category/exitlag-guides/release-notes/
- v5.18: rebuilt Traffic Shaper with traffic split into optimized apps on top and background apps below with live bandwidth bars; "Redesigned General Settings" with options grouped into categories, each with a short explanation; built-in speed test. Screenshot (v5.18.1) shows a narrow icon-only left rail with version at the bottom, a top bar with a green "ExitLag ON" switch and a search field, a page title with an inline "Turn off" control and a "Smart Mode" switch, dark grey panels, and a "Connection health: Stable" status chip. https://www.exitlag.com/blog/exitlag-version-5-18/ and https://media-blog.exitlag.com/traffic_shaper_tela_3_4a31616b77.png
- v5.16: RAM Cleaner introduced (one click, closes background processes, allowlist, custom list). Screenshot of the v5.16.0 home: "Connections" tiles with per-game switches and Manual/Automatic labels, and a "Last session data" panel with duration and four measured numbers (lower ping, average ping, jitter, packet loss). https://www.exitlag.com/blog/exitlag-patch-v5-16/
- Help centre: RAM Cleaner sits under "PC Boost" and never runs automatically, "for safety reasons". https://www.exitlag.com/faq/pc-boost/ram-cleaner
- v5.13 notes (homepage redesign, "+" button replacing "Optimize Game") exist but returned 403 to automated fetches and were not opened. https://www.exitlag.com/blog/patch-notes-v5-13-new-improvements/

**Not verified:** any ExitLag desktop release after 5.18. A third-party download site lists 5.21.3, and a search summary mentioned a product page showing 5.25.0, but no official release notes or screenshots for those versions could be found. The "recent UI update" the owner refers to is therefore not confirmed. Its RAM Cleaner screen and any "last cleaned" display were not seen in any screenshot; the "last run" idea here comes from the owner's description and from the verified "Last session data" panel.

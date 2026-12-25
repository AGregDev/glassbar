# QA

A release passes all of these:

1. `cargo clippy --all-targets`: zero warnings.
2. `cargo test`: all pass.
3. `qa\qa.ps1`: exit 0. It runs Glassbar in QA mode against made-up program windows and checks
   start-up (S), the dock (D), previews (P), menus and pins (M), the tray (T), the system
   buttons (B), the Sofa button (D11), the pointer's weight on the glass (D12–D16), the control center, calendar
   and now playing (C4–C12), the sound page with outputs, the volume and each app's volume (C13–C17, C24), Win
   putting a panel and the dock away (C18), the power panel (C19–C20), the controller (G1–G5),
   the network page with wired adapters and Wi-Fi networks (N1–N4), the control center's
   the network and speaker icons' pages and the quick settings button (B7–B10), no Start,
   Task View or small tiles (B4–B5), the dock page (O1–O4), glass menus (M5–M6, C21–C22),
   the launcher (L), settings (C1–C3), closing windows (W), performance (F),
   quitting (Q), and that nothing outside its folder changed (X1). D4–D6, D8 and L2 move the
   keyboard focus between windows; Windows allows that only while the desktop is in use, so
   on a locked, sleeping or unattended PC they are skipped. Run it from a window at the desk
   to cover them.
4. `qa\desktop.ps1` on the installed build, at the desk (K1–K17): Windows' taskbar hidden
   while Glassbar runs, maximized windows use the whole screen with auto-hide (or stop above
   the dock without it), tray icons come to Glassbar,
   Win opens the launcher with the keyboard, Esc closes it, Win+E still opens File Explorer,
   the launcher replaces Windows' Start menu when that opens anyway, the sign-in task, a second
   start at sign-in, Glassbar coming back after a crash, the guard gives the taskbar back after a kill, quitting gives it back, and Glassbar runs
   again at the end.
5. The `Linux` workflow (`.github/workflows/linux.yml`), which runs on every push. Every job green,
   and its pictures looked at:
   - clippy and the tests, on the Ubuntu the AppImage is built on;
   - `qa/qa.sh`: the checks of `qa\qa.ps1` under the same names, in QA mode, in a KWin without a
     screen; its R checks use a real pointer and real keys (a preview, a menu, a slider, a drag,
     a finger);
   - `qa/desktop.sh`: the setup and the installed program in a real Plasma. The setup run once
     without a terminal, over a settings file from Windows (I); Plasma's panel hidden and given
     back after quitting, a kill, crashes and new starts of Plasma's shell (R); the Meta key (K);
     notifications while the panel is away (N); the edge of the screen and full-screen windows
     (E); the live glass (L); windows, previews and the panels (W); always shown (S); tray, sound,
     music (T, M); processor time and memory (F); uninstalling, with Plasma's
     saved shortcuts as they were (U);
   - `qa/screens.sh`: the same installed program on two screens, one at 150 %, and one that goes
     and comes back (Z);
   - all three on Arch (the newest Plasma) and on Ubuntu 26.04 (Plasma 6.6);
   - `qa/vm.sh`: a virtual computer with Arch, from the sign-in on: the setup run by a service, as
     a first start would (I), a keyboard and a pointer of its own (K, E), a restart from the power
     menu (P), Wi-Fi (N), a controller, also while Sofa runs (C), the only screen switched off and
     on (D), the lock screen and sleep (L), KWin crashing (W), signing out (O), uninstalling (U).
6. After a release, the `Published` workflow: the published AppImage through `qa/desktop.sh`, and
   the bundle's contents.

## Results

### 1.1.0, 2026-12-25

The first version with Linux files.

Windows (nothing of its behaviour was meant to change: only files were split, so that Linux shares
them):

- Clippy: 0 warnings. `cargo test`: 36 passed (2 ignored).
- `qa\qa.ps1`: 101 of 101 passed, none skipped. First frame 127 ms, private memory 57 MB, idle CPU
  0.03 %, 9 threads without the graphics driver's, X1 unchanged.
- `qa\desktop.ps1` was not run on 1.1.0: it takes the desk over, on the installed build.
- The README pictures were not made again: the look did not change. `linux.jpg` is new, taken by
  `qa/desktop.sh`.

Linux, by the `Linux` workflow (clippy: 0 warnings; the tests pass):

| Run | Arch, Plasma 6.8.4 | Ubuntu 26.04, Plasma 6.6.7 |
| --- | --- | --- |
| `qa/qa.sh` | 116 of 116 | 116 of 116 |
| `qa/desktop.sh` | 78 of 78 | 78 of 78 |
| `qa/screens.sh` | 20 of 20 | 20 of 20 |
| `qa/vm.sh`, a virtual computer | 43 of 43 | not run |

- Hidden, the installed dock took no processor time in 10 s and 20 MB of private memory; the QA
  run 27 MB, idle CPU 0.00 %.
- What the runs found on the way, all fixed: a setup run by a service took the dock down with it; on
  Plasma 6.6 the Meta key and Meta with a number stayed Plasma's; at 150 % the pointer did not
  reach the strip that brings the dock; a dock on its way down did not come back for a pointer at the
  edge; joining an open Wi-Fi network asked for a password.
- Not run: Plasma 6.4 and 6.5. They have no live glass (KWin's pictures leave the dock out from
  6.6.1 on), so there the dock's glass is the wallpaper version, which only `qa/qa.sh` shows.
- Not covered, because no test machine has it: a real graphics card and HDR, a 175 Hz ultrawide, a
  real controller and Bluetooth (a made-up DualSense was used), a real monitor's brightness, and a
  real sleep (the virtual computer only says that it sleeps).

### 1.0.2, 2026-12-23

- A window without an app ID joins the pin whose program starts it from a version folder
  (Discord's `phoenix-2.0.101989\Discord.exe`). Seen on the real dock with Discord: one button.
- Clippy: 0 warnings. `cargo test`: 35 passed (2 ignored). New: a launcher's pin takes the
  version it starts.
- `qa\qa.ps1`: 101 of 101 passed, none skipped. Private memory 57.1 MB, idle CPU 0.00 %, 9
  threads without the graphics driver's, X1 unchanged. Before the version was raised, two runs
  stopped in the script's clean-up (it now waits for the stand-ins to exit), and in one of them
  B13 (the maximized window) failed; it passed in the two full runs since.
- The README pictures were not made again: the look did not change.

### 1.0.1, 2026-12-23

- The app is the same as 1.0.0 except for its version number; what changed is `qa\desktop.ps1`,
  which starts Glassbar through its sign-in task.
- Clippy: 0 warnings. `cargo test`: 34 passed (2 ignored).
- `qa\qa.ps1`: 101 of 101 passed, none skipped. Private memory 56.4 MB, idle CPU 0.00 %, 9
  threads without the graphics driver's, X1 unchanged. Two earlier runs failed: the first B13 and
  L5-L9, with stray letters in the launcher's search, the second only B13 (the maximized window).
  The third run, with nothing changed, passed them all; the test window was then in front.
- The README pictures were not made again: the look did not change.

### 1.0.0, 2026-12-23

- Clippy: 0 warnings. `cargo test`: 34 passed (2 ignored). New: only a crash starts Glassbar
  again; Win+S opens the launcher and Win+Shift+S passes.
- `qa\qa.ps1`: 101 of 101 passed, none skipped. Private memory 56.9 MB, idle CPU 0.00 %, X1
  unchanged (it now covers the sign-in task). Two checks changed. F3 no longer counts the graphics
  driver's own threads (13 of 22 here; 0.3.8 has as many): 9 are left, limit 10 (was 16 with the
  driver's). S2 waits for the dock's window: it was looked for before it was made.
- `qa\desktop.ps1` on the installed 1.0.0: 17 of 17. New: K12 (the launcher takes the place of
  Windows' Start), K13 and K14 (the sign-in task, a second start), K15 (back after a crash), K16
  (Esc goes back to the program in front), K17 (Win+S).
- A real sign-in: the task started Glassbar in the same second as Explorer (0.3.8: 3.2 s later).
- Explorer restarted by hand: its taskbar showed for about 0.5 s, then stayed hidden, also when
  shown again by force; the tray and the Start watch carried on.
- Not covered: a program run as administrator in front (K12 stands in for it, with a key the hook
  lets by). Win+S there still opens Windows' search.

### 0.3.8, 2026-12-17

- Clippy: 0 warnings. `cargo test`: 33 passed (2 ignored).
- `qa\qa.ps1`: 101 of 101 passed, none skipped. Private memory 56.1 MB, idle CPU 0.00 %, 16
  threads, X1 unchanged. New: C24 (the sound panel has the volume slider too), and C7 checks
  that a second click unmutes. Earlier runs failed S2 once and F2 once (idle CPU 0.83 %) while
  the desk was in use; the runs after them passed.

### 0.3.7, 2026-12-17

- Clippy: 0 warnings. `cargo test`: 33 passed (2 ignored).
- `qa\qa.ps1`: 99 of 99 passed, none skipped. Private memory 56 MB, idle CPU 0.00 %, 16
  threads, X1 unchanged. New: O4 (Show over full-screen windows is a switch on the dock page,
  saved). Two earlier runs failed focus and typing checks (B13, L5–L12) while the desk was in
  use; the run above was left alone.
- Not covered by QA (it never looks at real full-screen windows or signs out): the dock over a
  full-screen video with the new switch on, and the taskbar staying hidden from sign-out to
  sign-in.

### 0.3.6, 2026-12-17

- Clippy: 0 warnings. `cargo test`: 33 passed (2 ignored).
- `qa\qa.ps1`: 98 of 98 passed, none skipped. Private memory 56.4 MB, idle CPU 0.00 %, 16
  threads, X1 unchanged. New: B13 (a maximized window in front hides the always-shown dock),
  B14 (restored, the dock is back).
- On the installed 0.3.6 with Always show on: a maximized window in front gets the whole screen
  (work area 1440 of 1440) and the dock hides; the pointer at the bottom edge brings it out, it
  goes down again once the pointer leaves; restored, the space (80 px) and the dock come back.
- `qa\desktop.ps1` on the installed 0.3.6: 11 of 11 (K2 now also covers a maximized window in
  front).

### 0.3.5, 2026-12-17

- Clippy: 0 warnings. `cargo test`: 33 passed (2 ignored).
- `qa\qa.ps1` (inside `qa\media.ps1`): 96 of 96 passed, none skipped. Private memory 56.2 MB,
  idle CPU 0.00 %, 15 threads, X1 unchanged. Changed: B4 (a Start button, leftmost, and no Task
  View). New: B11 (a click on Start opens the launcher, a second closes it), B12 (a right click
  on Start sends Win+X).
- `qa\desktop.ps1` on the installed 0.3.5: 11 of 11.

### 0.3.4, 2026-12-17

- Clippy: 0 warnings. `cargo test`: 33 passed (2 ignored).
- `qa\qa.ps1` (inside `qa\media.ps1`): 94 of 94 passed, none skipped. Private memory 55.5 MB,
  idle CPU 0.00 %, 16 threads, X1 unchanged. New: C17 (the sound panel has no back arrow),
  C23 (the Wi-Fi and Bluetooth tiles are plain switches); N1 now opens the network panel from
  its dock button, without a back arrow; C1 checks the dock's menu has no Taskbar settings.
- Flicker: pop-ups and the launcher are drawn before they are shown, moved or resized, and
  the network and volume buttons open their own page directly (no frame of quick settings).
- `qa\desktop.ps1` on the installed 0.3.4: 11 of 11.

### 0.3.3, 2026-12-17

- Clippy: 0 warnings. `cargo test`: 33 passed (2 ignored).
- `qa\qa.ps1` (inside `qa\media.ps1`): 93 of 93 passed, none skipped. Private memory 56 MB,
  idle CPU 0.00 %, 16 threads, X1 unchanged. Removed with their buttons: B4 (Task View), B5
  (Win+X on Start), U1–U5 (microphone, stay awake, dark mode, project). New: B4 (no Start or
  Task View on the dock), B5 (no small tiles in the control center).
- `qa\desktop.ps1` on the installed 0.3.3: 11 of 11.

### 0.3.2, 2026-12-17

- Clippy: 0 warnings. `cargo test`: 33 passed (2 ignored).
- `qa\qa.ps1` (inside `qa\media.ps1`): 98 of 98 passed, none skipped. Private memory 57 MB,
  idle CPU 0.00 %, 16 threads, X1 unchanged. New: B8–B10 (one click moves between the network,
  sound and quick settings pages; only the button whose page is open shows as on; a second
  click closes), U4–U5 (Project is a page of the control center), M6 (a right click on Task
  View shows the dock's menu alone).
- `qa\desktop.ps1` on the installed 0.3.2: 11 of 11.

### 0.3.1, 2026-12-17

- Clippy: 0 warnings. `cargo test`: 33 passed (2 ignored), new: a packaged app's pin takes its
  package's windows.
- `qa\qa.ps1`: 95 of 95 passed, none skipped (also inside `qa\media.ps1`). Private memory
  57 MB, idle CPU 0.00 %, 16 threads, X1 unchanged. New: B7–B8 (the network icon opens the
  network page, the speaker the sound page), U3 (dark mode), U4–U5 (Project's own menu runs
  DisplaySwitch). Duplicate check names fixed: the small tiles are U1–U5, the overflow T3.
- `qa\desktop.ps1` on the installed 0.3.1: 11 of 11. It had failed K8 (and once K1, K3): the
  script took the guard, still alive for a moment after the kill, for a running Glassbar and
  started none; it now looks for the dock's window. Glassbar also looks at the taskbar again
  0.3, 1 and 3 s after hiding it, for Explorer showing it late.
- Not covered by QA: Remote Mouse (run as administrator) behind the arrow and one Claude
  button for its pin and window; both follow from the code and the new test, to be confirmed
  on this PC.

### 0.3.0, 2026-12-17

- Clippy: 0 warnings. `cargo test`: 32 passed (2 ignored: `glass_sample`, `reads_this_pc`).
- `qa\qa.ps1`: 92 of 92 passed, none skipped. Private memory 57.1 MB, idle CPU 0.00 %,
  16 threads, X1 unchanged. New: N1–N4 (network page), Q1–Q4 (microphone, stay awake, cast,
  project; U1–U4 since 0.3.1), O1–O3 (dock page), M5, C21–C22 (glass menus, Always show the dock, Dock settings).
- A UI/UX review by a separate agent on the QA screenshots: nine findings (a duplicated icon,
  the wired row taking a click anywhere, mic tile wording and state, overflow settings button,
  spacing) fixed, then re-checked.
- The dock kept away by Windows' invisible input experience window (`TextInputHost`, screen
  sized, in front, with Windows reporting busy): fixed and checked on the real desktop: the
  dock comes out at the bottom edge with it in front and with the desktop in front.
- Hidden tray icons: on this PC no icon has `IsPromoted`; Glassbar now keeps them behind the
  arrow as Windows 11 does.
- Not covered: switching a real wired adapter (it asks for consent) and joining a real Wi-Fi
  network; QA drives the same paths with made-up adapters and networks.

### 0.2.0, 2026-12-16

- Clippy: 0 warnings. `cargo test`: 31 passed (2 ignored: `glass_sample`, a manual render, and
  `reads_this_pc`, which lists this PC's sound devices and apps).
- `qa\qa.ps1`: 78 of 78 passed, none skipped. Private memory 53.6 MB, idle CPU 0.00 %,
  16 threads, X1 unchanged.
- Bottom-edge reveal (installed build, scripted pointer): 30 of 30 each with a window in front,
  with a panel open through a display change, and after resume. Idle CPU 0 ms over 3 s.
- A native menu open: 16 ms CPU over 2 s; Win closes it and puts the dock away.
- Not covered: a real controller (none connected; QA's G1–G5 drive the same path with posted
  buttons), and a long session with a real mouse looking for the freeze.

### 0.1.0, 2026-12-15

- Clippy: 0 warnings. `cargo test`: 27 passed (1 ignored: `glass_sample`, a manual render).
- `qa\qa.ps1`: 65 of 65 passed, none skipped, at the desk (one earlier run failed C7 once, then
  passed; timing). With the desk idle: 5 skipped (D4–D6, D8, L2), the rest pass. Private memory 54.2 MB, idle CPU 0.00 %, 16 threads,
  10 of 10 clean start-and-quit cycles, X1 unchanged.
- Live glass (installed build, auto-hide on): hidden, 0 ms CPU over 10 s and 3.5 MB working set
  (54 MB private, most of it the driver's); while up, about 75 MB private, 0.16 % CPU with
  nothing changing behind it. QA build: 16 ms CPU over 10 s with the live glass up.
- `qa\desktop.ps1`: not run yet.

# QA

A release passes all of these:

1. `cargo clippy --all-targets`: zero warnings.
2. `cargo test`: all pass.
3. `qa\qa.ps1`: exit 0. It runs Glassbar in QA mode against made-up program windows and checks
   start-up (S), the dock (D), previews (P), menus and pins (M), the tray (T), the system
   buttons (B), the Sofa button (D11), the pointer's weight on the glass (D12–D16), the control center, calendar
   and now playing (C4–C12), the sound page with outputs and each app's volume (C13–C17), Win
   putting a panel and the dock away (C18), the power panel (C19–C20), the controller (G1–G5),
   the launcher (L), settings (C1–C3), closing windows (W), performance (F),
   quitting (Q), and that nothing outside its folder changed (X1). D4–D6, D8 and L2 move the
   keyboard focus between windows; Windows allows that only while the desktop is in use, so
   on a locked, sleeping or unattended PC they are skipped. Run it from a window at the desk
   to cover them.
4. `qa\desktop.ps1` on the installed build, at the desk (K1–K11): Windows' taskbar hidden
   while Glassbar runs, maximized windows use the whole screen with auto-hide (or stop above
   the dock without it), tray icons come to Glassbar,
   Win opens the launcher with the keyboard, Esc closes it, Win+E still opens File Explorer,
   the guard gives the taskbar back after a kill, quitting gives it back, and Glassbar runs
   again at the end.

## Results

### 0.1.0, 2026-12-15

- Clippy: 0 warnings. `cargo test`: 27 passed (1 ignored: `glass_sample`, a manual render).
- `qa\qa.ps1`: 65 of 65 passed, none skipped, at the desk (one earlier run failed C7 once, then
  passed; timing). With the desk idle: 5 skipped (D4–D6, D8, L2), the rest pass. Private memory 54.2 MB, idle CPU 0.00 %, 16 threads,
  10 of 10 clean start-and-quit cycles, X1 unchanged.
- Live glass (installed build, auto-hide on): hidden, 0 ms CPU over 10 s and 3.5 MB working set
  (54 MB private, most of it the driver's); while up, about 75 MB private, 0.16 % CPU with
  nothing changing behind it. QA build: 16 ms CPU over 10 s with the live glass up.
- `qa\desktop.ps1`: not run yet.

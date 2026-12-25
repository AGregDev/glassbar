# Glassbar: notes for coding agents

Read PRODUCT.md first: what Glassbar promises and what is left out on purpose. QA.md lists
the checks a release must pass.

Glassbar is one native Rust executable with no web engine, built the way Sofa is
(github.com/AGregDev/sofa): Direct2D, DirectWrite and WIC drawn into DirectComposition swap
chains. The dock draws its own glass from what is behind it (desktop duplication, `gfx::Behind`,
with Direct2D effects) or, without that, from the wallpaper (`liquid.rs`); the launcher and pop-ups use
the same live picture (the dock's band reaches them, `view::panel_glass`), over the system's
acrylic blur, which shows until the picture is there. The dock's window is `size::ROOM` taller
than the dock: its top edge swells into it under the pointer (`view::step_weight`).

On Linux the same dock runs in KDE Plasma 6 on Wayland: state, layout and drawing are shared;
the system's side is written twice, with the same functions (`main.rs` lists which files). There
tiny-skia and swash draw on the CPU into Wayland layer surfaces, and KWin's screenshot interface
gives the live picture. It is one executable too, linked to nothing but glibc.

## Commands

```powershell
$env:Path = "$env:USERPROFILE\.cargo\bin;C:\tools\winlibs\mingw64\bin;$env:Path"
$env:CARGO_TARGET_DIR = "$env:LOCALAPPDATA\glassbar-build\target"
cargo build --release                       # target\release\glassbar.exe
cargo test                                  # grouping, search, tray parsing, store, icons
cargo clippy --all-targets                  # must stay at zero warnings
powershell -NoProfile -ExecutionPolicy Bypass -File qa\qa.ps1        # automated QA, exit 0 = pass
powershell -NoProfile -ExecutionPolicy Bypass -File qa\desktop.ps1   # installed build, real desktop
```

Linux, on any Linux (a release build there needs only Rust), and type-checked from Windows with
`rustup target add x86_64-unknown-linux-gnu`:

```bash
cargo clippy --target x86_64-unknown-linux-gnu --all-targets   # from Windows: zero warnings too
cargo build --release && cargo build --release --example poke  # poke: the QA's hands in KWin
packaging/linux/build-appimage.sh target/release/glassbar      # dist/Glassbar-Setup-<version>-x86_64.AppImage
qa/qa.sh target/release/glassbar target/release/examples/poke  # automated QA in a KWin of its own
qa/desktop.sh dist/Glassbar-Setup-*.AppImage target/release/examples/poke  # the installed build in a real Plasma
qa/screens.sh dist/Glassbar-Setup-*.AppImage target/release/examples/poke  # two screens, other scales, one unplugged
qa/vm.sh dist/Glassbar-Setup-*.AppImage                        # sign-in, restart, Wi-Fi, pads, in a virtual computer
```

`.github/workflows/linux.yml` runs all of that on every push (`qa/container.sh` prepares Arch and
Ubuntu). None of it touches the desktop it is started from.

`glassbar.exe` flags: `--log` (`%TEMP%\glassbar.log`), `--qa`, `--uninstall [--quiet]`,
`--restore` (gives Windows' taskbar back), `--signin` (a start with Windows: quiet if the dock is up), `--live-glass` (QA mode with the live glass), and the internal `--guard <pid>`, `--scan <cache>`
and `--standin <name> [--aumid <id>] [--tray] [--icon <exe>]` (a made-up program window for QA). Named
`Glassbar-Setup-*.exe` (anything containing "setup"), the same file installs itself.

On Linux the flags are the same, with these differences: the log is
`~/.cache/glassbar/glassbar.log`, `--install` installs any build, `--tell <words>` sends the
running dock what `heard` (`linux/app.rs`) knows (`open`, `quit`, `state`, which writes its state
to the log, and a QA run's steps), and `--standin` also takes `--listed`, `--fullscreen` and
`--maximized`. The AppImage installs itself when it is run.

Debug switches (environment variables, for finding a fault by turning one part off):
`GLASSBAR_BISECT_A` turns the live glass off; `GLASSBAR_BISECT_C` never attaches input threads in
`platform::focus`. For the README pictures (`qa\media.ps1` sets them): `GLASSBAR_WALLPAPER=<png>`
makes a QA run's glass from that picture instead of the wallpaper, and `GLASSBAR_MEDIA=1` makes
`qa.ps1` record the dock's animation frames into `shots\demo\`. Stand-ins take `--icon <exe>`.

The README pictures never show this PC: the backdrop is drawn by the script, a QA run lists only
Windows' built-in apps (`apps::only_built_in`), and its sound devices, apps and track are made up.

## Layout

| Path | What it does |
| --- | --- |
| `app/src/main.rs` | the list of modules (which are written once for each system), clock, log |
| `app/src/winapp.rs` | the Windows program: windows, message loop, routing, timers, single instance, app bars, modes (setup, uninstall, guard, scan, stand-in), QA messages |
| `app/src/linux/` | the Linux program: see below |
| `app/src/frame.rs` | one frame: what is drawn again, and the glass behind it |
| `app/src/input.rs` | what the pointer does to the dock, launcher and pop-ups; a QA run's steps |
| `app/src/os.rs` | what the shared code asks of Windows: windows moved and shown, what is in front, Settings pages, previews |
| `app/src/ui.rs` | state and behaviour: buttons, clicks, menus, pop-ups, launcher, settings, `state()` for QA |
| `app/src/view.rs` | all drawing: dock, launcher, pop-ups |
| `app/src/draw.rs` | what both renderers share: rectangles, colours, fitting art, icon paths |
| `app/src/gfx.rs` | Direct2D on DirectComposition swap chains, DirectWrite (Figtree), WIC decode thread, icons |
| `app/src/glass.rs` | acrylic blur (`SetWindowCompositionAttribute`), DWM corners, screens |
| `app/src/liquid.rs` | the dock's liquid glass: its shape, bend map and light; the wallpaper version |
| `app/src/wallpaper.rs` | the wallpaper on Windows, fitted, for the wallpaper version |
| `app/src/panels.rs` | the control center and the calendar (layout and drawing) |
| `app/src/controls.rs` | radios, network name, brightness (DDC/CI), on short threads |
| `app/src/mixer.rs` | sound outputs (policy config interface) and each app's volume and mute (audio sessions) |
| `app/src/pad.rs` | controllers: XInput (Guide via ordinal 100) and DualSense over HID on their own threads; let go while Sofa runs |
| `app/src/media.rs` | what is playing (Windows' media sessions), on the `media` thread |
| `app/src/tasks.rs` | open windows (Alt-Tab rules, cloaking, app IDs), activate, minimize, close |
| `app/src/pins.rs` | an app as the dock knows it: list entries, pins, what starts one |
| `app/src/apps.rs` | Start menu entries, which window belongs to which app, launching, the `icons` thread |
| `app/src/search.rs` | the launcher's search: apps, Settings pages, tools, sums, run, files, web |
| `app/src/places.rs` | Windows' Settings pages, tools and file search for it |
| `app/src/tray.rs` | the notification area: a `Shell_TrayWnd` window receiving `Shell_NotifyIcon`, forwarded to Explorer |
| `app/src/taskbar.rs` | hides Windows' taskbar and gives it back; the guard |
| `app/src/winkey.rs` | the low-level keyboard hook: Win alone, Win+digit, Win+S, Ctrl+Esc |
| `app/src/startwatch.rs` | Windows' own Start menu opened anyway (`IAppVisibility` events): the launcher takes its place, the hook is set again |
| `app/assets/signin.ps1` | registers or removes the sign-in task; run only by install, uninstall and the Start with Windows switch |
| `app/src/status.rs` | network, volume (set, mute), battery, clock; notifications |
| `app/src/platform.rs` | focus, shell execute, shortcuts, synthetic keys, clipboard, power |
| `app/src/install.rs` | install, start with Windows, Start menu shortcut, Installed apps entry, uninstall |
| `app/src/store.rs` | `%APPDATA%\glassbar\glassbar.json` |
| `app/src/startmenu.rs` | Start menu enumeration and icons; runs only in the `--scan` child |
| `qa/qa.ps1`, `qa/desktop.ps1` | the automated QA run and the desktop checks |
| `qa/media.ps1` | the README pictures: QA run over a drawn backdrop, shots placed on it, `docs/screenshots/*.jpg` and `docs/demo.webp` (needs ffmpeg) |
| `qa/glass-sample.ps1` | renders the dock's glass from this PC's wallpaper to `shots\` (for working on the look) |
| `qa/qa.sh`, `qa/desktop.sh`, `qa/screens.sh`, `qa/vm.sh` | the same for Linux: the QA run, the installed build in a real Plasma, on several screens, a virtual computer; `qa/nested.sh` has what they share |
| `packaging/linux/build-appimage.sh` | the Linux setup file |

`app/src/linux/`: `app` (the loop, modes, single instance), `wl` (Wayland: our layer surfaces,
pointer, keyboard, screens, KWin's window list), `keys` (the keyboard layout), `gfx` and `text`
(drawing, Figtree as DirectWrite lays it out), `shot` and `behind` (the live picture, window
previews), `wallpaper`, `plasma` (Plasma's panel, its keys and the place of its notifications,
taken and given back; the guard), `os`, `tasks`, `apps`, `desktop` (desktop entries, icon themes),
`scan`, `tray` and `dbusmenu` (StatusNotifierItem), `status`, `clock`, `controls` (NetworkManager,
BlueZ, Plasma's brightness), `sound` and `mixer` (`pactl`), `media` (MPRIS), `pad` (evdev),
`platform` (starting programs, clipboard, power), `places`, `install`, `standin`, `bus`, `proc`,
`wake`. `app/examples/poke.rs` moves the pointer, presses keys, takes pictures and asks KWin
questions for the QA scripts.

## Rules that keep Glassbar working

- **The dock costs nothing while hidden.** The screen duplication is opened only while a dock
  is up and dropped when it slides away (it can also stop a full-screen game from going
  straight to the screen); its effects and the driver's memory are given back 4 s later
  (`Gfx::release_glass`). The dock is left out of captures (`WDA_EXCLUDEFROMCAPTURE`) so it
  never sees itself. To look at it, set `GLASSBAR_GLASS_SHOT=1`: the first picture is kept and
  the dock may then be captured.
- **QA mode (`--qa`) never touches the real world.** It uses `%TEMP%\glassbar-qa`, its own
  classes (`GlassbarQA`, `GlassbarBarQA`, …, its tray host is `GlassbarQATray`) and mutex; no
  app bar, no hiding the taskbar, no keyboard hook, no topmost tray takeover, no guard; launching,
  power, opening panels and synthetic keys only log `action …`. It lists only stand-in windows.
  Add the same guard to anything new with side effects. Check X1 compares the real settings,
  Run key, shortcut, Installed apps entry and the taskbar before and after.
- **Always give the taskbar back.** `taskbar::hide` writes the earlier state to
  `taskbar.txt` before changing anything; `restore` runs on quit, `--restore`, uninstall and
  from the guard. Never hide Explorer's windows any other way.
- **Start-up order.** Keyboard hook, guard, then hiding the taskbar, then everything slow. The
  sign-in task can start Glassbar before Explorer has a taskbar: `taskbar::wait`. Anything tied
  to Explorer's process is set again when `TaskbarCreated` says it restarted.
- **PowerShell never runs while the dock is in use**, only to set the sign-in task up or remove it.
- **On Linux: always give Plasma back what is Plasma's.** `linux/plasma.rs` writes the panels'
  screens, the keys and the notifications' place to `plasma.json` before it changes any of them,
  and nothing changes before the guard runs. `restore` runs on quit, `--restore`, uninstall and
  from the guard. A release build aborts on a panic: a signal handler leaves the mark by which
  the guard knows a crash.
- **On Linux, KWin (up to Plasma 6.7) tells only an installed program about the open windows**:
  one whose desktop entry asks for `org_kde_plasma_window_management` and whose `Exec` is the
  file that runs. Run a build with `--install` once to try it.
- **The tray is borrowed, not taken.** Every `Shell_NotifyIcon` message is also forwarded to
  Explorer's tray, so quitting loses nothing. (On Linux Plasma's own watcher keeps the list.)
- **Draw only when something changed** (`dirty` flags, `WM_DRAW` posted once). No timers that
  redraw.
- **Win32 calls inside an action can send messages back.** `with_app` holds the app; messages
  that arrive while it is borrowed are posted again (ours) or get the default. Never hold the app
  across a call that pumps messages without that guard.
- **Synthetic input** carries `platform::GLASSBAR_MARK`, so the keyboard hook lets it through.
- **Unsafe code** only for system calls, each block with a `// SAFETY:` comment.

## Design rules

Dark glass, one accent (amber) for state only (a button asking for attention). Lucide-style
1.5 px line icons. Plain copy, no exclamation marks, no emoji, no glows, no uppercase tracked
labels. Sizes are in `ui::size` (device-independent pixels, scaled per screen).

## Toolchain (Windows, no Visual Studio)

- Rust stable, GNU host, plus WinLibs MinGW-w64 (`windres`) in `C:\tools\winlibs\mingw64\bin`.
- Builds go to `CARGO_TARGET_DIR=%LOCALAPPDATA%\glassbar-build\target`.
- The Linux setup file comes from the `Linux` workflow (artifact `glassbar-linux`): built on
  Ubuntu 20.04, so it runs with glibc 2.31 and later.

## Releasing

Releases go through a pull request on GitHub (github.com/AGregDev/glassbar): never merge into
`main` locally, and never delete or mark older releases as outdated.

1. On a branch `release/v<version>`, bump `version` in `app/Cargo.toml` (and `Cargo.lock` with
   a build).
2. `cargo clippy --all-targets` for both systems (no warnings), `cargo test`, `qa\qa.ps1` (all
   pass), and the `Linux` workflow green on the branch: look at its screenshots (artifacts
   `qa-arch`, `qa-ubuntu`, `vm-linux`). Record the results in QA.md under a new heading for the
   version.
3. If the look changed, run `qa\media.ps1` so the README pictures match the release.
4. Commit, push the branch, `gh pr create`, and merge the PR on GitHub (`gh pr merge`). Then
   `git switch main` and `git pull`.
5. From `main`: `cargo build --release`, copy `glassbar.exe` to
   `dist\Glassbar-Setup-<version>.exe`. The Linux file: `gh run download <run> -n glassbar-linux`
   of the `Linux` run on the merge commit, `Glassbar-Setup-<version>-x86_64.AppImage`.
6. The Sofa bundle: `gh release download --repo AGregDev/sofa --pattern "Sofa-Setup-*.exe"`
   (the latest Sofa release) into `dist\bundle\`, add `dist\Glassbar-Setup-<version>.exe` and a
   `README.txt` (what each file is, install Glassbar first, both install per user), and zip the
   folder to `dist\Glassbar-<version>-with-Sofa-<sofa version>.zip`. The same for Linux: both
   AppImages with their executable bits (`tar --mode`, or packed on Linux) and a `README.txt` in
   `dist/Glassbar-<version>-with-Sofa-<sofa version>-linux.tar.gz`.
7. `gh release create v<version>` with those four files and notes on what changed.
8. Check the release from what was published: `gh release download v<version>` into an empty
   folder, run the setup from there, and confirm the installed Glassbar reports the new version
   and comes up (then `qa\desktop.ps1` at the desk). Open the zip and confirm both setups are in it.
   For Linux, run the `Published` workflow (`gh workflow run published.yml -f version=<version>`):
   it does the same in Plasma with the published AppImage and opens the archive.

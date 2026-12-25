<div align="center">

<img src="assets/icon.png" width="88" alt="Glassbar">

# Glassbar

**A floating glass dock that replaces the Windows 11 taskbar, and Plasma's panel on Linux.**<br>
Everything the taskbar does, a Windows key that opens search the moment you press it,<br>
and glass that shows what is really behind it. No widgets, no system monitors, no phone link.

[![Release](https://img.shields.io/github/v/release/AGregDev/glassbar?style=flat-square&color=f0a24b&labelColor=1c1a18)](https://github.com/AGregDev/glassbar/releases/latest)
[![Windows 11](https://img.shields.io/badge/Windows-11-efe9de?style=flat-square&labelColor=1c1a18)](#install)
[![Linux: Plasma 6](https://img.shields.io/badge/Linux-Plasma%206-efe9de?style=flat-square&labelColor=1c1a18)](#linux)
[![QA](https://img.shields.io/badge/QA-101%2F101-efe9de?style=flat-square&labelColor=1c1a18)](QA.md)
[![Hidden](https://img.shields.io/badge/hidden-0%25%20CPU-efe9de?style=flat-square&labelColor=1c1a18)](#small-and-quiet)
[![Works with Sofa](https://img.shields.io/badge/works%20with-Sofa-efe9de?style=flat-square&labelColor=1c1a18)](https://github.com/AGregDev/sofa)
[![License: MIT](https://img.shields.io/badge/license-MIT-efe9de?style=flat-square&labelColor=1c1a18)](LICENSE)

[**Download**](https://github.com/AGregDev/glassbar/releases/latest) · [Install](#install) · [Linux](#linux) · [What it does](#what-it-does) · [Controller](#controller) · [Build from source](#build-and-test)

<br>

<img src="docs/demo.webp" width="100%" alt="The pointer moving along the dock and pressing a button">

</div>

<br>

## Why Glassbar

The Windows 11 taskbar is a strip glued to the bottom of the screen, and the Start menu
makes you wait before you can type. Glassbar is one small native program (Rust, Direct2D, no
browser engine) that puts a single glass dock in its place: apps, windows, tray, sound,
power and search in one row that stays out of sight until you reach for it.

<table>
  <tr>
    <td width="50%"><img src="docs/screenshots/launcher.jpg" alt="The launcher over the dock"><br><b>Press Win and type.</b> The search box has the cursor before the panel finishes opening. Apps, Settings pages, system tools, sums, a Run line, files and the web.</td>
    <td width="50%"><img src="docs/screenshots/search.jpg" alt="Search results for calc"><br><b>Enter opens the top result.</b> Arrows move, Esc closes. Win+S opens it too. Win with another key (Win+E, Win+R, Win+Shift+S) works as it always has.</td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/control.jpg" alt="The control center"><br><b>Control center.</b> Wi-Fi and Bluetooth switches, volume, brightness over DDC/CI, what is playing, a screenshot, Settings and power.</td>
    <td><img src="docs/screenshots/sound.jpg" alt="The sound page with outputs and per-app volume"><br><b>Sound, all of it.</b> Pick the output (speakers, headphones, the TV) and set or mute each app on its own.</td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/network.jpg" alt="The network page with wired and Wi-Fi"><br><b>Wired or Wi-Fi, from the dock.</b> Switch the cable's adapter on or off, turn Wi-Fi on, join a saved or open network, and see which connection is in use.</td>
    <td><img src="docs/screenshots/menu.jpg" alt="A button's right-click menu"><br><b>Menus in the same glass.</b> Right-click a button for recent files, a new window, administrator, the file's folder, pinning and closing.</td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/previews.jpg" alt="Live window previews"><br><b>Live previews.</b> Hover a button to see its windows, switch to one or close it from there.</td>
    <td><img src="docs/screenshots/power.jpg" alt="The power panel"><br><b>Power in one place.</b> Lock, sign out, sleep, restart and shut down, in the same glass as the rest.</td>
  </tr>
  <tr>
    <td><img src="docs/screenshots/calendar.jpg" alt="The calendar"><br><b>Calendar.</b> The clock opens the time, the date and the month, with Windows' notifications one click away.</td>
    <td><img src="docs/screenshots/controller.jpg" alt="The dock with a controller's focus ring"><br><b>Controller.</b> PS or Xbox brings the dock up; the D-pad walks its buttons. With Sofa running, the button belongs to Sofa.</td>
  </tr>
</table>

## What it does

- **Apps and windows.** Pinned apps and open windows sit in one row, grouped by app. A dot marks
  an app that is open, and a longer one the window in front. Clicking brings an app forward;
  clicking again minimizes it, or moves to its next window. Middle click or Shift+click opens a
  new window; Ctrl+Shift+click runs it as administrator. Drag to reorder pins. Win+1…9 open
  the buttons in order. A window asking for attention turns its dot amber.
- **Right-click menu.** Recent files, a new window, Run as administrator, Open file location,
  Pin or Unpin, and Close, in glass like the panels.
- **Notification area.** Programs' tray icons, and network, volume (scroll to change), battery,
  clock and date. Icons Windows keeps hidden (Settings, Taskbar, Other system tray icons) wait
  behind the arrow, as on Windows' taskbar.
- **Network without Settings.** The dock's network icon opens a panel with the wired
  adapters (a switch each; Windows asks for consent) and the Wi-Fi networks in reach: join a
  saved or open one there, and see which connection is in use.
- **Now playing.** While music or a video plays (Spotify, a browser, any player Windows knows),
  the dock shows its title with a play and pause button.
- **One Start key for everything.** Win opens search. With a panel or menu open, Win puts
  everything away at once: the panel, the menu and the dock.
- **Hides until you want it.** The dock slides away and comes back when the pointer touches the
  bottom of the screen under it, every time, after sleep and display changes too. Maximized
  windows get the whole screen. To keep it up, tick Always show the dock in its right-click
  menu, or on the dock page (Dock settings in that menu): windows then stop above it, except a
  maximized window in front, which gets the whole screen while the dock steps aside (the pointer
  at the bottom still brings it out).
- **Liquid glass.** The glass shows what is directly behind the dock, live, magnified and bent
  at its thick edges. The pointer has weight: the top edge swells under it, lags, overshoots and
  settles, and pressing pushes it in. The launcher and panels are the same glass, a little
  frostier so text reads. Without the live picture (a remote session) the glass is made from
  the wallpaper.
- **Sofa.** With [Sofa](https://github.com/AGregDev/sofa) installed, its button sits at the
  left of the dock: one click opens the couch home screen or brings it back.
- **A plain dock.** A Start button at the left opens the launcher, for anyone who would rather
  click than press the Windows key (right click: Windows' quick link menu). No Task View button:
  Win+Tab opens it. Show desktop (Win+D) and Task Manager (the dock's menu) are there.

Windows' own taskbar is hidden while Glassbar runs. It comes back when you quit or uninstall,
and also if Glassbar is ended in Task Manager: a small guard process watches for that. After a
crash the guard starts Glassbar again.

## Controller

An Xbox controller or a DualSense (USB or Bluetooth) drives the dock while
[Sofa](https://github.com/AGregDev/sofa) is not running.

| Button | Does |
| --- | --- |
| PS / Xbox | Brings the dock up with a focus ring, or puts it away |
| D-pad left / right | Moves along the dock |
| ✕ / A | Opens the app, panel or launcher under the ring |
| ○ / B | Closes the panel, or puts the dock away |
| Options / Menu | Opens the launcher |

Once Sofa starts, Glassbar lets go of the controller, and the PS button opens Sofa as before.

## Small and quiet

Hidden, the dock takes no CPU and about 4 MB of memory in use: the screen picture is dropped as
soon as it slides away, so it never gets between a full-screen game and the screen. Shown, it
looks at what is behind it at most 15 times a second and draws again only when that changed.
The dock is left out of screenshots and screen recordings (that is how its glass sees what is
behind it without seeing itself).

## Install

Download `Glassbar-Setup-<version>.exe` from
[Releases](https://github.com/AGregDev/glassbar/releases/latest) and run it. It installs for your
user only (no administrator rights), starts as you sign in (a scheduled task, set up by a short
PowerShell script, `signin.ps1`, that you can read in the program folder), and shows up in Installed apps for
uninstalling. The setup isn't signed, so SmartScreen may ask once.

Each release also has `Glassbar-<version>-with-Sofa-<version>.zip`: both setups in one download,
for a PC that is both a desk and a couch.

## Linux

<img src="docs/screenshots/linux.jpg" width="100%" alt="Glassbar in KDE Plasma on Linux: the dock with a window's preview">

The same dock runs in KDE Plasma 6 (6.4 or later) on Wayland, as CachyOS, Arch and other
distributions install it. Everything above works there, with Meta for the Windows key; what
does not is listed [below](#what-differs-on-linux).

Download `Glassbar-Setup-<version>-x86_64.AppImage` from
[Releases](https://github.com/AGregDev/glassbar/releases/latest), make it executable (its
Properties in the file manager, or `chmod +x`) and run it once. It asks nothing and needs no
root: it puts the program in `~/.local/bin/glassbar`, adds it to the menu and to the start at
sign-in, and starts it. A newer setup updates it. Where an AppImage does not start because there
is no FUSE, add `--appimage-extract-and-run`.

**Coming from Windows.** The settings are the same file: put `%APPDATA%\glassbar\glassbar.json`
at `~/.config/glassbar/glassbar.json` before the first start. The switches and the search engine
count at once. A pin becomes the Linux app of the same name (File Explorer becomes your file
manager); one that is not installed waits in the file until it is.

**Plasma gets everything back.** While Glassbar runs, Plasma's panel at the bottom (and any panel
that lists windows) is out of sight, and Meta, Meta+S and Meta+1…9 come to the dock; a bar along
the top stays. Notifications are still Plasma's own, in their usual corner. The panel and the keys
return when you quit or uninstall, and also if Glassbar is killed: the guard watches for that here
too. `glassbar --restore` does it by hand.

**Uninstall** from the entry's right-click menu in Plasma's launcher, or with
`glassbar --uninstall`. Your settings stay in `~/.config/glassbar`.

Each release also has `Glassbar-<version>-with-Sofa-<version>-linux.tar.gz` with both AppImages.

### What differs on Linux

- The live picture behind the glass needs Plasma 6.6.1. Before that the dock's glass is made from
  the wallpaper, and the panels have KWin's blur.
- Window previews are pictures, taken again every second, not live video.
- The dock is in screenshots and recordings. KWin leaves it out only of the pictures Glassbar
  takes itself.
- No Run as administrator. A right click on the launcher button opens the dock's own menu: there
  is no quick link menu to open.
- The calendar has no button for past notifications. Plasma does not let another program open
  its list.
- Programs get the left and right clicks on their tray icons, not the middle one or the wheel.
- Per-app volume and outputs need `pactl` (`libpulse`, there with every PipeWire desktop).
- From Plasma 6.6 on KWin can use a controller as a mouse and keyboard. While Glassbar holds the
  controller, it does not.
- GNOME is not supported: it has no layer shell, which a dock is made with. X11 sessions are not
  either. Hyprland, Sway and others were not tried, and give no list of windows that Glassbar
  reads.

## Not in this version yet

- Badges and progress bars on buttons. Apps send these to Explorer's taskbar (or Plasma's), which
  Glassbar doesn't read.
- Apps' own jump-list tasks. Only recent files are shown.
- Dropping files on a button to open them with that app.

## Build and test

Rust (GNU toolchain) and WinLibs `windres`. See [CLAUDE.md](CLAUDE.md) for the setup.

```powershell
cargo build --release
cargo test
powershell -NoProfile -ExecutionPolicy Bypass -File qa\qa.ps1       # the full flow, in QA mode
powershell -NoProfile -ExecutionPolicy Bypass -File qa\desktop.ps1  # the installed build
powershell -NoProfile -ExecutionPolicy Bypass -File qa\media.ps1    # the pictures in this README
```

The QA run starts Glassbar in a mode that leaves your real taskbar, keyboard and settings alone.
It opens made-up program windows and works through the dock, previews, menus, tray, search,
sound, power, the controller and settings. It also measures start-up time, memory and idle CPU.
[QA.md](QA.md) has the results.

On Linux a build needs nothing but Rust. The same checks run in a KWin without a screen, then the
installed program in a real Plasma, and in a virtual computer from the sign-in on:

```bash
cargo build --release && cargo build --release --example poke
packaging/linux/build-appimage.sh target/release/glassbar
qa/qa.sh target/release/glassbar target/release/examples/poke
qa/desktop.sh dist/Glassbar-Setup-*.AppImage target/release/examples/poke
qa/screens.sh dist/Glassbar-Setup-*.AppImage target/release/examples/poke
qa/vm.sh dist/Glassbar-Setup-*.AppImage
```

All of that runs on every push (`.github/workflows/linux.yml`), and none of it touches the desktop
it is started from.

The README pictures come from that same QA run, over a backdrop drawn by `qa\media.ps1` and with
only Windows' built-in apps listed, so they show nothing of the PC they were made on. The Linux
one is from the run in Plasma on GitHub.

## License

MIT

# Glassbar

A floating glass dock that replaces the Windows 11 taskbar. It has everything the taskbar
does, and a Windows key that opens search the moment you press it. Its glass shows what is
really behind it, bent at the edges like a thick pane that splits light into colours, and it
swells like liquid under the weight of your pointer. The launcher and panels are the same glass. No system monitors, no phone link, no widgets.

![The dock](docs/screenshots/dock.png)

## What it does

- **Apps and windows.** Pinned apps and open windows sit in one row, grouped by app. A dot marks
  an app that is open, and a longer one the window in front. Clicking brings an app forward;
  clicking again minimizes it, or moves to its next window. Middle click or Shift+click opens a
  new window; Ctrl+Shift+click runs it as administrator. Drag to reorder pins. Win+1…9 open
  the buttons in order. A window asking for attention turns its dot amber.
- **Previews.** Hover a button to see its windows, and close any of them from there.
- **Right-click menu.** Recent files, a new window, Run as administrator, Open file location,
  Pin or Unpin, and Close.
- **Windows key search.** Press Win and type. You get apps, Settings pages, system tools
  (Device Manager, Control Panel and others) and sums (Enter copies the result). There's also a
  Run line, and the search can carry on in Windows' file search or on the web. Win with another
  key (Win+E, Win+R, Win+V, Win+Shift+S…) works as it always has.

  ![Search](docs/screenshots/launcher-search.png)

- **Notification area.** Programs' tray icons, with hidden ones behind an arrow, and network,
  volume (scroll to change), battery, clock and date.
- **Control center.** Network, volume or battery opens it: switch Wi-Fi and Bluetooth (the
  arrow opens their Settings page), set the volume and mute, set the screen's brightness (on
  screens that allow it over DDC/CI), play, pause and skip what is playing, take a screenshot,
  open Settings, and lock, sleep, restart or shut down.

  ![Control center](docs/screenshots/control.png)

- **Calendar.** The clock opens the time, the date and the month, with Windows' notifications
  one click away.
- **Now playing.** While music or a video plays (Spotify, a browser, any player Windows knows),
  the dock shows its art and title with a play and pause button.
- **Hides until you want it.** The dock stays out of sight until the pointer touches the bottom
  of the screen under it, or you press Win; maximized windows get the whole screen. (Turn this
  off in the dock's right-click menu to keep it up.)
- **Liquid glass.** The glass shows what is directly behind the dock, live, magnified and bent
  at its thick edges, with a rainbow fringe where light splits. The pointer has weight: the
  dock's top edge swells up under it and what is behind gets larger there; moving along, the
  swell lags behind, heaps up, overshoots and settles, and pressing pushes it in. The launcher,
  control center, calendar and previews are the same glass, a little frostier so text reads.
  Without the live picture (a remote session) the dock's glass is made from the wallpaper and
  the panels use the system blur. The live glass leaves the dock and panels out of screenshots
  (they would otherwise show themselves).
- **Sofa.** With [Sofa](https://github.com/AGregDev/sofa) installed, its button sits next to
  Task View: one click opens the couch home screen or brings it back.
- **Task View, Show desktop, Task Manager.** All from the dock.
- **Settings** are in the dock's right-click menu: hide automatically, show on all displays,
  start with Windows, and which search engine the web search uses.

Windows' own taskbar is hidden while Glassbar runs. It comes back when you quit or uninstall,
and also if Glassbar is ended in Task Manager or crashes: a small guard process watches for that.

The dock is left out of screenshots and screen recordings (that is how its glass sees what is
behind it without seeing itself).

Hidden, it takes no CPU and about 4 MB of memory in use. Shown, it looks at what is behind it
at most 15 times a second and draws again only when that changed.

## Install

Download `Glassbar-Setup-<version>.exe` from
[Releases](https://github.com/AGregDev/glassbar/releases) and run it. It installs for your
user only (no administrator rights), starts with Windows, and shows up in Installed apps for
uninstalling. The setup isn't signed, so SmartScreen may ask once.

## Not in 0.1 yet

- Badges and progress bars on buttons. Apps send these to Explorer's taskbar, which Glassbar
  can't read.
- Apps' own jump-list tasks. Only recent files are shown.
- Dropping files on a button to open them with that app.

## Build and test

Rust (GNU toolchain) and WinLibs `windres`. See [CLAUDE.md](CLAUDE.md) for the setup.

```powershell
cargo build --release
cargo test
powershell -NoProfile -ExecutionPolicy Bypass -File qa\qa.ps1       # the full flow, in QA mode
powershell -NoProfile -ExecutionPolicy Bypass -File qa\desktop.ps1  # the installed build
```

The QA run starts Glassbar in a mode that leaves your real taskbar, keyboard and settings alone.
It opens made-up program windows and works through the dock, previews, menus, tray, search and
settings. It also measures start-up time, memory and idle CPU. [QA.md](QA.md) has the results.

## License

MIT

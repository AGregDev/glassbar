# Glassbar

A floating glass dock that replaces the Windows 11 taskbar. It has everything the taskbar
does, and a Windows key that opens search the moment you press it. Nothing else: no system
monitors, no phone link, no settings panels of its own.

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

- **Notification area.** Programs' tray icons, with hidden ones behind an arrow. Network, volume
  (scroll to change) and battery open Windows' Quick Settings. The clock opens notifications
  and the calendar.
- **Task View, Show desktop, Task Manager.** All from the dock.
- **Settings** are in the dock's right-click menu: hide automatically, show on all displays,
  start with Windows, and which search engine the web search uses.

Windows' own taskbar is hidden while Glassbar runs. It comes back when you quit or uninstall,
and also if Glassbar is ended in Task Manager or crashes: a small guard process watches for that.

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

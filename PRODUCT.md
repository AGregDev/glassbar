# Glassbar: what it promises

Glassbar replaces the Windows 11 taskbar with a floating glass dock, centred at the bottom of
each screen. It does what the taskbar does, faster, and nothing else. On Linux it does the same
for Plasma's panel ([below](#on-linux)).

## Promises

- **Everything the taskbar does.** Pinned apps and open windows in one row, grouped by app;
  previews on hover with a close button; jump-list recent files, Pin/Unpin, Run as
  administrator, Open file location and Close in the right-click menu; Win+1…9; middle click or
  Shift+click for a new window; drag to reorder; flashing buttons; the notification area with
  hidden icons behind an arrow (the ones Windows hides, programs run as administrator included); network (opens the network page), volume (opens sound; wheel to change), battery, a quick settings button (the control center), clock and date; one click moves between their pages;
  Show desktop (Win+D); Task Manager. A Start button (the launcher, as the Windows key;
  right click: Win+X). No Task View button: Win+Tab does that.
- **The Windows key opens search at once.** Press Win and type: apps, Settings pages, system
  tools, sums, a command to run, or carry the search on in Windows' file search or the web.
  Win+S opens it too. Win with another key (Win+E, Win+R, Win+Shift+S, Win+V…) works as before.
- **Its own control center and calendar.** Windows' Quick Settings and calendar flyouts look
  broken with the taskbar hidden, so Glassbar has its own: Wi-Fi and wired networks (switch
  between them and join a saved or open Wi-Fi network without Settings), Bluetooth,
  volume and outputs, brightness, now playing, capture,
  Settings and power; the time, date and month. Everything deeper links to Windows Settings.
- **Out of the way.** Hidden by default, like the taskbar's auto-hide: the pointer at the
  bottom under the dock, or the Windows key, brings it up. Always show the dock keeps it up and its space free,
  except for a maximized window in front: the dock steps aside for it (the bottom edge still
  brings it out). A
  full-screen game or video puts it away; Windows' own invisible overlays do not. With Show
  over full-screen windows on, only games (and presentations) put it away: over a full-screen
  video or app it acts as anywhere else.
- **Liquid glass.** The dock's glass shows what is directly behind it, live (blur, bent edges,
  a rim of light, a colour fringe, smooth corners). The pointer weighs on it: the top edge swells
  under the pointer, follows it on a spring and is pushed in by a press. The launcher and panels
  are the same live glass. Without the live picture the dock uses the wallpaper and the panels
  the system blur. The launcher, a panel or a menu always bring the dock up with them, even over
  a full-screen window.
- **Sofa built in.** When Sofa is installed, its button opens the couch home screen.
- **Part of Windows from the first second.** A sign-in task starts Glassbar with the desktop, not
  after the other start-up apps. If Windows' Start menu opens all the same (a program run as
  administrator is in front), the launcher takes its place.
- **Small and quiet.** One native executable, no web engine, no background services, no
  telemetry. Hidden: no CPU and a few MB of memory in use; the screen is looked at only while
  the dock is up.
- **Always gives the taskbar back.** On quitting, on uninstall, and if Glassbar is killed or
  keeps crashing (a guard process restores it; after a single crash it starts Glassbar again).
  Signing out with Glassbar set to start with Windows leaves the taskbar on auto-hide, so it
  does not flash up at the next sign-in.

## On Linux

The same promises, in KDE Plasma 6 (6.4 or later) on Wayland: Meta for the Windows key, Plasma's
panel for the taskbar, its tray, its System Settings, Spectacle and System Monitor for Windows'
own. What is different:

- **Plasma keeps what is Plasma's.** While Glassbar runs, the panel along the bottom (and any that
  lists windows) is out of sight, and Meta, Meta+S and Meta+1…9 are the dock's; a bar along the
  top stays. Notifications are Plasma's own, in their corner. The panel, the keys and the
  notifications' place come back on quitting, on uninstall, and if Glassbar is killed or keeps
  crashing.
- **Installed by one file, for one person.** The AppImage asks nothing and needs no root. It
  installs itself, starts at sign-in, and reads the settings file of the Windows version.
- **The live glass needs Plasma 6.6.1**, the first that can leave the dock out of the picture it
  takes. Before it, the dock's glass is made from the wallpaper and the panels have KWin's blur.
- **Left out, because Plasma has no way to do it:** hiding the dock from screenshots, previews as
  live video, opening Plasma's list of past notifications. Run as administrator and the quick
  link menu are Windows' own.
- GNOME (no layer shell) and X11 sessions are not supported.

## On purpose, not in Glassbar

- CPU, memory or uptime read-outs, phone links, widgets, weather, news.
- Themes and a settings window. The few settings are on the control center's dock page (and
  Always show the dock in the dock's right-click menu): always show, all displays, start with
  Windows, web search engine.

## Not in 0.1 yet

- Badges and progress bars on buttons (`ITaskbarList3`): apps send them to Explorer's hidden
  taskbar, which Glassbar cannot read.
- Apps' own jump-list tasks (only recent files are shown).
- Dragging files onto a button to open them with that app.

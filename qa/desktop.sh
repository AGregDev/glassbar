#!/usr/bin/env bash
# Checks the installed Glassbar in a real Plasma: what the QA run (qa.sh) must leave alone, as
# qa\desktop.ps1 does on Windows. Installing from the setup file, a settings file from Windows,
# Plasma's panel hidden and given back (also after a kill and a crash), the Meta key,
# notifications while the panel is away, auto-hide, real programs and windows, tray, sound and
# music, the live glass, uninstalling: with a real pointer and real keys, in a Plasma of its own
# without a screen (nested.sh). Screenshots and results.txt go to shots/desktop/. Exit code 0 =
# all pass.
#
#   qa/desktop.sh path/to/Glassbar-Setup-<version>-x86_64.AppImage [path/to/poke] [out-dir]
#
# Needs Plasma 6.4 or later, PipeWire, mpv with mpv-mpris, ffmpeg, jq and dbus-run-session.
set -u
. "$(dirname "${BASH_SOURCE[0]}")/nested.sh"
SETUP=$(realpath "${1:-$root/dist/Glassbar-Setup.AppImage}")
POKE=$(realpath "${2:-$root/target/release/examples/poke}")
OUT=$(realpath -m "${3:-$root/shots/desktop}")
[ -x "$SETUP" ] && [ -x "$POKE" ] || { echo "FAIL  build first: $SETUP, $POKE"; exit 1; }
nested "${BASH_SOURCE[0]}" "$SETUP" "$POKE" "$OUT"

EXE="$HOME/.local/bin/glassbar"
MODE=
LOG="$HOME/.cache/glassbar/glassbar.log"
CONFIG="$HOME/.config/glassbar/glassbar.json"
ENTRY="$HOME/.local/share/applications/glassbar.desktop"
ICON="$HOME/.local/share/icons/hicolor/256x256/apps/glassbar.png"
AUTOSTART="$HOME/.config/autostart/glassbar.desktop"
mkdir -p "$OUT"
rm -f "${OUT:?}"/*.png
: > "$OUT/stderr.txt"

# ---------------------------------------------------------------- what the checks look at
saved() { jq -r "$1" "$CONFIG" 2> /dev/null; }

# What KWin knows: an expression in its scripting language, the answer as JSON in K.
K=null
kwin() {
  echo "kwin $1" >&"${HANDS[1]}"
  read -r -t 10 -u "${HANDS[0]}" K || K=null
}
k() { jq -r "$1" <<< "$K" 2> /dev/null; }
kt() { jq -e "$1" <<< "$K" > /dev/null 2>&1; }
windows() { kwin 'workspace.windowList().map(w => ({ title: w.caption, app: w.desktopFileName, class: String(w.resourceClass), notice: w.notification || w.criticalNotification, popup: w.appletPopup, dock: w.dock, active: w.active, minimized: w.minimized, full: w.fullScreen, x: w.x, y: w.y, w: w.width, h: w.height }))'; }
# The room maximized windows get: x, y, width, height.
room() { kwin '(a => [a.x, a.y, a.width, a.height])(workspace.clientArea(KWin.MaximizeArea, workspace.activeScreen, workspace.currentDesktop))'; k 'map(tostring) | join(" ")'; }
in_front() { windows; kt ".[] | select(.active and .app == \"$1\")"; } # app
open_window() { windows; kt ".[] | select(.app == \"$1\")"; }          # app
notice() { windows; kt '.[] | select(.notice)'; }

plasma_script() { timeout 8 qdbus6 org.kde.plasmashell /PlasmaShell org.kde.PlasmaShell.evaluateScript "$1" 2> /dev/null; }
# The screens Plasma's panels are on. (Out of sight: a screen there is not. Up to Plasma 6.6 that is -1.)
panels() { plasma_script 'print(panels().map(p => p.screen).join(" "))'; }
panel_away() { case "$(panels)" in 77 | -1) ;; *) return 1 ;; esac; }
panel_back() { [ "$(panels)" = 0 ]; }
# The screens it has saved for them.
saved_panels() { awk '/^\[/ {panel = $0 ~ /^\[Containments\]\[[0-9]+\]$/; text = ""; found = 0} panel && /^lastScreen=/ {text = substr($0, 12)} panel && /^plugin=org.kde.panel$/ {found = 1} panel && text != "" && found {print text; found = 0; text = ""}' "$HOME/.config/plasma-org.kde.plasma.desktop-appletsrc"; }
notifies() { dbus-send --session --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus.NameHasOwner string:org.freedesktop.Notifications 2> /dev/null | grep -q 'boolean true'; }
# Where the settings say Plasma's notifications come up (nothing: as Plasma comes).
notice_place() { sed -n 's/^PopupPosition=//p' "$HOME/.config/plasmanotifyrc" 2> /dev/null; }

app_pid() { cat "$XDG_RUNTIME_DIR/glassbar.lock" 2> /dev/null; }
runs() { [ "$(readlink "/proc/$(app_pid)/exe" 2> /dev/null)" = "$EXE" ]; }
guarded() { pgrep -f -- "--guard $(app_pid)" > /dev/null; }

start_plasma() {
  plasmashell >> "$OUT/plasmashell.log" 2>&1 &
  SHELL_PID=$!
  until_true 40 'plasma_script "print(panels().length)" | grep -q "^[1-9]"'
}

start_glassbar() { # [arguments]
  rm -f "$LOG"
  "$EXE" --log "$@" > /dev/null 2>> "$OUT/stderr.txt" &
  until_true 8 'grep -q "wayland: " "$LOG" 2> /dev/null'
  until_true 10 panel_away
  pause 500
}

quit() {
  local pid
  pid=$(app_pid)
  "$EXE" --tell quit
  gone "$pid" 6
}

launcher_open() { state; jt .launcher.open; }
dock_shown() { state; jt '.docks[0].shown'; }

# The mean colour of a part of a picture, as "r g b".
colour() { ffmpeg -v error -i "$OUT/$1.png" -vf "crop=$4:$5:$2:$3,scale=1:1:flags=area" -f rawvideo -pix_fmt rgb24 - < /dev/null | od -An -tu1 | awk '{print $1, $2, $3}'; } # picture x y w h

# ---------------------------------------------------------------- a Plasma as it comes
W=1920 H=1080
start_kwin $W $H
mkdir -m 700 "$XDG_RUNTIME_DIR/pulse" # (pipewire-pulse gives up when a client makes it first.)
{ pipewire & sleep 0.5; wireplumber & pipewire-pulse & } > "$OUT/pipewire.log" 2>&1
until_true 10 'pactl info > /dev/null 2>&1'
for s in Speakers Headphones; do pactl load-module module-null-sink "sink_name=$s" "sink_properties=device.description=$s"; done > /dev/null 2>&1
pactl set-default-sink Speakers
pactl set-sink-volume Speakers 50%
kded6 > "$OUT/kded.log" 2>&1 &
start_plasma
sleep 5
shot plasma
ROOM=$(room)
c 'A1 Plasma stands, with its own panel' 'panel_back' "panels on screens $(panels), room for windows $ROOM"
notify-send 'Before' 'With the panel of Plasma' 2>> "$OUT/stderr.txt"
c 'A2 and shows notifications' 'until_true 5 notice' '=k "map(select(.notice)) | tojson"'
shot plasma-notification 500

# ---------------------------------------------------------------- installing
# The settings of a Glassbar on Windows, put there before the first start.
mkdir -p "$(dirname "$CONFIG")"
cat > "$CONFIG" << 'E'
{
  "settings": { "autoHide": true, "allDisplays": false, "overFullScreen": false, "launchAtLogin": true, "webSearch": "https://duckduckgo.com/?q=%s" },
  "pins": [
    { "name": "File Explorer", "appId": "Microsoft.Windows.Explorer" },
    { "name": "Some Game", "appId": "Some.Game", "exe": "C:\\Games\\Some Game\\game.exe" },
    { "name": "Kate", "link": "C:\\ProgramData\\Microsoft\\Windows\\Start Menu\\Programs\\Kate.lnk" }
  ],
  "recent": ["Microsoft.Windows.Explorer"],
  "imported": true
}
E
T0=$(date +%s%N)
setsid "$SETUP" < /dev/null > "$OUT/setup.txt" 2>&1
CODE=$?
c 'I1 run once, without arguments or a terminal, the setup installs Glassbar and ends' '[ $CODE = 0 ]' "$((($(date +%s%N) - T0) / 1000000)) ms; $(head -c 200 "$OUT/setup.txt" | tr '\n' ' ')"
c 'I2 its program, menu entry, icon and start at sign-in are there' '[ -x "$EXE" ] && grep -q "^Exec=$EXE$" "$ENTRY" && [ -s "$ICON" ] && grep -q "^Exec=$EXE --signin$" "$AUTOSTART"'
c 'I3 it runs: the installed copy, with its guard' 'until_true 10 runs && until_true 5 guarded' '=readlink "/proc/$(app_pid)/exe"'
c "I4 Plasma's panel goes out of sight" 'until_true 15 panel_away' '=panels'
until_true 25 '[ "$(saved ".pins | length")" = 2 ]'
c 'I5 the settings from Windows are kept; its pins are here for the apps that are, the others wait' '[ "$(saved .settings.webSearch)" = "https://duckduckgo.com/?q=%s" ] && [ "$(saved .settings.allDisplays)" = false ] && [ "$(saved "[.pins[].appId] | sort | join(\" \")")" = "org.kde.dolphin org.kde.kate" ] && [ "$(saved "[.windowsPins[].name] | join(\" \")")" = "Some Game" ]' "$(saved '{pins: [.pins[].appId], waiting: [.windowsPins[]?.name]} | tojson')"
OLD=$(app_pid)
APPIMAGE_EXTRACT_AND_RUN=1 setsid "$SETUP" < /dev/null >> "$OUT/setup.txt" 2>&1
CODE=$?
c 'I6 run again (an update, here without FUSE), it takes the place of the one that runs' '[ $CODE = 0 ] && ! kill -0 $OLD 2> /dev/null && until_true 10 runs && until_true 15 panel_away'

# ---------------------------------------------------------------- giving back, taking again
quit
c "R1 quitting gives Plasma's panel back, and its notifications their place" 'until_true 5 panel_back && [ ! -e "$HOME/.config/glassbar/plasma.json" ] && [ -z "$(notice_place)" ]' '=echo "$(panels) $(notice_place)"'
pause 1000
p keys meta
c "R2 and Plasma's launcher its key" 'until_true 5 "windows; kt \".[] | select(.popup)\""' '=k "map(select(.popup)) | tojson"'
shot plasma-launcher 600
p keys esc
pause 600
start_glassbar
c 'R3 started again, the panel is out of sight' panel_away "$(panels)"
APP=$(app_pid)
R=$(room)
c 'P1 auto-hide: maximized windows have the whole screen' '[ "$R" = "0 0 $W $H" ]' "$R (with the panel $ROOM)"
c 'P2 the dock is hidden' '! dock_shown'
shot hidden

# ---------------------------------------------------------------- the Meta key
p keys meta
c 'K1 the Meta key opens the launcher' 'until_true 3 launcher_open'
shot launcher 700
p type kcalc
c 'K2 ready to type' 'until_true 3 "state; [ \"\$(j .launcher.query)\" = kcalc ]"' '=j ".launcher.rows[0] | tojson"'
shot launcher-typed 300
p keys enter
c 'K3 Enter starts the app: its window comes to the front' 'until_true 15 "in_front org.kde.kcalc"' '=k "map(select(.active)) | tojson"'
state
c 'K4 and has its button on the dock' '[ "$(item KCalc .windows)" = 1 ]' "$(j '[.items[] | "\(.name) \(.windows)"] | join(", ")')"
p keys meta; until_true 3 launcher_open; pause 300
p keys meta
c 'K5 the Meta key puts the launcher away' 'until_true 3 "! launcher_open"'
p keys meta; until_true 3 launcher_open; pause 300
p keys esc
c 'K6 so does Esc, and the program that was in front has the keyboard again' 'until_true 3 "! launcher_open" && until_true 3 "in_front org.kde.kcalc"'
p keys meta+e
c 'K7 Meta with another key works as before: Meta+E opens the file manager' 'until_true 20 "open_window org.kde.dolphin" && ! launcher_open'
pause 1500
state
N=$(($(index KCalc) + 1))
c 'K8 Meta and a number goes to that app' '[ $N -gt 0 ] && ! in_front org.kde.kcalc && p keys "meta+$N" && until_true 4 "in_front org.kde.kcalc"' "Meta+$N; $(j '[.items[].name] | join(", ")')"

# ---------------------------------------------------------------- notifications without the panel
sleep 6 # (the first one is gone by now)
notify-send 'Glassbar test' 'A notification while the panel of Plasma is out of sight' 2>> "$OUT/stderr.txt"
c "N1 notifications show while Plasma's panel is out of sight" 'until_true 5 notice' '=k "map(select(.notice)) | tojson"'
c 'N2 in the corner of the screen, whole' "kt '.[] | select(.notice and .x > $W / 2 and .x + .w <= $W and .y > $H / 2 and .y + .h <= $H)'"
shot notification 500
p glide $((W / 2)) 700 $((W / 2)) $((H - 1))
shot notification-dock 900
p move 300 300

# ---------------------------------------------------------------- Plasma's shell restarted
c 'R13 what Plasma saves is where its panel belongs: started without Glassbar, it is there' 'until_true 12 "[ \"\$(saved_panels)\" = 0 ]"' '=saved_panels'
cp "$HOME/.config/plasma-org.kde.plasma.desktop-appletsrc" "$OUT/plasma-settings.txt"
kill $SHELL_PID; gone $SHELL_PID 10
start_plasma
c "R4 Plasma's shell started again: its panel goes out of sight again" 'until_true 20 "notifies && panel_away"' '=panels'
pause 1500
p keys meta
c 'R5 and the Meta key still opens the launcher' 'until_true 4 launcher_open'
windows
c "R6 not Plasma's own" "! kt '.[] | select(.popup)'"
p keys esc
notify-send 'Glassbar test' 'After a new start of the shell' 2>> "$OUT/stderr.txt"
c 'N3 notifications show after that too' 'until_true 5 notice' '=k "map(select(.notice)) | tojson"'
shot notification-again 500

# ---------------------------------------------------------------- the edge of the screen
p move 960 500
until_true 4 '! dock_shown'
p glide 960 700 960 $((H - 1))
c 'E1 the pointer at the bottom edge brings the dock' 'until_true 3 dock_shown'
shot dock 900
p glide 960 $((H - 1)) 960 500
c 'E2 it goes when the pointer leaves' 'until_true 4 "! dock_shown"'
AGAIN=0
for i in 1 2 3 4 5; do
  p move 960 $((H - 1)); until_true 3 dock_shown && AGAIN=$((AGAIN + 1))
  p move 960 500; until_true 4 '! dock_shown' || break
done
c 'E3 every time' '[ $AGAIN = 5 ]' "$AGAIN of 5"
p move 960 $((H - 1)); until_true 3 dock_shown
p keys meta; until_true 3 launcher_open; pause 400
p keys meta; until_true 3 '! launcher_open'; pause 1500
p move 965 $((H - 1)); pause 600
c 'E4 with the pointer resting there while the launcher came and went, the dock is still reached' 'dock_shown'
p move 960 500; until_true 4 '! dock_shown'
"$EXE" --standin Film --fullscreen > /dev/null 2>&1 &
FILM=$!
until_true 5 'windows; kt ".[] | select(.title == \"Film\" and .full and .active)"'
pause 800
p glide 960 700 960 $((H - 1)); pause 900
c 'E5 a full-screen window keeps the edge to itself' '! dock_shown'
p keys meta
c 'E6 the Meta key opens the launcher over it' 'until_true 3 launcher_open'
shot over-fullscreen 700
p keys esc; p move 960 500
kill $FILM

# ---------------------------------------------------------------- the glass
# A window of one colour behind the dock: the glass takes it on, live.
glass() { # name
  p move 700 $((H - 1)); until_true 3 dock_shown
  shot "$1" 1300
  p move 700 500
  until_true 4 '! dock_shown'
}
state
p move 700 $((H - 1)); until_true 3 dock_shown; pause 500; state
read -r VX VY <<< "$(place 'Item(0)')"
glass glass-before
"$EXE" --standin Colour --maximized > /dev/null 2>&1 &
COLOUR=$!
until_true 5 'windows; kt ".[] | select(.title == \"Colour\" and .active)"'
glass glass-colour
G1=$(colour glass-before $((VX - 24)) $((VY + 20)) 48 4); G2=$(colour glass-colour $((VX - 24)) $((VY + 20)) 48 4); BACK=$(colour glass-colour 200 400 48 48)
if grep -q 'live glass needs' "$LOG"; then
  skip 'L1 the glass takes on the colour of what is behind it' 'KWin leaves no window out of its pictures before Plasma 6.7'
else
  c 'L1 the glass takes on the colour of what is behind it' '[ -n "$G1" ] && [ "$G1" != "$G2" ]' "before $G1, over the window $G2, the window $BACK"
fi
kill $COLOUR
pause 500

# ---------------------------------------------------------------- windows and panels
state
p move 960 $((H - 1)); until_true 3 dock_shown; pause 400; state
p move $(place 'Launcher') , wait 150 , click left
c 'W1 a click on the launcher button opens the launcher' 'until_true 3 launcher_open'
p move 300 300 , wait 100 , click left
c 'W2 a click elsewhere closes it' 'until_true 3 "! launcher_open"'
p move 960 $((H - 1)); until_true 3 dock_shown; pause 400; state
p move $(place 'Control') , wait 150 , click left
c 'W3 the control center opens' 'until_true 3 "state; jt \".popup.control != null\""' '=j ".popup | tojson"'
shot control 900
p move 300 300 , wait 100 , click left
c 'W4 a click elsewhere closes it' 'until_true 3 "state; jt \".popup == null\""'
p move 960 $((H - 1)); until_true 3 dock_shown; pause 400; state
p move $(place "Item($(index KCalc))"); pause 1400; state
c "W5 the pointer on an app's button shows its window's picture" 'jt ".popup.previews | length == 1"' "$(j '.popup | tojson')"
shot preview 700
p click left; pause 700
in_front org.kde.kcalc || p click left
c 'W6 a click brings its window to the front' 'until_true 3 "in_front org.kde.kcalc"'
p click left
c 'W7 a second click minimizes it' 'until_true 3 "windows; kt \".[] | select(.app == \\\"org.kde.kcalc\\\" and .minimized)\""'
p click left
c 'W8 a third brings it back' 'until_true 3 "in_front org.kde.kcalc"'
p move $(place "Item($(index KCalc))") , wait 100 , click right; pause 600; state
ROW=$(j '.popup.menu | index("Close window") // -1')
c "W9 its menu closes the window" '[ "$ROW" -ge 0 ] && p move $(place "popup Menu($ROW)") , wait 150 , click left && until_true 5 "! open_window org.kde.kcalc"' "$(j '[.popup.menu[]?] | join(" / ")')"
p move 960 500

# ---------------------------------------------------------------- always shown
p move 960 $((H - 1)); until_true 3 dock_shown; pause 400; state
p move $(place 'Clock') , wait 100 , click right; pause 600; state
ROW=$(j '.popup.menu | index("Always show the dock") // -1')
p move $(place "popup Menu($ROW)") , wait 150 , click left , wait 400 , move 960 500
sleep 3
R=$(room)
c 'S1 Always show the dock: it stays, with its space free of windows' 'dock_shown && [ "${R##* }" -lt $H ] && [ "$(saved .settings.autoHide)" = false ]' "room $R"
shot always 500
"$EXE" --standin Big --maximized > /dev/null 2>&1 &
BIG=$!
until_true 5 'windows; kt ".[] | select(.title == \"Big\" and .active)"'
c 'S2 a maximized window in front gets the whole screen: the dock steps aside' 'until_true 4 "! dock_shown" && until_true 4 "windows; kt \".[] | select(.title == \\\"Big\\\" and .h == $H)\""' '=k "map(select(.title == \"Big\")) | tojson"'
kill $BIG
c 'S3 without it the dock is back' 'until_true 4 dock_shown'
state
p move $(place 'Clock') , wait 100 , click right; pause 600; state
ROW=$(j '.popup.menu | index("Always show the dock") // -1')
p move $(place "popup Menu($ROW)") , wait 150 , click left , wait 400 , move 960 500
c 'S4 auto-hide again: the space is given back' 'until_true 5 "! dock_shown" && [ "$(room)" = "0 0 $W $H" ]' '=room'

# ---------------------------------------------------------------- tray, sound, music
"$EXE" --standin Radio --listed > /dev/null 2>&1 &
RADIO=$!
c "T1 a program's icon in Plasma's tray is on the dock too" 'until_true 8 "state; jt \"[.tray[].tip] | index(\\\"Radio tray\\\") != null\""' '=j ".tray | tojson"'
p move 960 $((H - 1)); until_true 3 dock_shown; pause 400; state
TI=$(j '[.tray[] | select(.shown)] | map(.tip) | index("Radio tray") // -1')
p move $(place "Tray($TI)") , wait 100 , click left; pause 600
c 'T2 a click on it reaches the program' 'grep -q "tray activate" "$TMPDIR/glassbar-qa/standin-Radio.log"' "$(tr '\n' ';' < "$TMPDIR/glassbar-qa/standin-Radio.log")"
kill $RADIO
ffmpeg -v error -f lavfi -i 'sine=frequency=220:duration=120' -metadata title='Night Drive' -metadata artist='Glass Ensemble' "$TMPDIR/night-drive.flac" < /dev/null
mpv --no-video --no-terminal --loop --volume=60 "$TMPDIR/night-drive.flac" > "$OUT/mpv.log" 2>&1 &
MPV=$!
c 'M1 what plays shows on the dock' 'until_true 8 "state; jt \".playing.title == \\\"Night Drive\\\" and .playing.playing\""' '=j ".playing | tojson"'
state
volume() { pactl get-sink-volume Speakers | grep -o '[0-9]*%' | head -1; }
BEFORE=$(volume)
p move $(place 'Volume') , wait 200 , wheel -1; pause 700
AFTER=$(volume)
c "M2 the wheel over the speaker changes the system's volume" '[ "$BEFORE" = 50% ] && [ -n "$AFTER" ] && [ "$AFTER" != 50% ]' "$BEFORE, then $AFTER"
p click left; pause 900; state
c 'M3 the sound page lists the outputs and what plays' 'jt "(.popup.sound.outputs | length) == 2 and .popup.sound.default == \"Speakers\" and any(.popup.sound.apps[].name; test(\"mpv\"))"' "$(j '.popup.sound | tojson')"
shot sound 400
I=$(j '.popup.sound.outputs | index("Headphones") // 0')
p move $(place "popup Output($I)") , wait 100 , click left
c 'M4 a click on an output makes it the default' 'until_true 4 "[ \"\$(pactl get-default-sink)\" = Headphones ]"' '=pactl get-default-sink'
p move $(place 'MediaPlay') , wait 100 , click left; pause 800; state
c "M5 the dock's pause button pauses it" 'jt ".playing.playing == false"' "$(j '.playing | tojson')"
kill $MPV
c 'M6 when the player ends, its place on the dock goes' 'until_true 5 "state; jt \".playing == null\""'
p move 300 300 , wait 100 , click left; p move 960 500

# ---------------------------------------------------------------- small and quiet
until_true 5 '! dock_shown'
sleep 6
T0=$(cpu_ticks $APP); sleep 10; T1=$(cpu_ticks $APP)
MB=$(awk '/^Private_/ {n += $2} END {printf "%.1f", n / 1024}' "/proc/$APP/smaps_rollup")
c 'F1 hidden, it takes no processor time' '[ $((T1 - T0)) -le 1 ]' "$((T1 - T0)) ticks in 10 s"
c 'F2 and little memory' 'awk "BEGIN{exit !($MB < 40)}"' "$MB MB, $(rss_mb $APP) MB with its share of common libraries"

# ---------------------------------------------------------------- killed, crashed, removed
"$EXE" --signin; pause 500
c 'R7 a second start at sign-in ends quietly' '[ "$(app_pid)" = $APP ] && ! launcher_open'
"$EXE"; pause 700
c 'R8 a second start opens the launcher' 'launcher_open'
p keys esc
cp "$LOG" "$OUT/glassbar.log"
kill -9 $APP
c "R9 killed, the guard gives Plasma's panel back" 'until_true 6 panel_back && [ ! -e "$HOME/.config/glassbar/plasma.json" ]' '=panels'
shot killed 1500
start_glassbar
APP=$(app_pid)
c 'R10 started again, the panel is out of sight again' panel_away
sleep 61
kill -ABRT $APP
c 'R11 crashed after a minute, Glassbar comes back by itself, the panel still out of sight' 'gone $APP 5; until_true 10 "runs && [ \"\$(app_pid)\" != $APP ]" && sleep 6 && panel_away' '=echo "$(app_pid), was $APP"'
APP=$(app_pid)
kill -SEGV $APP
c "R12 crashed again at once, it stays away and Plasma's panel comes back" 'gone $APP 5; until_true 8 panel_back && ! runs' '=panels'
start_glassbar
# The end of a session, with the shell first: it saves its panel out of sight.
kill $SHELL_PID; gone $SHELL_PID 10
quit
c "R14 Plasma's shell ended before Glassbar: its panel is there at the next start" '[ "$(saved_panels)" = 0 ] && [ ! -e "$HOME/.config/glassbar/plasma.json" ]' '=saved_panels'
start_plasma
c 'R15 and in sight' 'until_true 10 panel_back' '=panels'
start_glassbar
"$EXE" --uninstall --quiet
c 'U1 uninstalling takes its program, entries, icon and cache away' '[ ! -e "$EXE" ] && [ ! -e "$ENTRY" ] && [ ! -e "$ICON" ] && [ ! -e "$AUTOSTART" ] && [ ! -e "$HOME/.cache/glassbar" ]'
c 'U2 ends it, and Plasma has its panel back, notifications beside it' '! runs && until_true 5 panel_back && [ -z "$(notice_place)" ]' '=echo "$(panels) $(notice_place)"'
notify-send 'Glassbar test' 'With the panel of Plasma again'
c 'N4 as before' "until_true 5 notice && kt '.[] | select(.notice and .x > $W / 2 and .x + .w <= $W and .y > $H / 2)'" '=k "map(select(.notice)) | tojson"'
shot notification-after 500
c 'U3 the settings stay, for another time' '[ "$(saved .settings.webSearch)" = "https://duckduckgo.com/?q=%s" ]'
pause 800
p keys meta
c "U4 the Meta key opens Plasma's launcher" 'until_true 5 "windows; kt \".[] | select(.popup)\""'
shot uninstalled 600
c 'X1 no fault was reported' '[ ! -s "$OUT/stderr.txt" ]' "$(head -c 300 "$OUT/stderr.txt" | tr '\n' ' ')"
finish "Desktop run in Plasma $(plasmashell --version 2> /dev/null | grep -o '[0-9.]*$')"

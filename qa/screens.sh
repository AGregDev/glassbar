#!/usr/bin/env bash
# Checks the installed Glassbar where the screens differ and change: two of them, one at 150 %,
# one that goes and comes back, in a Plasma of its own without a screen (nested.sh). Screenshots
# and results.txt go to shots/screens/. Exit code 0 = all pass.
#
#   qa/screens.sh path/to/Glassbar-Setup-<version>-x86_64.AppImage [path/to/poke] [out-dir]
#
# Needs Plasma 6.4 or later with kscreen-doctor, jq and dbus-run-session.
set -u
. "$(dirname "${BASH_SOURCE[0]}")/nested.sh"
SETUP=$(realpath "${1:-$root/dist/Glassbar-Setup.AppImage}")
POKE=$(realpath "${2:-$root/target/release/examples/poke}")
OUT=$(realpath -m "${3:-$root/shots/screens}")
[ -x "$SETUP" ] && [ -x "$POKE" ] || { echo "FAIL  build first: $SETUP, $POKE"; exit 1; }
nested "${BASH_SOURCE[0]}" "$SETUP" "$POKE" "$OUT"
installed
mkdir -p "$OUT"
rm -f "${OUT:?}"/*.png
: > "$OUT/stderr.txt"
W=1600 H=900

# The screens as KWin has them, in K: name, scale, place and size in logical pixels.
screens() { kwin 'workspace.screens.map(s => ({ name: s.name, scale: s.devicePixelRatio, x: s.geometry.x, y: s.geometry.y, w: s.geometry.width, h: s.geometry.height }))'; }
listed() { k 'map("\(.name) \(.w)x\(.h) at \(.x),\(.y), scale \(.scale)") | join("; ")'; }
# Changes a screen, as System Settings does, and gives everyone time to follow.
change() { # screen setting [value]
  KSCREEN_BACKEND_INPROCESS=1 timeout 20 kscreen-doctor "output.$1.$2${3:+.$3}" >> "$OUT/kscreen.log" 2>&1
  sleep 3
  screens
}
# The pointer moved down against the bottom edge of a screen (by its number), then off it again.
edge() { p glide $(k ".[$1] | \"\(.x + .w / 2 | floor) \(.y + .h - 250 | floor) \(.x + .w / 2 | floor) \(.y + .h - 1 | floor)\""); }
off() { p move $(k ".[$1] | \"\(.x + .w / 2 | floor) \(.y + 100 | floor)\""); }
# Where a button is on a screen's dock. The state has the first dock's, in pixels; every dock has
# the same buttons at the same distance from the middle of its screen and from its bottom.
at() { # screen button
  local x y
  read -r x y <<< "$(place "$2")"
  k ".[0].scale as \$s | .[$1] | \"\(.x + .w / 2 + ($x % 100000 - $W / 2) / \$s | floor) \(.y + .h - ($H - $y) / \$s | floor)\""
}
shown() { state; jt ".docks[$1].shown"; } # dock
docks() { state; jt ".bars == $1"; }      # how many
# The part of the plane the open launcher is in (each screen has its own, linux/wl.rs).
launcher_on() { j '[.places | to_entries[] | select(.key | startswith("launcher ")) | .value[0]] | (min / 100000 | floor)'; }

start_kwin $W $H --output-count 2
start_plasma
sleep 3
mkdir -p "$(dirname "$CONFIG")"
echo '{ "settings": { "allDisplays": true }, "imported": true, "system": "linux" }' > "$CONFIG"
setsid "$SETUP" < /dev/null > "$OUT/setup.txt" 2>&1
until_true 10 runs && until_true 20 panel_away
quit
start_glassbar

# ---------------------------------------------------------------- a dock on every screen
screens
A=$(k '.[0].name'); B=$(k '.[1].name')
c 'Z1 two screens, a dock on each' 'until_true 5 "docks 2"' '=listed'
change "$B" scale 1.5
c 'Z2 the second one set to 150 %: still two' 'kt ".[1].scale == 1.5" && docks 2' '=listed'
off 0
edge 1
c 'Z3 its bottom edge brings its dock, not the other' 'until_true 3 "shown 1" && ! shown 0' '=j ".docks | tojson"'
shot second-dock 900
p move $(at 1 'Control'); pause 900; state
c 'Z4 its buttons are where they are drawn' 'jt ".popup != null"' '=j ".popup | tojson"'
p move $(at 1 'Launcher') , wait 200 , click left
c 'Z5 its launcher button opens the launcher on that screen' 'until_true 3 launcher_open && [ "$(launcher_on)" = 1 ]' '=launcher_on'
shot second-launcher 800
p keys esc; pause 300
off 1; until_true 4 '! shown 1'
edge 0
c 'Z6 the first screen has its own' 'until_true 3 "shown 0" && ! shown 1' '=j ".docks | tojson"'
shot first-dock 900
p move $(at 0 'Launcher') , wait 200 , click left
c 'Z7 and the launcher opens there' 'until_true 3 launcher_open && [ "$(launcher_on)" = 0 ]' '=launcher_on'
p keys esc; pause 300
off 0

# ---------------------------------------------------------------- a screen goes and comes back
change "$A" disable
c 'Z8 the first screen gone, the other keeps its dock' 'until_true 5 "docks 1"' '=listed'
edge 0
c 'Z9 it comes at the edge' 'until_true 4 "shown 0"'
c "Z10 and Plasma's panel stays out of sight" 'until_true 12 panel_away' '=panels'
off 0
change "$A" enable
c 'Z11 back again, both have one' 'until_true 5 "docks 2"' '=listed'
FIRST=$(k "map(.name) | index(\"$A\")")
edge "$FIRST"
c 'Z12 at its edge as before' 'until_true 4 "shown 0 || shown 1"' '=j ".docks | tojson"'
c "Z13 Plasma's panel is still out of sight" 'until_true 12 panel_away' '=panels'
off "$FIRST"

# ---------------------------------------------------------------- the main screen only
quit
c "Z14 quitting gives Plasma's panel back" 'until_true 5 panel_back' '=panels'
jq '.settings.allDisplays = false' "$CONFIG" > "$TMPDIR/settings" && cat "$TMPDIR/settings" > "$CONFIG"
start_glassbar
c 'Z15 without a dock on every screen, one' 'docks 1' '=listed'
change "$B" disable
change "$A" scale 1.5
c 'Z16 one screen at 150 %: its dock comes at the edge' 'edge 0 && until_true 4 "shown 0"' '=listed'
shot dock-150 900
state
p move $(at 0 'Launcher') , wait 200 , click left
c 'Z17 and a click lands where it should' 'until_true 3 launcher_open' "at $(at 0 'Launcher')"
shot launcher-150 800
p keys esc; pause 300
off 0
change "$A" scale 1
edge 0
c 'Z18 back at 100 % too' 'until_true 4 "shown 0"' '=listed'
quit
cp "$LOG" "$OUT/glassbar.log"
c "Z19 and Plasma's panel is back" 'until_true 5 panel_back' '=panels'
c 'X1 no fault was reported' '[ ! -s "$OUT/stderr.txt" ]' "$(head -c 300 "$OUT/stderr.txt" | tr '\n' ' ')"
finish "Screens in Plasma $(plasmashell --version 2> /dev/null | grep -o '[0-9.]*$')"

#!/usr/bin/env bash
# Glassbar's automated QA run on Linux: the checks of qa\qa.ps1 under the same names, in a KWin
# of its own without a screen (nested.sh). Glassbar runs in QA mode (--qa: its own data folder,
# only made-up windows (--standin), tray icons, sound devices and networks, and nothing is
# launched), is told what to do (glassbar --qa --tell "click 1000"), and says in its log how it
# is; the R checks use a real pointer and real keys. Screenshots and results.txt go to
# shots/linux/. Exit code 0 = all pass.
#
#   qa/qa.sh [path/to/glassbar] [path/to/poke] [out-dir]
#
# Build both first: cargo build --release && cargo build --release --example poke
# Needs KWin 6.4 or later, jq and dbus-run-session.
set -u
. "$(dirname "${BASH_SOURCE[0]}")/nested.sh"
EXE=$(realpath "${1:-$root/target/release/glassbar}")
POKE=$(realpath "${2:-$root/target/release/examples/poke}")
OUT=$(realpath -m "${3:-$root/shots/linux}")
[ -x "$EXE" ] && [ -x "$POKE" ] || { echo "FAIL  build first: $EXE, $POKE"; exit 1; }
nested "${BASH_SOURCE[0]}" "$EXE" "$POKE" "$OUT"

QA="$TMPDIR/glassbar-qa"
LOG="$QA/qa.log"
JSON="$QA/glassbar.json"
mkdir -p "$OUT" "$QA"
rm -f "${OUT:?}"/*.png

# What a QA run must never touch: the real settings, the start at sign-in, the menu entry, the
# installed program, its cache, and the keys and panel of Plasma it would have borrowed.
fingerprint() {
  local f
  for f in "$HOME/.config/glassbar" "$HOME/.config/autostart/glassbar.desktop" "$HOME/.local/share/applications/glassbar.desktop" "$HOME/.local/share/icons/hicolor/256x256/apps/glassbar.png" "$HOME/.local/bin/glassbar" "$HOME/.cache/glassbar"; do
    if [ -e "$f" ]; then echo -n "$(basename "$(dirname "$f")")/$(basename "$f")=there "; else echo -n "$(basename "$(dirname "$f")")/$(basename "$f")=none "; fi
  done
  echo "keys=$(dbus-send --session --print-reply --dest=org.kde.kglobalaccel /kglobalaccel org.kde.KGlobalAccel.allComponents 2> /dev/null | grep -c glassbar)"
}

# Tells Glassbar something, and gives it time (WAIT ms).
tell() { "$EXE" --qa --tell "$*"; pause "${WAIT:-300}"; }
click() { tell "click $1 ${2:-0}"; } # spot [0 left, 1 middle, 2 right, 3 shift, 5 ctrl+shift]
popup() { tell "popup $1 $2"; }

# How Glassbar is now, as JSON in S.
S='{}'
state() {
  local n
  n=$(grep -c ' state {' "$LOG")
  "$EXE" --qa --tell state
  until_true 3 '[ "$(grep -c " state {" "$LOG")" -gt '"$n"' ]'
  S=$(grep ' state {' "$LOG" | tail -1 | sed 's/^ *[0-9]* state //')
}
j() { jq -r "$1" <<< "$S"; }
jt() { jq -e "$1" <<< "$S" > /dev/null; }
saved() { jq -r "$1" "$JSON" 2> /dev/null; }
item() { jq -r --arg n "$1" "[.items[] | select(.name == \$n)][0] | $2" <<< "$S"; } # name field
index() { jq -r --arg n "$1" '[.items[].name] | index($n) // -1' <<< "$S"; }
place() { jq -r --arg k "$1" '.places[$k] | "\(.[0]) \(.[1])"' <<< "$S"; }

# Log lines written since the last mark.
mark() { MARK=$(wc -l < "$LOG"); }
since() { tail -n +$((MARK + 1)) "$LOG"; }
logged() { since | grep -Eq "$1"; }

declare -A PID
standin() { # name [arguments]
  local name=$1
  shift
  "$EXE" --standin "$name" "$@" > /dev/null 2>&1 &
  PID[$name]=$!
  pause 500
}
told() { grep -q "$2" "$QA/standin-$1.log" 2> /dev/null; } # stand-in line

start_qa() {
  rm -f "$LOG"
  "$EXE" --qa >> "$OUT/stderr.txt" 2>&1 &
  APP=$!
  until_true 6 'grep -q "first frame" "$LOG" 2> /dev/null'
}

# ---------------------------------------------------------------- start
: > "$OUT/stderr.txt"
start_kwin 1600 900
BEFORE=$(fingerprint)
export GLASSBAR_WALLPAPER="${GLASSBAR_WALLPAPER:-$(ls /usr/share/wallpapers/*/contents/images/*.{png,jpg,webp} 2> /dev/null | head -1)}"
start_qa
MS=$(grep -o 'first frame [0-9]* ms' "$LOG" | grep -o '[0-9]*' | head -1)
c 'S1 starts, first frame under 1 s' '[ "${MS:-99999}" -lt 1000 ]' "${MS:-?} ms"
pause 800
state
c 'S2 the dock is up' 'jt ".docks[0].shown"'
until_true 20 'grep -q "start menu: [0-9]* apps" "$LOG"'
APPS=$(grep -o 'start menu: [0-9]* apps' "$LOG" | tail -1 | grep -o '[0-9]*')
c 'S3 the installed apps are read' '[ "${APPS:-0}" -gt 0 ]' "${APPS:-0} apps"

# ---------------------------------------------------------------- dock
standin Notes --tray
standin Mail --aumid Glassbar.QA.Mail
state
c 'D1 open windows get buttons' '[ "$(index Notes)" -ge 0 ] && [ "$(index Mail)" -ge 0 ]' "$(j '[.items[].name] | join(", ")')"
standin 'Notes 2'
state
c 'D2 windows of one program share a button; an app ID keeps its own' '[ "$(item Notes .windows)" = 2 ] && [ "$(item Mail .windows)" = 1 ] && [ "$(index "Notes 2")" = -1 ]' "Notes $(item Notes .windows), Mail $(item Mail .windows)"
shot dock 600

NI=$(index Notes)
mark; WAIT=700 click "$NI"
state
FIRST=$(since | grep -o 'action activate Notes [0-9]' | tail -1)
c 'D4 a click brings the window forward' 'logged "action activate Notes" && [ "$(item Notes .active)" = true ]' "$FIRST"
mark; WAIT=700 click "$NI"
NEXT=$(since | grep -o 'action activate Notes [0-9]' | tail -1)
c 'D5 a click on the window in front goes to its next window' '[ -n "$NEXT" ] && [ "$FIRST" != "$NEXT" ]' "$FIRST, then $NEXT"
MI=$(index Mail)
WAIT=700 click "$MI"
mark; WAIT=700 click "$MI"
c 'D6 a click on a single window in front minimizes it' 'logged "action minimize Mail" && told Mail suspended'
kill -USR1 "${PID[Mail]}"; pause 700
state
c 'D7 a window asking for attention flashes its button' '[ "$(item Mail .flashing)" = true ]'
shot dock-attention 200
mark; WAIT=700 tell "winnum $((MI + 1))"
state
c 'D8 Meta+number opens that button' 'logged "action activate Mail" && [ "$(item Mail .flashing)" = false ]'
mark; click "$MI" 1
c 'D9 middle click opens a new window' 'logged "action launch"'
mark; click "$MI" 5
c 'D10 no click starts a program as root' 'logged "action launch" && ! logged "admin"'
state
mark; click 1009
c 'D11 the Sofa button opens Sofa' 'jt ".sofa.shown" && logged "action launch.*sofa"'

# The pointer's weight on the glass: the dock's top edge swells up under the pointer; moving on,
# the swell lags behind (a spring) and settles under it; pressing pushes it in; it goes when the
# pointer leaves.
WAIT=900 tell 'hover 0'; state; W0=$(j .weight)
c 'D12 the glass swells under the pointer' 'jt ".weight.on == 1 and .weight.swell > 4 and .weight.room > .weight.swell"' "$(j '.weight | tojson')"
shot dock-swell 0
X0=$(j .weight.x)
WAIT=70 tell 'hover 1'; state; X1=$(j .weight.x)
pause 900; state; X2=$(j .weight.x)
c 'D13 moving on, the swell lags behind like liquid' '[ "$X1" != "$X2" ] && jq -ne "$X1 > $X0 and $X1 < $X2 - 10" > /dev/null' "from $X0 px: $X1 px after 70 ms, then $X2 px"
c 'D14 and settles under the pointer' 'jq -ne "$X2 > $X0 + 40 and ($(j .weight.swell) - $(jq .swell <<< "$W0") | fabs) <= 1" > /dev/null' "$(j '.weight | tojson')"
WAIT=900 tell 'point 1'; state
c 'D15 pressing pushes the glass in' 'jt ".weight.swell < 0"' "$(j '.weight | tojson')"
WAIT=100 tell 'point 0'
WAIT=900 tell 'hover 9999'; state
c 'D16 it goes when the pointer leaves' 'jt ".weight.on == 0 and .weight.swell == 0"' "$(j '.weight | tojson')"

# Previews: hover, then close one window from its preview.
NI=$(index Notes)
WAIT=1200 tell "hover $NI"; state
c "P-1 hovering shows each window's preview" 'jt "(.popup.previews | length) == 2"' "$(j '.popup.previews | join(", ")')"
shot previews 300
AT=$(j '.popup.previews | index("Notes 2")')
WAIT=900 popup "$AT" 1; state
c "P-2 a preview's close button closes that window" 'told "Notes 2" close && [ "$(item Notes .windows)" = 1 ]'
tell 'hover 9999'

# Menu, pinning, reordering.
state; click "$(index Notes)" 2; state
TEXTS=$(j '[.menu[].text] | join(" / ")')
c "M1 a button's menu: new window, pin, close" '[[ "$TEXTS" == *"Notes"*"Pin to dock"*"Close window"* ]]' "$TEXTS"
c "M5 menus are Glassbar's own glass" 'jt "(.popup.menu | length) >= 3"'
shot menu
tell 'cmd 2'; state
c 'M2 pinning saves the pin' '[ "$(item Notes .pinned)" = true ] && [ "$(saved ".pins | length")" = 1 ]'
click "$(index Mail)" 2; tell 'cmd 2'; state
c 'M3 pinned buttons come first, in pin order' '[ "$(j "[.items[0:2][].name] | join(\",\")")" = Notes,Mail ] && [ "$(item Mail .pinned)" = true ]'
tell 'drag 0 1'; state
c 'M4 dragging reorders pins, and the order is saved' '[ "$(j ".items[0].name")" = Mail ] && [ "$(saved ".pins[0].name")" = Mail ]' "$(saved '[.pins[].name] | join(", ")')"

# ---------------------------------------------------------------- tray
until_true 5 'state; jt "[.tray[].tip] | index(\"Notes tray\") != null"'
c "T1 a program's tray icon appears on the dock" 'jt "[.tray[].tip] | index(\"Notes tray\") != null"' "$(j '.tray | tojson')"
TI=$(j '[.tray[] | select(.shown)] | map(.tip) | index("Notes tray") // -1')
if [ "$TI" -ge 0 ]; then
  WAIT=700 click $((2000 + TI))
  c 'T2 clicking a tray icon tells its program' 'told Notes "tray activate"' "$(tail -3 "$QA/standin-Notes.log" | tr '\n' ';')"
  WAIT=900 click $((2000 + TI)) 2; state
  TEXTS=$(j '[.popup.menu[]?] | join(" / ")')
  c "T4 its right click shows the program's own menu, as our glass" '[[ "$TEXTS" == *"Open"*"Muted"*"More"* ]]' "$TEXTS"
  shot tray-menu
  p keys down , wait 80 , keys enter; pause 500; state
  c 'T5 a row tells the program' 'told Notes "menu clicked 1" && jt ".popup == null"' "$(tail -3 "$QA/standin-Notes.log" | tr '\n' ';')"
else
  WAIT=500 click 1002; state
  c 'T3 hidden tray icons are behind the arrow' 'jt ".popup.overflow >= 1"'
  shot overflow
  click 1002
fi

# ---------------------------------------------------------------- status and system buttons
WAIT=600 click 1010; state
c 'B1 the quick settings button opens the control center' 'jt ".popup.control.network == \"Home\" and (.popup.control.tiles | length) >= 8"' "tiles $(j '.popup.control.tiles | tojson')"
shot control
WAIT=400 click 1010
WAIT=600 click 1003; state
c 'B7 the network icon opens the network page' 'jt ".popup.network != null and .pageSpot == 1003"'
WAIT=600 click 1004; state
c 'B8 from the network page, one click on the speaker turns to the sound page' 'jt ".popup.sound != null and .pageSpot == 1004"'
WAIT=600 click 1010; state
c 'B9 the quick settings button turns it to the quick settings, no Back needed' 'jt ".popup.control != null and .pageSpot == 1010"'
WAIT=400 click 1010; state
c 'B10 a second click on the same button closes it' 'jt ".popup == null"'
WAIT=600 click 1010
mark; WAIT=400 popup 1 3; state
c 'C4 the Bluetooth tile switches the radio' 'logged "action radio Bluetooth on" && jt ".popup.control.bluetooth"'
mark; popup 25 4; state
c 'C5 the volume slider sets the volume' 'logged "action set-volume 25" && jt ".popup.control.volume == 25"'
mark; popup 1040 4
c 'C6 the brightness slider sets the brightness' 'logged "action brightness 40"'
mark; popup 2 3; state
c 'C7 mute' 'logged "action mute" && jt ".popup.control.muted"'
popup 2 3; state
c 'C7 a second click unmutes' 'jt ".popup.control.muted == false and .popup.control.volume == 25"'
mark; popup 8 3; state
c 'C8 play and pause what is playing' 'logged "action media toggle" && jt ".playing.playing == false"'
WAIT=500 click 1004; state
c 'C13 the speaker opens the sound panel' 'jt "(.popup.sound.outputs | length) == 3 and .popup.sound.default == \"Speakers\" and (.popup.sound.apps | length) == 3"' "$(j '.popup.sound | tojson')"
shot sound
mark; popup 1 6; state
c 'C14 picking an output makes it the default' 'logged "action output Headphones" && jt ".popup.sound.default == \"Headphones\""'
mark; popup 17030 4; state
c "C15 an app's slider sets its volume" 'logged "action app-volume Music 30" && jt ".popup.sound.apps[1].volume == 30"'
mark; popup 1 7; state
c "C16 an app's mute button" 'logged "action app-mute Music on" && jt ".popup.sound.apps[1].muted"'
c 'C17 the sound panel stands alone: no back arrow' 'jt ".popup.sound != null and .popupBack == false"'
mark; popup 60 4; state
c 'C24 the sound panel has the volume slider too' 'logged "action set-volume 60" && jt ".popup.sound.volume == 60"'
WAIT=500 click 1003; state
c 'N1 the network icon opens the network panel: wired and Wi-Fi, no back arrow' 'jt ".popupBack == false and (.popup.network.wired | length) == 1 and (.popup.network.wlans | length) == 4 and .popup.network.wlans[0].connected"' "$(j '.popup.network | tojson')"
shot network
mark; popup 0 10; state
c 'N2 the wired switch turns the adapter off' 'logged "action wired Ethernet off" && jt ".popup.network.wired[0].enabled == false"'
popup 0 10
mark; WAIT=400 popup 1 11; state
c 'N3 a saved Wi-Fi network is joined from the page' 'logged "action wifi-join Studio" && jt ".popup.network.wlans[1].connected"'
mark; popup 23 3
c "N4 the page's Wi-Fi switch turns the radio" 'logged "action radio Wifi off"'
popup 23 3
WAIT=500 click 1010; state
c "C23 the control center's Wi-Fi and Bluetooth tiles are plain switches" 'jt ".popup.control != null and ([.popup.control.tiles[] | select(. == 6 or . == 12 or . == 13)] | length) == 0"'
WAIT=400 tell 'cmd 30'; state
c 'O1 Dock settings opens the dock page' 'jt ".popup.dock.switches == 4 and .popup.dock.engines == 4"' "$(j '.popup | tojson')"
shot dock-settings
WAIT=400 popup 0 12; state
c 'O2 Always show the dock is a switch on the page, saved' '[ "$(saved .settings.autoHide)" = false ] && jt ".popup.dock != null"'
WAIT=400 popup 0 12
popup 2 13
c 'O3 the web search engine is picked on the page' '[ "$(saved .settings.autoHide)" = true ] && [[ "$(saved .settings.webSearch)" == *duckduckgo* ]]'
popup 0 13
popup 3 12; state
c 'O4 Show over full-screen windows is a switch on the page, saved' '[ "$(saved .settings.overFullScreen)" = true ] && jt ".popup.dock != null"'
popup 3 12
popup 14 3
popup 5 3; state
c 'C19 power opens a page of five' 'jt ".popup.power.back and .popup.power.rows == 5"'
shot power
mark; popup 2 8; state
c 'C20 a power row does it and everything goes away' 'logged "action power Sleep" && jt ".popup == null"'
WAIT=400 click 1010; WAIT=400 click 1010; state
c 'C9 a second click closes the control center' 'jt ".popup == null"'
WAIT=400 click 1010; WAIT=400 tell win; state
c 'C18 Meta with the control center open closes it, without opening the search' 'jt ".popup == null and .launcher.open == false"'

# ---------------------------------------------------------------- controller
tell 'pad 1'; state; P1=$(j .pad)
c 'G1 the PS button puts a focus ring on the dock' '[ "$P1" != null ]' "$P1"
shot dock-controller 200
tell 'pad 16'; state
c 'G2 the d-pad moves the ring' '[ "$(j .pad)" != null ] && [ "$(j .pad)" != "$P1" ]' "$P1, then $(j .pad)"
for _ in 1 2 3 4 5 6 7 8; do [ "$(j .pad)" -ge 1000 ] || break; WAIT=150 tell 'pad 16'; state; done
mark; WAIT=400 tell 'pad 2'; state
c 'G3 cross presses the app the ring is on and the ring goes' 'logged "click Item\([0-9]+\) Left" && jt ".pad == null"'
tell 'pad 1'; tell 'pad 4'; state
c 'G4 circle puts the dock away' 'jt ".pad == null"'
WAIT=400 tell 'pad 128'; tell 'pad 64'; state; SEL=$(j .launcher.sel)
tell 'pad 4'; state
c 'G5 options opens the launcher, the d-pad moves in it, circle closes it' '[ "$SEL" = 1 ] && jt ".launcher.open == false"' "row $SEL"

WAIT=600 click 1006; state
c 'B2 the clock opens the calendar' 'jt ".popup.calendar.title == \"December 2026\""' "$(j .popup.calendar.title)"
c 'C11 the calendar has no link to notifications (only Plasma can show its own)' 'jt "[.places | keys[] | select(. == \"popup Tile(10)\")] | length == 0"'
shot calendar
popup 2 5; state
c 'C10 the calendar moves to the next month' 'jt ".popup.calendar.month == 1 and .popup.calendar.title == \"January 2027\""' "$(j .popup.calendar.title)"
WAIT=400 click 1006
mark; click 1008
c "C12 the dock's play button plays and pauses" 'logged "action media toggle"'
mark; tell 'wheel 1004 120'
c 'B3 the wheel over volume changes it' 'logged "action volume \+"'
state
c 'B4 the dock has a launcher button, leftmost' 'jt ".spots[0] == 1000"' "$(j '.spots | tojson')"
WAIT=600 click 1000; state; OPEN=$(j .launcher.open)
WAIT=400 click 1000; state
c 'B11 a click on it opens the launcher, a second click closes it' '[ "$OPEN" = true ] && jt ".launcher.open == false"'
click 1000 2; state
c "B12 a right click on it shows the dock's menu" 'jt "[.popup.menu[]?] | index(\"Dock settings\") != null"' "$(j '[.popup.menu[]?] | join(" / ")')"
tell 'key 27'
mark; tell desktop
c 'B6 show desktop' 'logged "action keys Desktop"'

# A maximized window in front: the always-shown dock steps aside, and comes back once it is not.
standin Big --maximized; pause 600; state
c 'B13 a maximized window in front hides the dock' 'jt ".docks[0].maxed and (.docks[0].shown | not)"' "$(j '.docks | tojson')"
kill "${PID[Big]}"; pause 900; state
c 'B14 without it the dock is back' 'jt "(.docks[0].maxed | not) and .docks[0].shown"' "$(j '.docks | tojson')"

# ---------------------------------------------------------------- launcher
WAIT=600 tell win; state
c 'L1 Meta opens the launcher with every app' 'jt ".launcher.open and (.launcher.sections | index(\"All apps\")) != null and (.launcher.rows | length) > 0"' "$(j '.launcher.sections | tojson')"
shot launcher
p type kcal; pause 500; state
c 'L2 the search box has the keyboard' '[ "$(j .launcher.query)" = kcal ]' "$(j .launcher.query)"
c 'L3 typing finds an app' 'jt ".launcher.rows[0].name == \"KCalc\" and .launcher.rows[0].kind == \"App\""' "$(j '.launcher.rows[0] | tojson')"
shot launcher-search
mark; p keys enter; pause 500; state
c 'L4 Enter opens the top result and closes the launcher' 'logged "launcher run KCalc" && logged "action launch" && jt ".launcher.open == false"'
WAIT=500 tell win; state
c 'L5 apps opened lately come first' 'jt "(.launcher.sections | index(\"Recent\")) != null and .launcher.rows[0].name == \"KCalc\""'
p type bluetooth; pause 500; state
c 'L6 Settings pages are found' 'jt "[.launcher.rows[] | select(.kind == \"Settings\")] | length > 0"' "$(j '.launcher.rows[0] | tojson')"
p keys backspace , keys backspace; pause 300; state
c 'L7 Backspace edits the search' '[ "$(j .launcher.query)" = bluetoo ]'
WAIT=400 tell win; WAIT=400 tell win
tell 'type 2+3*4'; state
c 'L8 sums are worked out' 'jt ".launcher.rows[0].kind == \"Copy result\" and (.launcher.rows[0].name | contains(\"14\"))"' "$(j '.launcher.rows[0] | tojson')"
mark; p keys enter; pause 400
c 'L9 Enter copies the result' 'logged "action copy 14"'
WAIT=400 tell win
tell 'type zqxv report'; state
c 'L10 search can go on in the file search and the web' 'jt "[.launcher.rows[].kind] | (index(\"Files\") != null) and (index(\"Web\") != null)"' "$(j '[.launcher.rows[].kind] | join(", ")')"
WAIT=400 tell win; WAIT=400 tell win
tell 'type kate'; tell 'row 0 1'; state
TEXTS=$(j '[.menu[].text] | join(" / ")')
c "L11 an app's menu offers pinning, not starting it as root" '[[ "$TEXTS" == *"Pin to dock"* && "$TEXTS" != *dministrator* ]]' "$TEXTS"
tell 'cmd 2'
p keys esc; pause 400; state
c 'L12 Esc closes the launcher; the pinned app is on the dock' 'jt ".launcher.open == false and ([.items[] | select(.pinned and .name == \"Kate\")] | length) == 1"'

# ---------------------------------------------------------------- a real pointer
state
p move 10 10 , wait 200 , glide 10 10 $(place 'Item(0)'); pause 900; state
c 'R1 the pointer resting on a button shows what it is' 'jt ".popup != null and .weight.on == 1"' "$(j '.popup | tojson')"
shot pointer-label 0
state; NI=$(index Notes)
p move $(place "Item($NI)"); pause 1300; state
c 'R2 on a button with a window, its preview' 'jt ".popup.previews | length == 1"' "$(j '.popup | tojson')"
FROM=$(place "Item($NI)"); TO=$(place 'popup Window(0)')
p glide $FROM $TO; pause 600; state
c 'R3 the pointer can go up into the preview' 'jt ".popup.previews | length == 1"'
mark; p click left; pause 700; state
c 'R4 a click on it brings the window forward' 'logged "action activate Notes" && [ "$(item Notes .active)" = true ]'
p glide $TO 200 200; pause 600; state
c 'R5 the pointer gone, so are preview and swell' 'jt ".popup == null and .weight.on == 0"' "$(j '.weight | tojson')"
p move $(place "Item($NI)") , wait 100 , click right; pause 500; state
ROW=$(j '.popup.menu | index("Unpin from dock") // -1')
c 'R6 a right click shows the menu' '[ "$ROW" -ge 0 ]' "$(j '[.popup.menu[]?] | join(" / ")')"
p move $(place "popup Menu($ROW)") , wait 150; shot pointer-menu 100
p click left; pause 400; state
c 'R7 a click on a row does it' '[ "$(item Notes .pinned)" = false ]'
mark; p move $(place Volume) , wait 150 , wheel -1; pause 400
c 'R8 the wheel over the speaker turns the volume up' 'logged "action volume \+"'
p click left; pause 600; state
FROM=$(place 'popup Slider(0)')
mark; p move $FROM , press left , wait 60 , move $((${FROM% *} + 60)) "${FROM#* }" , wait 120; pause 200
c 'R9 a slider follows the pointer while it is held' 'logged "action set-volume"' "$(since | grep -o 'set-volume [0-9]*' | tail -1)"
p release left , move $(place Volume) , wait 100 , click left; pause 400; state
c 'R10 a second click closes the panel' 'jt ".popup == null"'
A=$(j '.items[0].name'); B=$(j '.items[1].name')
p move $(place 'Item(0)') , press left , wait 60 , glide $(place 'Item(0)') $(place 'Item(1)') , wait 100; shot pointer-drag 50
p release left; pause 400; state
c 'R11 a button dragged over the next takes its place' '[ "$(j ".items[1].name")" = "$A" ] && [ "$(saved ".pins[0].name")" = "$B" ]' "$A, $B; now $(saved '[.pins[].name] | join(", ")')"
mark; p move $(place "Item($(index Mail))") , down shift , wait 60 , click left , wait 60 , up shift; pause 400
c 'R12 Shift+click opens a new window' 'logged "action launch"' "$(since | grep action | head -2 | tr '\n' ';')"
mark; p touch $(place Launcher); pause 700; state
c 'R13 a finger works as a click does' 'jt ".launcher.open"'
[ "$(j .launcher.open)" = true ] && WAIT=400 tell win
p move 10 10

# ---------------------------------------------------------------- settings
mark; click 1001 2; state
c "M6 a right click on the dock's free space shows only its menu" 'jt "(.menu | length) >= 3" && ! logged "action keys"' "$(j '.menu | length') rows"
click 1006 2; state
TEXTS=$(j '[.menu[].text] | join(" / ")')
c "C1 the dock's menu: System Monitor, Dock settings, Quit" '[[ "$TEXTS" == *"System Monitor"* && "$TEXTS" == *"Dock settings"* && "$TEXTS" == *"Quit Glassbar"* ]]' "$TEXTS"
c "C21 the dock's menu: Always show the dock" '[[ "$TEXTS" == *"Always show the dock"* ]]'
shot menu-dock
WAIT=400 tell 'cmd 30'; state
c 'C22 Dock settings opens the dock page' 'jt ".popup.dock != null"'
click 1006; click 1006
click 1006 2; tell 'cmd 22'
click 1006 2; tell 'cmd 26'
c 'C2 settings are saved' '[ "$(saved .settings.autoHide)" = false ] && [[ "$(saved .settings.webSearch)" == *google* ]]'
click 1006 2; tell 'cmd 22'
c 'C3 a setting turns back on' '[ "$(saved .settings.autoHide)" = true ]'

# ---------------------------------------------------------------- closing windows
state; click "$(index Mail)" 2; WAIT=900 tell 'cmd 3'; state
c 'W1 Close window closes it; the pin stays' 'told Mail close && [ "$(item Mail .windows)" = 0 ] && [ "$(item Mail .pinned)" = true ]'
click "$(index Mail)" 2; tell 'cmd 2'; state
c 'W2 unpinning a closed app removes its button' '[ "$(index Mail)" = -1 ]'
c 'D3 buttons have icons' 'jt "[.items[] | select(.icon | not)] | length == 0"' "$(j '[.items[] | "\(.name) \(.icon)"] | join(", ")')"

# ---------------------------------------------------------------- performance
sleep 6
T0=$(cpu_ticks $APP); sleep 5; T1=$(cpu_ticks $APP)
IDLE=$(awk "BEGIN{printf \"%.2f\", ($T1 - $T0) / $(getconf CLK_TCK) / 5 * 100 / $(nproc)}")
MB=$(awk '/^Private_/ {n += $2} END {printf "%.1f", n / 1024}' "/proc/$APP/smaps_rollup")
c 'F1 private memory under 60 MB' 'awk "BEGIN{exit !($MB < 60)}"' "$MB MB, $(rss_mb $APP) MB with its share of common libraries"
c 'F2 idle CPU under 0.5 %' 'awk "BEGIN{exit !($IDLE < 0.5)}"' "$IDLE %"
THREADS=$(cat /proc/$APP/task/*/comm | sort | uniq -c | awk '{printf "%s%s", (NR > 1 ? ", " : ""), $2 ($1 > 1 ? " x" $1 : "")}')
c 'F3 threads' '[ "$(ls /proc/$APP/task | wc -l)" -le 14 ]' "$(ls /proc/$APP/task | wc -l): $THREADS"

# ---------------------------------------------------------------- quitting
click 1006 2; WAIT=0 tell 'cmd 29'
c 'Q1 Quit closes Glassbar' 'gone $APP 3'
cp "$LOG" "$OUT/qa.log"
CLEAN=0
for _ in 1 2 3 4 5 6 7 8 9 10; do
  start_qa; pause 400; kill -TERM $APP
  if gone $APP 3; then wait $APP && CLEAN=$((CLEAN + 1)); else kill -9 $APP; fi
done
c 'Q2 starts and quits cleanly ten times' '[ "$CLEAN" = 10 ]' "$CLEAN of 10"
AFTER=$(fingerprint)
c 'X1 nothing outside the QA folder changed' '[ "$BEFORE" = "$AFTER" ]' "$([ "$BEFORE" = "$AFTER" ] || echo "before $BEFORE, after $AFTER")"
c 'X2 no fault was reported' '[ ! -s "$OUT/stderr.txt" ]' "$(head -c 300 "$OUT/stderr.txt" | tr '\n' ' ')"
finish "QA run in KWin $(kwin_wayland --version 2> /dev/null | grep -o '[0-9.]*$')"

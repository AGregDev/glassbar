#!/usr/bin/env bash
# (A first look, not a check.)
set -u
. "$(dirname "$0")/nested.sh"
EXE=$(realpath dist/glassbar); POKE=$(realpath dist/poke); SETUP=$(realpath dist/Glassbar-Setup-*.AppImage)
export EXE POKE SETUP
nested "$0" "$@"
OUT=$PWD/shots/smoke; mkdir -p "$OUT"; export OUT
exec 2>&1
start_kwin 1600 900
q() { timeout 8 qdbus6 "$@" 2>&1; }
ev() { q org.kde.plasmashell /PlasmaShell org.kde.PlasmaShell.evaluateScript "$1"; echo; }
panels() { ev 'panels().forEach(p => print(p.id + ":" + p.screen + ":" + p.location + " "))'; }
echo "== QA mode"
rm -rf "$TMPDIR/glassbar-qa"
RUST_BACKTRACE=1 "$EXE" --qa > "$OUT/qa-out.txt" 2>&1 & D=$!
sleep 3
for n in Notes Browser Mail; do "$EXE" --standin $n > "$OUT/standin-$n.txt" 2>&1 & done
"$EXE" --standin Chat --tray > "$OUT/standin-Chat.txt" 2>&1 &
sleep 3
kill -0 $D && echo "QA dock runs" || echo "QA dock died"
shot q1-dock
"$EXE" --qa --tell "state"; sleep .4
"$EXE" --qa --tell "click 1000"; shot q2-launcher 900
"$EXE" --qa --tell "type kon"; shot q3-search 600
"$EXE" --qa --tell "key 27"; "$EXE" --qa --tell "key 27"; sleep .4
for s in 1010:control 1003:network 1004:sound 1006:clock 1002:chevron; do "$EXE" --qa --tell "click ${s%%:*}"; shot q4-${s##*:} 700; "$EXE" --qa --tell "click ${s%%:*}"; sleep .4; done
"$EXE" --qa --tell "hover 1"; shot q5-hover 1200
"$EXE" --qa --tell "click 0 2"; shot q6-menu 600
"$EXE" --qa --tell "state"; sleep .3
grep -E '^(Name|State|VmRSS|Threads)' /proc/$D/status; rss_mb $D; echo " MB PSS"; ls /proc/$D/task | while read t; do cat /proc/$D/task/$t/comm; done | sort | uniq -c
"$EXE" --qa --tell quit; gone $D 6 && echo "quit" || { echo "did not quit"; kill -9 $D; }
cp -r "$TMPDIR/glassbar-qa" "$OUT/glassbar-qa"
pkill -f -- --standin
echo "== Plasma"
kded6 > "$OUT/kded.log" 2>&1 &
plasmashell > "$OUT/shell.log" 2>&1 &
until_true 40 'ev "print(panels().length)" | grep -q "^[1-9]"'; sleep 6; panels
shot p0-plasma
mkdir -p "$HOME/.config/glassbar"
echo '{"settings":{"autoHide":true,"allDisplays":true,"overFullScreen":true,"launchAtLogin":true,"webSearch":""},"pins":[{"name":"File Explorer","appId":"Microsoft.Windows.Explorer"},{"name":"Steam","appId":"Valve.Steam","exe":"c:\\steam\\steam.exe"},{"name":"Kate","appId":"x"}],"recent":["Microsoft.Windows.Explorer"],"imported":true}' > "$HOME/.config/glassbar/glassbar.json"
s=$(date +%s%N); setsid "$SETUP" < /dev/null > "$OUT/setup.txt" 2>&1; echo "setup: $? after $(( ($(date +%s%N) - s) / 1000000 )) ms"; cat "$OUT/setup.txt"
sleep 5; pgrep -a glassbar; panels
cat "$HOME/.config/glassbar/glassbar.json"; ls -la "$HOME/.local/bin" "$HOME/.config/autostart" "$HOME/.local/share/applications"
shot p1-installed
"$HOME/.local/bin/glassbar" --tell quit; sleep 2; pgrep -a glassbar; panels
RUST_BACKTRACE=1 "$HOME/.local/bin/glassbar" --log > "$OUT/real-out.txt" 2>&1 & D=$!
sleep 5; panels
shot p2-hidden
p glide 800 500 800 899; shot p3-out 900
p keys meta; shot p4-launcher 900
p type konsole; shot p5-typed 900
p keys enter; sleep 3; shot p6-konsole
p move 800 400; sleep 1; shot p7-away
notify-send "A notification" "While Plasma's panel is out of sight" 2>&1; shot p8-notification 1200
"$HOME/.local/bin/glassbar" --tell state; sleep .5
echo "== kill -9"; kill -9 $D; sleep 3; panels; shot p9-killed
pgrep -a glassbar
cp "$HOME/.cache/glassbar/glassbar.log" "$OUT/glassbar.log"; tail -60 "$OUT/glassbar.log"
echo "== done"; tail -5 "$OUT/kwin.log"

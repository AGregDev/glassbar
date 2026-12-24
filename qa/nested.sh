#!/usr/bin/env bash
# What qa.sh, desktop.sh and screens.sh share: a session of its own to test in (a home folder, a
# D-Bus and a KWin without a screen, so nothing of the real desktop is touched), the pointer and
# the keys in it, pictures of it, what Glassbar says about itself, Plasma around an installed
# Glassbar, and the list of checks. Sourced, not run.

here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
root=$(dirname "$here")

# Runs the script again inside a session of its own, and ends with its result.
nested() { # script [arguments]
  [ -z "${GLASSBAR_NESTED:-}" ] || return 0
  local dir code
  dir=$(mktemp -d "${TMPDIR:-/tmp}/glassbar-nested-XXXXXX")
  mkdir -p "$dir/home/.config" "$dir/tmp"
  mkdir -m 700 "$dir/run"
  env -u DBUS_SESSION_BUS_ADDRESS -u WAYLAND_DISPLAY -u DISPLAY -u XDG_CONFIG_HOME -u XDG_DATA_HOME -u XDG_CACHE_HOME -u XDG_STATE_HOME -u XDG_SESSION_ID \
    GLASSBAR_NESTED="$dir" HOME="$dir/home" TMPDIR="$dir/tmp" XDG_RUNTIME_DIR="$dir/run" XDG_CURRENT_DESKTOP=KDE KDE_FULL_SESSION=true KDE_SESSION_VERSION=6 XDG_MENU_PREFIX=plasma- LANG=C.UTF-8 \
    dbus-run-session -- bash "$@"
  code=$?
  rm -rf "${dir:?}"
  exit $code
}

# ---------- The session ----------

# KWin with one or more screens in memory, and the hands that act in it (examples/poke.rs).
start_kwin() { # width height [more of kwin_wayland's options]
  local w=$1 h=$2
  shift 2
  # Up to Plasma 6.7 KWin hears only a program whose desktop entry asks for these.
  mkdir -p "$HOME/.local/share/applications"
  printf '[Desktop Entry]\nType=Application\nName=Glassbar QA\nExec=%s\nNoDisplay=true\nX-KDE-Wayland-Interfaces=org_kde_kwin_fake_input\nX-KDE-DBUS-Restricted-Interfaces=org.kde.KWin.ScreenShot2\n' "$POKE" > "$HOME/.local/share/applications/glassbar-poke.desktop"
  kbuildsycoca6 > /dev/null 2>&1
  kwin_wayland --virtual --width "$w" --height "$h" --socket kwin-qa --no-lockscreen "$@" > "$OUT/kwin.log" 2>&1 &
  KWIN=$!
  export WAYLAND_DISPLAY=kwin-qa QT_QPA_PLATFORM=wayland
  until_true 15 '[ -S "$XDG_RUNTIME_DIR/kwin-qa" ]' || { echo "KWin did not start:"; tail -20 "$OUT/kwin.log"; exit 1; }
  sleep 1
  dbus-update-activation-environment --all
  coproc HANDS { "$POKE" 2> "$OUT/poke.log"; }
  p wait 1
}

# Moves the pointer, presses keys: a line for examples/poke.rs.
p() {
  local answer
  echo "$*" >&"${HANDS[1]}"
  read -r -t 20 -u "${HANDS[0]}" answer || answer="no answer"
  [ "$answer" = ok ] || echo "poke $*: $answer"
}

shot() { # name [settle ms]
  pause "${2:-400}"
  p shot "$OUT/$1.png"
}

# ---------- Glassbar ----------

# How Glassbar is now, as JSON in S (it writes it to its log: LOG). MODE is --qa in a QA run.
S='{}'
state() {
  local n
  n=$(grep -c ' state {' "$LOG")
  # shellcheck disable=SC2086 # (nothing, or one word)
  "$EXE" ${MODE:-} --tell state
  until_true 3 '[ "$(grep -c " state {" "$LOG")" -gt '"$n"' ]'
  S=$(grep ' state {' "$LOG" | tail -1 | sed 's/^ *[0-9]* state //')
}
j() { jq -r "$1" <<< "$S"; }
jt() { jq -e "$1" <<< "$S" > /dev/null; }
item() { jq -r --arg n "$1" "[.items[] | select(.name == \$n)][0] | $2" <<< "$S"; } # name field
index() { jq -r --arg n "$1" '[.items[].name] | index($n) // -1' <<< "$S"; }
place() { jq -r --arg k "$1" '.places[$k] | "\(.[0]) \(.[1])"' <<< "$S"; }

# Log lines written since the last mark.
mark() { MARK=$(wc -l < "$LOG"); }
since() { tail -n +$((MARK + 1)) "$LOG"; }
logged() { since | grep -Eq "$1"; }

# ---------- KWin and Plasma ----------

# What KWin knows: an expression in its scripting language, the answer as JSON in K.
K=null
kwin() {
  echo "kwin $1" >&"${HANDS[1]}"
  read -r -t 10 -u "${HANDS[0]}" K || K=null
}
k() { jq -r "$1" <<< "$K" 2> /dev/null; }
kt() { jq -e "$1" <<< "$K" > /dev/null 2>&1; }
windows() { kwin 'workspace.windowList().map(w => ({ title: w.caption, app: w.desktopFileName, class: String(w.resourceClass), notice: w.notification || w.criticalNotification, popup: w.appletPopup, dock: w.dock, active: w.active, minimized: w.minimized, full: w.fullScreen, x: w.x, y: w.y, w: w.width, h: w.height }))'; }

plasma_script() { timeout 8 qdbus6 org.kde.plasmashell /PlasmaShell org.kde.PlasmaShell.evaluateScript "$1" 2> /dev/null; }
# The screens Plasma's panels are on. (Out of sight: a screen there is not. Up to Plasma 6.6 that is -1.)
panels() { plasma_script 'print(panels().map(p => p.screen).join(" "))'; }
panel_away() { case "$(panels)" in 77 | -1) ;; *) return 1 ;; esac; }
panel_back() { [ "$(panels)" = 0 ]; }
notifies() { dbus-send --session --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus.NameHasOwner string:org.freedesktop.Notifications 2> /dev/null | grep -q 'boolean true'; }

start_plasma() {
  plasmashell >> "$OUT/plasmashell.log" 2>&1 &
  SHELL_PID=$!
  until_true 40 'plasma_script "print(panels().length)" | grep -q "^[1-9]"'
}

# ---------- The installed Glassbar ----------

installed() { # names for what follows
  EXE="$HOME/.local/bin/glassbar"
  MODE=
  LOG="$HOME/.cache/glassbar/glassbar.log"
  CONFIG="$HOME/.config/glassbar/glassbar.json"
}
saved() { jq -r "$1" "$CONFIG" 2> /dev/null; }

app_pid() { cat "$XDG_RUNTIME_DIR/glassbar.lock" 2> /dev/null; }
runs() { [ "$(readlink "/proc/$(app_pid)/exe" 2> /dev/null)" = "$EXE" ]; }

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

# ---------- Checks ----------

RESULTS=()
FAILS=0
check() { # name pass(1/0) [detail]
  local mark=PASS
  [ "$2" = 1 ] || { mark=FAIL; FAILS=$((FAILS + 1)); }
  local line="$mark  $1"
  [ -n "${3:-}" ] && line="$line  ($3)"
  RESULTS+=("$line")
  echo "$line"
}
# c name 'condition' [detail]: the condition is evaluated as written (so && and || stay in it).
# A detail that begins with = is a command: what it prints once the condition was looked at.
c() {
  local pass=0 detail=${3:-}
  if eval "$2"; then pass=1; fi
  case $detail in =*) detail=$(eval "${detail#=}") ;; esac
  check "$1" $pass "$detail"
}

# A check that this Plasma cannot have.
skip() { RESULTS+=("SKIP  $1  ($2)"); echo "SKIP  $1  ($2)"; } # name why

pause() { sleep "$(awk "BEGIN{print $1/1000}")"; }

# Waits until a condition holds, at most so many seconds.
until_true() { # seconds 'condition'
  local i
  for ((i = 0; i < $1 * 10; i++)); do eval "$2" && return 0; sleep 0.1; done
  return 1
}

gone() { until_true "${2:-5}" "! kill -0 $1 2> /dev/null"; } # pid [seconds]

rss_mb() { awk '/^Pss:/ {printf "%.1f", $2 / 1024}' "/proc/$1/smaps_rollup"; }
cpu_ticks() { awk '{print $14 + $15}' "/proc/$1/stat"; }

finish() { # what
  local n skipped
  skipped=$(printf '%s\n' "${RESULTS[@]}" | grep -c '^SKIP')
  n=$((${#RESULTS[@]} - skipped))
  { echo "$1: $((n - FAILS)) of $n passed, $skipped skipped"; printf '%s\n' "${RESULTS[@]}"; } | tee "$OUT/results.txt"
  exit $((FAILS > 0))
}

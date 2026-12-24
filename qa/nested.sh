#!/usr/bin/env bash
# What qa.sh and desktop.sh share: a session of its own to test in (a home folder, a D-Bus and a
# KWin without a screen, so nothing of the real desktop is touched), the pointer and the keys in
# it, pictures of it, what Glassbar says about itself, and the list of checks. Sourced, not run.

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
    GLASSBAR_NESTED="$dir" HOME="$dir/home" TMPDIR="$dir/tmp" XDG_RUNTIME_DIR="$dir/run" XDG_CURRENT_DESKTOP=KDE KDE_FULL_SESSION=true KDE_SESSION_VERSION=6 LANG=C.UTF-8 \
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

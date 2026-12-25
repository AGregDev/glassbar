#!/usr/bin/env bash
# Checks Glassbar in a whole computer of its own: a virtual one with Arch and Plasma, set up as
# CachyOS sets it up (SDDM, systemd, NetworkManager, PipeWire). What a session without a screen
# (desktop.sh) cannot show: a real sign-in, a restart, keys and a pointer that come through the
# kernel, the lock screen, Wi-Fi, a controller, KWin starting again, signing out. Screenshots and
# results.txt go to shots/vm/. Exit code 0 = all pass.
#
#   qa/vm.sh path/to/Glassbar-Setup-<version>-x86_64.AppImage [out-dir]
#
# Needs KVM, QEMU 7.1 or later, cloud-localds (cloud-image-utils), socat, jq, ssh and openssl.
# The first run downloads Arch's cloud image (500 MB; VM_IMAGE names one that is here already).
set -u
. "$(dirname "${BASH_SOURCE[0]}")/nested.sh"
SETUP=$(realpath "${1:-$root/dist/Glassbar-Setup.AppImage}")
OUT=$(realpath -m "${2:-$root/shots/vm}")
[ -f "$SETUP" ] || { echo "FAIL  build first: $SETUP"; exit 1; }
mkdir -p "$OUT"
rm -f "${OUT:?}"/*.png
D=$(mktemp -d)
PASSWORD=glass
W=1920 H=1080
EXE=/home/tester/.local/bin/glassbar
LOG=/home/tester/.cache/glassbar/glassbar.log

end() {
  kill "$QEMU" 2> /dev/null
  rm -rf "${D:?}"
}
trap end EXIT

# ---------------------------------------------------------------- the computer
IMAGE=${VM_IMAGE:-}
if [ -z "$IMAGE" ]; then
  IMAGE="$D/arch.qcow2"
  curl -fsSL --retry 3 -o "$IMAGE" https://geo.mirror.pkgbuild.com/images/latest/Arch-Linux-x86_64-cloudimg.qcow2 || exit 1
fi
qemu-img create -q -f qcow2 -b "$(realpath "$IMAGE")" -F qcow2 "$D/disk.qcow2" 16G
ssh-keygen -q -t ed25519 -N '' -C qa -f "$D/key"
cat > "$D/user-data" << E
#cloud-config
hostname: glassbar-vm
users:
  - name: tester
    shell: /bin/bash
    sudo: ALL=(ALL) NOPASSWD:ALL
    lock_passwd: false
    passwd: $(openssl passwd -6 $PASSWORD)
    ssh_authorized_keys: ["$(cat "$D/key.pub")"]
E
cloud-localds "$D/seed.img" "$D/user-data"
qemu-system-x86_64 -enable-kvm -cpu host -smp "$(nproc)" -m 6G \
  -drive "file=$D/disk.qcow2,if=virtio,cache=unsafe" -drive "file=$D/seed.img,if=virtio,format=raw" \
  -vga none -device "virtio-vga,xres=$W,yres=$H" -display none \
  -device qemu-xhci -device usb-kbd -device usb-tablet \
  -audiodev none,id=sound -device intel-hda -device hda-duplex,audiodev=sound \
  -netdev user,id=net,hostfwd=tcp:127.0.0.1:2222-:22 -device virtio-net-pci,netdev=net \
  -qmp "unix:$D/qmp,server=on,wait=off" -serial "file:$OUT/serial.log" 2> "$OUT/qemu.log" &
QEMU=$!

# A command in the computer, as the person who signed in, with their session's names.
g() { ssh -q -i "$D/key" -p 2222 -o StrictHostKeyChecking=no -o UserKnownHostsFile=/dev/null -o ConnectTimeout=5 -o ServerAliveInterval=3 -o ControlMaster=auto -o ControlPersist=60 -o "ControlPath=$D/ssh-%n" tester@127.0.0.1 "export XDG_RUNTIME_DIR=/run/user/1000 DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/1000/bus WAYLAND_DISPLAY=wayland-0 QT_QPA_PLATFORM=wayland XDG_CURRENT_DESKTOP=KDE; $1"; }
send() { g "cat > '$1' && chmod 755 '$1'"; } # path (what is on standard input)

# ---------- Its keyboard, pointer and screen ----------
coproc MACHINE { until [ -S "$D/qmp" ]; do sleep 0.1; done; socat -t 1e9 - "UNIX-CONNECT:$D/qmp"; }
qmp() { # command [arguments as JSON]
  local answer
  echo "{\"execute\":\"$1\",\"arguments\":${2:-{\}}}" >&"${MACHINE[1]}"
  while read -r -t 20 -u "${MACHINE[0]}" answer; do
    case $answer in *'"return"'*) return 0 ;; *'"error"'*) echo "qmp $1: $answer"; return 1 ;; esac
  done
}
qmp qmp_capabilities
key() { # names of keys held together: meta_l, "meta_l 1"
  local k list=
  for k in $1; do list="$list,{\"type\":\"qcode\",\"data\":\"$k\"}"; done
  qmp send-key "{\"keys\":[${list#,}],\"hold-time\":60}"
  sleep 0.15
}
type_text() { local i; for ((i = 0; i < ${#1}; i++)); do key "${1:i:1}"; done; }
move() { # x y
  [ "$1" != null ] || { echo "(no such place)"; return 1; }
  qmp input-send-event "{\"events\":[{\"type\":\"abs\",\"data\":{\"axis\":\"x\",\"value\":$(($1 * 32767 / (W - 1)))}},{\"type\":\"abs\",\"data\":{\"axis\":\"y\",\"value\":$(($2 * 32767 / (H - 1)))}}]}"
}
click() { # left|right
  local down
  for down in true false; do qmp input-send-event "{\"events\":[{\"type\":\"btn\",\"data\":{\"button\":\"$1\",\"down\":$down}}]}"; sleep 0.08; done
}
# The dock out, then the pointer on one of its buttons (or a row of what it opened). Two moves: a
# pointer that is told to go where it was last sends nothing, and a new KWin has it elsewhere.
point() { # place
  move 960 $((H - 9)); move 960 $((H - 1)); until_true 4 dock_shown; sleep 0.5; state
  # shellcheck disable=SC2046 # (two numbers)
  move $(place "$1"); sleep 0.3
}
on_panel() { state; local at; at=$(place "$1"); [ "$at" != 'null null' ] && move ${at% *} ${at#* } && sleep 0.3 && click left; } # place
shot() { sleep "${2:-0.6}"; qmp screendump "{\"filename\":\"$OUT/$1.png\",\"format\":\"png\"}"; } # name [seconds]

# ---------- Glassbar in it ----------
state() {
  S=$(g "n=\$(grep -c ' state {' $LOG); $EXE --tell state; for i in \$(seq 30); do [ \$(grep -c ' state {' $LOG) -gt \$n ] && break; sleep 0.1; done; grep ' state {' $LOG | tail -1 | sed 's/^ *[0-9]* state //'")
  [ -n "$S" ] || S='{}'
}
launcher_open() { state; jt .launcher.open; }
dock_shown() { state; jt '.docks[0].shown'; }
panels() { g "timeout 8 qdbus6 org.kde.plasmashell /PlasmaShell org.kde.PlasmaShell.evaluateScript 'print(panels().map(p => p.screen).join(\" \"))' 2> /dev/null"; }
panel_away() { case "$(panels)" in 77 | -1) ;; *) return 1 ;; esac; }
panel_back() { [ "$(panels)" = 0 ]; }
runs() { g "[ \"\$(readlink /proc/\$(cat /run/user/1000/glassbar.lock)/exe)\" = $EXE ]"; }
pid() { g 'cat /run/user/1000/glassbar.lock 2> /dev/null'; }
window() { g "pgrep -x $1 > /dev/null"; } # program

boot_id() { g 'cat /proc/sys/kernel/random/boot_id'; }
restarted() { local id; id=$(boot_id); [ -n "$id" ] && [ "$id" != "$BEFORE" ]; }
plasma_up() { until_true 90 '[ -n "$(panels)" ]'; }
restart() {
  BEFORE=$(boot_id)
  g 'sudo systemctl reboot' 2> /dev/null
  until_true 150 restarted && plasma_up && return
  echo 'FAIL  the virtual computer did not come back'
  tail -30 "$OUT/serial.log"
  exit 1
}
notifies() { g 'dbus-send --session --print-reply --dest=org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus.NameHasOwner string:org.freedesktop.Notifications' | grep -q 'boolean true'; }

# ---------------------------------------------------------------- setting it up
until_true 180 'g true' || { echo 'FAIL  the virtual computer did not start'; tail -30 "$OUT/serial.log"; exit 1; }
g 'cloud-init status --wait' > /dev/null
g 'sudo pacman-key --init && sudo pacman-key --populate && sudo pacman -Syu --noconfirm --needed linux plasma-desktop plasma-workspace kwin sddm networkmanager plasma-nm plasma-pa bluez bluedevil powerdevil kscreen kscreenlocker \
  pipewire pipewire-pulse pipewire-alsa wireplumber libpulse mesa konsole dolphin kate kcalc systemsettings fuse3 qt6-tools qt6-wayland breeze breeze-icons ttf-dejavu noto-fonts jq python python-dbusmock python-gobject hostapd dnsmasq iw libnotify' > "$OUT/pacman.log" 2>&1 || { tail -20 "$OUT/pacman.log"; exit 1; }
g 'sudo mkdir -p /etc/sddm.conf.d && printf "[Autologin]\nUser=tester\nSession=plasma\nRelogin=true\n" | sudo tee /etc/sddm.conf.d/qa.conf > /dev/null
sudo touch /etc/cloud/cloud-init.disabled
sudo systemctl disable systemd-networkd systemd-networkd.socket 2> /dev/null
sudo systemctl enable NetworkManager sddm systemd-resolved
printf "uhid\nmac80211_hwsim\n" | sudo tee /etc/modules-load.d/qa.conf > /dev/null
mkdir -p ~/.config
printf "[Daemon]\nAutolock=false\nLockOnResume=false\n" > ~/.config/kscreenlockerrc
printf "[Wallet]\nEnabled=false\n" > ~/.config/kwalletrc
printf "[AC][Display]\nDimDisplayWhenIdle=false\nTurnOffDisplayWhenIdle=false\n[AC][SuspendAndShutdown]\nAutoSuspendAction=0\n" > ~/.config/powerdevilrc' > "$OUT/setup.log" 2>&1
send /home/tester/setup.AppImage < "$SETUP"
send /home/tester/pad.py < "$here/pad.py"
restart
sleep 6
echo "$(g 'uname -r; plasmashell --version; systemctl --version | head -1; loginctl show-session $(loginctl list-sessions --no-legend | grep seat0 | head -1 | cut -d" " -f1 | tr -d " ") -p Type -p Service -p Active 2> /dev/null' | tr '\n' ' ')"
c 'A1 signed in through SDDM: Plasma stands, with its own panel' panel_back "$(panels)"
shot plasma

# ---------------------------------------------------------------- installing
# As a program of the system would run it, once, after the first sign-in: a service of the
# person's, which ends everything it started when it is done.
g 'systemd-run --user --wait --collect --unit=firstrun /home/tester/setup.AppImage' > "$OUT/setup.txt" 2>&1
CODE=$?
c 'I1 run by a service, without a terminal, the setup installs Glassbar and ends' '[ $CODE = 0 ]' "$(tr '\n' ' ' < "$OUT/setup.txt" | head -c 300)"
c 'I2 Glassbar runs on after that service has ended' 'until_true 10 runs' '=pid'
c "I3 Plasma's panel is out of sight" 'until_true 20 panel_away' '=panels'
c 'I4 it starts at sign-in from now on' "g 'grep -q \"^Exec=$EXE --signin$\" ~/.config/autostart/glassbar.desktop'"
# (Its log is on in all that follows.)
g "sed -i 's/ --signin$/ --signin --log/' ~/.config/autostart/glassbar.desktop; $EXE --tell quit; sleep 3; systemd-run --user --collect $EXE --log" > /dev/null 2>&1
until_true 15 panel_away

# ---------------------------------------------------------------- keys and a pointer
key meta_l
c 'K1 the Meta key of the keyboard opens the launcher' 'until_true 5 launcher_open'
shot launcher 1
type_text kcalc
c 'K2 ready to type' 'until_true 5 "state; [ \"\$(j .launcher.query)\" = kcalc ]"' '=j ".launcher.rows[0] | tojson"'
key ret
c 'K3 Enter starts the app' 'until_true 20 "window kcalc"'
sleep 2
key 'meta_l e'
c 'K4 Meta+E still opens the file manager' 'until_true 20 "window dolphin"'
sleep 2
c 'K5 and the launcher stays away' '! launcher_open'
move 960 600; until_true 5 '! dock_shown'
move 960 $((H - 1))
c 'E1 the pointer at the bottom edge brings the dock' 'until_true 5 dock_shown'
shot dock 1.2
move 960 500
c 'E2 it goes when the pointer leaves' 'until_true 5 "! dock_shown"'
g "notify-send 'Glassbar test' 'While the panel of Plasma is out of sight'"
shot notification 1.5

# ---------------------------------------------------------------- restarting the computer
point Control; click left; sleep 1; state
shot control 0.8
BEFORE=$(g 'cat /proc/sys/kernel/random/boot_id')
on_panel 'popup Tile(5)'; sleep 0.8; state
shot power 0.4
on_panel 'popup Power(3)'
sleep 1; shot restarting 0.5
c 'P1 Restart in the power menu restarts the computer' 'until_true 150 restarted'
plasma_up
c 'P2 after the sign-in Glassbar is there by itself' 'until_true 40 runs' '=g "systemctl --user list-units --no-legend --plain \"*glassbar*\"" | cut -d" " -f1 | tr "\n" " "'
c "P3 and Plasma's panel is not" 'until_true 30 panel_away' '=g "grep -E \"panel hidden|tray came|first frame\" $LOG" | tr -s " " | tr "\n" ";"'
c "P4 Plasma's notifications have their place there" 'until_true 5 notifies'
sleep 3
key meta_l
c 'P5 the Meta key opens the launcher' 'until_true 5 launcher_open'
key esc
g "notify-send 'Glassbar test' 'After the sign-in'"
shot signed-in 1.5

# ---------------------------------------------------------------- networks
state
point Control; click left; sleep 1.2; state
c 'N1 the control center names the wired network' 'jt "(.popup.control.network // \"\") != \"\""' "$(j '.popup | tojson')"
key esc
g 'sudo nmcli device set wlan1 managed no; printf "interface=wlan1\ndriver=nl80211\nssid=GlassNet\nhw_mode=g\nchannel=6\n" > ~/ap.conf; sudo ip link set wlan1 up; sudo systemd-run --collect --unit=ap hostapd /home/tester/ap.conf; sleep 1; sudo ip addr add 10.9.0.1/24 dev wlan1; sudo systemd-run --collect --unit=dhcp dnsmasq --no-daemon --port=0 --interface=wlan1 --bind-interfaces --dhcp-range=10.9.0.10,10.9.0.50,1h' > "$OUT/wifi.log" 2>&1
sleep 3
point Net; click left
c 'N2 a Wi-Fi network in reach is listed' 'until_true 15 "state; jt \"[.popup.network.wlans[]?.ssid] | index(\\\"GlassNet\\\") != null\""' '=j ".popup | tojson"'
shot network 0.6
I=$(j '[.popup.network.wlans[]?.ssid] | index("GlassNet") // 0')
on_panel "popup Wlan($I)"
c 'N3 a click joins it' 'until_true 25 "[ \"\$(g \"nmcli -t -g GENERAL.CONNECTION device show wlan0\")\" = GlassNet ]"' '=g "nmcli -t device" | tr "\n" " "'
sleep 2
shot network-joined 0.5
key esc

# ---------------------------------------------------------------- a controller
move 960 500; until_true 5 '! dock_shown'
g 'mkfifo ~/pad 2> /dev/null; sudo systemd-run --collect --unit=pad python3 /home/tester/pad.py /home/tester/pad' > "$OUT/pad.log" 2>&1
sleep 2
pad() { g "echo $1 > ~/pad"; sleep 0.4; } # button
pad guide
c 'C1 the PS or Guide button of a controller brings the dock' 'until_true 5 "state; jt \".docks[0].shown and .pad != null\""' '=j .pad'
pad right; pad right; state
shot controller 0.5
pad guide
c 'C2 and puts it away' 'until_true 5 "! dock_shown"'
g 'cp /usr/bin/sleep ~/sofa; systemd-run --user --collect --unit=sofa ~/sofa 1000' > /dev/null 2>&1
sleep 3
pad guide; sleep 1
c 'C3 while Sofa runs the controller is let go' '! dock_shown && ! g "sudo ls -l /proc/$(pid)/fd | grep -q /dev/input/"' "$(g "sudo ls -l /proc/$(pid)/fd | grep -c /dev/input/")"
g 'systemctl --user stop sofa'
sleep 3
pad guide
c 'C4 and used again after it' 'until_true 5 dock_shown'
pad guide
g 'sudo systemctl stop pad'

# ---------------------------------------------------------------- the screen goes and comes back
# As one does that is switched off or sleeps: KWin has none for a while, then a new one.
screen() { g "echo $1 | sudo tee /sys/class/drm/card*-Virtual-1/status; sleep 0.5; sudo udevadm trigger --subsystem-match=drm --action=change; sleep $2; cat /sys/class/drm/card*-Virtual-1/status"; } # off|detect seconds
at_edge() { move 960 500; sleep 0.3; move 960 $((H - 1)); sleep 0.7; dock_shown; }
APP=$(pid)
GONE=$(screen off 5 | tail -1)
BACK=$(screen detect 5 | tail -1)
c 'D1 the only screen gone and back, Glassbar still runs' '[ "$GONE" = disconnected ] && [ "$BACK" = connected ] && [ "$(pid)" = "$APP" ] && runs' "$GONE, $BACK"
c 'D2 its dock comes at the edge' 'until_true 5 at_edge'
shot screen-back 0.8
c "D3 Plasma's panel stays out of sight" 'until_true 15 panel_away' '=panels'
key meta_l
c 'D4 the Meta key opens the launcher' 'until_true 5 launcher_open'
key esc

# ---------------------------------------------------------------- the lock screen, sleep
# (Its power menu: Lock, Sign out, Sleep, Restart, Shut down.)
power() { point Control; click left; sleep 1; on_panel 'popup Tile(5)'; sleep 0.8; on_panel "popup Power($1)"; }
locked() { g 'pgrep -x kscreenlocker_g > /dev/null'; } # (A process's name has 15 letters. -f would find this very command.)
power 0
c 'L1 Lock in the power menu locks the screen' 'until_true 10 locked'
sleep 2
move 960 $((H - 1)); sleep 1
key meta_l; sleep 1
c 'L2 nothing of Glassbar comes up over it' '! launcher_open && ! jt ".docks[0].shown"'
shot locked 0.5
type_text $PASSWORD; shot password 0.3; key ret
c 'L3 after it, all is as before' 'until_true 10 "! locked" && sleep 1 && key meta_l && until_true 5 launcher_open'
key esc
g 'sudo loginctl unlock-sessions' # (So that what follows does not hang on it.)
# (This computer only says that it sleeps: its screen would not wake.)
g 'sudo mkdir -p /etc/systemd/system/systemd-suspend.service.d && printf "[Service]\nExecStart=\nExecStart=/usr/bin/touch /run/slept\n" | sudo tee /etc/systemd/system/systemd-suspend.service.d/qa.conf > /dev/null; sudo systemctl daemon-reload'
power 2
c 'L4 Sleep in the power menu sends the computer to sleep' 'until_true 15 "g \"[ -e /run/slept ]\""'
sleep 3
c 'L5 awake again, Glassbar runs and its dock comes' 'runs && until_true 5 at_edge'

# ---------------------------------------------------------------- KWin starts again
sleep 45 # (Glassbar comes back by itself when it ran for a minute.)
APP=$(pid)
g 'pkill -SEGV -x kwin_wayland'
c 'W1 after KWin crashed Glassbar is back by itself' 'until_true 40 "[ \"\$(pid)\" != $APP ] && runs"' '=echo "$APP, now $(pid)"'
plasma_up
c "W2 and Plasma's panel out of sight, its notifications there" 'until_true 40 "notifies && panel_away"' '=panels'
sleep 3
key meta_l
c 'W3 the Meta key opens the launcher' 'until_true 8 launcher_open'
shot kwin-again 1
key esc

# ---------------------------------------------------------------- signing out and in
SESSION=$(g 'loginctl list-sessions --no-legend | grep seat0 | awk "{print \$1}"')
power 1
c 'O1 Sign out in the power menu ends the session at once' 'until_true 40 "! g \"loginctl list-sessions --no-legend | grep -q \\\"^ *$SESSION .*seat0\\\"\""' "$SESSION"
plasma_up
c 'O2 signed in again, Glassbar is there, the panel is not, notifications have their place' 'until_true 40 runs && until_true 30 "notifies && panel_away"' '=echo "$(pid) $(panels)"'
c 'O3 once' '[ "$(g "pgrep -c -x glassbar")" -le 2 ]' "$(g 'pgrep -a -x glassbar' | tr '\n' ' ')"
sleep 3
key meta_l
c 'O4 the Meta key opens the launcher' 'until_true 8 launcher_open'
key esc

# ---------------------------------------------------------------- removed
g "cp $LOG ~/glassbar.log; $EXE --uninstall --quiet"
c "U1 removed: the program is gone, Plasma's panel is back" '! g "[ -e $EXE ]" && until_true 8 panel_back' '=panels'
sleep 1
key meta_l
shot removed 2
key esc
restart
sleep 5
c 'U2 and after a restart nothing of it is left' '[ -z "$(g "pgrep -x glassbar")" ] && panel_back' '=panels'
shot after 1
g 'cat ~/glassbar.log' > "$OUT/glassbar.log"
g 'journalctl --user -b -1 --no-pager | tail -400' > "$OUT/journal.log" 2>&1
c 'X1 Glassbar left no crash behind' '[ "$(g "coredumpctl list --no-legend glassbar 2> /dev/null | wc -l")" = 0 ]'
finish 'Virtual computer run'

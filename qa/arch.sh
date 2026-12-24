#!/usr/bin/env bash
# The Linux QA in a fresh Arch container, as CI runs it: installs Plasma and what the checks look
# at, makes an ordinary user, and runs the scripts named as that user.
#
#   docker run --rm --privileged -v /dev:/dev -v "$PWD:/w" archlinux:latest bash /w/qa/arch.sh qa.sh "desktop.sh dist/Glassbar-Setup-….AppImage dist/poke"
set -u
cd /w || exit 1
mkdir -p shots
pacman -Syu --noconfirm --needed kwin plasma-workspace plasma-desktop kded kglobalacceld powerdevil mesa vulkan-swrast \
  qt6-tools qt6-wayland breeze-icons ttf-dejavu noto-fonts-cjk fontconfig jq fuse3 procps-ng \
  pipewire pipewire-pulse pipewire-audio wireplumber libpulse mpv mpv-mpris ffmpeg libnotify kdialog \
  plasma-nm plasma-pa bluedevil kscreen kinfocenter \
  dolphin konsole kate kcalc systemsettings spectacle plasma-systemmonitor gwenview kinfocenter kfind > shots/pacman.log 2>&1 || { tail -30 shots/pacman.log; exit 1; }
pacman -Q kwin plasma-workspace plasma-desktop kglobalacceld mesa qt6-base pipewire
id tester > /dev/null 2>&1 || useradd -m tester
chmod 666 /dev/udmabuf /dev/dri/* /dev/fuse /dev/uinput 2> /dev/null
chown -R tester shots
code=0
for script in "$@"; do
  echo "== $script"
  # shellcheck disable=SC2086 # (a script with its arguments)
  su tester -c "cd /w && timeout 1200 bash qa/$script" || code=1
done
exit $code

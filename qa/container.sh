#!/usr/bin/env bash
# The Linux QA in a fresh container, as CI runs it: installs Plasma and what the checks look at,
# makes an ordinary user, and runs the scripts named as that user. Arch has the newest Plasma,
# as CachyOS has; Ubuntu 26.04 an older one (6.6), where KWin has other rules for programs.
#
#   docker run --rm --privileged -v /dev:/dev -v "$PWD:/w" archlinux:latest bash /w/qa/container.sh qa.sh "desktop.sh dist/Glassbar-Setup-….AppImage dist/poke"
set -u
cd /w || exit 1
mkdir -p shots
apps='dolphin konsole kate kcalc systemsettings plasma-systemmonitor gwenview kinfocenter kfind kdialog'
if command -v pacman > /dev/null; then
  # shellcheck disable=SC2086 # (a list)
  pacman -Syu --noconfirm --needed kwin plasma-workspace plasma-desktop kded kglobalacceld powerdevil \
    plasma-nm plasma-pa bluedevil kscreen mesa vulkan-swrast qt6-tools qt6-wayland breeze-icons ttf-dejavu \
    noto-fonts-cjk fontconfig jq fuse3 procps-ng pipewire pipewire-pulse pipewire-audio wireplumber libpulse \
    mpv mpv-mpris ffmpeg libnotify spectacle $apps > shots/packages.log 2>&1 || { tail -30 shots/packages.log; exit 1; }
  pacman -Q kwin plasma-workspace plasma-desktop kglobalacceld mesa qt6-base pipewire
else
  export DEBIAN_FRONTEND=noninteractive
  # shellcheck disable=SC2086
  { apt-get update && apt-get install -y --no-install-recommends kwin-wayland plasma-workspace plasma-desktop kded6 powerdevil \
    plasma-nm plasma-pa bluedevil kscreen libgl1-mesa-dri qdbus-qt6 qt6-wayland breeze-icon-theme fonts-dejavu-core \
    fonts-noto-cjk fontconfig jq fuse3 procps dbus dbus-bin pipewire pipewire-pulse wireplumber pulseaudio-utils \
    mpv mpv-mpris ffmpeg libnotify-bin kde-spectacle $apps; } > shots/packages.log 2>&1 || { tail -30 shots/packages.log; exit 1; }
  dpkg-query -W kwin-wayland plasma-workspace plasma-desktop libgl1-mesa-dri pipewire
fi
id tester > /dev/null 2>&1 || useradd -m tester
chmod 666 /dev/udmabuf /dev/dri/* /dev/fuse /dev/uinput 2> /dev/null
chown -R tester shots
code=0
for script in "$@"; do
  echo "== $script"
  # shellcheck disable=SC2086 # (a script with its arguments)
  su tester -c "cd /w && timeout 1200 bash qa/$script" || code=1
done
chmod -R a+rX shots
exit $code

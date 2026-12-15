#!/usr/bin/env bash
set -eu

bin_dir=${1:?Pass the Cargo output directory}
stage=${2:?Pass the package staging directory}
assets=$(cd "$(dirname "$0")" && pwd)

install -Dm755 "$bin_dir/rustyfiles" "$stage/usr/bin/rustyfiles"
install -Dm755 "$bin_dir/rustyfiles-portal" "$stage/usr/bin/rustyfiles-portal"
install -Dm644 "$assets/com.rustyfiles.linux.desktop" "$stage/usr/share/applications/com.rustyfiles.linux.desktop"
install -Dm644 "$assets/rustyfiles.png" "$stage/usr/share/icons/hicolor/256x256/apps/rustyfiles.png"
install -Dm644 "$assets/portal/rustyfiles.portal" "$stage/usr/share/xdg-desktop-portal/portals/rustyfiles.portal"
install -Dm644 "$assets/portal/org.freedesktop.impl.portal.desktop.rustyfiles.service" \
  "$stage/usr/share/dbus-1/services/org.freedesktop.impl.portal.desktop.rustyfiles.service"
install -Dm644 "$assets/portal/README.md" "$stage/usr/share/doc/rustyfiles/portal.md"

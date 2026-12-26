#!/usr/bin/env bash
set -Eeuo pipefail

# The shared driver handles flags, bootstrap, compilation and the install tree.
if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  exec bash "$(dirname "$0")/build-linux.sh" "$@" --deb
fi

# Keep Debian metadata out of the AppDir when building both formats.
DEB_DIR="$WORK_DIR/debian"
mkdir -p "$DEB_DIR/DEBIAN"
cp -al "$APP_DIR/usr" "$DEB_DIR/usr"
install -Dm644 LICENSE "$DEB_DIR/usr/share/doc/$PKG_NAME/copyright"
deb_version="${PKG_VERSION/-/~}"
artifact="$OUT_DIR/${PKG_NAME}_${deb_version}_amd64.deb"
cat > "$DEB_DIR/DEBIAN/control" <<EOF
Package: $PKG_NAME
Version: $deb_version
Architecture: amd64
Maintainer: myhlinc <myhlinc@users.noreply.github.com>
Section: sound
Priority: optional
Homepage: https://github.com/smyhlin/SmartEqualizerPresetsSwitcher
Installed-Size: $(du -sk "$DEB_DIR/usr" | cut -f1)
Depends: libc6, libgcc-s1, libfontconfig1, libx11-6, libxcursor1, libxi6,
 libxrandr2, libxkbcommon0, libxkbcommon-x11-0, libwayland-client0
Recommends: xdg-desktop-portal, xdg-utils
Suggests: pipewire, pipewire-pulse, wireplumber, pulseaudio-utils
Description: Equalizer preset manager with PipeWire export support
 Organize, edit, apply, import, export and back up equalizer presets.
 Includes a native desktop interface, system tray and terminal commands.
EOF

dpkg-deb --root-owner-group --build "$DEB_DIR" "$artifact"

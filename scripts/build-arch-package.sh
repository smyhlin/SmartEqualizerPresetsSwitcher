#!/usr/bin/env bash
set -Eeuo pipefail

# The shared driver handles flags, bootstrap, compilation and the install tree.
if [[ ${BASH_SOURCE[0]} == "$0" ]]; then
  exec bash "$(dirname "$0")/build-linux.sh" "$@" --arch
fi

arch_version="${PKG_VERSION//-/_}"
artifact="$OUT_DIR/$PKG_NAME-$arch_version-1-x86_64.pkg.tar.zst"
cat > "$WORK_DIR/PKGBUILD" <<EOF
pkgname=$PKG_NAME
pkgver=$arch_version
pkgrel=1
pkgdesc='Equalizer preset manager with PipeWire export support'
arch=('x86_64')
url='https://github.com/smyhlin/SmartEqualizerPresetsSwitcher'
license=('MIT')
depends=('glibc' 'gcc-libs' 'fontconfig' 'libx11' 'libxcursor' 'libxi' 'libxrandr'
         'libxkbcommon' 'libxkbcommon-x11' 'wayland')
optdepends=('xdg-desktop-portal: native file dialogs'
            'xdg-utils: open links in your browser'
            'pipewire: Linux equalizer filter chain'
            'wireplumber: PipeWire session manager'
            'pipewire-pulse: PulseAudio compatibility'
            'libpulse: pactl for audio routing')

package() {
  cp -a "\$startdir/AppDir/usr" "\$pkgdir/"
}
EOF

(
  cd "$WORK_DIR"
  PKGDEST="$OUT_DIR" PKGEXT=.pkg.tar.zst makepkg --force --nodeps --nocheck
)

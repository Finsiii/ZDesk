#!/usr/bin/env bash
set -euo pipefail
cd -- "$(dirname -- "${BASH_SOURCE[0]}")/.."

prefix="$HOME/.local"
config="${XDG_CONFIG_HOME:-$HOME/.config}"
desktop="${XDG_DATA_HOME:-$prefix/share}/applications"
icons="${XDG_DATA_HOME:-$prefix/share}/icons/hicolor/scalable/apps"
bridge="$PWD/target/tsnet/libzdesk_tsnet.so"

cargo build --locked --release -p zdesk-host-linux -p zdesk-client -j "${CARGO_BUILD_JOBS:-2}"
integrations/tsnet/build.sh "$bridge"
cmake -S clients/desktop -B target/linux-dashboard -G Ninja \
    -DCMAKE_BUILD_TYPE=Release -DZDESK_CORE_LIBRARY="$PWD/target/release/libzdesk_client.so"
cmake --build target/linux-dashboard -j "${CARGO_BUILD_JOBS:-2}"

install -d "$prefix/lib/zdesk"
install -m 755 target/release/{zdesk-host,libzdesk_client.so} "$bridge" \
    target/linux-dashboard/zdesk-desktop target/linux-dashboard/dashboard/zdesk-dashboard \
    deployment/linux/zdesk-dashboard-host "$prefix/lib/zdesk/"
if [[ "${ZDESK_INSTALL_HYPRLAND_INPUT:-0}" == 1 ]]; then
    make -B -C integrations/hyprland
    install -m 755 integrations/hyprland/zdesk-hyprland.so "$prefix/lib/zdesk/"
fi
install -d "$prefix/bin"
ln -sfn ../lib/zdesk/zdesk-dashboard "$prefix/bin/zdesk-dashboard"
install -D -m 644 deployment/systemd/zdesk-dashboard-host.service \
    "$config/systemd/user/zdesk-dashboard-host.service"

entry="$desktop/com.zerobits.zdesk.dashboard.desktop"
install -d "$desktop"
install -D -m 644 assets/brand/drawable-nodpi/zdesk_icon.png "$icons/com.zerobits.zdesk.png"
sed -e "s|^Exec=.*|Exec=\"$prefix/bin/zdesk-dashboard\"|" \
    -e "/^TryExec=/d" deployment/linux/com.zerobits.zdesk.dashboard.desktop > "$entry"
systemctl --user daemon-reload
printf 'ZDesk is available from the application menu.\n'

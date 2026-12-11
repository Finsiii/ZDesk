# Hyprland input integration

ZDesk uses the desktop portal for each screen sharing session. This optional
plugin adds an input path for Hyprland builds whose portal has no RemoteDesktop
interface. Build against the headers of the running compositor. The plugin
refuses to load when their ABI hashes differ.

```sh
make -C integrations/hyprland
hyprctl plugin load "$PWD/integrations/hyprland/zdesk-hyprland.so"
```

ZDesk arms the plugin only for an explicitly selected controller session after
the monitor has been approved in the ScreenCast dialog. The socket is private
to the compositor user. Arming accepts one connection from the nominated host
PID and expires after three seconds. The compositor also applies its normal
permissions for the synthetic keyboard. Control is visible through the sharing
indicator and the plugin's start and end notifications.

Run `hyprctl dispatch zdesk-stop` locally to revoke control. Unloading the plugin
also revokes it.

```sh
hyprctl plugin unload "$PWD/integrations/hyprland/zdesk-hyprland.so"
```

The input session uses one active, unrotated output. For mirrored displays,
choose the source in the portal dialog. Its scope is the monitor identified by
the portal, with coordinates in the compositor's logical space. Pointer
motion remains blocked while a Wayland pointer constraint is active. The
plugin releases held keys and mouse buttons at lock,
disconnect, geometry changes, or unload. It also rejects input while the
compositor session is inactive or another local program is capturing input.
Local processes with access to the user's Hyprland IPC are inside the trusted
boundary. Plugin control requires no system daemon.

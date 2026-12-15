# RustyFiles FileChooser portal

Build the two binaries together from this checkout:

```sh
cargo build --locked --release -p rf-app -p rf-portal --bin rustyfiles --bin rustyfiles-portal
```

The backend opens a RustyFiles dialog for Open File, Save File, and Save Files.
It keeps the normal XDG portal frontend in charge of returning access to the
requesting application. The backend handles the file chooser interface only.

For a system package, install both binaries beside each other in `/usr/bin`.
Install `rustyfiles.portal` in `/usr/share/xdg-desktop-portal/portals/` and the
D-Bus service file in `/usr/share/dbus-1/services/`.

Once installed, select the RustyFiles backend for file dialogs by adding this
key under `[preferred]` in
`~/.config/xdg-desktop-portal/hyprland-portals.conf`:

```ini
org.freedesktop.impl.portal.FileChooser=rustyfiles
```

Restart `xdg-desktop-portal.service` in the user session after changing the
configuration. Restore the previous chooser value (usually `gtk`) and restart
the service again to revert. Browsers must use the XDG portal to see the picker.
Native dialogs that bypass the portal continue to use their application's
existing chooser.

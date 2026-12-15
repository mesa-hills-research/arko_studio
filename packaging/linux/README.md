# Linux desktop integration

After [building Arko Studio](../../README.md#build-and-install), run these commands from the
repository root to install it for your user account.

```sh
install -Dm755 target/release/arko-studio ~/.local/bin/arko-studio
install -Dm644 packaging/linux/com.mesahillsresearch.ArkoStudio.desktop ~/.local/share/applications/com.mesahillsresearch.ArkoStudio.desktop
mkdir -p ~/.local/share/icons && cp -r packaging/linux/icons/hicolor ~/.local/share/icons/
```

Make sure `~/.local/bin` is on the desktop session's `PATH`. The desktop entry starts
`arko-studio` by name and uses `com.mesahillsresearch.ArkoStudio` to match the window and icon.
On X11 the window sets its own icon even when you run the binary from the build folder. Wayland
uses the icon from the desktop entry.

The icon comes in sizes from 16 to 512 px and in a scalable version. At 32 px and below, the
full mark fills the icon to make the most of the space in 22, 24, and 32 px panels. See
[App icon](../../CONTRIBUTING.md#app-icon) for the artwork and generation script.

The app needs a working Vulkan driver. Mesa's `mesa-vulkan-drivers` package supplies drivers for
supported hardware and a software renderer.

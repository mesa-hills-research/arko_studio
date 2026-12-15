<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/mesa-hills-research/arko_studio/main/assets/readme-header-dark.svg">
    <img src="https://raw.githubusercontent.com/mesa-hills-research/arko_studio/main/assets/readme-header-light.svg" alt="Arko Studio" width="482">
  </picture>
</h1>

Arko Studio is the desktop app for the [Arko](https://github.com/mesa-hills-research/arko) AI
agent harness. It runs on macOS, Windows, and Linux and shares sessions with Arko in the terminal.
The native interface is written in Rust with [GPUI](https://www.gpui.rs) and
[GPUI Kit](https://github.com/mesa-hills-research/gpui_kit).

<picture>
  <source media="(prefers-color-scheme: dark)" srcset="https://raw.githubusercontent.com/mesa-hills-research/arko_studio/main/docs/images/studio-dark.png">
  <img src="https://raw.githubusercontent.com/mesa-hills-research/arko_studio/main/docs/images/studio-light.png" alt="Arko Studio lists sessions in the sidebar. In the open session, the agent edited a parser, ran its tests until they passed, and replied." width="830">
</picture>

- Chat with a model or work in a folder with tools and background workers.
- Give each worker its own model. Profiles set the model, effort, and instructions. Workers appear
  under the worker that started them.
- Read streamed replies, Markdown, highlighted code, diffs, and images in one transcript.
- Dictate messages with Arko's speech engine. Speech recognition runs on your computer.
- Answer questions while the agent works. Use the panel above the message box (Alt+Q) or reply in
  your next message.
- Review requests in the tray above the message box and approve one or several at once. The
  agent can ask to add a skill, add an MCP server, or start a worker billed per token.
- Use keyboard shortcuts or the command palette to find, edit, regenerate, branch, and export
  conversations.
- Check context usage, costs, and cache expiry. Share a session through its web page.
- Get notified when a turn ends, the agent asks a question or requests approval, or a prompt cache
  is about to expire. You can also get notifications about worker reports, failures, and stops.
  Open the session from the notification history.
- Choose light and dark themes, fonts, input keys, spell checking, and word suggestions.

## Build and install

Install a current stable [Rust toolchain](https://rustup.rs) (Rust 1.97 or later) and the build
tools for your platform:

- On macOS, install Xcode and its command-line tools. With Xcode 26, install the Metal toolchain
  using `xcodebuild -downloadComponent MetalToolchain` if it is missing.
- On Windows, install the Visual Studio C++ build tools and use Rust's MSVC toolchain.
- On Debian or Ubuntu, install the compiler, development libraries, and Vulkan driver below.
  Other Linux distributions have equivalent packages.

```sh
sudo apt install build-essential pkg-config cmake libfontconfig-dev libwayland-dev \
  libxkbcommon-x11-dev libx11-xcb-dev libvulkan1 mesa-vulkan-drivers
```

On Linux, dictation records through PulseAudio or PipeWire. Desktop distributions run one of
these by default. To build without dictation, add `--no-default-features --features code-mode`.

Clone the repository and build it:

```sh
git clone https://github.com/mesa-hills-research/arko_studio.git
cd arko_studio
cargo build --release --locked
```

The executable is `target/release/arko-studio` (`arko-studio.exe` on Windows). On Linux,
[install the desktop entry and icon](packaging/linux/README.md) to add it to your launcher.

## Start a session

Open the app and choose **New session**. Use the chip below the message box to select a model
and a mode (Chat or Agent). In Agent mode, choose a folder to work in.

Add credentials in **Settings › Models & accounts** or use an existing ChatGPT or Claude Code
login. Type a message and press Enter to send it. To change the send key, open **Settings › Input**.

Open a session from the sidebar, then click its title at the top of the window to open
**Session info**. Use **Help › Keyboard shortcuts** to find an action's keys.

## More

- [Configuration and data](docs/configuration.md) covers shared sessions, preferences, and logs.
- [Themes](themes/README.md) explains how to add a color scheme.
- [Contributing](CONTRIBUTING.md) covers tests and the source layout.
- [Arko](https://github.com/mesa-hills-research/arko) documents the engine, providers, and commands.

## License

Licensed under either the [Apache License, Version 2.0](LICENSE-APACHE) or the
[MIT License](LICENSE-MIT), at your option.

See [NOTICE](NOTICE) for the separate licenses of the bundled fonts, color themes, and icons.

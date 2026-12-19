# Contributing to Arko Studio

Follow the [build instructions](README.md#build-and-install) to install the platform dependencies
and build the app.

## Tests

```sh
cargo test --locked
cargo clippy --all-targets --locked -- --deny warnings
cargo fmt --check
```

Include a test for each change in behavior. Interaction tests use GPUI Kit's `TestWindowExt` to
drive windows by element ID on GPUI's test platform. To make an element available to tests, call
`.test_support()` before `.track_focus()`. Tests use `FakeBackend` for session fixtures or run
Arko's engine against local mock provider servers.

In a test module, import items by name if the parent module imports `gpui_kit::*`.
`use super::*` would bring in GPUI's `test` macro and shadow Rust's `#[test]`.

### Screenshots

On Linux, `tests/screenshots.rs` renders windows headlessly with Mesa's software Vulkan driver
(lavapipe, part of `mesa-vulkan-drivers` on Ubuntu). It compares the results with PNG goldens
in `tests/screenshots`. `tests/fonts.rs` checks font loading and rendering.

If a screenshot differs from its golden, the test writes the actual image and a diff to
`tests/screenshots/failures`. Inspect both images. If the change is intentional, update the
goldens:

```sh
UPDATE_GOLDENS=1 cargo test --locked --test screenshots
```

Look at the updated images in light and dark themes. The commit body should name the goldens
that changed and explain why.

The `shifts` tests in the same file set every value of every choice and flip every switch in
Settings and Session info, at window widths from 400 to 1300 pixels. They fail if anything on the
screen moves or changes size, so text that depends on a value must take the same lines for every
value.

## Where dependencies come from

Every dependency comes from crates.io. The Sources workflow runs `cargo deny check sources` on
every push. The check fails for git dependencies and other registries.

Cargo records local overrides in `Cargo.lock`. Before committing, remove any overrides and
regenerate `Cargo.lock`.

## Building against a local GPUI Kit

`Cargo.toml` pins `mhr-gpui-kit` to an exact version on crates.io. GPUI Kit uses the published
`mhr-gpui` crates. Only the Linux test harness depends on GPUI crates directly.

To try changes in a local GPUI Kit checkout, add this override to the ignored `.cargo/config.toml`.
Cargo will also use the kit's other crates from the checkout.

```toml
[patch.crates-io]
mhr-gpui-kit = { path = "../gpui_kit/crates/kit" }
```

The local kit version must match `Cargo.toml`. The kit and the app must also use the same
`mhr-gpui` release. When updating the kit, change both `gpui-kit` entries in `Cargo.toml`. If the
kit changes `mhr-gpui` versions, update the `=` pins for `mhr-gpui-screenshot` and `mhr-gpui-wgpu`
to match.

## Building against local Arko and framework checkouts

Cargo fetches Arko (`arko-tui`) and its framework crates from crates.io. To work on them alongside
the app, clone [Arko](https://github.com/mesa-hills-research/arko) and
[arko_framework](https://github.com/mesa-hills-research/arko_framework) next to this repository.
Add these overrides to the ignored `.cargo/config.toml`:

```toml
[patch.crates-io]
arko-tui = { path = "../arko" }
arko_ai = { path = "../arko_framework/arko_ai" }
arko_agents = { path = "../arko_framework/arko_agents" }
arko_workflows = { path = "../arko_framework/arko_workflows" }
arko_index = { path = "../arko_framework/arko_index" }
```

Override all five packages so the app and Arko use the same framework crates. The local versions
must match the requirements in `Cargo.toml`.

## App icon

The artwork in `assets/` has three levels of detail. The basic mark has an arch, a stem, and an
arrow. The next level adds nodes. The full mark includes thin links and a gap in the top of the
arch.

Icons at 48 px and above use `icon.svg` with its wide margin. At smaller sizes the margin would
leave little room for the mark, so the script scales it to fill the canvas.

In `assets/make-icons.py`, `CHOICE` selects a drawing for each size below 48 px (16, 20, 22, 24,
32, and 40 px). Each defaults to `d`. To use a different drawing at one size, change its letter
and rerun the script.

| Letter | Drawing |
|---|---|
| `d` | The full mark scaled to fill the canvas |
| `n` | The full mark scaled with its original margin |
| `e` | `d` with extra weight around each shape |
| `f` | The script fits the size, position, and weight of `e` to the pixel grid. It draws the result at 8 times the target size and averages the pixels to scale it down. |
| `g` | A variation on `f` that adds weight only to thin parts. The arrow shaft is a whole number of pixels thick and the nodes are slightly larger. |
| `a` | The arch, stem, and arrow only |
| `b` | `a` plus the nodes and the line through them |
| `c` | `b` on a rounded tile |

The hand-drawn candidates `a` to `c` are in `assets/icon-candidates/icon-<size>-<letter>.svg`.
The script generates `d` to `g` from `icon.svg`, so changes to the mark apply at every size.
`LOOK` sets the weight at each size. The numbers the script aligns to the pixel grid are next to
`LOOK`.
`icon-tile.svg` shows the full mark on a rounded tile.

After changing an SVG, run `python3 assets/make-icons.py` with `rsvg-convert` or `resvg` on your
`PATH`. Commit the generated files:

- `assets/icon.ico` (16, 20, 24, 32, 40, 48, 64, 128, and 256 px)
- `assets/icon-1024.png`
- The icons in `packaging/linux/icons`

Inspect small icons at their actual size. Scaling in an image viewer hides the sharp edges, so
turn off smoothing before you zoom in.

The binary embeds the 128 px icon for X11 windows (`src/chrome.rs`). The
screenshot tests use the 256 px icon as a sample image, so changing the artwork also changes the
transcript goldens.

## Source layout

| Path | What it holds |
|---|---|
| `src/main.rs`, `src/lib.rs` | Logging, startup, and app globals |
| `src/backend.rs`, `src/backend/` | Session storage, credentials, defaults, extensions, and worker profiles |
| `src/live.rs` | Running sessions and engine events |
| `src/workspace.rs` | Window panes, sheets, resizing, and actions |
| `src/sidebar.rs` | Session grouping, filtering, renaming, and deleting |
| `src/session_view.rs`, `src/composer.rs`, `src/dictation.rs` | Session controls, message input, attachments, and dictation |
| `src/transcript/` | Transcript rows, selection, navigation, and find |
| `src/status_bar.rs`, `src/workers_panel.rs`, `src/workers.rs` | Session statistics, the workers panel, and its worker list |
| `src/notify.rs`, `src/cache_reminders.rs` | Notices for turns, questions, workers, and cache expiry |
| `src/notifications.rs`, `src/notifications_panel.rs` | Notification history and the notifications panel |
| `src/settings_page.rs`, `src/settings_page/` | Settings pages and fields |
| `src/theme_picker.rs`, `src/appearance.rs` | Themes, previews, fonts, zoom, and motion |
| `src/prefs.rs`, `src/drafts.rs` | Saved preferences and message drafts |
| `src/commands.rs`, `src/menus.rs` | Commands, keyboard shortcuts, and menus |
| `src/paths.rs` | Data and log folders |
| `themes/` | Color themes bundled into the binary |
| `packaging/linux/` | The desktop entry and the icon sizes for Linux |
| `assets/`, `build.rs` | The icon artwork, the files generated from it, and the Windows resources |

## Platform windows

On macOS, the content extends under a transparent title bar. The traffic lights appear in the
app's bar and the menus in the system menu bar. Closing the last window leaves the app running.
Clicking the Dock icon opens a window.

On Windows, the app draws the title bar, menus, and window buttons. Windows handles dragging,
snapping, snap layouts on the maximize button, and Alt+F4. Release builds start without a console.

On Linux, the app draws the frame, title bar, menus, and window buttons. Floating windows also
have a shadow and resizable edges.

Wrap title bar buttons and menus in `title_bar_item` so clicks don't start a window drag.

## Words in the app

Use the fewest words that keep the meaning. Omit anything the user can already see in the
surrounding labels or the state of the app. One word can replace a sentence. For example, use
"Pending" for a note the agent hasn't read.

Keep every fact the reader needs. Write plain sentences. Instead of joining clauses with colons or
semicolons, use periods, commas, or "so".

## Commit messages

Start the subject with the area followed by a sentence. For example, `sidebar: Enter opens the
first match of the filter`. Explain what changes for the user and why in the body.

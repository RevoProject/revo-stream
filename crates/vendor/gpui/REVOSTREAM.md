# Vendored GPUI 0.2.2

Unmodified copy of the crates.io release (Apache-2.0, see `LICENSE-APACHE`)
without its examples and tests, except for the changes below, marked
`RevoStream`. The first three are in `src/window.rs`:

1. **No extra presents when rendering on the CPU.** GPUI repaints the window at
   the display's rate for a second after every input event. With a software
   renderer (no GPU with `VK_KHR_dynamic_rendering`, e.g. NVIDIA driver 470) that
   takes ten CPU cores for moving the mouse.
2. **`Window::set_ui_scale`.** Scales the whole interface at run time, which the
   "UI scale" accessibility setting needs and GPUI offers no API for.
3. **`Window::set_square_corners`.** Themes can ask for square corners, which
   would otherwise have to be decided in every view.
4. **The Windows frame is left to Windows** (`src/platform/windows/events.rs`).
   GPUI kept clicks on the title bar buttons and edges to itself, which only
   windows that draw their own title bar need.
5. **Wayland without server-side decorations**
   (`src/platform/linux/wayland/window.rs`). `window_decorations` said the
   desktop draws the frame although GNOME had not offered to.
6. **Cheap pixels inside boxes and pictures**
   (`src/platform/blade/shaders.wgsl`, `plain_area`). Away from borders and round
   corners the pixel shader no longer reads the whole description of the box.

7. **Text that uses the parts of a pixel** (`lcd` in `src/text_system.rs`,
   `src/platform/linux/text_system.rs`, and `src/platform/blade`). On X11 with
   `Xft.rgba` set to `rgb` or `bgr`, as other programs have it. Gray smoothing alone
   blurs small text. The contrast correction of gray text stays on for it: sharper
   than in other programs, and preferred by the user over the plain look of Cairo.
   Everywhere else text is drawn as before.
8. **Windows that open in full screen on X11** (`toggle_fullscreen` in
   `src/platform/linux/x11/window.rs`). GPUI asked for it before the window was
   shown, which window managers ignore, and they chose the monitor themselves.
9. **`X11_WINDOW_ICON`** (`src/platform.rs`, `src/platform/linux/x11/window.rs`).
   Without a desktop entry, as in the portable package, the desktop knows no icon.
10. **ashpd 0.14 and oo7 0.7** (`Cargo.toml`, `src/platform/linux/platform.rs`). The
   versions GPUI asks for bring a zbus with RUSTSEC-2026-0724.

Two literals in `src/taffy.rs` are also typed, which newer compilers ask for.

Drop the copy and the `[patch.crates-io]` entry in `crates/revo-gpui/Cargo.toml`
when a GPUI release covers them.

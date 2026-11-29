# Vendored GPUI 0.2.2

Unmodified copy of the crates.io release (Apache-2.0, see `LICENSE-APACHE`)
without its examples and tests, except for three changes in `src/window.rs`, both
marked `RevoStream`:

1. **No extra presents when rendering on the CPU.** GPUI repaints the window at
   the display's rate for a second after every input event. With a software
   renderer (no GPU with `VK_KHR_dynamic_rendering`, e.g. NVIDIA driver 470) that
   takes ten CPU cores for moving the mouse.
2. **`Window::set_ui_scale`.** Scales the whole interface at run time, which the
   "UI scale" accessibility setting needs and GPUI offers no API for.
3. **`Window::set_square_corners`.** Themes can ask for square corners, which
   would otherwise have to be decided in every view.

Two literals in `src/taffy.rs` are also typed, which newer compilers ask for.

Drop the copy and the `[patch.crates-io]` entry in `crates/revo-gpui/Cargo.toml`
when a GPUI release covers them.

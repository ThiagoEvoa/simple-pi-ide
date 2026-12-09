# simple-pi-ide

Simple Pi IDE for macOS, built with [GPUI](https://gpui.rs) (Rust-only UI, no WebView).

## Run on macOS

```sh
cargo run
```

This opens the Simple Pi IDE window with a sidebar placeholder and an empty
workspace (no chat selected). Dependencies are pinned in `Cargo.lock`.

Requires the Rust toolchain (rustup) and the Xcode command line tools. The app
uses GPUI's `runtime_shaders` mode, so no separate Metal Toolchain component is
needed.

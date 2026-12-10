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

## Pi readiness (SPI-014)

In an available project, open **New Chat**, write a draft, and choose **Send**.
This milestone checks Pi configuration only; it does **not** submit the draft,
validate credentials against a remote provider, or create a saved Pi session.
Running/rendering the first chat belongs to SPI-015.

The app discovers `pi` on its inherited `PATH` and starts
`pi --mode rpc --no-session` in the selected working folder. Pi retains control
of its inherited settings, provider configuration, and project trust; the IDE
never adds approval flags, reads credentials, or starts its own sign-in flow.
Missing/unlaunchable Pi, unavailable configured provider/model, startup/protocol
failure, and timeout have distinct guidance. Fix installation/configuration in
Pi, then retry **Send**; the draft remains editable and is never consumed by a
readiness check. RPC `get_state` and `get_available_models` establish configured
availability, not whether a key is still valid remotely.

### Behavior checks

```sh
cargo fmt --all -- --check
cargo clippy --workspace --all-targets
cargo test --workspace
# Requires actual Pi on PATH; uses disposable HOME/config and no inherited keys:
cargo test --test behavior spi014_actual_pi_without_credentials_respects_trust_and_retains_draft -- --ignored --nocapture
```

The default suite drives production GPUI Send/composer actions using disposable
executable fixtures (missing Pi, unusable provider, retries, safe error handling,
timeout/child cleanup). The opt-in check uses actual Pi, generated settings and
empty auth, verifies untrusted extensions are skipped, then verifies an explicitly
saved disposable Pi trust decision is respected on retry. It never uses real
user config or makes a provider request. Native window rendering and VoiceOver
remain separate from the GPUI test backend.

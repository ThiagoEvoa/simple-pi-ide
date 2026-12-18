<h1 align="center">Simple Pi IDE</h1>

<p align="center"><b>Your Pi coding sessions, in a native Mac workspace.</b><br>
A lightweight desktop interface for <a href="https://pi.dev">Pi</a>, built with
<a href="https://gpui.rs">GPUI</a> and Rust. No WebView.</p>

<p align="center"><a href="https://github.com/ThiagoEvoa/simple-pi-ide/releases/latest"><b>Download the Mac app</b></a>
· <a href="#build-from-source"><b>Build from source</b></a><br>
<sub>Choose how to install. Both options use your existing Pi setup.</sub></p>

<p align="center"><img src="docs/app.png" width="960" alt="Simple Pi IDE on macOS, showing the Chat and Projects sidebar, a conversation with a streamed reply, and the message composer with model and thinking controls."></p>

Simple Pi IDE brings your projects and Pi conversations into one native macOS
window. Add a project, start a chat, and work with Pi without switching between
terminal sessions. Use the permanent **Chat** section for conversations that
don't belong to a project.

- **Keep conversations organized.** Browse projects and chats in the sidebar,
  reopen saved Pi sessions, and keep unsent drafts across app restarts.
- **Work in parallel.** New chats in eligible Git projects get their own
  worktrees, so working copies stay separate. Non-Git folders use the selected
  folder directly, with an explicit isolation notice.
- **Follow the work.** Read streaming responses, inspect tool arguments and
  results, and stop the selected chat while other chats keep running.
- **Use your Pi setup.** Choose a model and thinking level per chat. Pi owns
  provider configuration, authentication, and saved conversation history.

Worktrees isolate working copies, not permissions: they are **not a security
sandbox**. Model requests use your configured Pi provider; the native interface
does not mean inference runs locally.

## Install

**Choose one installation method—you do not need to do both.**

| Method | Best for | What you need |
| --- | --- | --- |
| **[Download the app](#download-for-macos-apple-silicon)** — recommended | Use the app without compiling anything | Apple Silicon (M1 or newer), macOS 12+, and a one-time macOS security override for the unsigned download. No Rust toolchain required. |
| **[Build from source](#build-from-source)** | Develop the app, customize it, or build for an Intel Mac | Rust, Git, and Apple's Xcode Command Line Tools; compile and launch from Terminal. |

**Both methods require Pi, Node.js, Git, and a configured Pi provider.** The app
download does not bundle Pi. Follow [Set up Pi](#set-up-pi) for either method.

### Download for macOS (Apple Silicon)

[**Download the latest macOS app**](https://github.com/ThiagoEvoa/simple-pi-ide/releases/latest)
— choose **Simple-Pi-IDE-apple-silicon.dmg** under **Assets**.
Requires an **M1 or newer Mac running macOS 12 or later**. Intel users can build
from source below. No Rust toolchain is needed for the download.

1. Open the DMG and drag **Simple Pi IDE** to **Applications**.
2. Install Pi and configure your provider using [Set up Pi](#set-up-pi) below.
   Node.js and Git are also required; Rust and Xcode are not needed for the
   prebuilt app itself. Git may prompt you to install Apple's Command Line Tools
   if it is not already available.
3. Open the app from Applications. These builds are **not Developer ID signed
   or notarized**, so macOS may block the first launch. After attempting to open
   it, go to **System Settings → Privacy & Security → Open Anyway** and confirm.
   On macOS 12, use **System Preferences → Security & Privacy → General**.
   Only bypass this warning for a download you trust.

The app loads your **zsh login configuration** so Finder launches can find Pi,
Node.js and Git. If they work in Terminal but not in the app, make their PATH
setup available in `~/.zprofile` (not only `~/.zshrc`), then quit and reopen the
app. Check the same environment with:

```sh
/bin/zsh -lc 'pi --version; node --version; git --version'
```

Existing Pi authentication is reused; Pi is not bundled with the download.

Each push to `main` triggers an automated build and publishes a new release if
successful. Releases are named with the app version only: the tag and release
title are `vX.Y.Z` (the current version is **v0.0.2**). An existing version's
tag is preserved, so bump the version in `Cargo.toml` before pushing to `main`
to publish a new release; a push whose version tag already exists stops the
release job with an error instead of renaming it. New pushes can cancel an
older build still in progress. These are **development snapshots**, not
manually tested stable releases. Releases include
`SHA256SUMS.txt`; run `shasum -a 256 Simple-Pi-IDE-apple-silicon.dmg` to compare
the downloaded file's checksum. There is no in-app updater: download a newer
DMG and replace the app when needed.

### Set up Pi

Pi must be available on the same terminal's `PATH`. If you already use Pi, check
`pi --version` before continuing. Otherwise, install it with
[Node.js](https://nodejs.org/) **22.19 or newer** and npm:

```sh
npm install -g --ignore-scripts @earendil-works/pi-coding-agent@1.9.0
pi --version
pi
```

Inside Pi, use `/login` to connect your provider and select a model, then exit Pi
before opening the IDE. See the [Pi documentation](https://pi.dev) for provider
setup.

The install command pins **Pi 1.9.0**, the version used for the project's broader
session and command checks. Saved-session discovery also supports **Pi 1.10.x**;
that is not a claim that every command has been verified on 1.10.x.

### Build from source

Use this instead of the DMG if you want to develop the app or build for an Intel
Mac. Set up Pi as described above, then install the
[Rust toolchain](https://rustup.rs), Git, and Apple's Xcode Command Line Tools.
If the Command Line Tools are not already installed:

```sh
xcode-select --install
```

GPUI uses runtime Metal shaders, so a separate Metal Toolchain component is not
needed.

Build and launch:

```sh
git clone https://github.com/ThiagoEvoa/simple-pi-ide.git
cd simple-pi-ide
cargo run --locked --release --bin simple-pi-ide
```

The first run compiles the app and its dependencies. Later, launch the built
binary from the same terminal environment:

```sh
./target/release/simple-pi-ide
```

Before opening a pull request or publishing a macOS snapshot, run the shared
fast verification gate; it aggregates every failure and exits non-zero if any
check fails:

```sh
bash scripts/fast-checks.sh
```

### Start a conversation

1. Click **+** beside **Projects** and choose a working folder, or use **+** beside
   **Chat** for a standalone conversation.
2. Create a project chat with the project's **+** button. Check the selected model
   and thinking level, write a message, and choose **Send**.
3. Expand tool entries to inspect their details. Use **Stop** or **Esc** to stop
   the selected running chat.

The IDE starts `pi --mode rpc` in the chat's working folder. Configure providers
and credentials in Pi, not in the IDE. Close a saved session in other Pi or IDE
instances before reopening it here; external writers cannot be detected.

For detailed behavior, development checks, compatibility notes, and known
limitations, see [Behavior and verification](docs/behavior-and-verification.md).
For view/runtime ownership, persistence, transport, and storage invariants,
see the [Architecture guide](docs/architecture.md).

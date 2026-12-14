<h1 align="center">Simple Pi IDE</h1>

<p align="center"><b>Your Pi coding sessions, in a native Mac workspace.</b><br>
A lightweight desktop interface for <a href="https://pi.dev">Pi</a>, built with
<a href="https://gpui.rs">GPUI</a> and Rust. No WebView.</p>

<p align="center"><a href="#install"><b>Install on macOS</b></a><br>
<sub>Built from source. Bring your existing Pi setup.</sub></p>

<p align="center"><img src="docs/app.png" width="960" alt="Simple Pi IDE on macOS, showing the project and chat sidebar, a new chat workspace, and the message composer with model and thinking controls."></p>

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

**macOS · build from source.** The app currently runs from a local Rust build;
these instructions do not require a DMG or app bundle.

### 1. Prepare your Mac

Install the [Rust toolchain](https://rustup.rs), Git, and Apple's Xcode Command
Line Tools. If the Command Line Tools are not already installed:

```sh
xcode-select --install
```

GPUI uses runtime Metal shaders, so a separate Metal Toolchain component is not
needed.

### 2. Set up Pi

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

### 3. Build and launch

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

### 4. Start a conversation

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

<p align="center">
  <img src="assets/linux/hicolor/128x128/apps/editar.png" width="96" alt="EditAR logo">
</p>

<h1 align="center">EditAR</h1>

<p align="center">
  A fast code editor for the desktop, with coding agents that see what you see and help before you ask.
</p>

<p align="center">
  <a href="https://github.com/znxr/EditAR/releases/latest">Download</a> ·
  <a href="#keyboard">Keyboard</a> ·
  <a href="#agents">Agents</a> ·
  <a href="CHANGELOG.md">Changelog</a>
</p>

![EditAR with a project open](docs/images/editor.png)

EditAR is written in Rust on [GPUI](https://gpui.rs), the GPU-drawn UI framework behind
the Zed editor. It opens at once and keeps up with a 144 Hz screen while you scroll,
type and move panels.

## Download

| System | File |
|---|---|
| Linux (x86_64) | `EditAR-<version>-x86_64.AppImage` |
| macOS 12 or later (Apple silicon) | `EditAR-<version>-macos-arm64.dmg` |
| Windows 10 or later (x64) | `EditAR-<version>-windows-x64-setup.exe` |

Get them from the [latest release](https://github.com/znxr/EditAR/releases/latest).
EditAR looks for new versions when it starts and every few hours, verifies each
download's signature and checksum, and puts the previous version back if the new one
fails to open. You can turn the check off in Settings › About.

**Linux.** Make the file executable and open it. The first time, EditAR adds itself to
your applications menu.

```bash
chmod +x EditAR-*-x86_64.AppImage
./EditAR-*-x86_64.AppImage
```

**macOS.** Open the disk image and drag EditAR into Applications. EditAR is not notarized
by Apple, so the first time macOS refuses to open it: go to System Settings › Privacy &
Security, click **Open Anyway** next to EditAR, and confirm.

**Windows.** Run the setup. By default it installs for your user only, without
administrator rights, and can add the `editar` command to your PATH. EditAR is not signed,
so SmartScreen may warn you: click **More info**, then **Run anyway**.

## What it does

**Edit.** Highlighting for more than 40 languages, several cursors, folding, minimap,
sticky scroll, snippets of the language server, and an optional Vim mode. Unsaved changes
survive a crash, and every file keeps its local history.

**Understand.** Language servers, formatters and linters install with one click and start
when they are needed. Go to definitions, references, implementations and symbols, rename
across the project, and fix problems from the list.

**Git.** Stage a file or a single change, commit, switch branches, stash, and browse a graph
of the whole history. Blame, file history and comparison with any branch are one shortcut
away.

**Work with several projects.** One window holds as many projects as you want, each with its
own Git, servers, search and API requests.

**Everything around the code.** Terminal with tabs and splits, API client, Docker containers,
Markdown preview with math and diagrams, image viewer, forms for `.env`, JSON, YAML and TOML
files, and a toolbox of converters.

**Yours.** Themes, accent colors, density, glass (Linux and macOS) and a layout you can move around. Settings,
themes and shortcuts come over from VS Code, Zed and JetBrains.

## Agents

The side panel talks to Claude Code, Codex, Gemini CLI, OpenCode, or any agent that speaks the
[Agent Client Protocol](https://agentclientprotocol.com). It uses the account you already have
in each one. Agents can read what is on your screen, open files, run commands in a terminal you
can see and use the API client, and they ask before they do something you have not allowed.

When a change of yours breaks other files, EditAR notices and offers to fix them while you keep
going. You can review it, undo it or turn it off.

## Keyboard

Everything works without a mouse. `F1` opens every command, and Settings › Keyboard shortcuts
changes any of them or starts from the ones of VS Code, Zed or JetBrains.

| | Linux and Windows | macOS |
|---|---|---|
| Go to a file | `Ctrl+P` | `⌘P` |
| Command palette | `F1` | `F1` |
| Terminal | `Ctrl+J` | `⌘J` |
| Agent | `Ctrl+Alt+B` | `⌘⌥B` |
| Search in the project | `Ctrl+Shift+F` | `⌘⇧F` |
| Source control | `Ctrl+Shift+G` | `⌃⇧G` |

## The `editar` command

Install it from Settings › About (on Windows, the setup offers it).

```bash
editar .
editar src/main.rs:42
editar --diff old.txt new.txt
git config --global core.editor "editar --wait"
```

## Your data

| System | Settings | Everything else |
|---|---|---|
| Linux and macOS | `~/.config/editar` | `~/.local/share/editar`, `~/.local/state/editar`, `~/.cache/editar` |
| Windows | `%APPDATA%\EditAR` | `%LOCALAPPDATA%\EditAR` |

EditAR has no telemetry and no account. It goes online to look for updates, to download the
servers and agents you install, to show the GitHub pictures of commit authors (Settings › Git
turns them off), and for what you ask it to do.

## Build from source

You need the stable Rust toolchain. On Linux, also the libraries GPUI links against; on Debian
or Ubuntu:

```bash
sudo apt install build-essential clang libclang-dev pkg-config libdbus-1-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libx11-xcb-dev libwayland-dev \
  libvulkan-dev libfontconfig-dev libfreetype-dev libzstd-dev libbrotli-dev
```

Then:

```bash
cargo run --release
```

The installers are built by `packaging/linux/build-appimage.sh`, `packaging/macos/build-dmg.sh`
and `packaging/windows/editar.iss`, and released by `.github/workflows/release.yml`.

## License

[MIT](LICENSE). Geist and Geist Mono are under the OFL 1.1, and the icons are from Lucide (ISC).

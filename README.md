<p align="center">
  <img src="assets/fletch.svg" width="96" alt="Fletch logo">
</p>

<h1 align="center">Fletch</h1>

Fast, lightweight, local-first command palette for Linux and Windows — app launcher, clipboard hub, window switcher, and script runner in one native desktop app.

![Fletch showing search results for apps, scripts and windows](screenshots/search.png)

## Features

- **Unified search**: launch apps, switch open windows, and find files from a single fuzzy prompt.
- **Instant tools**: calculator, unit conversions, color previews, timestamps, direct URLs, and `!bangs` web search.
- **Clipboard history**: text and image capture with side-by-side previews, pinning, and quick paste. On GNOME with Wayland, new entries are picked up when you open Fletch. Wayland needs `wl-clipboard`, which the cargo and `.tar.gz` installs do not add.
- **Script runner**: add, edit, and run custom scripts with live streaming output and interactive terminal prompts. A notification tells you when a script needs your input (including multi-line TUI prompts) while Fletch is hidden.
- **Themes & accents**: dark, light, and system themes with monochrome and color accent presets.
- **Low overhead**: native background daemon with system tray, automatic restart after package updates, and minimal memory usage.

## Install

- **Debian / Ubuntu / Mint / Pop!_OS (APT)**:
  ```bash
  curl -fsSL https://novakr12.github.io/packages/pubkey.gpg | sudo gpg --dearmor -o /usr/share/keyrings/novakr12.gpg
  echo "deb [signed-by=/usr/share/keyrings/novakr12.gpg] https://novakr12.github.io/packages/apt stable main" | sudo tee /etc/apt/sources.list.d/novakr12.list
  sudo apt update && sudo apt install fletch
  ```
- **Arch / CachyOS / EndeavourOS / Manjaro (pacman)**:
  ```bash
  curl -fsSL https://novakr12.github.io/packages/pubkey.gpg | sudo pacman-key --add -
  sudo pacman-key --lsign-key "$(curl -fsSL https://novakr12.github.io/packages/pubkey.gpg | gpg --show-keys --with-colons | awk -F: '$1 == "fpr" { print $10; exit }')"
  printf '\n[novakr12]\nServer = https://novakr12.github.io/packages/arch/$arch\n' | sudo tee -a /etc/pacman.conf
  sudo pacman -Syu fletch
  ```
- **NixOS / Nix (Flake)**: `nix run github:novakr12/fletch` (or add `github:novakr12/fletch` as a flake input)
- **Fedora (COPR)**: `sudo dnf copr enable novakr12/fletch && sudo dnf install fletch` (see [`packaging/README.md`](packaging/README.md))
- **Direct downloads**: `.deb`, Linux `.tar.gz`, and Windows installer/portable `.zip` on [Releases](https://github.com/novakr12/fletch/releases)
- **Cargo**: `cargo install --path . --force`

## Quick Setup

- **Linux**: run `fletch --daemon` on login (or `systemctl --user enable --now fletch.service`), then bind hotkeys in your desktop or compositor to `fletch --toggle` and `fletch --clipboard`. For floating window rules, match app ID `io.github.novakr12.Fletch`.
- **Windows**: the installer can start Fletch at sign-in and automatically registers `Alt+Space` (falling back to `Ctrl+Alt+Space`).

Run `fletch --help` for all CLI flags (`--toggle`, `--show`, `--clipboard`, `--add-script`, `--reload`, `--quit`).

## Shortcuts

| Keys | Action |
| --- | --- |
| `↑` / `↓`, `Ctrl+J` / `Ctrl+K` | Move selection |
| `Enter` | Open / copy selected item (press twice to restart, shut down or log out) |
| `Tab` | Cycle filter (`All` / `Apps` / `Windows` / `Files` / `Scripts`) |
| `Alt+V` / `Alt+1`–`9` | Toggle clipboard / quick-copy entry |
| `Ctrl+Enter` | Pin clipboard item / reveal file |
| `Ctrl+E` / `Ctrl+Delete` | Edit / delete script (press twice to delete) |
| `Ctrl+,` / `Esc` | Open settings / back or hide |

## Scripts

Add and edit scripts from the **Scripts** tab, via `fletch --add-script`, or by placing `.sh`, `.py`, `.js`, or `.ps1` files in `~/.config/fletch/scripts/` (`%APPDATA%\fletch\scripts\` on Windows). On Linux, `.ps1` files need PowerShell (`pwsh`). Optional `@fletch.*` header comments customize `title`, `description`, `mode` (`full`, `interactive`, `silent`, `terminal-window`), `arg`, and `timeout` in seconds (30 by default, up to 3600; `0` means no limit). Interactive scripts have no limit unless you set one. `terminal-window` opens the script in your own terminal, with full colors and no time limit, and keeps the window open when it ends. Scripts added with an older version keep their 30 second limit until you choose **No limit** in Edit.

While a script runs, its output fills the window, and `PgUp` / `PgDn` scroll it. Press `↑` / `↓` or `Tab`, or start typing, to get back to the results; the log then shrinks to a panel at the bottom. **Expand** and **Shrink** switch between the two sizes. Only one script with output runs at a time.

## Build from source

Requires Rust (edition 2024):

```bash
cargo build --release --locked
cargo test --workspace
```

## License

[AGPL-3.0-or-later](LICENSE)

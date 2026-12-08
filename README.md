<p align="center">
  <img src="assets/brand/rustwave-banner.jpg" alt="RustWave Banner" width="760" />
</p>

# RustWave

**RustWave** is an unofficial, **pure-Rust fork and rewrite** of [**LastWave-Desktop**](https://github.com/Clash-Projects/LastWave-Desktop) for Linux — rebuilt from the ground up with zero Electron, zero WebView, and zero `libmpv`.

Built as a modular Cargo workspace using `iced` (Wayland & X11 GPU/software rendering), `symphonia` (audio decoding), `cpal` (PipeWire/ALSA playback), `biquad` (10-band Parametric EQ + AutoEQ), `rusqlite` (local SQLite persistence), and `zbus` (D-Bus MPRIS2).

Maintained by [@elyxified](https://github.com/elyxified). Full credit for the original design, UX, stream/lyrics architecture, and Jam backend goes to the **LastWave** team and contributors ([Clash-Projects/LastWave-Desktop](https://github.com/Clash-Projects/LastWave-Desktop)).

---

## Features

- **YouTube Music Streaming & Radio**: Editorial Home shelves, categorized search (`Songs`, `Albums`, `Artists`, `Playlists`), album/artist/playlist browsing, Next Up radio, and multi-client InnerTube resolution with automatic fallback and expired-stream cache recovery.
- **Pure-Rust Audio Engine**: Wait-free real-time `cpal` callback with 4-point Catmull-Rom resampling, bounded 16 MiB sliding-window PCM streaming (even for Hi-Res local FLACs), playback speed control, 10-band Parametric EQ + presets + headphone AutoEQ profiles, bit-perfect mode evaluation, and device selection.
- **Synced & Karaoke Lyrics**: Multi-provider lyrics pipeline with selector pill, line-sync, word-by-word and character-by-character sweep, centered auto-scrolling Full-Screen lyrics view with drag-to-browse, plus optional offline lyrics embedding on downloads.
- **Spotify Playlists & Account Library (`sp_dc`)**:
  - Paste any public Spotify, Apple Music, or YouTube Music playlist URL to match and import tracks automatically.
  - Connect your Spotify `sp_dc` cookie in **Settings → Integrations** (TOTP session exchange + Pathfinder GraphQL) to browse and import your **Liked Songs** and **private Spotify playlists**.
- **Jam Rooms**: Real-time WebSocket collaborative & host-only listening rooms with queue sharing and chat.
- **Linux Desktop Integration**:
  - **MPRIS2 (`org.mpris.MediaPlayer2.rustwave`)**: Live `PropertiesChanged` & `Seeked` signals for **Noctalia Shell**, **KDE Plasma Media Player**, GNOME, and `playerctl`.
  - **Noctalia Live Color Sync**: Auto-detects and hot-reloads colors from Noctalia/Matugen/KDE color schemes (`~/.config/noctalia/colors.json`, `~/.cache/noctalia/colors.json`, `~/.config/quickshell/noctalia-shell/colors.json`, `~/.local/share/color-schemes/Noctalia.colors`, GTK color CSS).
  - **Discord Rich Presence**: Persistent IPC worker supporting native, Flatpak (`com.discordapp.Discord`, Vesktop), and Snap Discord sockets with track timestamps.
- **Local Library, Downloads, Podcasts, Last.fm & UI Customizability**: Resizable sidebar panels, Liked Songs, listening stats, lossless BYOS addons, and `Ctrl+K` Command Palette.

---

## Quick Start (All Linux Distros & Launchers)

### 1. Install system build dependencies

RustWave compiles cleanly against standard system packages on all major Linux distributions:

#### Fedora / Nobara / Bazzite (KDE Plasma + Workstation)
```bash
sudo dnf install -y \
  rust cargo gcc pkgconf-pkg-config \
  sqlite-devel alsa-lib-devel \
  wayland-devel libxkbcommon-devel \
  mesa-libEGL-devel vulkan-loader-devel \
  google-noto-sans-fonts google-noto-sans-devanagari-fonts google-noto-emoji-color-fonts \
  desktop-file-utils appstream
```
*(PipeWire audio works out of the box via Fedora's `pipewire-alsa` integration. The `google-noto-*` packages ensure non-Latin scripts like Hindi/CJK and emojis render cleanly.)*

#### Arch Linux / CachyOS / EndeavourOS
```bash
sudo pacman -S --needed \
  rust base-devel pkgconf \
  sqlite alsa-lib \
  wayland libxkbcommon \
  mesa vulkan-icd-loader \
  noto-fonts noto-fonts-emoji \
  desktop-file-utils appstream
```

#### Ubuntu / Debian / Linux Mint / Pop!_OS
```bash
sudo apt update && sudo apt install -y \
  cargo rustc build-essential pkg-config \
  libsqlite3-dev libasound2-dev \
  libwayland-dev libxkbcommon-dev \
  libegl1 libvulkan1 mesa-vulkan-drivers \
  fonts-noto-core fonts-noto-color-emoji \
  desktop-file-utils appstream
```
*(If your Ubuntu/Debian repo has an older `rustc`, install current Rust via [rustup.rs](https://rustup.rs/) instead — workspace uses Rust edition `2024`.)*

#### openSUSE Tumbleweed / Leap
```bash
sudo zypper install -y \
  rust cargo gcc pkg-config \
  sqlite3-devel alsa-devel \
  wayland-devel libxkbcommon-devel \
  libvulkan1 desktop-file-utils AppStream
```

#### Nix / NixOS (`nix-shell`)
```bash
nix-shell -p rustc cargo pkg-config sqlite alsa-lib wayland libxkbcommon vulkan-loader libGL desktop-file-utils
```

---

### 2. Clone, Build & Install into Your Application Launcher

```bash
git clone https://github.com/elyxified/rustwave.git
cd rustwave
chmod +x packaging/linux/install.sh packaging/linux/uninstall.sh
./packaging/linux/install.sh
```

What `./packaging/linux/install.sh` does:
1. Compiles the optimized release binary (`cargo build --release --bin rustwave`).
2. Installs the binary to `~/.local/bin/rustwave`.
3. Installs [`packaging/linux/rustwave.desktop`](packaging/linux/rustwave.desktop) into `~/.local/share/applications/rustwave.desktop` using the full executable path (so GUI launchers always find it even if `~/.local/bin` is not in your graphical session `$PATH`).
4. Installs multi-size `hicolor` icons (`48x48` through `1024x1024`) and AppStream metadata (`~/.local/share/metainfo/app.rustwave.RustWave.metainfo.xml`).
5. Refreshes desktop, icon, and KDE Plasma launcher caches (`update-desktop-database`, `gtk-update-icon-cache`, `kbuildsycoca6` / `kbuildsycoca5`).

RustWave will immediately appear as **RustWave** in:
- **KDE Plasma Kickoff & KRunner (`Alt+Space`)**
- **Noctalia Launcher**
- **GNOME Application Grid**, **XFCE Whisker Menu**, **Cinnamon**, **MATE**
- **Rofi**, **Fuzzel**, **Wofi**, **Walker**, **Tofi**, **Anyrun**

#### System-wide installation (optional, all users)
```bash
sudo ./packaging/linux/install.sh --system
```
Installs under `/usr/local/bin/rustwave` and `/usr/local/share/...`.

#### Run without installing
```bash
cargo run --release --bin rustwave
```

#### Update RustWave (keeps playlists, settings & Spotify session)
Run inside your cloned `rustwave` directory (close and reopen RustWave afterward so the new binary loads):

```bash
# For normal --user installs (~/.local):
cd ~/rustwave && git pull && chmod +x packaging/linux/install.sh packaging/linux/uninstall.sh && ./packaging/linux/install.sh

# For system-wide --system installs (/usr/local):
cd ~/rustwave && git pull && chmod +x packaging/linux/install.sh packaging/linux/uninstall.sh && sudo ./packaging/linux/install.sh --system
```

#### Uninstall
From inside your cloned `rustwave` directory:
```bash
cd ~/rustwave && ./packaging/linux/uninstall.sh        # or with sudo --system for system install
```
Or, if you deleted the cloned folder (`--user` install):
```bash
rm -f ~/.local/bin/rustwave ~/.local/share/applications/rustwave.desktop ~/.local/share/metainfo/app.rustwave.RustWave.metainfo.xml ~/.local/share/icons/hicolor/*/apps/rustwave.png
```
*(Add `rm -rf ~/.local/share/rustwave` if you also want to erase saved settings, database, and cache.)*

---

## Fedora + KDE Plasma + Noctalia Setup Guide

1. **Application Icon & Taskbar Matching**:
   RustWave sets Wayland `application_id = "rustwave"` and `StartupWMClass=rustwave`, matching `rustwave.desktop` and `DesktopEntry="rustwave"` over D-Bus so KDE Plasma's Task Manager (Wayland & X11) groups windows and pins cleanly.
2. **Noctalia Live Colors**:
   - Open RustWave → **Settings → Appearance** and select **Noctalia**.
   - RustWave automatically watches Noctalia's palette files (`~/.config/noctalia/colors.json`, `~/.cache/noctalia/colors.json`, `~/.config/quickshell/noctalia-shell/colors.json`, `~/.local/share/color-schemes/Noctalia.colors`).
   - Clicking **Reload** or changing your Noctalia wallpaper/theme live-updates RustWave's colors.
3. **Noctalia / KDE Media Controls (MPRIS2)**:
   - Enabled by default (`org.mpris.MediaPlayer2.rustwave` in **Settings → Integrations**).
   - Emits live `PropertiesChanged` and `Seeked` D-Bus signals so Noctalia's media bar/widget and KDE's Media Player applet stay synced cleanly.

---

## Window Managers & Graphics Fallback Tips

RustWave uses `iced` (`0.13`), which supports both **Wayland** and **X11** (Hyprland, Sway, Niri, River, i3, bspwm, AwesomeWM, KDE Plasma, GNOME, XFCE, Cosmic).

If you run a minimal WM or virtual machine without working Vulkan drivers and hit a window creation error:
- Force OpenGL backend:
  ```bash
  WGPU_BACKEND=gl rustwave
  ```
- Force pure-CPU software renderer (`tiny-skia`, works on any X11/Wayland compositor without GPU drivers):
  ```bash
  ICED_BACKEND=tiny-skia rustwave
  ```
- Force XWayland if running Wayland with compositor quirks:
  ```bash
  WAYLAND_DISPLAY= rustwave
  ```

---

## Optional Integrations Setup

### Spotify Private Playlists & Liked Songs (`sp_dc`)
1. Log in to [open.spotify.com](https://open.spotify.com) in your browser.
2. Open DevTools (`F12` / `Ctrl+Shift+I`) → **Application** (Chromium) or **Storage** (Firefox) → **Cookies** → `https://open.spotify.com`.
3. Copy the **`sp_dc`** cookie value (you can paste either the raw token, `sp_dc=...`, or the whole copied row).
4. In RustWave: go to **Settings → Integrations → Spotify Web Token (`sp_dc`)**, paste it, and click **Connect Spotify**.
5. Open **Playlists** to browse and import your Liked Songs and private playlists.

### Discord Rich Presence
- Toggle in **Settings → Integrations**. Works with native Discord, Flatpak (`com.discordapp.Discord`, `dev.vencord.Vesktop`), and Snap (`snap.discord`).

### Last.fm Scrobbling
- Configure your Last.fm API key, secret, and session in **Settings → Last.fm**.

---

## Local Data Paths

RustWave stores user data in `${XDG_DATA_HOME:-~/.local/share}/rustwave/`:
- `rustwave.db` — SQLite library, playlists, liked songs, exclusions, stream & lyrics caches (automatically migrates existing `lastwave` DB/prefs on first launch if present)
- `preferences.json` — all `lw_*` settings, theme, EQ, and integration credentials
- `downloads/` — downloaded offline audio tracks (customizable in **Settings → Downloads**)

---

## Workspace Crates

| Crate | Responsibility |
| --- | --- |
| [`lastwave-core`](crates/lastwave-core) | Track/quality models, themes + Noctalia palette loader, SQLite schema (`AppDatabase`), `Prefs`, artist credit parser |
| [`lastwave-innertube`](crates/lastwave-innertube) | YouTube Music InnerTube API client & track matcher |
| [`lastwave-audio`](crates/lastwave-audio) | `cpal` output, `symphonia` streaming decoder, 4-point Catmull-Rom resampler, `biquad` 10-band Parametric EQ + AutoEQ |
| [`lastwave-services`](crates/lastwave-services) | Multi-provider synced/word/char lyrics, Spotify `sp_dc` TOTP + Pathfinder API, playlist importer, Last.fm, MPRIS2, Discord RPC, Jam WebSocket rooms, podcasts, `lofty` scanner |
| [`lastwave-app`](crates/lastwave-app) | Pure-Rust `iced` desktop UI (`rustwave` binary) |

## Credits & License

- **Upstream / Inspiration**: RustWave is a pure-Rust fork/reimplementation of [**LastWave-Desktop**](https://github.com/Clash-Projects/LastWave-Desktop) by **Clash-Projects** and its contributors. Full credit to LastWave for the original desktop application design, InnerTube/lyrics pipeline concepts, Spotify `sp_dc` approach, themes, and Jam infrastructure.
- **Maintainer**: [elyxified](https://github.com/elyxified) (`elyxified@gmail.com`)
- **License**: [GPL-3.0-or-later](LICENSE)

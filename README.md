<div align="center">

<img src="assets/app-icons/128x128@2x.png" width="112" alt="Resonance icon">

# Resonance

**A fast, good-looking music player for Navidrome and other Subsonic servers.**

Native Rust, GPU-rendered at your monitor's full refresh rate. No Electron, no webview.

[Download](https://github.com/C1ht/Resonance/releases/latest) · [Features](#features) · [Install](#install) · [Build from source](#build-from-source)

<img src="docs/screenshots/home.png" alt="Home, with the queue open" width="900">

</div>

## Screenshots

| Now Playing with synced lyrics | Album page (light theme) |
|---|---|
| <img src="docs/screenshots/now-playing.png" alt="Now Playing with lyrics"> | <img src="docs/screenshots/album-light.png" alt="Album page in light mode"> |

## Features

**Playback**
- Native audio engine (symphonia + cpal): FLAC, ALAC, MP3, AAC, Opus, Vorbis, WAV, AIFF
- Gapless playback, and **crossfade** (2 to 12 s) that keeps consecutive album tracks gapless
- **10-band equalizer** with presets, heard instantly while you drag
- ReplayGain (track or album), playback speed, output device picker, mute
- **Sleep timer** (15 min to 2 h, or end of the song) with a gentle fade-out
- Internet radio, plus **Find stations** from the radio-browser.info directory
- Endless stations and daily mixes built from your listening

**Lyrics and Now Playing**
- Synced lyrics with word-by-word highlighting, an Apple-Music-style line cascade and glowing held words
- Online lyrics from LRCLIB when your server has none
- A moving, blurred cover-art backdrop

**Library**
- Home with about twenty sections: quick picks, made for you, recently played, rediscover, genres, decades and more
- Albums, artists, songs, genres, favourites, recently added, most played
- **Folder browsing** for libraries whose tags don't tell the whole story
- Search with **Songs / Albums / Artists** filters
- Playlists: create, rename, reorder by drag, add songs from search or recommendations, **undo** removals
- Star ratings, favourites, song info, multi-disc albums with disc headings
- **Offline downloads** that play without a server

**Desktop**
- Media keys and MPRIS, desktop notifications on song change
- **Tray icon** (optional): keep the music playing with the window closed
- **Mini player** window (Ctrl+M)
- **Discord** "Listening to" status (optional)
- Last.fm, Libre.fm or any compatible scrobbler, plus server scrobbling
- AudioMuse-AI integration for sonic similarity and text search
- Responsive from tiny side windows to ultrawide monitors; dark, light and system themes
- Multiple servers; only a token is stored, never your password

## Install

Download the file for your distribution from the **[latest release](https://github.com/C1ht/Resonance/releases/latest)**. All builds are for x86_64.

| Distribution | File | Install |
|---|---|---|
| Debian, Ubuntu, Mint, Pop!_OS, elementary | `resonance_<version>-1_amd64.deb` | `sudo apt install ./resonance_*_amd64.deb` |
| Fedora, RHEL, Rocky, Alma | `resonance-<version>-1.x86_64.rpm` | `sudo dnf install ./resonance-*.x86_64.rpm` |
| openSUSE | `resonance-<version>-1.x86_64.rpm` | `sudo zypper install ./resonance-*.x86_64.rpm` |
| Arch, EndeavourOS, Manjaro, CachyOS | `resonance-<version>-1-x86_64.pkg.tar.zst` | `sudo pacman -U ./resonance-*-x86_64.pkg.tar.zst` |
| Any distribution (no install) | `Resonance-<version>-x86_64.AppImage` | `chmod +x Resonance-*.AppImage && ./Resonance-*.AppImage` |
| Any distribution (per user) | `resonance-<version>-x86_64-linux.tar.gz` | extract it, then run `./install.sh` |

The Arch package can also be built from [`packaging/arch/PKGBUILD`](packaging/arch/PKGBUILD) with `makepkg -si`. Every release includes a `SHA256SUMS` file.

**Requirements**
- glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 or anything newer)
- A GPU with Vulkan drivers (`mesa-vulkan-drivers`, `vulkan-radeon` / `vulkan-intel`, or the NVIDIA driver)
- Wayland or X11
- A Subsonic-compatible server: [Navidrome](https://www.navidrome.org) (recommended), Gonic, Airsonic-Advanced and others

## Usage tips

- **Keyboard:** Space play/pause · Shift+←/→ previous/next · ←/→ seek · ↑/↓ volume · M mute · S shuffle · R repeat · F Now Playing · L lyrics · Q queue · Ctrl+F or / search · Ctrl+M mini player · Alt+←/→ back/forward. The full list is in Settings.
- **Keep the mini player on top (Hyprland):** Wayland doesn't let apps ask for that, so add a window rule:
  ```
  windowrule = float, pin, class:resonance-rust-mini
  ```
- **Discord status:** create an application at [discord.com/developers/applications](https://discord.com/developers/applications) (its name is what Discord shows after "Listening to"), then turn on *Settings → Desktop → Discord status* and paste its Application ID. Only the title, artist and album are shared, never cover links.
- **Tray icon:** turn it on in *Settings → Desktop*. It needs a tray host (KDE, waybar's tray module, or GNOME with the AppIndicator extension).
- **Where things are stored:** settings in `~/.config/resonance-rust/`, downloads in `~/.local/share/resonance-rust/offline/`.

## Build from source

You need a recent stable Rust toolchain (edition 2024) and the development headers for ALSA, xkbcommon and xcb.

```sh
# Debian / Ubuntu
sudo apt install build-essential pkg-config libasound2-dev libxkbcommon-dev libxkbcommon-x11-dev \
  libxcb1-dev libxcb-xkb-dev libx11-xcb-dev libwayland-dev libvulkan-dev libfontconfig-dev clang cmake
# Fedora
sudo dnf install gcc pkgconf alsa-lib-devel libxkbcommon-devel libxkbcommon-x11-devel libxcb-devel \
  wayland-devel vulkan-loader-devel fontconfig-devel clang cmake
# Arch
sudo pacman -S --needed base-devel rust alsa-lib libxkbcommon-x11 libxcb fontconfig wayland vulkan-icd-loader

git clone https://github.com/C1ht/Resonance.git
cd Resonance
cargo build --release              # the binary is target/release/resonance
./scripts/install-desktop.sh       # optional: install into ~/.local and your app launcher
```

`packaging/build-linux.sh` builds the .tar.gz, .deb, .rpm and AppImage the way the release workflow does.

## License

Resonance is licensed under the [Apache License 2.0](LICENSE). See [NOTICE](NOTICE) for attributions. The text input is adapted from GPUI's example (Apache-2.0), and the Mona Sans font is © GitHub under the [SIL Open Font License](assets/fonts/OFL.txt). Every release ships a `THIRD_PARTY_LICENSES.md` listing the licenses of all the Rust libraries in the binary.

Resonance is an independent project and isn't affiliated with Navidrome, Subsonic, Discord or Apple.

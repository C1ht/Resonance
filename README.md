<div align="center">

<img src="assets/app-icons/128x128@2x.png" width="112" alt="Resonance icon">

# Resonance

A native Linux desktop client for Navidrome and other Subsonic servers.

[![Release](https://img.shields.io/github/v/release/C1ht/Resonance?style=flat-square&label=release)](https://github.com/C1ht/Resonance/releases/latest)
[![License](https://img.shields.io/github/license/C1ht/Resonance?style=flat-square)](LICENSE)
![Platform](https://img.shields.io/badge/platform-linux%20x86__64-informational?style=flat-square)

---

**[<kbd> <br> Install <br> </kbd>](#install)**
**[<kbd> <br> Features <br> </kbd>](#features)**
**[<kbd> <br> Setup notes <br> </kbd>](#setup-notes)**
**[<kbd> <br> Build <br> </kbd>](#build-from-source)**

---

<img src="docs/screenshots/home.png" alt="Home, with the queue open" width="900">

</div>

## Features

- **Word-by-word lyrics.** When your lyrics only time each line, Resonance analyses the song's audio to find when each word is sung. If your server has no lyrics, they come from [LRCLIB](https://lrclib.net).
- **Search that ranks its own results.** Subsonic servers return matches in no useful order. Resonance orders them by how closely they match and how often you play them. It also merges duplicate copies of a song and still finds things when you make a typo.
- **Crossfade** (2–12 s) that keeps the gaps between tracks of the same album gapless, a **10-band equalizer**, ReplayGain, and a sleep timer that fades out.
- **Offline downloads** that play without the server.
- **Folder browsing** for libraries whose tags are incomplete.
- **Stations and daily mixes** built from your listening history, plus [AudioMuse-AI](https://github.com/NeptuneHub/AudioMuse-AI) for sonic similarity and text search if you run it.
- **Internet radio**, with search of the radio-browser.info station directory built in.
- Scrobbling (Last.fm, Libre.fm or any compatible service), Discord status, a tray icon and a mini player. All optional.
- Multiple servers. Resonance stores a salted token, never your password.

<div align="center">

| Now Playing | Search | Album (light theme) |
|---|---|---|
| <img src="docs/screenshots/now-playing.png" alt="Now Playing with synced lyrics"> | <img src="docs/screenshots/search.png" alt="Search results"> | <img src="docs/screenshots/album-light.png" alt="Album page in light mode"> |

</div>

## Install

Download the package for your distribution from the [latest release](https://github.com/C1ht/Resonance/releases/latest).

| Distribution | Command |
|---|---|
| Debian, Ubuntu and derivatives | `sudo apt install ./resonance_*_amd64.deb` |
| Fedora, RHEL, Rocky, Alma | `sudo dnf install ./resonance-*.x86_64.rpm` |
| openSUSE | `sudo zypper install ./resonance-*.x86_64.rpm` |
| Arch and derivatives | `sudo pacman -U ./resonance-*-x86_64.pkg.tar.zst`, or `makepkg -si` in [`packaging/arch`](packaging/arch/PKGBUILD) |
| Any (AppImage) | `chmod +x Resonance-*.AppImage && ./Resonance-*.AppImage` |
| Any (per user, no root) | extract `resonance-*-x86_64-linux.tar.gz`, then run `./install.sh` |

Each release lists checksums in `SHA256SUMS`.

### Requirements

- x86_64 with glibc 2.35 or newer (Ubuntu 22.04, Debian 12, Fedora 36 or later)
- Vulkan drivers: `mesa-vulkan-drivers`, `vulkan-radeon` or `vulkan-intel`, or the NVIDIA driver
- A Subsonic-compatible server. [Navidrome](https://www.navidrome.org) is the one tested; Gonic, Airsonic-Advanced and other servers that follow the Subsonic API should work.

## Setup notes

**Mini player on top (Hyprland).** Wayland doesn't let apps keep their own window on top, so add a window rule:

```
windowrule = float, pin, class:resonance-rust-mini
```

**Discord status.** Create an application at [discord.com/developers](https://discord.com/developers/applications); Discord shows its name after "Listening to". Paste its Application ID into *Settings → Desktop → Discord status*. Only the title, artist and album are sent.

**Tray icon.** Turn it on in *Settings → Desktop*. It needs a tray host: KDE, waybar's `tray` module, or GNOME with the AppIndicator extension.

**Files.** Settings are stored in `~/.config/resonance-rust/` and downloads in `~/.local/share/resonance-rust/offline/`.

## Build from source

You need stable Rust (edition 2024) and these development packages:

```sh
# Debian / Ubuntu
sudo apt install build-essential pkg-config clang cmake libasound2-dev libfontconfig-dev \
  libxkbcommon-dev libxkbcommon-x11-dev libxcb1-dev libxcb-xkb-dev libx11-xcb-dev libwayland-dev libvulkan-dev
# Fedora
sudo dnf install gcc pkgconf clang cmake alsa-lib-devel fontconfig-devel \
  libxkbcommon-devel libxkbcommon-x11-devel libxcb-devel wayland-devel vulkan-loader-devel
# Arch
sudo pacman -S --needed base-devel rust alsa-lib fontconfig libxkbcommon-x11 libxcb wayland vulkan-icd-loader
```

```sh
git clone https://github.com/C1ht/Resonance.git && cd Resonance
cargo build --release            # binary: target/release/resonance
./scripts/install-desktop.sh     # optional: installs to ~/.local and adds a launcher entry
```

`packaging/build-linux.sh` builds the release packages (.tar.gz, .deb, .rpm and AppImage).

## License

[Apache-2.0](LICENSE). Attributions are in [NOTICE](NOTICE). Mona Sans is © GitHub, under the [SIL Open Font License](assets/fonts/OFL.txt). Each release includes `THIRD_PARTY_LICENSES.md` for the Rust dependencies.

Resonance is not affiliated with Navidrome, Subsonic or Discord.

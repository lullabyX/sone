<div align="center">
  <img src="sone.png" alt="SONE" width="150">
  <h1>SONE</h1>
  <p><strong>The Linux desktop app TIDAL never built.</strong></p>
  <p>A native Linux desktop client for <a href="https://tidal.com">TIDAL</a>. Lossless FLAC and Hi-Res up to 24-bit/192 kHz, at each track's own sample rate — your DAC, not your browser's resampler.</p>

[![License: GPL-3.0](https://img.shields.io/badge/License-GPL--3.0-blue.svg)](LICENSE)
![Platform: Linux](https://img.shields.io/badge/Platform-Linux-yellow.svg)
[![Built with Tauri 2](https://img.shields.io/badge/Built_with-Tauri_2-orange.svg)](https://v2.tauri.app/)

  <p>
    <a href="https://flathub.org/apps/io.github.lullabyX.sone">
      <img height="60" align="middle" alt="Download on Flathub" src="https://flathub.org/api/badge?locale=en"/>
    </a>
    <a href="https://snapcraft.io/sone">
      <img height="64" align="middle" alt="Get it from the Snap Store" src="https://snapcraft.io/static/images/badges/en/snap-store-black.svg"/>
    </a>
  </p>
</div>

> [!IMPORTANT]
> Requires an active [TIDAL](https://tidal.com) subscription. Not affiliated with TIDAL.

https://github.com/user-attachments/assets/67d7a8ed-352b-4ce6-8b9c-70b7427a5f22

<p align="center">
  <img src="data/sone_homepage_readme.png" width="32%" alt="SONE Linux TIDAL client — home page with lossless streaming library" />
  <img src="data/sone_drawer_readme.png" width="32%" alt="SONE now playing drawer — Hi-Res FLAC playback with synced lyrics" />
  <img src="data/sone_theme_readme.png" width="32%" alt="SONE custom theme — native Linux music player with full color customization" />
</p>

## Why SONE?

SONE is a native, open-source alternative to the TIDAL web player and Electron apps, built with Tauri 2, Rust and GStreamer.

- **Full TIDAL audio quality** — Chrome-based browsers and Electron apps [play everything at one fixed rate](https://chromium.googlesource.com/chromium/src/+/7d9688b0c09663a748da2d66891b5e735570ea4b/media/audio/pulse/audio_manager_pulse.cc#250), usually 48 kHz. SONE plays each track at its own rate, up to 192 kHz.
- **Straight to your DAC** — exclusive and bit-perfect modes skip the system mixer. Bit-perfect sends the audio untouched, and MQA passes through to MQA-capable DACs.
- **More than the web player** — the TIDAL features you use every day, plus what the web player doesn't have: TV mode, a miniplayer, custom themes, ListenBrainz and Libre.fm scrobbling, Discord Rich Presence, an MCP server and an OBS overlay.
- **Feels familiar** — a layout that works like the streaming apps you already use.
- **Private** — no telemetry, and your login is encrypted on disk, as are many settings and the cached content ([details](#privacy)). Plays are reported to TIDAL for Recently Played; turn that off in **Settings → Scrobbling**.

## Features

### Audio

- **Lossless and Hi-Res** — High (AAC, 320 kbps), Lossless (FLAC, 16-bit/44.1 kHz) or Hi-Res Lossless (FLAC, up to 24-bit/192 kHz). Steps down automatically when a track isn't available at your tier.
- **Exclusive output** — plays straight to the ALSA device, bypassing PipeWire and PulseAudio.
- **Bit-perfect mode** — no resampling, dithering, normalization or volume change; a USB DAC gets the samples unaltered.
- **MQA passthrough** — in bit-perfect mode, MQA streams reach an MQA-capable DAC unaltered (SONE does not decode MQA).
- **DAC format matching** — opens your DAC in the track's own format and sample rate where the DAC supports it. While the equalizer changes the sound, exclusive output uses the DAC's best 32- or 24-bit format instead.
- **Clean DAC hand-back** — turning exclusive output off, or quitting, frees the DAC for other apps right away.
- **Signal path** — shows every step from decoder to DAC and flags any resample, format or volume change (PRISTINE / MODIFIED / LOSSY).
- **Gapless playback** — on by default, in every output mode.
- **Volume normalization** — ReplayGain, album or track gain by context.
- **Equalizer** — choose your headphones by name for a ready-made correction, and drag five dots to taste. Works in normal and exclusive output and remembers the sound for each output.
- **Autoplay** — plays similar tracks when the queue ends.
- **Play on Google Cast** — a Chromecast, Google TV or Cast speaker gets the track as FLAC, without resampling. See [Casting](#casting).

See [how the three output modes compare](#exclusive-and-bit-perfect-output).

### Library and playback

- **Your TIDAL library** — playlists and folders, albums, artists, mixes, Loved Tracks, search and Explore.
- **Feed** — new albums and singles, grouped by time period.
- **Multi-select tracks** — Ctrl-click, Shift-click or Ctrl+A, then play next, add to queue or playlist, favorite or unfavorite, or remove from a playlist (with undo).
- **Edit your playlists** — drag tracks into place, **Move to top** / **Move to bottom**, or Alt+↑ / Alt+↓, with undo; change or remove a playlist's cover.
- **Save for Later** — a separate list for tracks, albums, artists, playlists, mixes and videos, in the sidebar.
- **Queue persistence** — the queue and position come back after a restart.
- **Lyrics** — synced; click a line to jump to it.
- **Content filters** — hide explicit or AI-generated tracks; filtered tracks are greyed out and never play, and AI-labelled content carries a badge.
- **Share and deep links** — copy a TIDAL link to anything, and open `tidal://` URLs in SONE.
- **Profile** — edit your bio, social links and avatar.

### Video

- **Music videos** — a dedicated player, fullscreen or minimized to the player bar (adaptive HLS).
- **One queue for tracks and videos** — shuffle, repeat, autoplay and history work across both.
- **Video library** — favorite videos separately from tracks, add them to playlists, find them in Explore and search.

### Interface

- **Eight languages** — English, German, Spanish, Brazilian Portuguese, Polish, French, Italian and Swedish. SONE follows your system language; change it in **Settings → General**.
- **Custom themes** — 15 light and dark presets plus a color picker, or a [theme file](#custom-theme-file).
- **Miniplayer** — a small floating window that adapts as you resize it.
- **Fullscreen player** — cover art or lyrics with auto-hiding controls.
- **[TV mode](#tv-mode)** — a fullscreen 10-foot interface for a TV or HTPC, driven by a remote, a gamepad or a keyboard.
- **MPRIS and system tray** — media keys, desktop widgets, tray controls and close-to-tray.
- **Keyboard shortcuts** — rebindable, with a built-in overview.
- **Stays awake while playing** — blocks suspend during playback; keeps the screen on only in the fullscreen player, TV mode or a video.
- **Rendering choice** — Auto, GPU or CPU, with a trial that [reverts on its own](#rendering). The [AppImage](#appimage) with GPU rendering follows your monitor's refresh rate instead of stopping at 60 fps, thanks to its patched WebKitGTK and GTK 3.

### Integrations

- **Scrobbling** — Last.fm, ListenBrainz (or your own ListenBrainz-compatible server) and Libre.fm, with ISRC and MusicBrainz IDs where available.
- **TIDAL play reporting** — keeps Recently Played in sync with what you play in SONE. On by default.
- **[Private session](#private-session)** — pauses scrobbling and play reporting until SONE closes.
- **Discord Rich Presence** — the current track with cover art and a "Listen on TIDAL" link.
- **Proxy support** — HTTP or SOCKS5 for everything, audio included, with optional login. If the proxy is unreachable, SONE stops rather than going around it.
- **OBS overlay** — a now-playing widget for streaming software. Off by default.

  <details>
  <summary>OBS overlay setup</summary>

  Enable it in **Settings → OBS Overlay**, then add `http://127.0.0.1:5578/overlay` as a Browser Source at **400×120**. It shows cover art, title, artist, quality badge and progress bar, and follows your SONE theme. Host and port are configurable; binding to `0.0.0.0` exposes the overlay on your local network.

  </details>

- **MCP server** — lets AI agents (Claude Code and other [Model Context Protocol](https://modelcontextprotocol.io) clients) search your library, control playback and manage playlists and favorites. Off by default.

  <details>
  <summary>MCP setup and sample client configuration</summary>

  Enable it in **Settings → MCP**, which generates the access token and shows a ready-to-copy snippet. The server speaks streamable HTTP on `http://127.0.0.1:5577/<token>/mcp`.

  ```json
  {
    "mcpServers": {
      "sone": {
        "type": "http",
        "url": "http://127.0.0.1:5577/<token>/mcp"
      }
    }
  }
  ```

  Replace `<token>` with the token shown under **Settings → MCP** (or use the copy button there).

  </details>

### Privacy

- **No telemetry** — SONE sends nothing to its developers. The update check contacts GitHub; switch it off in **Settings → General**. Searching for headphones in the equalizer, or opening a preset's other versions, downloads the preset lists from GitHub (AutoEq) and Roon Labs (OPRA, with GitHub as the backup), or renews them if they are more than a week old. The search itself stays on your computer; picking an AutoEq preset fetches that one from GitHub.
- **Encrypted at rest** — login, audio output, scrobbling and proxy settings, and the cached content, with AES-256-GCM. Not encrypted, among others: what the interface remembers (play queue, search history, volume and similar options), the theme, the equalizer's settings and preset lists, whether a proxy is on and its type, and the labels of cache entries.
- **Native and open source** — Rust, GStreamer and WebKitGTK; no Electron or bundled Chromium. GPL-3.0.

## Installation

| Method | Command or download | Good to know |
| --- | --- | --- |
| [Flatpak (Flathub)](#flathub) | `flatpak install flathub io.github.lullabyX.sone` | `x86_64` and `aarch64`; any distro |
| [Debian / Ubuntu, Fedora, openSUSE](#os-packages) | apt / dnf / zypper repository, or `.deb` / `.rpm` | `x86_64`; no extra steps |
| [Arch Linux (AUR)](#os-packages) | `yay -S sone-bin` | `x86_64`; no extra steps |
| [AppImage](#appimage) | one file from Releases | `x86_64`; updates itself, portable mode |
| [Snap](#snap-store) | `sudo snap install sone` | `amd64`; extra steps for ALSA, gamepad and Discord |
| [Nix](#nix) | `pkgs.sone` or `nix-shell -p sone` | in nixpkgs; flake for the latest release |

### Flathub

```bash
flatpak install flathub io.github.lullabyX.sone
```

Run it:

```bash
flatpak run io.github.lullabyX.sone
```

### OS packages

`.deb`, `.rpm` (Fedora and openSUSE) and Arch packages are on the [GitHub Releases](https://github.com/lullabyX/sone/releases) page.

[![Debian / Ubuntu .deb](https://img.shields.io/badge/Debian%20/%20Ubuntu-.deb-A81D33?logo=debian)](https://github.com/lullabyX/sone/releases/latest)
[![Fedora .rpm](https://img.shields.io/badge/Fedora-.rpm-51A2DA?logo=fedora)](https://github.com/lullabyX/sone/releases/latest)
[![openSUSE .rpm](https://img.shields.io/badge/openSUSE-.rpm-73BA25?logo=opensuse)](https://github.com/lullabyX/sone/releases/latest)
[![Arch Linux PKGBUILD](https://img.shields.io/badge/Arch%20Linux-PKGBUILD-1793D1?logo=archlinux)](https://github.com/lullabyX/sone/releases/latest)
[![AUR sone](https://img.shields.io/badge/AUR-sone-1793D1?logo=archlinux)](https://aur.archlinux.org/packages/sone)
[![AUR sone-bin](https://img.shields.io/badge/AUR-sone--bin-1793D1?logo=archlinux)](https://aur.archlinux.org/packages/sone-bin)

Or add the repository, so your package manager keeps SONE up to date (the setup script detects your distro and imports the signing key). To check the script first, open its URL in your browser, or download the `.deb` / `.rpm` from Releases instead:

<details>
<summary><b>Debian / Ubuntu (apt)</b></summary>

```bash
curl -1sLf 'https://dl.cloudsmith.io/public/lullabyx/sone/setup.deb.sh' | sudo -E bash
sudo apt install sone
```

Derivatives (Kubuntu, Linux Mint, Pop!\_OS, Zorin, MX, LMDE) use the same command.

</details>

<details>
<summary><b>Fedora (dnf)</b></summary>

```bash
curl -1sLf 'https://dl.cloudsmith.io/public/lullabyx/sone/setup.rpm.sh' | sudo -E bash
sudo dnf install sone
```

</details>

<details>
<summary><b>openSUSE (zypper)</b></summary>

```bash
curl -1sLf 'https://dl.cloudsmith.io/public/lullabyx/sone/setup.rpm.sh' | sudo -E bash
sudo zypper install sone
```

</details>

<details>
<summary><b>Arch Linux (AUR)</b></summary>

Two variants: [`sone-bin`](https://aur.archlinux.org/packages/sone-bin) (pre-built) and [`sone`](https://aur.archlinux.org/packages/sone) (builds from source).

```bash
yay -S sone-bin    # prebuilt binary — or 'yay -S sone' to build from source
```

</details>

<p align="center">
  <a href="https://cloudsmith.com">
    <img src="https://img.shields.io/badge/OSS%20hosting%20by-cloudsmith-blue?logo=cloudsmith&style=for-the-badge" alt="Package hosting by Cloudsmith" />
  </a>
</p>

### AppImage

One file, no root password, no FUSE needed. Download `SONE_<version>_x86_64.AppImage` from [GitHub Releases](https://github.com/lullabyX/sone/releases/latest), then:

```bash
chmod +x SONE_*_x86_64.AppImage
./SONE_*_x86_64.AppImage
```

It updates itself from inside the app (**Settings → General → Updates**). Gear Lever and AppImageUpdate also work.

**Verify the download.** Get SONE only from the [GitHub Releases](https://github.com/lullabyX/sone/releases/latest) page. Each release's checksums are signed with [minisign](https://jedisct1.github.io/minisign/). Save `SHA256SUMS` and `SHA256SUMS.minisig` next to your download, then run:

```bash
minisign -Vm SHA256SUMS -P RWSLsz9kmCo0xyDNMxWoB1xZxAfC2MecS9IgnkI3ZC1XTR7Pev1ZPUKg
sha256sum -c SHA256SUMS --ignore-missing
```

You should see `Signature and comment signature verified`, `Trusted comment: sone <version>`, and `SONE_<version>_x86_64.AppImage: OK`.

<details>
<summary>Updates, portable mode and the bundled WebKitGTK</summary>

**Self-updating:** SONE offers a new release in a notification. **Settings → General → Updates** has **Check now** and a **Check for updates on launch** switch. The updater installs only downloads that match the release's signed checksums, and **Restart now** starts the new version.

**Portable mode:** create a folder named after the AppImage plus `.config` next to it, e.g. `SONE_<version>_x86_64.AppImage.config/`. SONE then keeps its settings in a `sone` folder inside it instead of `~/.config/sone`. The folder name must match the AppImage's file name; SONE's own updater keeps the file name. The folder also holds your login, encrypted, and can hold the key that unlocks it, so keep it private.

**Bundled WebKitGTK:** the AppImage bundles WebKitGTK (LGPL) 2.54.4 with two upstream fixes backported ([WebKit bugs 324546](https://bugs.webkit.org/show_bug.cgi?id=324546) and [199376](https://bugs.webkit.org/show_bug.cgi?id=199376)) and a fix for a scrolling deadlock, plus GTK 3 and at-spi2-core (LGPL) builds with SONE's own patches for the refresh rate and a startup crash. Their sources are the release tarballs plus `build-scripts/build/patches/`; WebKitGTK is built by `build-scripts/build/webkit.sh`, GTK 3 and at-spi2-core by `build-scripts/build/Dockerfile.appimage`.

</details>

### Snap Store

```bash
sudo snap install sone
```

Run it:

```bash
sone
```

> For exclusive / bit-perfect ALSA output, also connect the hardware-access interface:
>
> ```bash
> sudo snap connect sone:alsa
> ```
>
> The Snap has no `pactl`, so in normal mode all outputs share one equalizer setting.
>
> For gamepads in TV mode, connect `sudo snap connect sone:joystick`. Discord Rich Presence requires a `socat` relay (see the [FAQ](#faq)).

### Nix

SONE is in nixpkgs (`nixos-unstable` and `nixos-26.11`). Add it to your NixOS configuration:

```nix
environment.systemPackages = [ pkgs.sone ];
```

Or try it without installing:

```bash
nix-shell -p sone
```

The nixpkgs package is maintained by the community and can be a release behind. For the latest version, use SONE's own [flake](flake.nix) (`x86_64-linux`, builds from source):

```bash
nix run github:lullabyX/sone              # run without installing
nix profile install github:lullabyX/sone  # install into your profile
```

### From source

See [Building from source](#building-from-source).

## Usage

1. Launch SONE.
2. On the **PKCE** tab (selected by default), click **Sign in with TIDAL**. Your browser opens TIDAL so you can sign in and approve SONE. This sign-in unlocks Hi-Res / MAX quality up to 24-bit/192 kHz.
   - *Fallback:* the **Login Code** tab signs in via [link.tidal.com](https://link.tidal.com) or a QR code, but TIDAL limits code sign-in to **High** quality (AAC, up to 320 kbps).
3. Your library loads on its own.

Settings, **TV mode**, **Shortcuts** and the audio output switches are in the account menu (your avatar).

### Exclusive and bit-perfect output

In the account menu, turn on **Exclusive output** and pick your DAC. **Bit-perfect** is a second switch below it. Shortcuts: Ctrl+E and Ctrl+B. Both take effect with the next track.

| | Normal | Exclusive | Bit-perfect |
| --- | --- | --- | --- |
| Output | PipeWire / PulseAudio | ALSA device, held by SONE | ALSA device, held by SONE |
| Other apps on the device | Yes | No | No |
| Resampling | Up to the sound server | Only if the DAC can't play the rate | Never |
| Volume and normalization | Yes | Yes | Fixed at 100%, off |
| Equalizer | Yes | Yes | Never |
| Gapless | Yes | Yes | Yes |

In bit-perfect, tracks join when the DAC would get the same format and sample rate anyway. Exclusive also joins a track that goes out at the same sample rate and fits the format the DAC is open in without losing bits. Otherwise the DAC reopens between them.

The signal path panel shows what is in effect for the playing track. More in the [FAQ](#faq).

### Private session

**Settings → Scrobbling → Private session** sends no scrobbles (Last.fm, ListenBrainz, Libre.fm) and reports no plays to TIDAL. It lasts until SONE closes; the next launch starts with it off.

<a id="casting"></a>

### Casting (beta)

Casting is new and hasn't been verified on every device yet; if something doesn't work with yours, please [open an issue](https://github.com/lullabyX/sone/issues).

**Play on** (the cast icon next to the volume, or in TV mode's Now Playing) sends the music to a Google Cast device: a Chromecast, a Google TV or a speaker with Cast built in. The device gets FLAC at the track's own sample rate and bit depth, up to 24-bit/96 kHz, changed only by volume normalization when it's on. Tracks above 96 kHz play in CD quality, and High (AAC) tracks are decoded and sent as FLAC, so they stay lossy.

If no device shows up, or a device can't play:

- The device and this computer must be on the same network.
- Allow incoming UDP port 5353 (mDNS, to find devices) and TCP port 5579 (the device fetches the music from SONE).

firewalld (add `--zone=<zone>` to each command if your network isn't in the default zone):

```sh
sudo firewall-cmd --permanent --add-service=mdns
sudo firewall-cmd --permanent --add-port=5579/tcp
sudo firewall-cmd --reload
```

ufw:

```sh
sudo ufw allow 5353/udp
sudo ufw allow 5579/tcp
```

Some VPNs block traffic on the local network. If devices only disappear while the VPN is on, allow local network access in its settings.

Receiver apps on Android phones and some TV boxes won't load music from an IP address. For those, SONE names this computer instead: by its name on your network when your router has one, otherwise through [sslip.io](https://sslip.io) or [nip.io](https://nip.io), public DNS services that turn a name like `192-168-0-150.sslip.io` back into that address. They only see your computer's local network address, and a device that takes the plain address is never sent these names.

### Rendering

Blank window, glitches or high CPU use? Change **Settings → General → Rendering** (Auto / GPU / CPU). After the restart, SONE asks whether to keep the new mode and switches back after 40 seconds without an answer, so a blank window recovers by itself.

### Troubleshooting

<details>
<summary>No sound</summary>

Make sure the GStreamer plugins are installed. You need at least `gstreamer1.0-plugins-base`, `gstreamer1.0-plugins-good`, `gstreamer1.0-plugins-bad` and `gstreamer1.0-libav` (or your distro's equivalents).

</details>

<details>
<summary>Audio won't play with a proxy enabled</summary>

A proxy with a username and password needs GStreamer's curl source (`curlhttpsrc`). Check whether you have it:

```bash
gst-inspect-1.0 curlhttpsrc
```

If it's missing, install the GStreamer "bad" plugin set and restart SONE: `gstreamer1.0-plugins-bad` (Debian/Ubuntu), `gst-plugins-bad` (Arch), `gstreamer-plugins-bad` (openSUSE), or `gstreamer1-plugins-bad-free` on Fedora 42+ (`gstreamer1-plugins-bad-free-extras` on Fedora 41 and earlier). Curl support is a build-time option, so the element can be missing even when the package is installed. The Flatpak build always includes it.

</details>

<details>
<summary>Playback errors in exclusive or bit-perfect mode</summary>

Your DAC may not support the track's format. Bit-perfect mode never resamples or cuts the bit depth, so a track at a rate the DAC can't play, a 24-bit track on a 16-bit DAC, or audio that is really 32-bit on a DAC without 32-bit, fails with a message: turn bit-perfect off, try a lower quality tier, or switch to normal output.

**"Device busy":** see the [FAQ](#faq).

</details>

<details>
<summary>Gamepad d-pad does nothing or the triggers act wrong in TV mode</summary>

A controller missing from libmanette's built-in layouts gets a fallback layout with no d-pad and the triggers on the wrong axes. libmanette 0.2.7 (Ubuntu 24.04) has no DualSense layout, for one. Add the controller's `platform:Linux` lines from the [SDL controller database](https://github.com/mdqinc/SDL_GameControllerDB) to `~/.config/libmanette/gamecontrollerdb` and reconnect it.

</details>

<details>
<summary>"Error 71 (Protocol error) dispatching to Wayland display" on launch</summary>

A known WebKitGTK/Wayland issue affecting Tauri apps on NVIDIA GPUs ([tauri-apps/tauri#10702](https://github.com/tauri-apps/tauri/issues/10702)). On **Auto**, SONE already disables the DMA-BUF renderer when it detects an NVIDIA GPU. If the error appears after switching **Rendering** to **GPU**, the next launch reverts to the previous mode; if it appears on **Auto**, set the mode to **CPU** or use the override below.

On X11 or without an NVIDIA GPU, try updating WebKitGTK and your graphics drivers.

</details>

<details>
<summary>Blank window, rendering glitches or high CPU use</summary>

Try the other modes under **Settings → General → Rendering**: **GPU** keeps hardware acceleration on (lower CPU use), **CPU** renders in software (most compatible). If the window stays blank after switching, wait for the 40-second trial to revert the change.

**Advanced override:** the WebKitGTK environment variables still work. A variable set in the environment wins over **Auto**:

```bash
WEBKIT_DISABLE_DMABUF_RENDERER=1 sone
WEBKIT_DISABLE_COMPOSITING_MODE=1 sone
```

On WebKitGTK 2.54 and newer, `WEBKIT_DISABLE_COMPOSITING_MODE=1` gives a black window on NVIDIA, so prefer the Rendering setting.

</details>

## TV mode

A fullscreen 10-foot interface for a TV, a living-room media PC (HTPC) or a large monitor. Large covers, a clear focus highlight, no mouse needed: a TV remote, a gamepad or a keyboard drives everything, with the same lossless, Hi-Res and bit-perfect playback as the desktop layout.

### Start it

- **In the app:** account menu → **TV mode**, or **Settings → General → TV mode**. SONE remembers it for the next launch.
- **Command line:** `sone --tv` (or `SONE_TV_MODE=1 sone`), for that run only. Handy for autostart on a media PC.
- **Already running:** `sone --tv` switches the open window. (`SONE_TV_MODE=1` cannot; only the first instance reads it.)
- **Leave:** **Exit TV mode** at the bottom of the side rail, or in TV **Settings**.

### Controls

Remotes that act as a keyboard (IR receivers, HDMI-CEC adapters, Bluetooth remotes) work out of the box. If yours sends other keys, map them to the arrows, Enter and Escape.

| Action | Remote or keyboard | Gamepad |
| --- | --- | --- |
| Move the focus | Arrow keys | D-pad or left stick |
| Open or play | **Enter** (OK) | A |
| Go back | **Back**, **Escape** or **Backspace** | B |
| Action menu | Hold **Enter**, or the **Menu** key | X, or Menu / Start |
| Side rail (and back) | The remote's **Home** key | View / Create |
| Play / pause | Play/pause key | Y |
| Previous / next | Track keys | LB / RB |
| Seek 10 seconds | Rewind / fast-forward keys | — |
| Volume | Volume and mute keys | LT / RT |

The **⋯** buttons also open the action menu. **Select** in a track's action menu lets you multi-select tracks and act on them together.

### Set it up for your TV

TV **Settings** has **Screen margin** (overscan), **Volume** (SONE or TV), **Text size**, and the usual audio, playback, content and theme options.

<details>
<summary>What each TV setting does</summary>

- **Screen margin (overscan):** if your TV cuts off the edges of the picture, open **Screen margin**. Arrows appear in the four corners; press the arrow keys until their tips touch the edges of the screen. Width (← / →) and height (↑ / ↓) adjust separately, and the interface follows live. **Enter** saves, **Back** cancels.
- **Volume (SONE or TV):** choose **TV** when the TV's own remote sets the volume over HDMI-CEC. SONE then plays at 100%, ignores its volume and mute keys, and hides its volume indicator and volume bar. On **SONE**, the volume keys change SONE's volume and an indicator shows the level. With bit-perfect output on, the volume stays fixed and the indicator says so.
- **Text size:** **Normal** or **Large**. The interface scales with the screen resolution, so it looks the same at 720p, 1080p and 4K.
- **More settings** opens the full desktop settings, navigable with the arrow keys; **Enter** on a text field opens the on-screen keyboard.

</details>

### Gamepad setup

- **Native, AUR, `.deb`, AppImage:** needs a WebKitGTK built with gamepad support. The AppImage bundles one.
- **Snap:** run `sudo snap connect sone:joystick` first.
- **Flatpak:** gamepad access (`--device=input`) was added in the 0.24.0 Flathub build.

## Custom theme file

SONE stores the theme in `theme.json` and applies outside edits while running, so scripts and theming tools can set it.

<details>
<summary>File location, format and rules</summary>

The path depends on how you installed SONE, because Flatpak and Snap redirect `XDG_CONFIG_HOME` into their own sandbox:

| Install | `theme.json` |
| --- | --- |
| Native (AUR, `.deb`, `.rpm`, AppImage) | `~/.config/sone/theme.json` |
| AppImage in portable mode | `<AppImage file name>.config/sone/theme.json` |
| Flatpak | `~/.var/app/io.github.lullabyX.sone/config/sone/theme.json` |
| Snap | `~/snap/sone/current/.config/sone/theme.json` |

A sandboxed SONE cannot read `~/.config/sone/`, so tools that write the theme need the matching path above.

```json
{
    "version": 1,
    "preset": "custom",
    "custom": {
        "accent": "#3B82F6",
        "background": "#0E1118"
    }
}
```

- `preset` = `"custom"`, or one of the built-in preset names (e.g. `"Ocean"`, `"Forest"`, `"Noir"`), case-sensitive.
- `custom.accent` / `custom.background` = `#RGB` or `#RRGGBB` colors.
- Both keys are required, even when `preset` names a built-in — `{"preset": "Ocean"}` on its own is rejected.
- Strict JSON only: comments and trailing commas are not accepted.
- When `preset` names a built-in, that preset's colors win and `custom` is ignored for display. SONE rewrites `custom` to match the preset the next time you change the theme in Settings.
- A file SONE cannot parse is left alone and the in-app theme is kept. Fix the file, or change the theme in Settings to overwrite it.

**Live reload:** SONE reads the file at startup and watches it while running, even when unfocused or in the tray. The watch can miss edits: it may fail to start (SONE logs a warning), it is not re-armed for the rest of the session if the config directory is deleted and recreated, and on filesystems where inotify does not work (NFS, sshfs, some overlay mounts) it never fires. Restarting SONE always applies the file.

</details>

## FAQ

<details>
<summary>Is SONE free and open source?</summary>

Yes. GPL-3.0, with no telemetry or tracking. Your plays are reported to TIDAL so Recently Played works; disable that in **Settings → Scrobbling**.

</details>

<details>
<summary>Do I need a TIDAL subscription?</summary>

Yes. SONE is a client for TIDAL and requires an active paid TIDAL subscription. SONE is an independent project and is not affiliated with or endorsed by TIDAL.

</details>

<details>
<summary>Which platforms, distributions and CPU architectures are supported?</summary>

Linux only (no Windows or macOS builds), on Wayland or X11 and any modern distribution: Flathub, Snap Store, AppImage, `.deb` (Debian/Ubuntu), `.rpm` (Fedora, openSUSE), AUR (Arch Linux), nixpkgs and a Nix flake. All of them target `x86_64` (`amd64`); Flathub also publishes `aarch64`. See [Installation](#installation).

</details>

<details>
<summary>Does SONE support offline downloads?</summary>

No. SONE is a streaming client only — it streams directly from TIDAL and does not download tracks for offline playback.

</details>

<details>
<summary>Does SONE support TIDAL Connect?</summary>

No. TIDAL Connect is not supported.

</details>

<details>
<summary>Can I watch music videos?</summary>

Yes, in a dedicated player that shares the queue, shuffle, repeat, autoplay, favorites and history with your tracks. Video audio does not use the bit-perfect lossless signal path that music tracks use.

</details>

<details>
<summary>Can I use SONE on a TV or HTPC?</summary>

Yes. [TV mode](#tv-mode) is a fullscreen interface for a TV remote, a gamepad or a keyboard. Start it with `sone --tv` or from the account menu.

</details>

<details>
<summary>How do I stop SONE from scrobbling or reporting plays for a while?</summary>

Turn on a [private session](#private-session) in **Settings → Scrobbling**.

</details>

<details>
<summary>What is the difference between exclusive mode and bit-perfect mode?</summary>

Both bypass the sound server (PipeWire/PulseAudio) and write directly to the ALSA device; see the [comparison table](#exclusive-and-bit-perfect-output).

**Exclusive mode** plays at the source's sample rate in a sample format the DAC supports, and resamples only when the DAC can't play that rate. You keep software volume and normalization (ReplayGain).

**Bit-perfect mode** adds no resampling, dithering, volume control or normalization; the volume slider is locked at 100%. If the DAC doesn't accept the source's sample format, SONE widens it to a larger container without changing the audio bits. If the DAC can't play the source's sample rate, only takes 16-bit and the track is 24-bit, or has no 32-bit and the audio is really 32-bit, playback fails with a message instead of changing the audio.

</details>

<details>
<summary>I'm getting a "Device busy" error in exclusive or bit-perfect mode</summary>

The sound server (PipeWire or PulseAudio) or another application is holding the ALSA device, and only one application can hold it at a time. Close the other application, or pick a different output device in SONE.

</details>

<details>
<summary>Discord Rich Presence isn't showing up (Flatpak or Snap)</summary>

Discord Rich Presence uses a socket in your session's runtime directory, which sandboxes restrict. Native packages (`.deb`, `.rpm`, AUR) are unaffected.

**Flatpak** — for native Discord, start Discord *before* SONE.

A Flatpak is granted that socket when the sandbox starts. If native Discord isn't running yet, the socket stays invisible to SONE for that run; quit SONE and reopen it once Discord is up. Flatpak, Vesktop and Snap Discord work in either order (if Snap Discord doesn't connect, start Discord first).

To stop caring about launch order with native Discord, grant SONE your whole runtime directory once:

```bash
flatpak override --user --filesystem=/run/user/$(id -u) io.github.lullabyX.sone
```

**Snap** — the connection is blocked outright.

Snap's strict confinement lets SONE *see* Discord's socket but denies the connection, and no Snap interface can grant it. SONE logs this:

```
Discord IPC socket at /run/user/1000/discord-ipc-0 exists but the sandbox
denied the connection; Rich Presence cannot reach Discord from this package
```

SONE can only reach sockets inside its own runtime directory, so forward Discord's into it:

```bash
mkdir -p $XDG_RUNTIME_DIR/snap.sone
socat UNIX-LISTEN:$XDG_RUNTIME_DIR/snap.sone/discord-ipc-0,fork \
      UNIX-CONNECT:$XDG_RUNTIME_DIR/discord-ipc-0
```

Leave that running, and start it before SONE (or restart SONE afterwards). To make it permanent, wrap it in a systemd user service, or use the Flatpak or a native package instead.

</details>

## Building from source

**Rust:**

```bash
curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
source "$HOME/.cargo/env"
```

**Node.js** 22+ (via [nvm](https://github.com/nvm-sh/nvm), [fnm](https://github.com/Schniz/fnm), or your preferred method)

**pnpm** 11.x:

```bash
npm install -g pnpm@11.1.3
# or, if corepack ships with your Node install:
corepack enable
```

**System dependencies:**

<details>
<summary>Ubuntu / Debian</summary>

```bash
sudo apt install -y \
    build-essential curl wget file patchelf \
    libwebkit2gtk-4.1-dev libgtk-3-dev libayatana-appindicator3-dev librsvg2-dev libssl-dev libdbus-1-dev \
    libgstreamer1.0-dev libgstreamer-plugins-base1.0-dev \
    gstreamer1.0-plugins-base gstreamer1.0-plugins-good gstreamer1.0-plugins-bad gstreamer1.0-libav gstreamer1.0-alsa \
    libsecret-1-dev libasound2-dev xdg-utils \
    pulseaudio-utils
```

</details>

<details>
<summary>Fedora</summary>

```bash
sudo dnf install -y \
    gcc gcc-c++ make curl wget file patchelf \
    webkit2gtk4.1-devel gtk3-devel libappindicator-gtk3-devel librsvg2-devel openssl-devel dbus-devel \
    gstreamer1-devel gstreamer1-plugins-base-devel \
    gstreamer1-plugins-base gstreamer1-plugins-good gstreamer1-plugins-bad-free gstreamer1-plugin-libav \
    libsecret-devel alsa-lib-devel xdg-utils \
    pulseaudio-utils
```

</details>

<details>
<summary>Arch Linux</summary>

To install rather than develop, use the [AUR packages](#os-packages).

```bash
sudo pacman -S --needed \
    base-devel curl wget file patchelf \
    webkit2gtk-4.1 gtk3 libayatana-appindicator librsvg openssl dbus \
    gstreamer gst-plugins-base gst-plugins-good gst-plugins-bad gst-libav \
    libsecret alsa-lib xdg-utils \
    libpulse
```

</details>

<details>
<summary>Nix</summary>

```bash
nix develop github:lullabyX/sone   # then: pnpm tauri dev
```

</details>

`pactl` (from `pulseaudio-utils`, or `libpulse` on Arch) lets the signal path panel read OS mixer state (sink format/rate, volume, mute) and the equalizer tell your outputs apart in normal mode. SONE runs without it, but the panel shows less and all outputs share one equalizer setting. Exclusive mode is unaffected.

**Build and run:**

```bash
git clone https://github.com/lullabyX/sone.git
cd sone
pnpm install
pnpm tauri dev             # Development mode
pnpm build                 # Every package via Docker (runs build-scripts/build/all.sh)
pnpm tauri build --no-bundle   # Release binary only (src-tauri/target/release/sone)
```

`pnpm build:web` builds only the web frontend. Packages are built with the scripts below; `pnpm tauri build` without `--no-bundle` refuses and points to them.

<details>
<summary>Packaging with the build scripts (<code>.deb</code>, <code>.rpm</code>, pacman, AppImage)</summary>

Docker-based scripts in `build-scripts/build/` produce distro-specific packages in isolated environments. Requires Docker. The first build of a format downloads its base image and build tools and keeps a builder image of about 3–5 GB (about 17 GB for every format); the scripts say what they will download and ask before that first build (`--yes` skips the question). `pnpm build:clean` removes the images again.

```bash
./build-scripts/build/all.sh              # Build all packages in parallel (deb, rpm, pacman, appimage)
./build-scripts/build/deb.sh              # Build .deb only (Ubuntu 22.04)
./build-scripts/build/rpm.sh              # Build .rpm only (Fedora)
./build-scripts/build/pacman.sh           # Build pacman package only (Arch)
./build-scripts/build/webkit.sh           # Build the AppImage's patched WebKitGTK (once, ~20 min; appimage.sh needs it)
./build-scripts/build/appimage.sh         # Build the AppImage only (pinned Arch)
./build-scripts/build/all.sh --omit rpm   # Build all except rpm
```

Output goes to `dist/<format>/`. Pass `--no-cache` to force a clean Docker build.

</details>

<details>
<summary>Testing the packages</summary>

`pnpm smoke` installs and starts every built package in clean containers of the distros it targets (`./build-scripts/test/all.sh`; `--omit deb,rpm` skips formats, `./build-scripts/test/<format>.sh` runs one). Each test pulls its distro images first; images not on the machine yet are listed (about 0.1–0.4 GB each, about 2 GB for every format) and the tests ask before downloading them (`--yes` skips the question).

</details>

## Tech stack

- **Backend:** Rust ([Tauri 2](https://v2.tauri.app/)), in `src-tauri/`
- **Frontend:** React 19, Tailwind 4, Jotai, in `src/`
- **Audio:** [GStreamer](https://gstreamer.freedesktop.org/), with direct ALSA output for exclusive mode
- **Config:** `~/.config/sone/` (Flatpak, Snap and portable AppImage paths are under [Custom theme file](#custom-theme-file))

## Contributing

Issues and pull requests are welcome on [GitHub](https://github.com/lullabyX/sone). To set up a development environment, follow [Building from source](#building-from-source). AI-assisted contributions are welcome, as long as they're reviewed and manually tested.

**Reporting a bug?** In **Settings → Utilities**, copy **System info** into the issue. If you can, turn on **Write logs to disk**, reproduce the problem and attach the log; the **Log folder** row shows where it is.

If you find SONE useful, a star on the repository helps others find it.

## Credits

The equalizer's headphone presets come from [AutoEq](https://github.com/jaakkopasanen/AutoEq) and from [oratory1990](https://www.reddit.com/r/oratory1990/) via [OPRA](https://github.com/opra-project/OPRA), an open, community-run collection of headphone presets licensed under [CC BY-SA 4.0](https://creativecommons.org/licenses/by-sa/4.0/).

## Disclaimer

SONE is an independent, community-driven project. It is **not affiliated with, endorsed by, or connected to TIDAL** in any way. All content is streamed directly from TIDAL's service and requires a valid paid subscription. SONE is a streaming client only — it does not support offline downloads, and does not redistribute or circumvent protection of any content. As with any third-party client, please be aware of TIDAL's terms of use.

SONE is developed with AI assistance; every change is reviewed and tested before release.

All trademarks belong to their respective owners.

## License

[GPL-3.0-only](LICENSE)

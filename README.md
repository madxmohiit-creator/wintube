# WinTube

[![License: GPL v3](https://img.shields.io/badge/License-GPLv3-blue.svg)](./LICENSE)
![Platform: Windows 10/11](https://img.shields.io/badge/Platform-Windows%2010%2F11-0078D6?logo=windows)
![Language: Rust](https://img.shields.io/badge/Built%20with-Rust%20%2B%20Slint-orange?logo=rust)

A lightweight, native Windows YouTube desktop client built in **Rust + Slint** — talking directly to YouTube's public InnerTube endpoints with **zero API keys**, **zero Electron/WebView bloat**, and **zero external runtime tools** (`yt-dlp`, `mpv`, `ffmpeg`, Python, CMake, or OpenSSL are **not** required).

WinTube combines hardware-accelerated **Windows Media Foundation** video decoding, low-latency **WASAPI** audio with pure-Rust real-time DSP, and a customizable **Windows 11 Mica/Acrylic** glass interface.

---

## Key Features

### Discovery & Direct InnerTube Client
- **No Google Account or API Key Required:** Live Home feed with topic chips (*For You*, *Subscriptions*, *History*, *Music*, *Gaming*, *Technology*, *4K Cinema*, *Podcasts*) and local algorithm personalization.
- **Instant Search & Filters:** Search videos with quick filters for **Most Relevant**, **Latest First**, **Channels**, and **Shorts**, plus local search history chips.
- **In-App Channel Pages:** View creator banners, subscriber counts, descriptions, and uploads without leaving the app, and subscribe locally.
- **Engagement & Comments:** Live Like/Dislike ratios (via YouTube + Return YouTube Dislike) and top comment threads.
- **Clipboard Quick-Open (`Ctrl+V`):** Copy any `youtube.com`, `youtu.be`, `/shorts/`, or 11-character video ID and press `Ctrl+V` (or click **Paste Link**) to open it immediately.

### Hardware-Accelerated Playback & Live Audio DSP
- **Native Windows Media Pipeline:** GPU-accelerated decoding via **Windows Media Foundation (DXVA2 / D3D11VA)** paired with a custom pure-Rust HTTP range streaming proxy (`127.0.0.1`) and **WASAPI** audio output (`cpal`).
- **5-Band Real-Time Audio Equalizer:** Pure-Rust biquad EQ applied live to the WASAPI audio stream with zero playback interruption (**Flat**, **Bass Boost**, **Vocal / Podcast**, **Cinema**, **Night Mode**).
- **Adaptive RMS Loudness Normalization:** Automatically balances volume across quiet speech and loud music videos with built-in soft-clipping peak protection.
- **Smart Next-Video Prefetch:** Pre-fetches stream manifests for your next queued or Up Next video so transitions start immediately.
- **Multi-Language Audio & Quality Switching:** Switch resolutions (`360p` up to `4K`) and dubbed audio tracks seamlessly mid-stream.

### Smart Player Controls
- **SponsorBlock Auto-Skip (Per-Category):** Automatically skips `sponsor`, `intro`, `outro`, `selfpromo`, and `interaction` segments with colored timeline markers — each category individually toggleable.
- **DeArrow Clean Titles:** Optional toggle to replace sensational or clickbait titles with community-sourced clean titles.
- **Loop & A–B Loop:** Repeat the current video or mark custom **A** and **B** timestamps on the scrubber bar to loop any section (e.g., music riffs or tutorials).
- **Sleep Timer:** Built-in countdown presets (`15m`, `30m`, `60m`, or `End of Video`) that pause playback automatically when time expires.
- **Resume, Chapters & Captions:** Remembers where you left off, renders clickable chapters, and overlays customizable timed captions (`14px` / `18px` / `24px`).

### Picture-in-Picture & Windows Integration
- **Upgraded Floating PiP Window:** Always-on-top mini-player with smooth Win32 dragging, automatic **screen-edge corner snapping**, S/M/L size presets, live bottom progress bar, and **Previous / Play-Pause / Next** controls.
- **Global Hardware Media Keys:** Keyboard and headset media keys (*Play/Pause*, *Next*, *Previous*, *Stop*) work even when WinTube is minimized or in the background.
- **System Tray Mode:** Optional *Minimize to System Tray* support with quick tray menu playback controls.
- **Dynamic Window Title:** Displays the active video title (`<Video Title> — WinTube`) in the Windows taskbar and Alt+Tab switcher.

### Offline Downloads, Playlists & Local Privacy
- **Background Concurrent Downloads:** Press & hold or click Download for a GTA-style radial quality wheel (`360p`, `720p`, `1080p`, `Audio Only`), with pause/resume, retry, and offline playback.
- **Custom Download Folder & Explorer Integration:** Save downloads to your chosen folder with one-click quick presets (`Videos\WinTube`, `Downloads\WinTube`, `Music\WinTube`) and **Open in Folder** (selects files directly in Windows Explorer).
- **Persistent LRU Disk Thumbnail Cache:** Caches thumbnails locally under `%LOCALAPPDATA%\WinTube\thumb_cache\` for instant scrolling and instant startup.
- **Playlists, Queue & Library Backup:** Build custom playlists, manage an Up Next playback queue, and export/import your entire library, subscriptions, history, and settings as a single portable JSON backup (`Documents\WinTube\WinTube_Backup.json`).
- **Windows 11 Design & Customization:** Choose **Mica**, **Acrylic**, or **Solid** window vibrancy, **Ambient Mode** background glow, animated skeleton loaders, resizable & auto-folding floating dock, and one-click **Reset All to Defaults**.

---

## Keyboard Shortcuts

| Shortcut | Action |
| :--- | :--- |
| `Ctrl + V` | Open YouTube URL or Video ID from clipboard |
| `Space` / `K` | Play / Pause (when player is open) |
| `J` / `L` | Seek backward / forward 10 seconds |
| `M` | Mute / Unmute audio |
| `C` | Toggle closed captions |
| `T` | Toggle Theater Mode |
| `F` | Toggle Fullscreen |
| `P` | Pop out Picture-in-Picture (PiP) |
| `1` – `5` | Switch tabs (*Home*, *Search*, *Playlists*, *Downloads*, *Settings*) |
| `Esc` | Exit Fullscreen, close player, or dismiss radial menu |
| `Media Keys` | Global Play/Pause, Next, Previous, Stop (background & tray) |

---

## Building the Native Desktop App (Windows)

### Prerequisites
- **Windows 10 / 11** (64-bit)
- **Rust toolchain** (`rustup`, supporting either `stable-x86_64-pc-windows-gnu` with MSYS2/MinGW-w64 `gcc`, or `stable-x86_64-pc-windows-msvc`)

> No Qt, Skia, CMake, Python, NASM, OpenSSL, `ffmpeg`, or `yt-dlp` installations are needed. TLS uses Windows built-in SChannel (`native-tls`) and media decoding uses Windows Media Foundation.

### Build & Run
```bash
cargo build --release
cargo run --release
```

The compiled executable is created at:
```text
target/release/wintube.exe
```

---

## Optional Web Preview

This repository also includes an optional browser preview (`server.ts`, `src/`). Requires **Node.js 20+**:

```bash
npm install
npm run dev
```

Open `http://localhost:3000` in your browser.

> **Note:** Browser tabs cannot access local Windows Media Foundation decoders, WASAPI audio DSP, global hardware media keys, or local download directories. For the full native Windows experience, build and run the Rust + Slint app inside `wintube/`.

---

## Project Structure

```text
.
├── wintube/                        # Standalone native Rust + Slint Windows app
│   ├── Cargo.toml                  # Lean Windows dependencies (Slint, Tokio, Media Foundation, WASAPI)
│   ├── build.rs                    # Slint UI compiler entry
│   ├── src/
│   │   ├── main.rs                 # App state, event loop, Win32 clipboard/PiP & callbacks
│   │   ├── tray.rs                 # Native Win32 system tray icon & global media keys listener
│   │   ├── config/                 # Theme, vibrancy, EQ, SponsorBlock & app settings persistence
│   │   ├── downloads/              # Concurrent HTTP download manager & Explorer integration
│   │   ├── innertube/              # Direct YouTube InnerTube, SponsorBlock, DeArrow, RYD & LRU thumb cache
│   │   ├── player/                 # Media Foundation GPU pipeline, MP4 demuxer, HTTP proxy & 5-band WASAPI DSP
│   │   └── storage/                # Atomic local JSON store & portable library Backup/Restore
│   └── ui/                         # Slint UI components, glass themes & PiP window
├── server.ts                       # Optional Express + InnerTube proxy for web preview
├── src/                            # Optional React browser preview UI
├── LICENSE                         # GNU General Public License v3.0
└── README.md
```

---

## License

This project is licensed under the **GNU General Public License v3.0 (GPL-3.0)** — see the [LICENSE](./LICENSE) file for full details.

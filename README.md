# WinTube

A standalone, lightweight Windows YouTube desktop client built in **pure Rust + Slint** — talking directly to YouTube's public InnerTube endpoints with zero API keys, zero WebView/Electron overhead, and zero external tools (`yt-dlp`, `mpv`, `ffmpeg`, Python, CMake, or Visual Studio Build Tools are **not** required).

This repository contains:
- **`wintube/`** — The standalone native Windows desktop app (strictly `Cargo.toml`, `.rs`, and `.slint` files).
- **Root web app (`server.ts`, `src/`)** — An optional browser preview of the interface and InnerTube client.

---

## Features

- **Direct InnerTube Client (No API Key):** Live Home feed, personalized recommendations based on local watch history + YouTube's related graph, and instant search.
- **Search Filters:** Filter directly by **Most Relevant**, **Latest First**, **Channels**, and **Shorts**.
- **In-App Channel Pages:** Browse creator banners, subscriber counts, descriptions, and uploads without launching an external browser.
- **Native Media Pipeline (`wintube/`):** Pure-Rust MP4 demuxer, H.264 decoder (`rusty_h264`), AAC/MP3 audio decoding (`symphonia` + `cpal`), HLS playlist parsing, stream quality selection, and multi-language audio track switching.
- **Engagement & Comments:** Live Like/Dislike counts (YouTube + Return YouTube Dislike) and top comments fetched directly.
- **Floating iOS-Style Dock:** Automatically folds to a compact icon while scrolling down and expands on scroll up or tap.
- **Downloads, Playlists & Offline Mode:** Local JSON storage, background HTTP downloads saved to `%USERPROFILE%\Videos\WinTube\`, custom playlists, and offline playback.
- **Settings & Visual Customization:** Themes, Windows Acrylic/Mica vibrancy, Ambient Mode glow toggle, and one-click Algorithm Cache & Media Cache reset.

---

## Building the Native Rust + Slint Desktop App (Windows)

### Prerequisites
- **Rust toolchain** (`stable-x86_64-pc-windows-gnu` or MSVC)
- **MSYS2 / MinGW-w64** (`mingw-w64-x86_64-gcc`) and **NASM** (if using the GNU ABI)

No C++ Skia, Qt, CMake, Python, OpenSSL, or FFmpeg installations are required.

### Build & Run
```bash
cd wintube
cargo build --release
cargo run --release
```

The optimized binary will be generated at:
```text
wintube/target/release/wintube.exe
```

---

## Running the Optional Web Preview

Requires **Node.js 20+**:

```bash
npm install
npm run dev
```

Open `http://localhost:3000` in your browser.

> **Note on Web Preview vs. Native Rust + Slint App:**
> Because browser tabs cannot access local Windows folders or bypass iframe audio restrictions, the web preview simulates local download progress and switches caption/UI languages on the embedded player. In the compiled native Rust + Slint app (`wintube/`), downloads write real files to disk, offline mode decodes saved local files, and the language selector switches YouTube's real multi-language audio tracks.

---

## Project Structure

```text
.
├── wintube/                  # Standalone pure Rust + Slint Windows app
│   ├── Cargo.toml
│   ├── build.rs
│   ├── src/
│   │   ├── main.rs
│   │   ├── config/           # Theme & vibrancy persistence
│   │   ├── downloads/        # Concurrent HTTP download manager
│   │   ├── innertube/        # Direct YouTube InnerTube & HLS client
│   │   ├── player/           # Pure-Rust MP4/H.264/AAC playback engine
│   │   └── storage/          # Atomic local JSON database
│   └── ui/                   # Slint UI components & themes
├── server.ts                 # Optional Express + InnerTube proxy for web preview
├── src/                      # Optional React web preview UI
├── .gitignore
├── .gitattributes
├── .env.example
└── LICENSE
```

---

## License

MIT — see [LICENSE](./LICENSE).

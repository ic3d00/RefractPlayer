# RefractPlayer

A fast video player and converter for Windows, written in Rust, in a window of live frosted glass.

![RefractPlayer playing a video, with the desktop refracted through the glass around it](assets/demo.gif)

**[Download for Windows](https://github.com/ic3d00/RefractPlayer/releases/latest)**: unzip anywhere and run `RefractPlayer.exe`. Nothing to install.

Or with winget: `winget install IC3D.RefractPlayer`

[![Downloads](https://img.shields.io/github/downloads/ic3d00/RefractPlayer/total?label=downloads&color=3b82f6)](https://github.com/ic3d00/RefractPlayer/releases) [![Latest release](https://img.shields.io/github/v/release/ic3d00/RefractPlayer?label=release&color=7c3aed)](https://github.com/ic3d00/RefractPlayer/releases/latest) [![Stars](https://img.shields.io/github/stars/ic3d00/RefractPlayer?style=flat&color=eab308)](https://github.com/ic3d00/RefractPlayer/stargazers) [![Buy me a coffee](https://img.shields.io/badge/Buy%20me%20a%20coffee-support-FFDD00?logo=buymeacoffee&logoColor=black)](https://buymeacoffee.com/guilhermeru)

- **Plays practically everything.** MP4, MKV, WebM, AVI, MOV, WMV, FLV, TS, ProRes, AV1, HEVC, VP9 and the rest, plus audio files. Decoding runs on the GPU when it can. Playback is done by [libmpv](https://mpv.io), which has FFmpeg inside.
- **Opens in a blink.** No store app or media library is started first. The window appears and the first frame follows.
- **Built-in converter.** MP4 (H.264, HEVC, AV1), WebM, MKV and MP4 remux, GIF, MP3, M4A, FLAC and WAV. It uses the AMD, NVIDIA or Intel GPU encoder when that works on the PC, and runs at low priority so games and other work stay smooth.
- **HyperGlass window.** The window bends and frosts the screen behind it, using the glass engine from [rustyfiles](https://github.com/gelenmedya/rustyfiles). If rustyfiles is installed, RefractPlayer follows its glass settings. The glass is switched off in full screen and while a game is in front.

## Settings

The gear in the title bar opens Settings:

- **Glass window**: switch the frosted glass off if you prefer a plain dark window. It uses less of the graphics card, and the next start is faster.
- **Hardware decoding**: decode on the graphics card (on by default). Turn it off if a video shows glitches.
- **Resume where I left off**: reopens a video where you stopped it (on by default).
- **Loop** and **Always on top**.
- **Play the next file**: goes on to the next file in the folder when one ends (off by default).
- **Smooth motion**: times the video to the refresh rate of your screen and blends frames where the two rates do not line up (off by default).
- **Check for updates**: once a day RefractPlayer asks GitHub for the latest release (on by default). That request is the only one it makes, and nothing about you or your videos goes with it. When there is a new version, a button in the title bar downloads it, checks its SHA-256 against the one GitHub publishes and installs it; a restart finishes. A copy installed with winget leaves updates to `winget upgrade`.
- **Set as default**: registers RefractPlayer with Windows for video and audio files and opens the Default apps page, where you click *Set default*. Windows does not let any program make itself the default without that click.

For installers and scripts: `RefractPlayer.exe --register` registers the file types silently, and `--unregister` removes them.

## Keys

| key | action |
| --- | --- |
| Space or K | play / pause |
| Left / Right | back / forward 5 s |
| J / L | back / forward 10 s |
| Up / Down, mouse wheel | volume |
| M | mute |
| F, Enter, double-click | full screen |
| Esc | leave full screen, close the converter |
| PgUp / PgDn | previous / next file in the folder |
| A / S | next audio track / next subtitles |
| [ / ] or - / + | slower / faster in steps of 0.05x |
| Backspace | normal speed |
| G / H | subtitles earlier / later by 0.1 s |
| C | converter |
| Ctrl+O | open a file |
| Ctrl+S | snapshot to the Desktop |
| Ctrl+scroll | zoom toward the pointer (drag to move around) |
| Ctrl+0 | reset zoom |

Playback speed is also in the control bar, and it is remembered. The pitch of the sound stays the same.

Drop a subtitle file (SRT, ASS, VTT and others) on a playing video to add it. The subtitle button opens a small panel with track, size and delay.

## Running it

RefractPlayer needs two engines next to `RefractPlayer.exe`:

```
RefractPlayer.exe
libmpv-2.dll            from https://github.com/shinchiro/mpv-winbuild-cmake/releases (mpv-dev-x86_64)
ffmpeg/bin/ffmpeg.exe   from https://github.com/BtbN/FFmpeg-Builds/releases (win64-gpl-shared)
ffmpeg/bin/ffprobe.exe
ffmpeg/bin/*.dll
```

Without `libmpv-2.dll` the window says that playback is missing. Without FFmpeg, only the converter is unavailable.

Settings and the log are kept in `%APPDATA%\RefractPlayer`. To turn the glass off, create an empty file named `noglass` there.

## Building

```
cargo build --release
```

Rust 1.88 or newer. There is no build-time dependency on mpv or FFmpeg: libmpv is loaded when the program starts, and FFmpeg runs as its own process.

## How the glass works

Inside the window there are three layers, from bottom to top:

1. HyperGlass, a DirectComposition visual placed behind the window's child windows.
2. The picture, a child window that mpv draws into with Direct3D 11.
3. The interface (egui on wgpu and DirectX 12), drawn on a DirectComposition visual placed above the child windows and cleared to transparent. The controls float over the picture, and the glass shows wherever nothing is painted.

wgpu normally puts its own visual behind the child windows, so `vendor/wgpu-hal` carries a one-line change that moves it on top (see `vendor/wgpu-hal/PATCH.md`). If DirectX 12 is unavailable, RefractPlayer falls back to OpenGL with a solid background.

## Licences

RefractPlayer's own code is MIT (see `LICENSE`). `vendor/rf-glass` is MIT, from rustyfiles. `vendor/wgpu-hal` is MIT or Apache-2.0, from wgpu. The mpv and FFmpeg builds named above are GPL. Anyone who distributes RefractPlayer bundled with those builds must follow the GPL for the bundle.

## Support

RefractPlayer is free and stays free. If it saves you time, you can [buy me a coffee](https://buymeacoffee.com/guilhermeru).

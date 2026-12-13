# Third-party notices

BOUNCE is licensed under the Mozilla Public License 2.0 (see `LICENSE`). It uses the following
third-party software. Full licence texts are in `LICENSES/`. Build and relinking instructions are in
`third_party/README.md`.

| Component | Licence | Text | Notes |
|---|---|---|---|
| FFmpeg 8.1.4 (libavutil, libavcodec, libavformat, libswresample) | LGPL-2.1-or-later | `LICENSES/FFmpeg-LGPL-2.1.txt` | Shared libraries, dynamically linked; source at https://ffmpeg.org/releases/ffmpeg-8.1.4.tar.xz |
| LAME 3.100 (libmp3lame) | LGPL-2.0-or-later | `LICENSES/LAME-LGPL-2.0.txt` | Shared library; source at https://lame.sourceforge.io |
| libsoxr 0.1.3 | LGPL-2.1-or-later | `LICENSES/libsoxr-LICENCE.txt` | Shared library; source at https://sourceforge.net/projects/soxr/ |
| libopus 1.6.1 | BSD-3-Clause | `LICENSES/libopus-BSD-3.txt` | Copyright Xiph.Org Foundation, Skype Limited, Octasic, Jean-Marc Valin, Timothy B. Terriberry, CSIRO, Gregory Maxwell, Mark Borgerding, Erik de Castro Lopo, Mozilla, Amazon |
| libogg 1.3.6 | BSD-3-Clause | `LICENSES/libogg-BSD-3.txt` | Copyright Xiph.Org Foundation |
| libvorbis 1.3.7 | BSD-3-Clause | `LICENSES/libvorbis-BSD-3.txt` | Copyright Xiph.Org Foundation |
| Monkey's Audio SDK 13.61 | BSD-3-Clause | `LICENSES/MonkeysAudio-BSD-3.txt` | Copyright 2000-2027 Matthew T. Ashland |
| cc, find-msvc-tools, shlex (Rust, build-time only) | MIT OR Apache-2.0 | crate sources | Not shipped in binaries |

BOUNCE's own Rust code has **no third-party runtime crates**. DSP, analysis, the FFT, the BS.1770
meter and the DSD decoder are original MPL-2.0 code.

Not used, by policy: libfdk-aac (non-free), any `--enable-gpl` FFmpeg component, Rubber Band (GPL).

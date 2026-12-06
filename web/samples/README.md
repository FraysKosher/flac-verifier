# CC0 Web Demo Audio Samples

Self-contained 12-second, 16-bit / 44.1 kHz stereo FLAC fixtures used by the 1-click Web Demo (`Try an example`) and WASM integration tests.

## Source & License

- **Work**: Cacotopos - "Vortex of leaves" (track 09, *Noctilucent* netlabel, 2012)
- **Source**: <https://archive.org/details/nocti22>
- **License**: **CC0 1.0 Universal (Public Domain Dedication)** - <https://creativecommons.org/publicdomain/zero/1.0/>

## Toolchain Provenance

Generated with:

```text
ffmpeg version 2025-01-20-git-504df09c34-full_build-www.gyan.dev Copyright (c) 2000-2025 the FFmpeg developers
built with gcc 14.2.0 (Rev1, Built by MSYS2 project)
libavutil      59. 55.100 / 59. 55.100
libavcodec     61. 31.101 / 61. 31.101
libavformat    61.  9.106 / 61.  9.106
libavdevice    61.  4.100 / 61.  4.100
libavfilter    10.  6.101 / 10.  6.101
libswscale      8. 13.100 /  8. 13.100
libswresample   5.  4.100 /  5.  4.100
libpostproc    58.  4.100 / 58.  4.100
```

## Generation Commands

```bash
# 1. 12-second 16-bit / 44.1 kHz stereo lossless reference
ffmpeg -v error -y -i demo_lossless_excerpt.flac \
  -t 12 -map_metadata -1 -c:a flac -sample_fmt s16 -compression_level 8 \
  web/samples/demo_lossless_reference.flac

# 2. MP3 320 kbps CBR round-trip transcode re-encoded to 16-bit / 44.1 kHz stereo FLAC
ffmpeg -v error -y -i web/samples/demo_lossless_reference.flac \
  -c:a libmp3lame -b:a 320k -ar 44100 /tmp/demo_320.mp3
ffmpeg -v error -y -i /tmp/demo_320.mp3 \
  -map_metadata -1 -c:a flac -sample_fmt s16 -compression_level 8 \
  web/samples/demo_mp3_320_transcode.flac
rm -f /tmp/demo_320.mp3
```

## Checksums & Expected Engine 17.6 Verdicts

| File | SHA-256 | Format | MD5 Integrity | Engine 17.6 Origin Verdict |
|---|---|---|---|---|
| `demo_lossless_reference.flac` | `355ca64231be97b7c0c222d22616578354c80b03c58a9256450840e231a2f354` | 12.0s, 44.1 kHz, 16-bit stereo FLAC | `match` (`Verified (MD5 match)`) | `GENUINE LOSSLESS` (`score: 1.0`, fullband 22.1 kHz ceiling) |
| `demo_mp3_320_transcode.flac` | `f96d5ed89d279da49a7c00508944f7cdbbd597b1860defc6ccb6cee90af68f67` | 12.0s, 44.1 kHz, 16-bit stereo FLAC | `match` (`Verified (MD5 match)`) | `PROBABLE UPSCALE` (`score: 0.0`, `PQMF-576 (MP3)` lattice + `20 kHz` shelf) |

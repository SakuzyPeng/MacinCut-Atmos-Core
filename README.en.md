# MacinCut-Atmos-Core

[简体中文](README.md) · English

MacinCut cuts, remuxes and joins AC-4, E-AC-3 and Dolby Digital Plus JOC audio without transcoding. It copies complete compressed audio access units, including object positions, gains, reconstruction matrices, EMDF, dynamic range controls and unknown bitstream extensions. Each output contains one audio track.

[Download the CLI](https://github.com/SakuzyPeng/MacinCut-Atmos-Core/releases/latest) · [Run the desktop app from source](#running-from-source) · [Join tracks](#packet-joins) · [Use the Rust library](#build-and-embed)

**Check the copied range before sharing.** Exact edits can retain all audio preceding the chosen start. That audio is recoverable. Physical edits round outwards and may also include material outside the selection. MP4 cuts can retain the source title, artist and artwork.

## Try a cut

Extract the CLI ZIP for Apple Silicon Macs, Windows x64 or Linux x64 and open a terminal in the extracted directory. These commands use the included synthetic AC-4 tone. On Windows, replace `./macincut` with `.\macincut.exe`.

```sh
./macincut cut examples/moving.mp4 -o clip.m4a --start 0.05 --end 0.25 --dry-run
./macincut cut examples/moving.mp4 -o clip.m4a --start 0.05 --end 0.25
./macincut inspect clip.m4a
```

The first command previews the cut. Compare `Presentation` with `Copied` to see the extra audio retained around the 0.2-second selection. The second writes and verifies the file. The third should report 9,600 samples. In a source checkout the sample is at `crates/macincut-core/tests/fixtures/moving.mp4`.

## Desktop app

Drop files into the window or press Cmd+O / Ctrl+O. Each row writes a separate file. New files start with the complete track selected. Choose a track in the top right, then use **Add another clip** to reuse the same file index and waveform.

- Drag across a full track to select a range. Move either handle, drag the selection to shift it or Shift-drag a new range. The wheel zooms around the pointer. Pale green marks other clips from the same file.
- Enter seconds, `MM:SS.sss`, `HH:MM:SS.sss` or `#` followed by an exact sample number. Press Enter to apply. Copy range preserves time across sample rates.
- Choose M4A, MP4 or the matching elementary stream. The extension follows the format. Estimates count compressed payload bytes. Check the actual copied and playback ranges under Technical details. Each file is verified before publication. Cancelling keeps completed files. Replacement cannot overwrite an input or resolve duplicate names in the batch.
- Waveforms show decoded channel or object peaks. JOC uses the E-AC-3 base channels. Editing and export remain available if decoding fails. This version has no audio playback. Use the CLI to concatenate files.

### Running from source

```sh
cargo run --locked --release -p macincut-gui -- input.m4a
python3 -B scripts/gui.py
```

The first command runs the GUI with E-AC-3 waveforms. The second builds a local application and prepares the GPAC runtime for wrapping elementary streams. Use `--rebuild-runtime` to refresh existing libraries. On macOS the script creates an ad hoc signed `dist/MacinCut.app`. On other platforms it prints the path to the release executable. The UI uses system CJK fonts such as Noto Sans CJK on Linux.

AC-4 waveforms require the ETSI tables generated according to the pinned [MacinDecode AC-4 Core](https://github.com/SakuzyPeng/MacinDecode-AC4-Core/tree/21c6b3b56dcb098f4b48ac8f752326087d8ad324) instructions. Pass `--spec-dir` or set `MACINDECODE_AC4_SPEC_DIR` to the spec directory containing `generated/`. With Cargo, set that variable and add `--features ac4-waveform`. Omit both if the tables are unavailable. AC-4 editing and verification still work. The CLI release package is built separately.

## CLI

Run `./macincut` from the extracted package, or `.\macincut.exe` on Windows. Keep `macincut-runtime` next to the executable for elementary-stream import into MP4. The following commands assume the CLI is on PATH.

```sh
macincut inspect input.m4a
macincut cut input.m4a -o clip.m4a --start 5 --end 10
macincut cut input.ac4 -o clip.m4a --start 00:00:05.5 --duration 30
macincut cut video.mp4 --track-id 2 -o clip.ec3 --start 5 --end 10
macincut cut input.m4a -o clip.m4a --start-sample 240001 --end-sample 480001
macincut cut input.m4a -o clip.m4a --start 5 --end 10 --dry-run --json
macincut cut input.ec3 -o clip.mp4 --start 15 --duration 10 --max-preroll 2
macincut cut input.mp4 -o aligned.m4a --mode aligned --start 5 --end 10
```

| Destination | Default | Audio coverage |
|---|---|---|
| `.mp4` or `.m4a` | `exact` | Sample-domain presentation selection. Also supports `--mode aligned` |
| `.ac4` | `aligned` | Complete AC-4 sync frames |
| `.ec3` or `.eac3` | `aligned` | Complete six-block E-AC-3 access units with dependent substreams |

- Input detection uses the file contents. If an MP4 has multiple supported audio tracks, specify the `--track-id` printed by `inspect`. Raw input has ID 1. Output must keep the same codec.
- The start is inclusive and the end exclusive. Use decimal seconds, `HH:MM:SS.sss` with up to nine decimal places or zero-based PCM frame numbers. Time values round to the nearest sample, ties upwards. `--duration` counts from the converted start. Omit both endpoints for whole-track remuxing. Raw time starts at the first coded unit and carries no original MP4 trim information.
- `--max-preroll` caps earlier audio, including original priming, in seconds or clock notation. Exceeding the limit fails. `--dry-run` reads and plans without creating a destination or invoking GPAC. `--force` permits atomic replacement except for the input or an alias of it.
- `--json` writes `schema_version: 1`, `kind` and `data` to stdout. `inspect` returns track information and the first 32 safe points. In `plan` and `cut` reports, `requested`, `copied` and `presentation` use source presentation samples. Negative numbers denote earlier hidden media. `duration_samples` counts actual output samples. Progress and diagnostics go to stderr. Exit codes are 0 for success, 2 for usage or selection errors, 130 for cancellation and 1 for other failures.
- The CLI writes a temporary file in the destination directory. It reads the result back, checking configuration, tags, timing, unit count, each payload and SHA-256 before publication. Ctrl+C requests cancellation. `verified` covers these checks.

## Precision and limitations

**Exact mode** composes the source edit and the requested selection, preserving any applicable leading silence. It uses an MP4 edit list with a movie clock matching the sample rate. The playback device must honour edits and decode preroll. Bitstream passthrough, another remux or a different player may ignore these instructions.

- AC-4 full random access permits independent playback. A local A-JOC comparison found that starting at an intermediate I-frame changed some decoded object samples. Exact AC-4 therefore retains the history from the first source AU. Preview the extra audio with `--dry-run`.
- Plain E-AC-3 uses one preceding AU. JOC looks for three consecutive full matrix and object updates with matching binding, sequence and timing. Inheritance, overlapping ramps and metadata offsets can require more history, up to the original start. QMF lookahead uses 577 samples for the ordinary path or 1217 for Flat 7.1 and uncertain bindings, bounded by actual media.
- **Aligned mode** starts at the latest independent point at or before the request and includes the complete final AU. AC-4 checks the global I-frame, all audio, OAMD and presentation independence flags and the container sync table. JOC needs a full refresh. Alignment can cross multiple packets to an earlier nonzero entry. The queue and CLI report how much earlier playback starts. If a later packet would have to fall back to the first packet or presentation zero, planning fails before export. Starting explicitly at zero or rounding within the first packet is allowed. No additional hiding edit is written. The cold-start sound may differ from an uninterrupted decode.
- Raw AC-4 copies preserve the original AC40 or AC41 frame and CRC. Import strips the Annex G framing and extraction adds AC40 framing. The payload digest excludes these transport headers. E-AC-3 retains I0 and dependent substreams intact.
- AC-4 indexing checks the sequence counter and configuration on each frame. It accepts normal wraparound and restarts after zero and rejects sequence gaps, object layout changes and substream remapping. For raw E-AC-3 import, the generated `dec3` records the peak rate across all copied frame sets, rounded up to whole kb/s, and the independent substream's audio service mode (`bsmod`).
- Some FFmpeg files shorten the final E-AC-3 packet in `stts`. When the packet is complete and its duration is a positive whole number of samples, MacinCut reports the trim and restores the coded duration of 1536 samples. Exact mode preserves the presentation end through the edit list. Aligned mode includes the tail padding. One-sample timestamp jitter is reported and preserved.
- MP4 cuts preserve the sample entry, `dac4` or `dec3`, track name, language and recognised iTunes tags such as title, artist, album, artwork, date, genre, copyright and track number. If the original dec3 omits a JOC flag, the original configuration is preserved with a warning. Chapters, lyrics, stale gapless fields and unrecognised tags are skipped. Raw outputs do not carry container metadata.
- Input must be clear, non-fragmented and self-contained with a single audio sample description per selected track, linear audio timestamps, stable configuration and a media clock divisible by the sample rate. An optional leading empty edit and one unit-rate media edit are supported. AC-4 alternating durations are preserved. A selection must include audio. Limits are 64 MiB of moov, approximately 16 MiB per AC-4 AU and four million AUs per track. Index memory scales with packet count. Audio is streamed.
- No decryption, video output, TrueHD, APAC, gain changes or fades. Distribution streams do not contain every detail of the original production master.

## Packet joins

`concat` copies complete compressed packets without transcoding. Pass two or more paths in order or use the [JSON manifest example](README.md#原码流拼接). Paths are relative to the manifest. A segment may specify `track_id`, times in `start` and `end`, or PCM frame positions in `start_sample` and `end_sample`.

```sh
macincut concat part1.ec3 part2.ec3 -o joined.ec3
macincut concat --manifest edit.json -o joined.m4a --dry-run --json
macincut concat --manifest edit.json -o joined.m4a
```

- MP4 uses one edit for the first segment's preroll and final segment's lookahead. Each internal join must end on a packet boundary and resume on an independent packet. AC-4 topology and sequence or JOC refresh, binding and sequence must be compatible. Separately encoded files may fail these checks.
- Raw output requires whole packet intervals. Explicit `--aligned` allows outward rounding and may repeat or expose extra audio. The first AC-4 segment includes the original decoding history from the beginning. Physical output plays that history. Check `source_packets` with `--dry-run --json`.
- File tags are omitted. GPAC supplies the MP4 configuration. Set `--scratch-dir` to keep the temporary compressed stream on another volume. MacinCut checks payload SHA-256 and timing before publication. `--force` protects inputs and the manifest. Identical packets do not guarantee uninterrupted decoder state or click-free joins.

## Build and embed

Rust 2024, MSRV 1.98. The optional native runtime needs Python 3.12+, CMake 3.21+ and a C toolchain. Set `MACINCUT_GPAC_ARCHIVE` to reuse the pinned source tarball. Production does not run FFmpeg or MP4Box.

```sh
cargo build --release --locked
python3 -B scripts/runtime.py --release
cargo fmt --all -- --check
cargo clippy --locked --workspace --all-targets -- -D warnings
cargo test --locked --workspace --release
python3 -B scripts/package.py --reuse-runtime
```

By default `scripts/package.py` builds the runtime and tests the staged executable before producing a ZIP and checksum under `dist/`. CI targets Apple Silicon, Windows x64 and Linux x64. Cargo alone builds everything except the dynamic runtime.

Use `macincut-core` from the same repository. `inspect` lists tracks, `plan` returns an immutable job, `execute` copies and verifies, and `verify` rechecks a completed output. Keep the seekable input unchanged and pass an empty readable and writable scratch file. Return false from the progress callback to cancel. A [Rust example](README.md#开发与集成) uses memory cursors. For raw import, pass `Some(&macincut_gpac::Gpac::bundled())` or implement `ConfigProvider`. A host muxer can call `mp4_sample_entry` and `visit_packets`, rebase the first DTS to zero and apply `media_start_ticks`, `leading_empty_samples` and the planned presentation duration.

See [validation](docs/VALIDATION.md) and [third-party notices and library replacement](THIRD_PARTY.md).

MacinCut is an independent project. Dolby product and format names identify compatible media.

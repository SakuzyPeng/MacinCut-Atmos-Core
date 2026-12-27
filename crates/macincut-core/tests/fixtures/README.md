These are synthetic test inputs from MacinDecode Spatial Player (commit 9f06967,
tests/fixtures/openjoc). No production audio is included. The two ordinary stereo
controls are FFmpeg-generated sine tones (MIT). The JOC vectors use OpenJOC's
Apache-2.0 synthetic admission fixtures. See licenses/OpenJOC-Apache-2.0.txt and
the source player's fixture notes for generation and modifications.

* seek-history.ec3 has 96 variable-length I0+D0 units. Units 5–74 reuse all
  matrices and 75–89 have overlapping 2048-sample ramps.
* edited-screen-joc.m4a has a 96-sample empty edit and exposes [200,1200).
  The unflagged dec3 is intentional. Its third AU repeats the second.
* offset-flat7.ec3 has three synthetic units with 1312-sample EMDF offsets.

service-vi.ec3 and service-hi.ec3 each contain two silent 48 kHz stereo frames
generated for MacinCut using FFmpeg 8.0.1 (MIT test inputs). Reproduce with
`ffmpeg -f lavfi -i anullsrc=sample_rate=48000:channel_layout=stereo -frames:a 1 -c:a eac3 -b:a 96k -audio_service_type vi -f eac3 service-vi.ec3`,
substituting `hi` for `vi` for the second frame.

moving.ac4 and moving.mp4 (MIT) contain the same synthetic 440 Hz mono tone
(16000 signed 16-bit samples, round(3500 sin(2π·440·i/48000))). Generated with
the author's own AC-4 encoder (A-SPX, I-frame interval 4, time-differential coding,
OAMD reuse). One object moves from (-1,1,0) to (1,1,0) at sample 8192.
The raw AC41 file has ten units. MP4 has 3392 priming samples and four sync points.

`seek-binding-change.ec3` is the Apache-2.0 synthetic fixture from MacinDecode
Spatial Player (043bda1, tests/fixtures/openjoc). It repeats six fully refreshed
units from seek-history with an opaque warp-3 trim element. The first six have
the complete compatibility signature. The last six only omit the codec data
on both payloads. Their dependent frame lengths and CRCs are updated.

"""Optional independent checks. Uses only local tools, test audio and temporary files."""
import argparse
import json
import os
from pathlib import Path
import subprocess
import tempfile

from smoke import FIX, run


def command(*args):
    return subprocess.check_output(args, text=True, stderr=subprocess.STDOUT)


def probe(movie):
    streams = json.loads(command("ffprobe", "-v", "error", "-select_streams", "a",
                                 "-show_streams", "-of", "json", movie))["streams"]
    assert len(streams) == 1
    return streams[0]


def decode(core, source, output):
    meta = json.loads(command(core, "export-objects-pcm", source, "-o", output))
    audio = meta["result"]["audio"]
    assert audio["bit_depth"] == 32 and audio["sample_rate_hz"] == 48000
    return audio["frames"], audio["channels"]


def pcm_compare(executable, core, source, dest, a, z, directory):
    # Reference is an uninterrupted decode from the actual source beginning.
    # Limit media to a short prefix with the same edit origin for long inputs.
    info, = run(executable, "inspect", source)
    if info["duration_samples"] > z + 48000:
        prefix = directory / "prefix.m4a"
        original = run(executable, "cut", source, "-o", prefix, "--end-sample", str(z + 48000))
        assert original["plan"]["first_unit"] == 0
        source = prefix
    full, short = directory / "source.wav", directory / "cut.wav"
    frames, channels = decode(core, source, full)
    assert decode(core, dest, short) == (z - a, channels)
    stride = channels * 4
    with full.open("rb") as x, short.open("rb") as y:
        x.seek((a - frames) * stride, os.SEEK_END)
        y.seek((a - z) * stride, os.SEEK_END)
        for remaining in range(z - a, 0, -4096):
            size = min(4096, remaining) * stride
            original = x.read(size)
            assert len(original) == size and y.read(size) == original
    print(f"AC-4 Core object PCM: {z-a} samples × {channels} rows, identical")


def check(args):
    with tempfile.TemporaryDirectory(prefix="macincut-") as scratch:
        directory = Path(scratch)
        src = args.ac4 or FIX / "moving.mp4"
        a, z = (240001, 480001) if args.ac4 else (5001, 14001)
        out = directory / "clip.m4a"
        report = run(args.executable, "cut", src, "-o", out, "--start-sample", str(a),
                     "--end-sample", str(z))
        assert report["verified"]
        stream = probe(out)
        assert stream["codec_tag_string"] == "ac-4"
        assert stream["duration_ts"] == z-a and stream["start_pts"] == 0
        assert "ac-4" in command("MP4Box", "-info", out)
        assert "AC-4" in command("mediainfo", "--Inform=Audio;%Format%", out)
        if args.core:
            pcm_compare(args.executable, args.core, src, out, a, z, directory)
        if args.player_tests:
            if not args.ac4:
                raise ValueError("player test requires --ac4 with several random access points")
            subprocess.run([args.player_tests, "--ignored",
                            "decoder::worker::tests::seeks_real_media_just_after_random_access_points",
                            "--exact"], env=dict(os.environ, MACINDECODE_AC4_TEST_MEDIA=str(out)),
                           check=True)
        src = args.joc or FIX / "seek-history.ec3"
        out = directory / "joc.mp4"
        run(args.executable, "cut", src, "--start", "0.25", "--duration", "1", "-o", out)
        stream = probe(out)
        assert stream["duration_ts"] == 48000
        assert "Atmos" in stream["profile"]
        assert "atmos" in command("MP4Box", "-info", out).lower()
        name = command("mediainfo", "--Inform=Audio;%Format_Commercial_IfAny%", out).strip()
        print("JOC MediaInfo:", name)
        # Some versions identify the synthetic dependent-substream vector
        # only as Dolby Digital Plus. Check the commercial label on real JOC.
        if args.joc:
            assert "Atmos" in name
        multi = directory / "multi.mp4"
        command("ffmpeg", "-nostdin", "-v", "error", "-f", "eac3", "-i", FIX / "48000-2ch.ec3",
                "-map", "0:a", "-map", "0:a", "-c", "copy", "-metadata", "artist=Artist",
                "-metadata", "title=Title", "-metadata:s:a:1", "language=chi",
                "-metadata:s:a:1", "handler_name=Second", multi)
        out = directory / "one.mp4"
        run(args.executable, "cut", multi, "--track-id", "2", "-o", out)
        stream = probe(out)
        assert stream["tags"]["language"] == "chi" and stream["tags"]["handler_name"] == "Second"
        tags = json.loads(command("ffprobe", "-v", "error", "-of", "json", "-show_format", out))
        assert tags["format"]["tags"]["title"] == "Title" and tags["format"]["tags"]["artist"] == "Artist"
        print("Single track selection, static tags and clocks OK")
        for rate in (32000, 44100, 48000):
            src = directory / f"encoded-{rate}.mp4"
            out = directory / f"exact-{rate}.m4a"
            command("ffmpeg", "-nostdin", "-v", "error", "-f", "lavfi", "-i",
                    f"sine=440:r={rate}:duration=1", "-c:a", "eac3", "-ac", "2", src)
            info, = run(args.executable, "inspect", src)
            duration = info["duration_samples"]
            report = run(args.executable, "cut", src, "-o", out)
            assert report["verified"] and probe(out)["duration_ts"] == duration
            tail = run(args.executable, "cut", out, "--start-sample", str(duration - 1),
                       "-o", directory / f"last-{rate}.m4a")
            assert tail["plan"]["duration_samples"] == 1
        print("Direct FFmpeg E-AC-3 input and one-sample EOF recuts OK")


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("executable", type=Path)
    cli.add_argument("--core", type=Path, help="macinac4 built with audio-decode")
    cli.add_argument("--ac4", type=Path, help="48 kHz A-JOC MP4 at least 11.1 seconds long")
    cli.add_argument("--joc", type=Path, help="48 kHz JOC test file at least 1.25 seconds long")
    cli.add_argument("--player-tests", type=Path, help="compiled Spatial Player test harness")
    args = cli.parse_args()
    check(args)

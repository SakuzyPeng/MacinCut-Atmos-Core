"""Exercise all container pairs with the packaged native libraries."""
import argparse
import json
from pathlib import Path
import subprocess
import tempfile

ROOT = Path(__file__).resolve().parents[1]
FIX = ROOT / "crates/macincut-core/tests/fixtures"


def run(exe, *args):
    proc = subprocess.run([exe, *args, "--json"], check=True, capture_output=True, text=True)
    reply = json.loads(proc.stdout)
    assert reply["schema_version"] == 1
    return reply["data"]


def smoke(exe):
    with tempfile.TemporaryDirectory() as tmp:
        tmp = Path(tmp)
        for name in ("moving.ac4", "seek-history.ec3", "offset-flat7.ec3",
                     "44100-2ch.ec3", "48000-2ch.ec3", "service-vi.ec3", "service-hi.ec3"):
            source = FIX / name
            raw = tmp / name
            movie = tmp / (name + ".m4a")
            clone = tmp / (name + ".mp4")
            info, = run(exe, "inspect", source)
            checks = []
            for src, out in [(source, movie), (movie, clone), (clone, raw)]:
                result = run(exe, "cut", src, "-o", out)
                assert result["verified"]
                assert result["plan"]["duration_samples"] == info["duration_samples"]
                checks.append(result["payload_sha256"])
            assert len(set(checks)) == 1
            if name in ("seek-history.ec3", "service-vi.ec3", "service-hi.ec3"):
                data = movie.read_bytes()
                pos = data.index(b"dec3") + 4
                rate = int.from_bytes(data[pos:pos+2], "big") >> 3
                assert rate == (139 if name == "seek-history.ec3" else 96)
                assert (data[pos+3] >> 4) & 7 == {"service-vi.ec3": 2, "service-hi.ec3": 3}.get(name, 0)
            back = run(exe, "cut", source, "-o", raw, "--force")
            assert back["payload_sha256"] == checks[0]
            assert raw.read_bytes() == source.read_bytes()
            for src in (source, movie):
                result = run(exe, "cut", src, "--start-sample", "120", "--end-sample", "121",
                             "-o", clone, "--force")
                assert result["plan"]["duration_samples"] == 1
                assert result["plan"]["unit_count"] == 1
            print(name, info["profile"], "OK")
        tone = FIX / "48000-2ch.ec3"
        joined = tmp / "joined.m4a"
        info = run(exe, "concat", tone, tone, "-o", joined)
        assert info["duration_samples"] == 24576
        extracted = tmp / "joined.ec3"
        report = run(exe, "cut", joined, "-o", extracted)
        assert info["payload_sha256"] == report["payload_sha256"]
        assert extracted.read_bytes() == tone.read_bytes() * 2
        print("Packet join and extraction OK")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    smoke(parser.parse_args().executable.resolve())

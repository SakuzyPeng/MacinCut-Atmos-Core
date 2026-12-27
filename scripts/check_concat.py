"""Check a packet join independently using two pre-encoded, aligned MP4 tracks."""
import argparse
import hashlib
import json
from pathlib import Path
import subprocess
import tempfile

from smoke import run


def packets(path):
    # Include priming and tail packets hidden by the presentation edit.
    table = json.loads(subprocess.check_output([
        "ffprobe", "-v", "error", "-ignore_editlist", "1", "-select_streams", "a:0",
        "-show_packets", "-show_entries", "packet=pos,size", "-of", "json", path,
    ]))["packets"]
    with path.open("rb") as stream:
        for row in table:
            stream.seek(int(row["pos"]))
            data = stream.read(int(row["size"]))
            assert len(data) == int(row["size"])
            yield data


def check(args):
    with tempfile.TemporaryDirectory(prefix="macincut-join-") as temp:
        folder = Path(temp)
        manifest = folder / "edit.json"
        manifest.write_text(json.dumps({"segments": [
            {"input": str(args.first.resolve()), "end_sample": args.split_sample},
            {"input": str(args.second.resolve()), "start_sample": args.split_sample},
        ]}), encoding="utf-8")
        joined = folder / "joined.m4a"
        result = run(args.executable, "concat", "--manifest", manifest, "-o", joined)
        assert result["verified"]
        assert result["segments"][1]["output_start_sample"] == args.split_sample
        digest = hashlib.sha256()
        count = 0
        # The two controls must have identical packet grids, edit origins and
        # durations. Require a different payload on each side of the splice.
        changed = [False, False]
        first, second = packets(args.first), packets(args.second)
        for i, out in enumerate(packets(joined)):
            a, b = next(first), next(second)
            if i < args.split_packet:
                assert out == a, i
                changed[0] |= out != b
            else:
                assert out == b, i
                changed[1] |= out != a
            count += 1
            digest.update(out)
        assert all(changed) and count == args.output_packets
        assert digest.hexdigest() == result["payload_sha256"]
        print(f"{count} packets matched, {result['duration_samples']} samples, SHA-256 {digest.hexdigest()}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("executable", type=Path)
    parser.add_argument("first", type=Path)
    parser.add_argument("second", type=Path)
    parser.add_argument("--split-sample", type=int, required=True, help="presentation sample")
    parser.add_argument("--split-packet", type=int, required=True, help="packet index including priming")
    parser.add_argument("--output-packets", type=int, required=True, help="including retained tail")
    check(parser.parse_args())

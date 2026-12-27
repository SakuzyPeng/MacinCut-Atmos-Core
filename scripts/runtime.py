"""Build the optional local GPAC runtime. Only the installed libraries persist."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import platform
import shutil
import subprocess
import tarfile
import tempfile
import urllib.request

ROOT = Path(__file__).resolve().parents[1]
VERSION = "26.02.0"
SHA = "7a265e1cd58b317d8c9175816a54e0ab14199c21d81eb779047d7088fca52ae4"
URL = f"https://codeload.github.com/gpac/gpac/tar.gz/refs/tags/v{VERSION}"


def target_dir():
    raw = subprocess.check_output(
        ["cargo", "metadata", "--locked", "--no-deps", "--format-version", "1"], cwd=ROOT)
    return Path(json.loads(raw)["target_directory"])


def build(archive, dest):
    dest = dest.resolve()
    dest.mkdir(parents=True, exist_ok=True)
    with tempfile.TemporaryDirectory(prefix="gpac-build-", dir=dest.parent) as temp:
        work = Path(temp)
        if not archive:
            archive = work / "source.tar.gz"
            with urllib.request.urlopen(URL, timeout=90) as response, archive.open("wb") as out:
                shutil.copyfileobj(response, out)
        if hashlib.sha256(archive.read_bytes()).hexdigest() != SHA:
            raise ValueError("GPAC source SHA-256 mismatch")
        with tarfile.open(archive) as tar:
            tar.extractall(work, filter="data")
        source = work / f"gpac-{VERSION}"
        flags = []
        if platform.system() == "Windows":
            flags.extend(["-A", "x64"])
        elif platform.system() == "Darwin":
            flags.append("-DCMAKE_OSX_DEPLOYMENT_TARGET=14.0")
        def cmake(*args):
            subprocess.run(["cmake", *args], check=True, cwd=work)
        cmake("-S", ROOT / "native", "-B", "build", "-DCMAKE_BUILD_TYPE=Release",
              f"-DGPAC_ROOT={source.as_posix()}", *flags)
        cmake("--build", "build", "--config", "Release", "--parallel", "4")
        cmake("--install", "build", "--config", "Release", "--prefix", dest)
        shutil.copyfile(source / "COPYING", dest / "COPYING")
        if platform.system() == "Darwin":
            for lib in dest.glob("*.dylib"):
                subprocess.run(["codesign", "--force", "--sign", "-", "--timestamp=none", lib], check=True)


if __name__ == "__main__":
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--archive", type=Path, default=os.environ.get("MACINCUT_GPAC_ARCHIVE"))
    cli.add_argument("--release", action="store_true")
    cli.add_argument("--dest", type=Path)
    args = cli.parse_args()
    build(args.archive, args.dest or target_dir() / ("release" if args.release else "debug") / "macincut-runtime")

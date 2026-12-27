"""Build a local desktop app using the workspace target directory."""
import argparse
import os
from pathlib import Path
import plistlib
import shutil
import subprocess
import sys
import tempfile
import tomllib

from runtime import ROOT, build as build_runtime, target_dir


def mac_app(release, runtime):
    folder = ROOT / "dist"
    folder.mkdir(exist_ok=True)
    destination = folder / "MacinCut.app"
    with tempfile.TemporaryDirectory(dir=folder) as scratch:
        bundle = Path(scratch) / "MacinCut.app"
        contents = bundle / "Contents"
        resources = contents / "Resources"
        bin_dir = contents / "MacOS"
        resources.mkdir(parents=True)
        bin_dir.mkdir()
        shutil.copy2(release / "macincut-gui", bin_dir / "MacinCut")
        local = bin_dir / "macincut-runtime"
        local.mkdir()
        shutil.copy2(runtime / "COPYING", resources / "GPAC-COPYING")
        for name in ("libgpac.dylib", "macincut_config.dylib"):
            shutil.copy2(runtime / name, local / name)
        for name in ("LICENSE", "THIRD_PARTY.md", "licenses/OpenJOC-Apache-2.0.txt"):
            (resources / name).parent.mkdir(exist_ok=True)
            shutil.copy2(ROOT / name, resources / name)
        png = ROOT / "crates/macincut-gui/assets/icon.png"
        icons = Path(scratch) / "MacinCut.iconset"
        icons.mkdir()
        for size in (16, 32, 128, 256, 512):
            for suffix, pixels in (("", size), ("@2x", size * 2)):
                if pixels > 512:
                    continue
                path = icons / f"icon_{size}x{size}{suffix}.png"
                subprocess.run(["sips", "-z", str(pixels), str(pixels), png, "--out", path],
                               stdout=subprocess.DEVNULL, check=True)
        subprocess.run(["iconutil", "-c", "icns", icons, "-o", resources / "MacinCut.icns"], check=True)
        version = tomllib.loads((ROOT / "Cargo.toml").read_text())["workspace"]["package"]["version"]
        info = {
            "CFBundleIdentifier": "com.sakuzypeng.macincut",
            "CFBundleName": "MacinCut",
            "CFBundleDisplayName": "MacinCut",
            "CFBundleExecutable": "MacinCut",
            "CFBundleIconFile": "MacinCut.icns",
            "CFBundlePackageType": "APPL",
            "CFBundleShortVersionString": version,
            "CFBundleVersion": version,
            "CFBundleDevelopmentRegion": "en",
            "CFBundleLocalizations": ["en", "zh_CN"],
            "LSMinimumSystemVersion": "14.0",
            "NSHighResolutionCapable": True,
        }
        (contents / "Info.plist").write_bytes(plistlib.dumps(info))
        subprocess.run(["codesign", "--force", "--sign", "-", "--timestamp=none", bundle], check=True)
        subprocess.run(["codesign", "--verify", "--strict", "--deep", bundle], check=True)
        # Only replace our previous local build after the new bundle verifies.
        previous = Path(scratch) / "previous.app"
        if destination.exists():
            with (destination / "Contents/Info.plist").open("rb") as f:
                if plistlib.load(f).get("CFBundleIdentifier") != info["CFBundleIdentifier"]:
                    raise ValueError(f"Unrelated bundle at {destination}")
            destination.rename(previous)
        try:
            bundle.rename(destination)
        except OSError:
            if previous.exists():
                previous.rename(destination)
            raise
    return destination


def main():
    cli = argparse.ArgumentParser(description=__doc__)
    cli.add_argument("--spec-dir", type=Path, default=os.environ.get("MACINDECODE_AC4_SPEC_DIR"),
                     help="AC-4 Core spec directory with generated tables for PCM waveforms")
    cli.add_argument("--archive", type=Path, default=os.environ.get("MACINCUT_GPAC_ARCHIVE"))
    cli.add_argument("--rebuild-runtime", action="store_true")
    args = cli.parse_args()
    env = os.environ.copy()
    cargo = ["cargo", "build", "--locked", "--release", "-p", "macincut-gui"]
    if args.spec_dir:
        env["MACINDECODE_AC4_SPEC_DIR"] = str(args.spec_dir.resolve())
        cargo.extend(["--features", "ac4-waveform"])
    else:
        print("No AC-4 tables. AC-4 trimming remains available without a waveform.", flush=True)
    subprocess.run(cargo, env=env, cwd=ROOT, check=True)
    release = target_dir() / "release"
    runtime = release / "macincut-runtime"
    suffix = {"darwin": ".dylib", "win32": ".dll"}.get(sys.platform, ".so")
    if args.rebuild_runtime or not all((runtime / file).is_file() for file in
                                       ("libgpac" + suffix, "macincut_config" + suffix, "COPYING")):
        build_runtime(args.archive, runtime)
    if sys.platform == "darwin":
        print(mac_app(release, runtime))
    else:
        print(release / ("macincut-gui.exe" if sys.platform == "win32" else "macincut-gui"))


if __name__ == "__main__":
    main()

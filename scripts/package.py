"""Package the native host CLI, its tested GPAC runtime and corresponding source."""
import argparse
import hashlib
import json
import os
from pathlib import Path
import shutil
import subprocess
import tempfile
import urllib.request
import zipfile

from runtime import build, ROOT, SHA, URL, VERSION, target_dir
from smoke import FIX, run, smoke


def notices(host):
    manifest = json.loads(subprocess.check_output(
        ["cargo", "metadata", "--locked", "--format-version", "1", "--filter-platform", host],
        cwd=ROOT))
    # The workspace also contains the desktop app. Include only crates
    # reachable from the CLI shipped here, including its build dependencies.
    nodes = {node["id"]: node["deps"] for node in manifest["resolve"]["nodes"]}
    pending = [p["id"] for p in manifest["packages"] if p["name"] == "macincut-cli"]
    used = set()
    while pending:
        package_id = pending.pop()
        if package_id in used:
            continue
        used.add(package_id)
        pending.extend(dep["pkg"] for dep in nodes[package_id]
                       if any(edge["kind"] != "dev" for edge in dep["dep_kinds"]))
    texts = {}
    version = None
    for crate in manifest["packages"]:
        if crate["id"] not in used:
            continue
        name = crate["name"]
        if name == "macincut-cli":
            version = crate["version"]
        if name.startswith("macincut-"):
            continue
        if name.startswith("openjoc-"):
            files = [ROOT / "licenses/OpenJOC-Apache-2.0.txt"]
        elif name in ("block2", "objc2", "dispatch2", "objc2-encode"):
            files = [ROOT / "licenses/objc2-MIT.txt"]
        else:
            folder = Path(crate["manifest_path"]).parent
            files = sorted(f for f in folder.iterdir() if f.is_file() and
                           f.name.lower().startswith(("license", "notice", "copying", "copyright")))
        if not files:
            raise ValueError(f"no license file for {name}")
        for f in files:
            text = f.read_text(encoding="utf-8").strip()
            texts.setdefault(text, []).append(f"{name} {crate['version']} ({crate['license']})")
    if not version:
        raise ValueError("CLI package not found")
    content = "\n\n".join("\n".join(names) + "\n\n" + text for text, names in texts.items())
    return version, content + "\n"


def package(archive, reuse):
    host = next(line.split()[1] for line in subprocess.check_output(
        ["rustc", "-vV"], cwd=ROOT, text=True).splitlines() if line.startswith("host:"))
    ext, lib_ext = {
        "aarch64-apple-darwin": ("", ".dylib"),
        "x86_64-pc-windows-msvc": (".exe", ".dll"),
        "x86_64-unknown-linux-gnu": ("", ".so"),
    }[host]
    subprocess.run(["cargo", "build", "--locked", "--release", "-p", "macincut-cli"], cwd=ROOT, check=True)
    release = target_dir() / "release"
    version, licenses = notices(host)
    folder = ROOT / "dist"
    folder.mkdir(exist_ok=True)
    base = f"macincut-v{version}-{host}"
    with tempfile.TemporaryDirectory(dir=folder) as tmp:
        work = Path(tmp)
        if archive is None:
            archive = work / "gpac.tar.gz"
            with urllib.request.urlopen(URL, timeout=90) as response, archive.open("wb") as out:
                shutil.copyfileobj(response, out)
        if hashlib.sha256(archive.read_bytes()).hexdigest() != SHA:
            raise ValueError("GPAC source SHA-256 mismatch")
        if not reuse:
            build(archive, release / "macincut-runtime")
        stage = work / base
        runtime = stage / "macincut-runtime"
        runtime.mkdir(parents=True)
        for filename in ["libgpac" + lib_ext, "macincut_config" + lib_ext, "COPYING"]:
            shutil.copy2(release / "macincut-runtime" / filename, runtime)
        executable = stage / ("macincut" + ext)
        shutil.copy2(release / executable.name, executable)
        for name in ["LICENSE", "README.md", "README.en.md", "THIRD_PARTY.md",
                     "licenses/OpenJOC-Apache-2.0.txt", "docs/VALIDATION.md"]:
            (stage / name).parent.mkdir(exist_ok=True)
            shutil.copy2(ROOT / name, stage / name)
        (stage / "RUST-LICENSES.txt").write_text(licenses, encoding="utf-8")
        sample = stage / "examples" / "moving.mp4"
        sample.parent.mkdir()
        shutil.copy2(FIX / sample.name, sample)
        smoke(executable)
        # Run the README example outside the archive's staging tree.
        clip = work / "clip.m4a"
        args = ("cut", sample, "-o", clip, "--start", "0.05", "--end", "0.25")
        plan = run(executable, *args, "--dry-run")
        if clip.exists() or plan["duration_samples"] != 9600:
            raise ValueError("Unexpected example dry run")
        result = run(executable, *args)
        track, = run(executable, "inspect", clip)
        if not result["verified"] or track["duration_samples"] != 9600:
            raise ValueError("Example cut failed verification")
        destination = folder / f"{base}.zip"
        with zipfile.ZipFile(work / "cli.zip", "w", compression=zipfile.ZIP_DEFLATED) as bundle:
            for path in sorted(stage.rglob("*")):
                if path.is_file():
                    bundle.write(path, path.relative_to(work))
            for name in ["native/CMakeLists.txt", "native/config_bridge.c", "scripts/runtime.py"]:
                bundle.write(ROOT / name, f"{base}/source/{name}")
            bundle.write(archive, f"{base}/source/gpac-v{VERSION}.tar.gz", compress_type=zipfile.ZIP_STORED)
        (work / "cli.zip").replace(destination)
        digest = hashlib.sha256(destination.read_bytes()).hexdigest()
        destination.with_suffix(".zip.sha256").write_text(f"{digest}  {destination.name}\n", encoding="utf-8")
        print(destination, digest)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--archive", type=Path, default=os.environ.get("MACINCUT_GPAC_ARCHIVE"))
    parser.add_argument("--reuse-runtime", action="store_true", help="reuse a matching release runtime built by runtime.py")
    args = parser.parse_args()
    package(args.archive, args.reuse_runtime)

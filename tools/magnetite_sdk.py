#!/usr/bin/env python3
"""The Magnetite SDK for WebAssembly mods (docs/magnetite/sdk.md): one folder, zipped per OS, that makes wasm mods
for this commit's game with no game source and no SDK download.

    python3 tools/magnetite_sdk.py build OUT [--version V] [--api DIR] [--std FILE] [--zip FILE]
    python3 tools/magnetite_sdk.py check OUT [--scratch DIR] [--jobs N]

`build` writes OUT (missing or empty):

    magnetite-sdk.toml        the marker cargo-horizon-mod finds the SDK by: Magnetite version, game, build, toolchain
    README.md                 how to start, English and Russian
    bin/cargo-horizon-mod     the mod tool, built here (`.exe` on Windows); run from here it uses this SDK
    api/                      the mod API crates with their generated code (tools/sdk_api_source.py), or --api's copy
    horizon-wasm-std.wasm     the std member the game links every wasm mod against, or --std's copy
    examples/                 packaging/sdk/examples, pointed at api/ and pinned to this build
    docs/                     the modding guides and reference

and with --zip, a zip of it whose root folder is OUT's name. `check` copies OUT to a scratch folder, builds every
example and a mod from every wasm template with the SDK's own tool, and loads all the `.hmod`s with the game's wasm
loader (crates/horizon-mod-wasm/tests/sdk_mods.rs). Run with the game's environment (CARGO_TARGET_DIR and so on);
on Windows set PYTHONUTF8=1 for paths outside ASCII.
"""

import argparse
import os
import re
import shutil
import subprocess
import sys
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
EXAMPLES = ROOT / "packaging/sdk/examples"
README = ROOT / "packaging/sdk/README.md"
DOCS = ["sdk.md", "sdk.en.md", "modding.md", "modding.en.md", "modding-reference.md", "modding-reference.en.md",
        "server-mods.md"]
GAME = "26.3"
MARKER = "magnetite-sdk.toml"
API_CRATE = "crates/horizon-mod-api"
EXE = ".exe" if os.name == "nt" else ""
TOOL = f"cargo-horizon-mod{EXE}"
# The in-repo examples' path to the API, and the one they get in the SDK.
REPO_API = '"../../../../crates/horizon-mod-api"'
SDK_API = '"../../api/crates/horizon-mod-api"'
# A mod from each wasm template, with ids no example uses.
TEMPLATES = {"wasm": "starter_wasm", "wasm-server": "starter_server", "wasm-client": "starter_client"}


def run(command: list, **kwargs) -> str:
    print("+", " ".join(str(part) for part in command), flush=True)
    return subprocess.run(command, check=True, text=True, stdout=subprocess.PIPE, **kwargs).stdout


def target_dir() -> Path:
    return Path(os.environ.get("CARGO_TARGET_DIR", ROOT / "target"))


def empty_folder(out: Path) -> None:
    if out.exists() and any(out.iterdir()):
        sys.exit(f"error: {out} is not empty")
    out.mkdir(parents=True, exist_ok=True)


def example(source: Path, to: Path, commit: str, lock: Path) -> None:
    """An in-repo example as the SDK carries it: the API by the SDK's path, this build pinned, the API's lockfile."""
    shutil.copytree(source, to, ignore=shutil.ignore_patterns("target", ".horizon", "mod.wasm", "Cargo.lock"))
    cargo = (to / "Cargo.toml").read_text(encoding="utf-8")
    if cargo.count(REPO_API) != 1:
        sys.exit(f"error: {source}/Cargo.toml names the API other than by {REPO_API}")
    cargo = re.sub(r"(?m)^# In the game's repository.*\n(?:# .*\n)*",
                   "# The SDK's API, offline (cargo horizon-mod builds against it).\n", cargo)
    cargo = cargo.replace(REPO_API, SDK_API)
    cargo = cargo.replace("\n[workspace]", f'\n[package.metadata.horizon]\nsdk = "{commit}"\n\n[workspace]')
    (to / "Cargo.toml").write_bytes(cargo.encode())
    shutil.copyfile(lock, to / "Cargo.lock")


def build(out: Path, version: str, api: Path | None, std: Path | None, archive: Path | None) -> None:
    empty_folder(out)
    commit = run(["git", "rev-parse", "HEAD"], cwd=ROOT).strip()
    toolchain = (ROOT / "tools/ci/rust-version").read_text().strip()
    if api is not None:
        shutil.copytree(api, out / "api")
    else:
        run([sys.executable, str(ROOT / "tools/sdk_api_source.py"), "build", str(out / "api")], cwd=ROOT)
    if not (out / "api" / API_CRATE / "Cargo.toml").is_file():
        sys.exit(f"error: {out / 'api'} has no {API_CRATE}")
    run(["cargo", "build", "--locked", "--release", "-p", "cargo-horizon-mod"], cwd=ROOT)
    (out / "bin").mkdir()
    shutil.copy2(target_dir() / "release" / TOOL, out / "bin" / TOOL)
    if std is not None:
        shutil.copyfile(std, out / "horizon-wasm-std.wasm")
    else:
        run([str(out / "bin" / TOOL), "wasm-std", str(out / "horizon-wasm-std.wasm")], cwd=ROOT)
    for source in sorted(EXAMPLES.iterdir()):
        example(source, out / "examples" / source.name, commit, out / "api/Cargo.lock")
    (out / "docs").mkdir()
    for name in DOCS:
        shutil.copyfile(ROOT / "docs/magnetite" / name, out / "docs" / name)
    shutil.copyfile(README, out / "README.md")
    shutil.copyfile(ROOT / "LICENSE", out / "LICENSE")
    (out / MARKER).write_bytes(
        (f'# A Magnetite SDK for WebAssembly mods: cargo horizon-mod finds it by this file.\n'
         f'magnetite = "{version}"\ngame = "{GAME}"\nbuild = "{commit}"\ntoolchain = "{toolchain}"\n').encode())
    print(f"wrote the Magnetite {version} SDK for build {commit} in {out}")
    if archive is not None:
        zip_folder(out, archive)


def zip_folder(folder: Path, archive: Path) -> None:
    """`folder` zipped under its own name, entries sorted, executables kept executable."""
    archive.parent.mkdir(parents=True, exist_ok=True)
    with zipfile.ZipFile(archive, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as out:
        for path in sorted(p for p in folder.rglob("*") if p.is_file()):
            name = (Path(folder.name) / path.relative_to(folder)).as_posix()
            info = zipfile.ZipInfo(name, date_time=(2026, 1, 1, 0, 0, 0))
            info.compress_type = zipfile.ZIP_DEFLATED
            executable = path.parent.name == "bin"
            info.external_attr = (0o755 if executable else 0o644) << 16
            out.writestr(info, path.read_bytes())
    print(f"wrote {archive} ({archive.stat().st_size} bytes)")


def check(out: Path, scratch: Path, jobs: int | None) -> None:
    """Builds every example and a mod from every wasm template with the SDK's own tool, in a copy of OUT, then
    loads all of them with the game's wasm loader."""
    if not (out / MARKER).is_file():
        sys.exit(f"error: {out} is no SDK (no {MARKER})")
    if scratch.exists():
        shutil.rmtree(scratch)
    sdk = scratch / out.name
    shutil.copytree(out, sdk)
    tool = sdk / "bin" / TOOL
    # The tool finds its SDK by its own folder: no flag, no variable, nothing fetched.
    environment = {key: value for key, value in os.environ.items()
                   if key not in ("MAGNETITE_SDK", "HORIZON_SDK_BASE")}
    environment["HORIZON_SDK_BASE"] = str(scratch / "no-sdk-releases")
    if jobs is not None:
        # Each mod compiles the API optimized in one unit: a few at once fill a small machine's memory.
        environment["CARGO_BUILD_JOBS"] = str(jobs)
    projects = [sdk / "examples" / source.name for source in sorted(EXAMPLES.iterdir())]
    (sdk / "mods").mkdir()
    for template, name in TEMPLATES.items():
        run([str(tool), "new", str(sdk / "mods" / name), "--template", template], cwd=sdk, env=environment)
        projects.append(sdk / "mods" / name)
    mods = scratch / "hmods"
    mods.mkdir()
    for project in projects:
        run([str(tool), "build", "--wasm"], cwd=project, env=environment)
        built = list((project / "target/horizon-mod").glob("*.hmod"))
        if len(built) != 1:
            sys.exit(f"error: {project} built {built}")
        shutil.copyfile(built[0], mods / built[0].name)
        run([str(tool), "check", str(built[0])], cwd=project, env=environment)
    print(run(["cargo", "test", "--locked", "-p", "horizon-mod-wasm", "--test", "sdk_mods", "--", "--ignored",
         "--nocapture"], cwd=ROOT,
        env={**os.environ, "MAGNETITE_SDK_MODS": str(mods), "HORIZON_WASM_STD": str(out / "horizon-wasm-std.wasm")}))
    print(f"{len(projects)} mods built from the SDK and loaded: " + ", ".join(p.name for p in sorted(mods.iterdir())))


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(dest="command", required=True)
    build_parser = commands.add_parser("build")
    build_parser.add_argument("out", type=Path)
    build_parser.add_argument("--version", default="dev")
    build_parser.add_argument("--api", type=Path, help="an API source folder already built for this commit")
    build_parser.add_argument("--std", type=Path, help="a horizon-wasm-std.wasm already built for this commit")
    build_parser.add_argument("--zip", type=Path)
    check_parser = commands.add_parser("check")
    check_parser.add_argument("out", type=Path)
    check_parser.add_argument("--scratch", type=Path, help="default: the target folder's magnetite-sdk-check")
    check_parser.add_argument("--jobs", type=int, help="compilers at once for each mod (CARGO_BUILD_JOBS)")
    args = parser.parse_args()
    if args.command == "build":
        build(args.out.resolve(), args.version, args.api, args.std, args.zip and args.zip.resolve())
    else:
        check(args.out.resolve(), (args.scratch or target_dir() / "magnetite-sdk-check").resolve(), args.jobs)


if __name__ == "__main__":
    main()

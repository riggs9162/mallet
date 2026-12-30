"""Build the tagged release in an isolated workspace with stable Cargo package identities.

Changing the package version invalidates rustc's incremental data even when the code is
identical. Only the private build copy uses 0.0.0. The editor and its Windows resources
get the real version from the tag, checked against both the manifest and the final binary.
"""

import os
from pathlib import Path
import re
import shutil
import subprocess


def retire_old_sessions(incremental: Path, previous: set[Path], workspace: Path) -> None:
    """Keep the Windows cache archive to one generation of compiler output per crate."""
    sessions = set(incremental.glob("*/s-*/dep-graph.bin"))
    refreshed = {graph.parent.parent.name.rsplit("-", 1)[0] for graph in sessions - previous}
    for graph in sessions & previous:
        session = graph.parent
        crate = session.parent
        if crate.name.rsplit("-", 1)[0] not in refreshed:
            continue
        retired = workspace / "previous" / crate.name
        try:
            retired.mkdir(parents=True, exist_ok=True)
            session.rename(retired / session.name)
        except OSError as error:
            print(f"::warning::Could not shrink the compiler cache: {error}")


def main() -> None:
    tag = os.environ["TAG"]
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+", tag):
        raise ValueError(f"Invalid release tag: {tag}")
    version = tag[1:]
    manifest = Path("Cargo.toml").read_text(encoding="utf-8")
    line = f'version = "{version}"'
    package = "[workspace.package]\n"
    if package + line + "\n" not in manifest:
        raise ValueError(f"{tag} does not match the workspace version")

    workspace = Path(os.environ["RUNNER_TEMP"]) / "mallet-release"
    workspace.mkdir()
    for folder in ("crates", "branding"):
        shutil.copytree(folder, workspace / folder)
    stable = 'version = "0.0.0"'
    (workspace / "Cargo.toml").write_text(manifest.replace(package + line, package + stable, 1), encoding="utf-8")
    lock = Path("Cargo.lock").read_text(encoding="utf-8")
    packages = r'(?m)^(name = "mallet(?:-[a-z0-9-]+)?"\n)' + re.escape(line) + "$"
    (workspace / "Cargo.lock").write_text(re.sub(packages, r"\g<1>" + stable, lock), encoding="utf-8")

    target = Path("target").resolve()
    command = [
        "cargo", "build", "--release", "--locked", "--target-dir", str(target),
        "-p", "mallet",
    ]
    if os.name != "nt":
        command.extend(["-p", "mallet-session"])
    incremental = target / "release" / "incremental"
    cache_windows = os.name == "nt" and os.environ.get("GITHUB_ACTIONS") == "true"
    previous = set(incremental.glob("*/s-*/dep-graph.bin")) if cache_windows else set()
    subprocess.run(command, cwd=workspace, env={**os.environ, "MALLET_RELEASE_VERSION": version}, check=True)
    if previous:
        retire_old_sessions(incremental, previous, workspace)
    if not any(incremental.glob("mallet-*/s-*/dep-graph.bin")):
        print("::warning::Cargo did not produce an incremental compiler cache for the editor.")
    program = target / "release" / ("mallet.exe" if os.name == "nt" else "mallet")
    reported = subprocess.check_output([program, "--version"], text=True).strip()
    if reported != f"Mallet {version}":
        raise RuntimeError(f"Expected {tag}, built {reported!r}")


if __name__ == "__main__":
    main()

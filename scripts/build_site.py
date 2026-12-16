"""Prepare GitHub Pages. Run with --verify-release to check the public assets."""

import argparse
import hashlib
from pathlib import Path
import re
import shutil
import subprocess
import tempfile
import tomllib

ROOT = Path(__file__).resolve().parents[1]
SITE = ROOT / "site"
RELEASES = "https://github.com/xmtlzzz/Arem/releases"
VERSION = r"\d+\.\d+\.\d+"


def assets(version):
    base = f"Arem-{version}-windows-x64"
    return (base + "-setup.exe", base + ".zip")


def render(html, version):
    if not re.fullmatch(VERSION, version):
        raise ValueError(f"Expected a stable release version, got {version!r}")
    # Only rewrite explicitly marked current-release fields. Benchmarks and
    # changelog entries are historical, even if they mention the same version.
    def update(match):
        return re.sub(VERSION, version, match[0])

    html = re.sub(r"<[^<>]* data-current\b[^<>]*>[^<]*", update, html)
    # Never carry a release-specific signing assessment into a new build.
    html = re.sub(r'<(span|p) data-unsigned="([^"]+)".*?</\1>',
                  lambda m: m[0] if m[2] == version else "", html)
    if f'<span>v{version}</span><span class="latest-badge"' not in html:
        html = html.replace('class="release is-latest"', 'class="release"')
        html = re.sub(r'<span class="latest-badge"[^>]*>.*?</span>', "", html)

    links = set(re.findall(r'href="([^"]*/releases/(?:download|tag)/[^"]+)"', html))
    expected = {f"{RELEASES}/download/v{version}/{name}" for name in assets(version)}
    expected.add(f"{RELEASES}/tag/v{version}")
    if links != expected or f'class="brand-version">{version}<' not in html:
        raise ValueError(f"Inconsistent release links or brand version for {version}: {links}")
    return html


def download(url, target):
    subprocess.run(
        [
            "curl", "--fail", "--silent", "--show-error", "--location",
            "--proto", "=https", "--max-time", "90", "--retry", "3",
            "--retry-all-errors", "--output", str(target), url,
        ],
        check=True,
    )


def verify_release(version):
    with tempfile.TemporaryDirectory() as tmp:
        for name in assets(version):
            url = f"{RELEASES}/download/v{version}/{name}"
            package = Path(tmp) / name
            checksum = Path(tmp) / (name + ".sha256")
            download(url + ".sha256", checksum)
            download(url, package)
            with package.open("rb") as content:
                digest = hashlib.file_digest(content, "sha256").hexdigest()
            fields = checksum.read_text(encoding="utf-8-sig").split()
            if (
                not package.stat().st_size
                or len(fields) != 2
                or fields[1] != name
                or fields[0].lower() != digest
            ):
                raise ValueError(f"Invalid release package or SHA-256 for {name}")
            print(f"Verified {name}: {digest}")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--verify-release", action="store_true")
    args = parser.parse_args()
    version = tomllib.loads((ROOT / "Cargo.toml").read_text("utf-8"))["workspace"]["package"]["version"]
    html = render((SITE / "index.html").read_text("utf-8"), version)
    if args.verify_release:
        verify_release(version)
    dest = ROOT / "target" / "pages"
    shutil.copytree(SITE, dest, dirs_exist_ok=True)
    (dest / "index.html").write_text(html, encoding="utf-8")
    print(f"Prepared Arem v{version} in {dest}")

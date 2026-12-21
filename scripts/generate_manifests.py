"""Generate Winget and Scoop manifests for an Arem release.

Uses only the Python standard library so it runs on stock CI Python without
PyYAML. Release hashes are taken verbatim from verified ``.sha256`` sidecars
(or passed directly) and are never recomputed here.
"""

from __future__ import annotations

import argparse
from datetime import date
import json
from pathlib import Path
import re
import tomllib

ROOT = Path(__file__).resolve().parents[1]
PACKAGE_IDENTIFIER = "xmtlzzz.Arem"
PUBLISHER = "xmtlzzz"
PACKAGE_NAME = "Arem"
HOMEPAGE = "https://github.com/xmtlzzz/Arem"
SITE_URL = "https://xmtlzzz.github.io/Arem/"
RELEASES_URL = f"{HOMEPAGE}/releases"
LICENSE = "MIT"
LICENSE_URL = f"{HOMEPAGE}/blob/main/LICENSE"
# Inno Setup AppId in installer/arem.iss (double braces are ISCC escaping).
APP_GUID = "A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9"
PRODUCT_CODE = f"{{{APP_GUID}}}_is1"
WINGET_MANIFEST_VERSION = "1.6.0"
WINGET_SCHEMA_ROOT = "https://aka.ms/winget-manifest"

VERSION_RE = re.compile(r"^\d+\.\d+\.\d+$")
SHA256_RE = re.compile(r"^[0-9A-Fa-f]{64}$")
SIDECAR_RE = re.compile(r"^([0-9A-Fa-f]{64})  ([^\r\n]+)\r?\n?$")
DATE_RE = re.compile(r"^\d{4}-\d{2}-\d{2}$")
PLAIN_YAML_RE = re.compile(r"^[A-Za-z0-9][A-Za-z0-9 ._/@:+-]*$")
YAML_RESERVED = {"true", "false", "null", "yes", "no", "on", "off", "~"}

EN_SHORT_DESCRIPTION = (
    "Lightweight Windows 11 context menu editor and Explorer shell extension "
    "with TOML rules and native Win32 popup rendering."
)
EN_DESCRIPTION = (
    "Arem is a lightweight Windows 11 context menu editor and Explorer shell "
    "extension. It ships a visual Studio for editing TOML rules and live "
    "previews, a zero-GPU resident runtime with a native Win32 popup renderer, "
    "and optional Explorer integration with file menu acceleration, virtual "
    "folders, local icon packs, and Nilesoft .nss migration."
)
EN_TAGS = [
    "context-menu",
    "explorer",
    "file-manager",
    "shell-extension",
    "windows",
    "windows-11",
    "custom-menu",
]
ZH_SHORT_DESCRIPTION = (
    "轻量的 Windows 11 右键菜单编辑器与资源管理器 Shell 扩展，"
    "支持 TOML 规则与 Win32 原生菜单渲染。"
)
ZH_DESCRIPTION = (
    "Arem 是一款轻量的 Windows 11 右键菜单编辑器与资源管理器 Shell 扩展。"
    "它提供用于编辑 TOML 规则和实时预览的可视化 Studio、零 GPU 依赖的常驻运行时"
    "与 Win32 原生弹出渲染器，并可选接入文件菜单加速、虚拟文件夹、本地图标包"
    "和 Nilesoft .nss 迁移。"
)
ZH_TAGS = [
    "右键菜单",
    "资源管理器",
    "Shell 扩展",
    "菜单编辑器",
    "Windows 11",
]
SCOOP_DESCRIPTION = (
    "Lightweight Windows 11 context menu editor and Explorer shell extension "
    "with TOML rules and native Win32 popup rendering."
)


def release_assets(version: str) -> tuple[str, str]:
    """Return the exact staged setup and portable ZIP filenames."""
    base = f"Arem-{version}-windows-x64"
    return f"{base}-setup.exe", f"{base}.zip"


def read_workspace_version(root: Path | None = None) -> str:
    root = ROOT if root is None else Path(root)
    manifest = tomllib.loads((root / "Cargo.toml").read_text("utf-8"))
    return manifest["workspace"]["package"]["version"]


def validate_version(version: str) -> str:
    if not isinstance(version, str) or not VERSION_RE.fullmatch(version):
        raise ValueError(
            f"Expected a stable X.Y.Z version, got {version!r}"
        )
    return version


def normalize_sha256(value: str, label: str = "SHA-256") -> str:
    if not isinstance(value, str) or not SHA256_RE.fullmatch(value):
        raise ValueError(
            f"Invalid {label}: expected exactly 64 hexadecimal characters, got {value!r}"
        )
    return value.lower()


def read_sha256_sidecar(path: Path | str, expected_name: str) -> str:
    """Read ``<64-hex><two spaces><exact filename>`` and return its lowercase hash."""
    path = Path(path)
    content = path.read_text("utf-8-sig")
    match = SIDECAR_RE.fullmatch(content)
    if not match:
        raise ValueError(
            f"Malformed checksum file {path}: expected "
            f"'<64 hex>  {expected_name}' with an optional trailing newline"
        )
    digest, name = match.groups()
    if name != expected_name:
        raise ValueError(
            f"Checksum file {path} names {name!r}, expected {expected_name!r}"
        )
    return digest.lower()


def validate_release_date(value: str | None) -> str | None:
    if value is None:
        return None
    if not isinstance(value, str) or not DATE_RE.fullmatch(value):
        raise ValueError(f"Expected a YYYY-MM-DD release date, got {value!r}")
    try:
        date.fromisoformat(value)
    except ValueError as error:
        raise ValueError(f"Invalid release date {value!r}: {error}") from error
    return value


def yaml_scalar(value: object) -> str:
    text = str(value)
    if (
        text
        and text == text.strip()
        and PLAIN_YAML_RE.fullmatch(text)
        and text.lower() not in YAML_RESERVED
        and ": " not in text
        and " #" not in text
        and not text.endswith(":")
    ):
        return text
    return json.dumps(text, ensure_ascii=False)


def _schema_url(kind: str) -> str:
    return f"{WINGET_SCHEMA_ROOT}.{kind}.{WINGET_MANIFEST_VERSION}.schema.json"


def _header(kind: str) -> str:
    return f"# yaml-language-server: $schema={_schema_url(kind)}"


def render_version_manifest(version: str) -> str:
    version = validate_version(version)
    return "\n".join(
        [
            _header("version"),
            f"PackageIdentifier: {PACKAGE_IDENTIFIER}",
            f"PackageVersion: {version}",
            "DefaultLocale: en-US",
            "ManifestType: version",
            f"ManifestVersion: {WINGET_MANIFEST_VERSION}",
        ]
    ) + "\n"


def render_installer_manifest(
    version: str,
    setup_sha256: str,
    release_date: str | None = None,
) -> str:
    version = validate_version(version)
    digest = normalize_sha256(setup_sha256, "setup SHA-256").upper()
    release_date = validate_release_date(release_date)
    setup_name, _ = release_assets(version)
    lines = [
        _header("installer"),
        f"PackageIdentifier: {PACKAGE_IDENTIFIER}",
        f"PackageVersion: {version}",
        "InstallerType: inno",
        "Scope: user",
        "InstallerSwitches:",
        "  Custom: /NORESTART",
        "Installers:",
        "  - Architecture: x64",
        f"    InstallerUrl: {RELEASES_URL}/download/v{version}/{setup_name}",
        f"    InstallerSha256: {digest}",
        "    UpgradeBehavior: install",
        "    AppsAndFeaturesEntries:",
        "      - DisplayName: Arem",
        f"        Publisher: {PUBLISHER}",
        f'        ProductCode: "{PRODUCT_CODE}"',
    ]
    if release_date is not None:
        lines.append(f"ReleaseDate: {release_date}")
    lines.extend(
        [
            "ManifestType: installer",
            f"ManifestVersion: {WINGET_MANIFEST_VERSION}",
        ]
    )
    return "\n".join(lines) + "\n"


def _render_locale_manifest(
    version: str,
    locale: str,
    short_description: str,
    description: str,
    tags: list[str],
    manifest_type: str,
    schema_kind: str,
) -> str:
    version = validate_version(version)
    lines = [
        _header(schema_kind),
        f"PackageIdentifier: {PACKAGE_IDENTIFIER}",
        f"PackageVersion: {version}",
        f"PackageLocale: {locale}",
        f"Publisher: {yaml_scalar(PUBLISHER)}",
        f"PublisherUrl: {yaml_scalar(HOMEPAGE)}",
        f"PublisherSupportUrl: {yaml_scalar(HOMEPAGE + '/issues')}",
        f"Author: {yaml_scalar(PUBLISHER)}",
        f"PackageName: {yaml_scalar(PACKAGE_NAME)}",
        f"PackageUrl: {yaml_scalar(HOMEPAGE)}",
        f"License: {yaml_scalar(LICENSE)}",
        f"LicenseUrl: {yaml_scalar(LICENSE_URL)}",
        f"Copyright: {yaml_scalar(f'Copyright (c) 2026 {PUBLISHER}')}",
        f"ShortDescription: {yaml_scalar(short_description)}",
        f"Description: {yaml_scalar(description)}",
        "Tags:",
    ]
    lines.extend(f"  - {yaml_scalar(tag)}" for tag in tags)
    lines.extend(
        [
            f"ReleaseNotesUrl: {yaml_scalar(f'{RELEASES_URL}/tag/v{version}')}",
            f"ManifestType: {manifest_type}",
            f"ManifestVersion: {WINGET_MANIFEST_VERSION}",
        ]
    )
    return "\n".join(lines) + "\n"


def render_default_locale_manifest(version: str) -> str:
    return _render_locale_manifest(
        version,
        "en-US",
        EN_SHORT_DESCRIPTION,
        EN_DESCRIPTION,
        EN_TAGS,
        "defaultLocale",
        "defaultLocale",
    )


def render_zh_cn_locale_manifest(version: str) -> str:
    return _render_locale_manifest(
        version,
        "zh-CN",
        ZH_SHORT_DESCRIPTION,
        ZH_DESCRIPTION,
        ZH_TAGS,
        "locale",
        "locale",
    )


def scoop_manifest(version: str, zip_sha256: str) -> dict[str, object]:
    version = validate_version(version)
    digest = normalize_sha256(zip_sha256, "zip SHA-256").lower()
    _, zip_name = release_assets(version)
    return {
        "version": version,
        "description": SCOOP_DESCRIPTION,
        "homepage": HOMEPAGE,
        "license": LICENSE,
        "architecture": {
            "64bit": {
                "url": f"{RELEASES_URL}/download/v{version}/{zip_name}",
                "hash": digest,
            }
        },
        "bin": ["arem-app.exe", "arem-runtime.exe"],
        "shortcuts": [["arem-app.exe", "Arem Studio"]],
        "checkver": "github",
        "autoupdate": {
            "architecture": {
                "64bit": {
                    "url": (
                        f"{RELEASES_URL}/download/v$version/"
                        "Arem-$version-windows-x64.zip"
                    ),
                    "hash": {
                        "url": (
                            f"{RELEASES_URL}/download/v$version/"
                            "Arem-$version-windows-x64.zip.sha256"
                        ),
                        "regex": "^([0-9A-Fa-f]{64})",
                    },
                }
            }
        },
    }


def render_scoop_manifest(version: str, zip_sha256: str) -> str:
    return json.dumps(scoop_manifest(version, zip_sha256), indent=2, ensure_ascii=False) + "\n"


def _write_utf8_lf(path: Path, content: str) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    path.write_bytes(content.encode("utf-8"))


def generate_manifests(
    version: str,
    setup_sha256: str,
    zip_sha256: str,
    out_dir: Path | str | None = None,
    release_date: str | None = None,
) -> list[Path]:
    """Write four Winget manifests and one Scoop manifest, returning their paths."""
    version = validate_version(version)
    setup_sha256 = normalize_sha256(setup_sha256, "setup SHA-256")
    zip_sha256 = normalize_sha256(zip_sha256, "zip SHA-256")
    release_date = validate_release_date(release_date)
    output = ROOT / "target" / "manifests" if out_dir is None else Path(out_dir)

    winget_dir = (
        output
        / "winget"
        / "manifests"
        / PACKAGE_IDENTIFIER[0].lower()
        / "xmtlzzz"
        / PACKAGE_NAME
        / version
    )
    files: list[tuple[Path, str]] = [
        (winget_dir / f"{PACKAGE_IDENTIFIER}.yaml", render_version_manifest(version)),
        (
            winget_dir / f"{PACKAGE_IDENTIFIER}.installer.yaml",
            render_installer_manifest(version, setup_sha256, release_date),
        ),
        (
            winget_dir / f"{PACKAGE_IDENTIFIER}.locale.en-US.yaml",
            render_default_locale_manifest(version),
        ),
        (
            winget_dir / f"{PACKAGE_IDENTIFIER}.locale.zh-CN.yaml",
            render_zh_cn_locale_manifest(version),
        ),
        (
            output / "scoop" / "arem.json",
            render_scoop_manifest(version, zip_sha256),
        ),
    ]
    for path, content in files:
        _write_utf8_lf(path, content)
    return [path for path, _ in files]


def build_parser() -> argparse.ArgumentParser:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--version",
        default=None,
        help="Release version X.Y.Z (default: [workspace.package].version in Cargo.toml)",
    )
    setup_group = parser.add_mutually_exclusive_group(required=True)
    setup_group.add_argument("--setup-sha256", help="SHA-256 of the Inno Setup installer")
    setup_group.add_argument(
        "--setup-sha256-file",
        type=Path,
        help="Path to the installer .sha256 sidecar",
    )
    zip_group = parser.add_mutually_exclusive_group(required=True)
    zip_group.add_argument("--zip-sha256", help="SHA-256 of the portable ZIP")
    zip_group.add_argument(
        "--zip-sha256-file",
        type=Path,
        help="Path to the portable ZIP .sha256 sidecar",
    )
    parser.add_argument(
        "--out-dir",
        type=Path,
        default=ROOT / "target" / "manifests",
        help="Output directory (default: target/manifests)",
    )
    parser.add_argument(
        "--release-date",
        default=None,
        help="Optional YYYY-MM-DD Winget ReleaseDate",
    )
    return parser


def main(argv: list[str] | None = None) -> int:
    parser = build_parser()
    args = parser.parse_args(argv)
    try:
        version = validate_version(
            read_workspace_version() if args.version is None else args.version
        )
        setup_name, zip_name = release_assets(version)
        setup_sha256 = (
            args.setup_sha256
            if args.setup_sha256 is not None
            else read_sha256_sidecar(args.setup_sha256_file, setup_name)
        )
        zip_sha256 = (
            args.zip_sha256
            if args.zip_sha256 is not None
            else read_sha256_sidecar(args.zip_sha256_file, zip_name)
        )
        paths = generate_manifests(
            version,
            setup_sha256,
            zip_sha256,
            args.out_dir,
            args.release_date,
        )
    except (OSError, ValueError) as error:
        parser.error(str(error))
    for path in paths:
        print(f"Wrote {path}")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

import contextlib
import io
import json
from pathlib import Path
import tempfile
import unittest

import generate_manifests as manifests

SETUP_HASH = "AB" * 32
ZIP_HASH = "cd" * 32
VERSION = "0.2.6"
PRODUCT_CODE = "{A7E4B910-5C3D-4E8A-9F12-6D8C2B4E10F9}_is1"


class GenerateManifestsTests(unittest.TestCase):
    def generate(self, root, *, setup_hash=SETUP_HASH, zip_hash=ZIP_HASH, release_date=None):
        return manifests.generate_manifests(
            VERSION,
            setup_hash,
            zip_hash,
            root,
            release_date,
        )

    def test_generates_all_manifests_from_direct_hashes(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            paths = self.generate(root, release_date="2026-12-21")
            winget = (
                root
                / "winget"
                / "manifests"
                / "x"
                / "xmtlzzz"
                / "Arem"
                / VERSION
            )
            expected = {
                winget / "xmtlzzz.Arem.yaml",
                winget / "xmtlzzz.Arem.installer.yaml",
                winget / "xmtlzzz.Arem.locale.en-US.yaml",
                winget / "xmtlzzz.Arem.locale.zh-CN.yaml",
                root / "scoop" / "arem.json",
            }
            self.assertEqual(set(paths), expected)
            for path in expected:
                self.assertTrue(path.is_file(), path)
                self.assertNotIn(b"\r\n", path.read_bytes())

            version_yaml = (winget / "xmtlzzz.Arem.yaml").read_text("utf-8")
            self.assertTrue(version_yaml.startswith(
                "# yaml-language-server: $schema=https://aka.ms/winget-manifest.version.1.6.0.schema.json\n"
            ))
            for line in (
                "PackageIdentifier: xmtlzzz.Arem",
                f"PackageVersion: {VERSION}",
                "DefaultLocale: en-US",
                "ManifestType: version",
                "ManifestVersion: 1.6.0",
            ):
                self.assertIn(line + "\n", version_yaml)

            installer_yaml = (winget / "xmtlzzz.Arem.installer.yaml").read_text("utf-8")
            setup_url = (
                "https://github.com/xmtlzzz/Arem/releases/download/v0.2.6/"
                "Arem-0.2.6-windows-x64-setup.exe"
            )
            for snippet in (
                "# yaml-language-server: $schema=https://aka.ms/winget-manifest.installer.1.6.0.schema.json",
                "PackageIdentifier: xmtlzzz.Arem",
                f"PackageVersion: {VERSION}",
                "InstallerType: inno",
                "Scope: user",
                "InstallerSwitches:",
                "  Custom: /NORESTART",
                "Installers:",
                "  - Architecture: x64",
                f"    InstallerUrl: {setup_url}",
                f"    InstallerSha256: {'AB' * 32}",
                "    UpgradeBehavior: install",
                "    AppsAndFeaturesEntries:",
                f'        ProductCode: "{PRODUCT_CODE}"',
                "ReleaseDate: 2026-12-21",
                "ManifestType: installer",
                "ManifestVersion: 1.6.0",
            ):
                self.assertIn(snippet, installer_yaml)
            self.assertNotIn("ab" * 32, installer_yaml)
            self.assertIn(PRODUCT_CODE, installer_yaml)

            en_yaml = (winget / "xmtlzzz.Arem.locale.en-US.yaml").read_text("utf-8")
            for snippet in (
                "https://aka.ms/winget-manifest.defaultLocale.1.6.0.schema.json",
                "PackageLocale: en-US",
                "Publisher: xmtlzzz",
                "License: MIT",
                "Tags:",
                "  - context-menu",
                "ReleaseNotesUrl: https://github.com/xmtlzzz/Arem/releases/tag/v0.2.6",
                "ManifestType: defaultLocale",
                "ManifestVersion: 1.6.0",
            ):
                self.assertIn(snippet, en_yaml)

            zh_yaml = (winget / "xmtlzzz.Arem.locale.zh-CN.yaml").read_text("utf-8")
            for snippet in (
                "https://aka.ms/winget-manifest.locale.1.6.0.schema.json",
                "PackageLocale: zh-CN",
                "ShortDescription:",
                "Description:",
                "右键菜单",
                "ReleaseNotesUrl: https://github.com/xmtlzzz/Arem/releases/tag/v0.2.6",
                "ManifestType: locale",
                "ManifestVersion: 1.6.0",
            ):
                self.assertIn(snippet, zh_yaml)

            scoop_text = (root / "scoop" / "arem.json").read_text("utf-8")
            scoop = json.loads(scoop_text)
            self.assertEqual(scoop["version"], VERSION)
            self.assertEqual(scoop["homepage"], "https://github.com/xmtlzzz/Arem")
            self.assertEqual(scoop["license"], "MIT")
            self.assertIn("description", scoop)
            zip_url = (
                "https://github.com/xmtlzzz/Arem/releases/download/v0.2.6/"
                "Arem-0.2.6-windows-x64.zip"
            )
            self.assertEqual(scoop["architecture"]["64bit"]["url"], zip_url)
            self.assertEqual(scoop["architecture"]["64bit"]["hash"], "cd" * 32)
            self.assertNotIn("CD" * 32, scoop_text)
            self.assertEqual(
                scoop["bin"], ["arem-app.exe", "arem-runtime.exe"]
            )
            self.assertEqual(
                scoop["shortcuts"], [["arem-app.exe", "Arem Studio"]]
            )
            self.assertEqual(scoop["checkver"], "github")
            autoupdate = scoop["autoupdate"]["architecture"]["64bit"]
            self.assertEqual(
                autoupdate["url"],
                "https://github.com/xmtlzzz/Arem/releases/download/v$version/"
                "Arem-$version-windows-x64.zip",
            )
            self.assertEqual(
                autoupdate["hash"]["url"],
                "https://github.com/xmtlzzz/Arem/releases/download/v$version/"
                "Arem-$version-windows-x64.zip.sha256",
            )

    def test_generates_from_sha256_sidecars_and_cli(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            setup_name, zip_name = manifests.release_assets(VERSION)
            setup_sidecar = root / (setup_name + ".sha256")
            zip_sidecar = root / (zip_name + ".sha256")
            # Upper-case digest with BOM/trailing newline; lower-case without newline.
            setup_sidecar.write_text(
                f"{SETUP_HASH}  {setup_name}\n", encoding="utf-8-sig"
            )
            zip_sidecar.write_text(f"{ZIP_HASH}  {zip_name}", encoding="utf-8")
            self.assertEqual(
                manifests.read_sha256_sidecar(setup_sidecar, setup_name),
                SETUP_HASH.lower(),
            )
            self.assertEqual(
                manifests.read_sha256_sidecar(zip_sidecar, zip_name),
                ZIP_HASH.lower(),
            )

            out = root / "out"
            stdout = io.StringIO()
            with contextlib.redirect_stdout(stdout):
                code = manifests.main(
                    [
                        "--version",
                        VERSION,
                        "--setup-sha256-file",
                        str(setup_sidecar),
                        "--zip-sha256-file",
                        str(zip_sidecar),
                        "--out-dir",
                        str(out),
                    ]
                )
            self.assertEqual(code, 0)
            self.assertEqual(len(stdout.getvalue().splitlines()), 5)
            installer_yaml = (
                out
                / "winget"
                / "manifests"
                / "x"
                / "xmtlzzz"
                / "Arem"
                / VERSION
                / "xmtlzzz.Arem.installer.yaml"
            ).read_text("utf-8")
            self.assertIn(f"InstallerSha256: {SETUP_HASH}", installer_yaml)
            self.assertNotIn("ReleaseDate:", installer_yaml)
            scoop = json.loads((out / "scoop" / "arem.json").read_text("utf-8"))
            self.assertEqual(scoop["architecture"]["64bit"]["hash"], ZIP_HASH.lower())

    def test_cli_defaults_to_cargo_workspace_version(self):
        version = manifests.read_workspace_version()
        self.assertRegex(version, r"^\d+\.\d+\.\d+$")
        setup_name, zip_name = manifests.release_assets(version)
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            setup_sidecar = root / (setup_name + ".sha256")
            zip_sidecar = root / (zip_name + ".sha256")
            setup_sidecar.write_text(f"{SETUP_HASH}  {setup_name}\n", encoding="utf-8")
            zip_sidecar.write_text(f"{ZIP_HASH}  {zip_name}\n", encoding="utf-8")
            with contextlib.redirect_stdout(io.StringIO()):
                code = manifests.main(
                    [
                        "--setup-sha256-file",
                        str(setup_sidecar),
                        "--zip-sha256",
                        ZIP_HASH.lower(),
                        "--out-dir",
                        str(root / "out"),
                    ]
                )
            self.assertEqual(code, 0)
            manifest = (
                root / "out" / "winget" / "manifests" / "x" / "xmtlzzz"
                / "Arem" / version / "xmtlzzz.Arem.yaml"
            )
            self.assertIn(f"PackageVersion: {version}\n", manifest.read_text("utf-8"))

    def test_rejects_bad_version(self):
        for bad in (
            "",
            "0.2",
            "v0.2.6",
            "0.2.6.1",
            "0.2.x",
            "0.2.6-rc1",
            " 0.2.6",
            "0.2.6 ",
        ):
            with self.subTest(version=bad):
                with self.assertRaises(ValueError):
                    manifests.validate_version(bad)
                with self.assertRaises(ValueError):
                    manifests.render_version_manifest(bad)

    def test_rejects_bad_sha256(self):
        for bad in ("", "0" * 63, "0" * 65, "g" * 64, " " * 64, "ab" * 31 + "g"):
            with self.subTest(sha=bad):
                with self.assertRaises(ValueError):
                    manifests.normalize_sha256(bad)
        self.assertEqual(manifests.normalize_sha256("AB" * 32), "ab" * 32)
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(ValueError):
                self.generate(Path(tmp), setup_hash="not-a-hash")
            with self.assertRaises(ValueError):
                self.generate(Path(tmp), zip_hash="0" * 63)
            with self.assertRaises(ValueError):
                manifests.scoop_manifest(VERSION, "z" * 64)

    def test_rejects_malformed_or_mismatched_sidecars(self):
        setup_name, zip_name = manifests.release_assets(VERSION)
        cases = [
            ("single-space", f"{SETUP_HASH} {setup_name}\n", setup_name),
            ("wrong-name", f"{SETUP_HASH}  {zip_name}\n", setup_name),
            ("trailing-text", f"{SETUP_HASH}  {setup_name} extra\n", setup_name),
            ("missing-name", f"{SETUP_HASH}\n", setup_name),
            ("extra-line", f"{SETUP_HASH}  {setup_name}\n{setup_name}\n", setup_name),
            ("bad-digest", f"{'g' * 64}  {setup_name}\n", setup_name),
        ]
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            for label, content, expected in cases:
                with self.subTest(case=label):
                    sidecar = root / f"{label}.sha256"
                    sidecar.write_text(content, encoding="utf-8")
                    with self.assertRaises(ValueError):
                        manifests.read_sha256_sidecar(sidecar, expected)

            wrong = root / "wrong.sha256"
            wrong.write_text(f"{SETUP_HASH}  {zip_name}\n", encoding="utf-8")
            good = root / "good.sha256"
            good.write_text(f"{ZIP_HASH}  {zip_name}\n", encoding="utf-8")
            stderr = io.StringIO()
            with contextlib.redirect_stderr(stderr):
                with self.assertRaises(SystemExit) as raised:
                    manifests.main(
                        [
                            "--version",
                            VERSION,
                            "--setup-sha256-file",
                            str(wrong),
                            "--zip-sha256-file",
                            str(good),
                            "--out-dir",
                            str(root / "out"),
                        ]
                    )
            self.assertEqual(raised.exception.code, 2)
            self.assertIn("expected", stderr.getvalue())

    def test_release_date_validation_and_optional_output(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            paths = self.generate(root)
            installer_yaml = (paths[1]).read_text("utf-8")
            self.assertNotIn("ReleaseDate:", installer_yaml)
            for bad in ("2026/12/21", "2026-13-01", "2026-02-30", "20261221", "2026-12-21T00:00:00"):
                with self.subTest(date=bad):
                    with self.assertRaises(ValueError):
                        manifests.validate_release_date(bad)
                    with self.assertRaises(ValueError):
                        self.generate(root, release_date=bad)

    def test_cli_rejects_bad_direct_hash_with_exit_code_two(self):
        with tempfile.TemporaryDirectory() as tmp:
            stderr = io.StringIO()
            with contextlib.redirect_stderr(stderr):
                with self.assertRaises(SystemExit) as raised:
                    manifests.main(
                        [
                            "--version",
                            VERSION,
                            "--setup-sha256",
                            "bad",
                            "--zip-sha256",
                            ZIP_HASH,
                            "--out-dir",
                            tmp,
                        ]
                    )
            self.assertEqual(raised.exception.code, 2)
            self.assertIn("64 hexadecimal", stderr.getvalue())


if __name__ == "__main__":
    unittest.main()

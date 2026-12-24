import hashlib
from pathlib import Path
import subprocess
import unittest
from unittest.mock import patch

import build_site as site


class SiteTests(unittest.TestCase):
    html = (site.SITE / "index.html").read_text("utf-8")

    def test_release_bump_preserves_historical_samples(self):
        page = site.render(self.html, "9.8.7")
        self.assertIn('class="brand-version">9.8.7<', page)
        for name in site.assets("9.8.7"):
            self.assertIn(f"/download/v9.8.7/{name}", page)
            self.assertIn(f"Get-FileHash .\\{name} ", page)
        self.assertNotIn("data-unsigned=", page)
        self.assertNotIn('class="latest-badge"', page)
        self.assertIn("Arem v0.2.9", page)
        self.assertIn("Explorer process CPU", page)
        self.assertIn("547.56", page)
        self.assertIn("545.11", page)
        self.assertIn("737.32", page)
        self.assertIn("20.05", page)
        self.assertIn("<span>v0.2.3</span>", page)

    def test_current_release_render(self):
        page = site.render(self.html, "0.2.9")
        self.assertIn('class="brand-version">0.2.9<', page)
        self.assertEqual(page.count('class="latest-badge"'), 1)
        self.assertEqual(page.count('class="release is-latest"'), 1)
        self.assertIn('<span>v0.2.9</span><span class="latest-badge"', page)
        self.assertIn('datetime="2026-12-24"', page)
        self.assertIn('<span data-unsigned="0.2.9" data-i18n="trust.badge">', page)
        self.assertIn('<p data-unsigned="0.2.9" data-i18n="trust.unsigned">', page)
        self.assertNotIn('data-unsigned="0.2.6"', page)
        self.assertNotIn('data-unsigned="0.2.8"', page)
        self.assertNotIn("/releases/tag/v0.2.4", page)
        self.assertIn("Arem v0.2.9", page)
        self.assertIn("Explorer process CPU", page)
        self.assertIn("120<span>/</span>120", page)
        self.assertIn("547.56", page)
        self.assertIn("545.11", page)
        self.assertIn("737.32", page)
        self.assertIn("20.05", page)
        self.assertIn("Why is custom-first only 20-odd ms?", page)
        self.assertIn("Not default — explicit config required", page)
        self.assertNotIn("v0.2.2 historical baseline", page)
        self.assertIn("<span>v0.2.3</span>", page)

    def test_wrong_link_rejected(self):
        with self.assertRaises(ValueError):
            site.render(self.html.replace("-setup.exe", "-broken.exe", 1), "9.8.7")

    def check_packages(self, fault=None):
        def fetch(url, target):
            name = Path(url).name.removesuffix(".sha256")
            payload = name.encode()
            if name.endswith(".zip") and fault == "missing":
                raise subprocess.CalledProcessError(22, "curl")
            if url.endswith(".sha256"):
                digest = hashlib.sha256(payload).hexdigest().upper()
                label = "other.zip" if fault == "name" else name
                target.write_text(f"{digest}  {label}\n", encoding="utf-8")
            else:
                target.write_bytes(b"corrupted" if fault == "digest" else payload)

        with patch.object(site, "download", side_effect=fetch) as mock:
            site.verify_release("9.8.7")
            self.assertEqual(mock.call_count, 4)

    def test_both_packages(self):
        self.check_packages()

    def test_missing_asset(self):
        with self.assertRaises(subprocess.CalledProcessError):
            self.check_packages("missing")

    def test_mismatched_hash(self):
        with self.assertRaises(ValueError):
            self.check_packages("digest")

    def test_wrong_filename(self):
        with self.assertRaises(ValueError):
            self.check_packages("name")

"""Run with python3 demos/dashboard/test_layout.py after building the debug app."""
import base64
from pathlib import Path
import unittest
import serve


class Layout(unittest.TestCase):
    def setUp(self):
        serve.binary = Path(__file__).resolve().parents[2] / "app/.build/debug/Guardian"
        self.options = dict(tab="system", metric="cpu", theme="light", flags=[], height=760)

    def test_responsive_native_geometry(self):
        for width in (470, 700, 1060, 1440):
            with self.subTest(width=width):
                result = serve.render(dict(self.options, width=width))
                self.assertTrue(base64.b64decode(result["image"]).startswith(bytes.fromhex("89504e47")))
                links = result["links"]
                self.assertEqual("tab-system" in links, width >= 700)
                tiles = [links[k] for k in ("metric-cpu", "metric-memory", "metric-swap", "storage")]
                for left, right in zip(tiles, tiles[1:]):
                    self.assertEqual(left[1], right[1])
                    self.assertLessEqual(left[0] + left[2], right[0])
                for x, y, w, h in links.values():
                    self.assertGreaterEqual(x, 0)
                    self.assertLessEqual(x + w, width + 1)
                if width >= 1060:
                    self.assertLess(links["activity"][1], 760)

    def test_only_preview_actions(self):
        with self.assertRaises(ValueError):
            serve.render(dict(self.options, width=700, flags=["--with-disk"]))


if __name__ == "__main__":
    unittest.main()

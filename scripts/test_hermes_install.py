# /// script
# requires-python = ">=3.11"
# dependencies = ["ruamel.yaml==0.19.1"]
# ///
"""Test rendering in a private directory with only synthetic settings."""
from pathlib import Path
import sys
from tempfile import TemporaryDirectory
import tomllib
import unittest

from ruamel.yaml import YAML

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / "hermes"))
import install

CONFIG = """slack:
  strict_mention: true
platform_toolsets:
  slack: [agentcore, web]
plugins:
  enabled: [agentcore, helper]
  disabled: [other, relaypage]
  entries:
    agentcore:
      settings:
        config_file: /run/demo/gateway.toml
"""
PATH = Path("/run/demo/relaypage.json")


class Installer(unittest.TestCase):
    def test_private_bundle_only(self):
        home = Path(self.enterContext(TemporaryDirectory()))
        (home / "config.yaml").write_text(CONFIG)
        inputs = [home / "base.toml", home / "gateway.toml"]
        inputs[0].write_text('gateway_host_targets = ["Calendar"] # preserve\n')
        inputs[1].write_text('allowed_users = ["UDEMO"]\n')
        dest = home / "review"
        install.render(home, inputs, PATH, dest)
        self.assertEqual((home / "config.yaml").read_text(), CONFIG)
        self.assertNotIn("Relaypage", inputs[0].read_text())
        plugins = YAML().load(dest / "config.yaml")["plugins"]
        self.assertEqual(plugins["enabled"], ["agentcore", "helper", "relaypage"])
        self.assertEqual(plugins["disabled"], ["other"])
        self.assertEqual(plugins["entries"]["relaypage"]["settings"]["config_file"], str(PATH))
        self.assertEqual({f.name for f in (dest / "plugins/relaypage").iterdir()}, set(install.FILES))
        self.assertEqual(dest.stat().st_mode & 0o077, 0)
        for f in dest.rglob("*"):
            if f.is_file():
                self.assertEqual(f.stat().st_mode & 0o077, 0)
        base = (dest / "base.toml").read_text()
        self.assertIn("# preserve", base)
        self.assertEqual(tomllib.loads(base)["gateway_host_targets"], ["Calendar", "Relaypage"])
        self.assertEqual(install.reserve(base), base)
        self.assertEqual(tomllib.loads((dest / "gateway.toml").read_text()),
                         {"allowed_users": ["UDEMO"], "gateway_host_targets": ["Relaypage"]})
        with self.assertRaises(FileExistsError):
            install.render(home, inputs, PATH, dest)

    def test_refuse_ambiguous_or_untrusted_configuration(self):
        for text in ('gateway_excluded_targets = ["Relaypage"]', 'gateway_host_targets = "invalid"',
                     'gateway_host_targets = [\n"Calendar"\n]'):
            with self.assertRaises(ValueError):
                install.reserve(text)
        for text in (CONFIG.replace("true", "false"), CONFIG.replace("web", "terminal"),
                     CONFIG.replace("agentcore, helper", "helper")):
            with self.assertRaises(ValueError):
                install.configure(text, PATH)
        with self.assertRaises(ValueError):
            install.configure(CONFIG, Path("relative.json"))


if __name__ == "__main__":
    unittest.main()

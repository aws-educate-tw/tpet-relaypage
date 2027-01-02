# /// script
# requires-python = ">=3.11"
# dependencies = ["ruamel.yaml==0.19.1"]
# ///
"""Render an offline installation bundle. Never edit the running host or create signing keys."""
import argparse
from io import StringIO
import json
import os
from pathlib import Path
import re
import tomllib

from ruamel.yaml import YAML

FILES = ("identity.py", "host.py", "__init__.py", "plugin.yaml")


def reserve(text):
    settings = tomllib.loads(text)
    targets = settings.get("gateway_host_targets", [])
    if not isinstance(targets, list) or "Relaypage" in settings.get("gateway_excluded_targets", []):
        raise ValueError("Review incompatible target settings first")
    if "Relaypage" in targets:
        return text
    settings["gateway_host_targets"] = targets + ["Relaypage"]
    line = "gateway_host_targets = " + json.dumps(settings["gateway_host_targets"])
    if "gateway_host_targets" not in tomllib.loads(text):
        output = line + "\n" + text
    else:
        output, count = re.subn(r"(?m)^[ \t]*gateway_host_targets[ \t]*=[ \t]*\[[^\]\n]*\]",
                                lambda _: line, text)
        if count != 1:
            raise ValueError("Expected one top-level host target list on one line")
    if tomllib.loads(output) != settings:
        raise ValueError("Review other settings before installing")
    return output


def configure(text, config_file):
    if not config_file.is_absolute() or ".." in config_file.parts:
        raise ValueError("Provide the absolute private config path as mounted in Hermes")
    yaml = YAML()
    config = yaml.load(text)
    plugins = config["plugins"]
    tools = config["platform_toolsets"]["slack"]
    if (config["slack"].get("strict_mention") is not True or not isinstance(tools, list)
            or "agentcore" not in tools or set(tools) - {"agentcore", "web", "clarify", "todo", "vision"}
            or "agentcore" not in plugins["enabled"] or "agentcore" in plugins.get("disabled", [])
            or not plugins["entries"]["agentcore"]["settings"]["config_file"]):
        raise ValueError("Require strict mentions, restricted Slack tools and active AgentCore")
    if "relaypage" not in plugins["enabled"]:
        plugins["enabled"].append("relaypage")
    plugins["disabled"] = [x for x in plugins.get("disabled", []) if x != "relaypage"]
    entry = plugins["entries"].setdefault("relaypage", {})
    entry.setdefault("settings", {})["config_file"] = str(config_file)
    stream = StringIO()
    yaml.dump(config, stream)
    return stream.getvalue()


def render(home, settings, config_file, output):
    sources = {path.name: path for path in settings}
    if not settings or len(sources) != len(settings) or any(p.suffix != ".toml" for p in settings):
        raise ValueError("Provide uniquely named AgentCore TOML files")
    contents = {"config.yaml": configure((home / "config.yaml").read_text(), config_file)}
    for name, source in sources.items():
        contents[name] = reserve(source.read_text())
    source_dir = Path(__file__).resolve().parent / "relaypage"
    for name in FILES:
        path = source_dir / name
        if path.is_symlink() or not path.is_file():
            raise ValueError("Use a reviewed local distribution")
        contents["plugins/relaypage/" + name] = path.read_text()
    output.mkdir(mode=0o700)
    (output / "plugins" / "relaypage").mkdir(mode=0o700, parents=True)
    for name, content in contents.items():
        with os.fdopen(os.open(output / name, os.O_CREAT | os.O_EXCL | os.O_WRONLY, 0o600), "w") as f:
            f.write(content)


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--home", required=True, type=Path)
    parser.add_argument("--settings", required=True, type=Path, action="append")
    parser.add_argument("--config-file", required=True, type=Path)
    parser.add_argument("--output", required=True, type=Path)
    try:
        render(**vars(parser.parse_args()))
    except Exception:
        raise SystemExit("Bundle incomplete. Check inputs and permissions. Do not activate.") from None

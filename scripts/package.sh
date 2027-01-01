#!/bin/sh
set -eu
cd "$(dirname "$0")/.."
target=aarch64-unknown-linux-musl
cargo zigbuild --release --locked --no-default-features --features cloud --bin relaypage --target "$target"
python3 - "$target" <<'PY'
import pathlib, sys, zipfile

executable = pathlib.Path("target", sys.argv[1], "release", "relaypage")
with zipfile.ZipFile("bootstrap.zip", "w", zipfile.ZIP_DEFLATED) as package:
    package.write(executable, "bootstrap")
with zipfile.ZipFile("bootstrap.zip") as package:
    assert package.namelist() == ["bootstrap"]
    assert (package.getinfo("bootstrap").external_attr >> 16) & 0o111
PY

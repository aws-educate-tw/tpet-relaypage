"""Run both Rust binaries over real stdio and loopback HTTP with synthetic data."""

import argparse
import datetime
import json
import os
from pathlib import Path
import secrets
import subprocess
import tempfile
import time
import tomllib
from urllib.error import HTTPError
from urllib.request import Request, urlopen


def send(mcp, method, params, number=None):
    request = {"jsonrpc": "2.0", "method": method, "params": params}
    if number is not None:
        request["id"] = number
    mcp.stdin.write(json.dumps(request) + "\n")
    mcp.stdin.flush()
    if number is None:
        return
    while line := mcp.stdout.readline():
        reply = json.loads(line)
        if reply.get("id") == number:
            assert "result" in reply, "MCP request failed"
            return reply["result"]
    raise RuntimeError("MCP closed unexpectedly")


def fetch(url, status, **headers):
    try:
        response = urlopen(Request(url, headers=headers), timeout=5)
    except HTTPError as error:
        response = error
    with response:
        assert response.status == status, (response.status, status)
        assert "no-store" in response.headers["Cache-Control"]
        return response.read()


def verify_browser(origin, page_url, video_url, private_url, reader):
    from playwright.sync_api import sync_playwright

    with sync_playwright() as pw:
        browser = pw.chromium.launch(channel="chrome", headless=True)
        page = browser.new_page(viewport={"width": 1200, "height": 850})
        external = []
        ranges = []

        def observe(request):
            if not request.url.startswith(origin + "/") or request.url.endswith(
                "/unused-background.png"
            ):
                external.append(request.resource_type)
            if "/media/" in request.url:
                ranges.append(request.headers.get("range", ""))

        page.on("request", observe)
        page.goto(page_url)
        frame = page.frame_locator("iframe")
        frame.locator("main h1").wait_for(timeout=5000)
        assert (
            frame.locator(
                "script,form,a[href],[onclick],meta[http-equiv=refresh]"
            ).count()
            == 0
        )
        assert page.locator("iframe").get_attribute("sandbox") == ""
        assert page.frames[1].evaluate("self.origin") == "null"
        assert (
            frame.locator(".fast").evaluate(
                "el => getComputedStyle(el).backgroundColor"
            )
            == "rgb(131, 224, 187)"
        )
        page.screenshot(path="target/example.png")
        page.set_viewport_size({"width": 390, "height": 844})
        assert page.frames[1].evaluate("document.body.scrollWidth <= innerWidth")
        video = page.locator("video")

        def wait_for_video(condition):
            deadline = time.monotonic() + 10
            while not video.evaluate(condition):
                if time.monotonic() >= deadline:
                    raise RuntimeError("Video playback check timed out")
                page.wait_for_timeout(100)

        def seek(url):
            ranges.clear()
            assert page.goto(url).status == 200
            wait_for_video("v => v.readyState >= 1")
            video.evaluate("v => { v.muted = true; v.currentTime = 7; v.play(); }")
            wait_for_video("v => v.currentTime > 7.1")
            assert len(ranges) >= 2 and not external

        seek(video_url)
        assert page.goto(private_url).status == 403
        page.context.add_cookies(
            [
                {
                    "url": origin,
                    "name": "relaypage-dev",
                    "value": reader,
                    "httpOnly": True,
                }
            ]
        )
        seek(private_url)
        browser.close()
        print(
            "Browser passed desktop, mobile, opaque frame, local resources and public/private MP4 seeking"
        )


def discover(mcp):
    initialized = send(
        mcp,
        "initialize",
        {
            "protocolVersion": "2025-06-18",
            "capabilities": {},
            "clientInfo": {"name": "smoke", "version": "1"},
        },
        1,
    )
    package = tomllib.loads(Path("Cargo.toml").read_text())["package"]
    assert initialized["serverInfo"]["name"] == "tpet-artifact-publisher"
    assert initialized["serverInfo"]["version"] == package["version"]
    send(mcp, "notifications/initialized", {})
    tools = send(mcp, "tools/list", {}, 2)["tools"]
    by_name = {tool["name"]: tool for tool in tools}
    assert set(by_name) == {"publish_artifact", "publish_html", "publish_video"}
    tool = by_name["publish_artifact"]
    assert tool["title"] == "Artifact Publisher"
    schema = tool["inputSchema"]
    assert schema["type"] == "object" and not schema["additionalProperties"]
    for key in ("html", "path"):
        assert key not in schema.get("required", [])
        assert schema["properties"][key]["type"] == "string"


def reject(mcp, number, **args):
    params = {"name": "publish_artifact", "arguments": args}
    assert send(mcp, "tools/call", params, number)["isError"]


def check(mcp, root, origin, reader, browser):
    discover(mcp)
    reject(mcp, 10)
    reject(mcp, 11, html="example", path="clip.mp4")
    reject(mcp, 12, html="example", path=None)
    reject(mcp, 13, html="example", visiblity="public")
    reject(mcp, 14, html="  ")
    reject(mcp, 15, path="../clip.mp4")

    def publish(number, name, **args):
        result = send(mcp, "tools/call", {"name": name, "arguments": args}, number)
        assert not result.get("isError"), "Publication failed"
        url = result["content"][0]["text"]
        assert url.startswith(origin + "/v/")
        return url

    cookie = "relaypage-dev=" + reader
    private = publish(3, "publish_artifact", html="<h1>Private fixture</h1>")
    assert b"Private fixture" not in fetch(private, 403)
    assert b"Private fixture" in fetch(private, 200, Cookie=cookie)
    html = Path("examples/explainer.html").read_text()
    # Ordinary page features outside the supported static fragment profile.
    html += """
        <meta http-equiv="refresh" content="600">
        <form></form><script type="application/json">{}</script>
        <a href="https://example.org/" onclick=""></a>
        <style>footer { background-image: url(/unused-background.png) }</style>
    """
    page_url = publish(4, "publish_html", html=html, visibility="public")
    assert b"Search skips" in fetch(page_url, 200)
    path = root / "clip.mp4"
    if browser:
        subprocess.run(
            [
                "ffmpeg",
                "-loglevel",
                "error",
                "-f",
                "lavfi",
                "-i",
                "testsrc2=duration=9:size=960x540:rate=24",
                "-an",
                "-c:v",
                "libx264",
                "-preset",
                "ultrafast",
                "-crf",
                "12",
                "-movflags",
                "+faststart",
                str(path),
            ],
            check=True,
        )
        assert path.stat().st_size > 3 * 1024 * 1024
    else:
        # A file-type box suffices for the HTTP range test. It is not playable.
        path.write_bytes(b"\x00\x00\x00\x10ftypisom\x00\x00\x00\x00")
    video = publish(5, "publish_artifact", path=path.name, visibility="public")
    media = video.replace("/v/", "/media/")
    assert fetch(media, 206, Range="bytes=4-7") == b"ftyp"
    fetch(media, 416, Range="bytes=999999999-")
    if browser:
        private_video = publish(7, "publish_video", path=path.name)
        verify_browser(origin, page_url, video, private_video, reader)
    # Allow debug builds to hash and upload the full clip before the deadline.
    deadline = int(time.time()) + (15 if browser else 4)
    expiry = datetime.datetime.fromtimestamp(
        deadline, datetime.timezone.utc
    ).isoformat()
    short = publish(
        6, "publish_video", path=path.name, expires_at=expiry, on_expire="delete"
    )
    media = short.replace("/v/", "/media/")
    fetch(media, 403, Range="bytes=4-7")
    fetch(media, 206, Cookie=cookie, Range="bytes=4-7")
    time.sleep(max(0, deadline - time.time() + 0.05))
    assert b"This link has expired" in fetch(short, 410, Cookie=cookie)
    fetch(media, 410, Cookie=cookie, Range="bytes=4-7")
    print("MCP passed discovery, private and public HTML, MP4 ranges and expiry")


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--browser", action="store_true")
    args = parser.parse_args()
    with tempfile.TemporaryDirectory() as directory:
        reader = secrets.token_hex(32)
        token = secrets.token_hex(32)
        env = {"PATH": os.environ["PATH"]}
        gateway = subprocess.Popen(
            ["target/debug/relaypage"],
            stderr=subprocess.PIPE,
            text=True,
            env=dict(
                env,
                RELAYPAGE_TOKEN=token,
                RELAYPAGE_PORT="0",
                RELAYPAGE_PUBLIC_ENABLED="true",
                RELAYPAGE_DEV_READER=reader,
            ),
        )
        try:
            ready = gateway.stderr.readline()
            assert ready.startswith(
                "Ephemeral development gateway on http://127.0.0.1:"
            ), ready
            origin = ready.strip().split()[-1]
            command = ["target/debug/artifact-publisher-mcp"]
            settings = dict(
                env,
                ARTIFACT_PUBLISHER_TOKEN=token,
                ARTIFACT_PUBLISHER_URL=origin,
                ARTIFACT_PUBLISHER_ROOT=directory,
            )
            for key in ("URL", "TOKEN", "ROOT", "ALLOW_PUBLIC"):
                mixed = settings | {"RELAYPAGE_" + key: "true"}
                result = subprocess.run(
                    command, env=mixed, input="", text=True, capture_output=True, timeout=5
                )
                assert result.returncode and "Do not mix" in result.stderr
                assert token not in result.stderr + result.stdout
            with subprocess.Popen(
                ["target/debug/relaypage-mcp"],
                env=dict(
                    env,
                    RELAYPAGE_TOKEN=token,
                    RELAYPAGE_URL=origin,
                ),
                text=True,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
            ) as legacy:
                discover(legacy)
                reject(legacy, 3, html="example", visibility="public")
                params = {"name": "publish_html", "arguments": {"html": "Legacy client"}}
                reply = send(legacy, "tools/call", params, 4)
                assert not reply.get("isError")
                assert b"Legacy client" not in fetch(reply["content"][0]["text"], 403)

            with subprocess.Popen(
                command,
                env=dict(settings, ARTIFACT_PUBLISHER_ALLOW_PUBLIC="true"),
                text=True,
                stdin=subprocess.PIPE,
                stdout=subprocess.PIPE,
            ) as mcp:
                check(mcp, Path(directory), origin, reader, args.browser)
        finally:
            gateway.terminate()
            gateway.wait(timeout=5)


if __name__ == "__main__":
    main()

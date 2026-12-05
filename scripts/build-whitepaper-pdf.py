#!/usr/bin/env python3
"""Prints the white paper (website/docs/whitepaper.html) to website/openshell-whitepaper.pdf.

The PDF is the rendered docs page with the site's print stylesheet (assets/pages.css, `@media print`), printed by a
headless Chromium-based browser (Chrome, Edge or Chromium). Run it after changing docs/whitepaper.md:

    python scripts/build-website.py          # render docs/whitepaper.md into website/docs/whitepaper.html first
    python scripts/build-whitepaper-pdf.py   # then print it

Set OPENSHELL_PDF_BROWSER to the browser executable if it is not found automatically. Standard library only.
"""
from __future__ import annotations

import os
import shutil
import subprocess
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PAGE = ROOT / "website" / "docs" / "whitepaper.html"
OUT = ROOT / "website" / "openshell-whitepaper.pdf"

CANDIDATES = [
    os.environ.get("OPENSHELL_PDF_BROWSER", ""),
    r"C:\Program Files\Google\Chrome\Application\chrome.exe",
    r"C:\Program Files (x86)\Microsoft\Edge\Application\msedge.exe",
    r"C:\Program Files\Microsoft\Edge\Application\msedge.exe",
    "/Applications/Google Chrome.app/Contents/MacOS/Google Chrome",
    "/Applications/Microsoft Edge.app/Contents/MacOS/Microsoft Edge",
    "google-chrome",
    "chromium",
    "chromium-browser",
    "microsoft-edge",
]


def find_browser() -> str | None:
    for c in CANDIDATES:
        if not c:
            continue
        if Path(c).is_file():
            return c
        found = shutil.which(c)
        if found:
            return found
    return None


def main() -> int:
    if not PAGE.exists():
        print("website/docs/whitepaper.html is missing – run python scripts/build-website.py first", file=sys.stderr)
        return 1
    browser = find_browser()
    if not browser:
        print("no Chrome, Edge or Chromium found – set OPENSHELL_PDF_BROWSER", file=sys.stderr)
        return 1
    with tempfile.TemporaryDirectory() as profile:
        cmd = [
            browser,
            "--headless=new",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            f"--user-data-dir={profile}",
            "--no-pdf-header-footer",
            "--virtual-time-budget=8000",  # let the web fonts load
            f"--print-to-pdf={OUT}",
            PAGE.as_uri(),
        ]
        subprocess.run(cmd, check=True, stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL, timeout=180)
    if not OUT.exists() or OUT.stat().st_size == 0:
        print("the browser did not write a PDF", file=sys.stderr)
        return 1
    print(f"wrote {OUT.relative_to(ROOT)} ({OUT.stat().st_size / 1024:.0f} KB)")
    return 0


if __name__ == "__main__":
    sys.exit(main())

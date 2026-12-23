#!/usr/bin/env bash
# What the store shows of an extension, checked: its icon and screenshots. check.sh runs it
# on pull requests, publish.sh before anything is released, so an extension whose pictures
# the catalog would refuse is never half published.
#
#   scripts/store-assets.sh extensions/<id>
#
# The icon: a 512×512 PNG, when there. The screenshots: `screenshots/`, required, with 1 to
# 10 plain files named with letters, digits, dots, dashes and underscores, each a real PNG
# or JPEG (.png, .jpg or .jpeg, any case) of at most 4 MB and 4096 pixels a side. The store
# shows them in their names' order, numbers by value ("2-history.png" before
# "10-search.png"). These are the limits Chita's catalog tool keeps to (`chita ext
# catalog`), with nothing else left in the folder.
set -euo pipefail

dir="${1:?an extension folder}"
dir="${dir%/}"
exec python3 - "$dir" <<'PY'
import os, struct, sys

folder = sys.argv[1]
MAX_SHOTS, MAX_BYTES, MAX_SIDE = 10, 4 * 1024 * 1024, 4096

def fail(message):
    print(f"FAIL: {message}")
    sys.exit(1)

def size(data):
    """(width, height) of a PNG or a JPEG, read as Chita's catalog tool reads it; None otherwise."""
    if data.startswith(b"\x89PNG\r\n\x1a\n"):
        # The first chunk is IHDR: width and height right after its type.
        return struct.unpack(">II", data[16:24]) if data[12:16] == b"IHDR" and len(data) >= 24 else None
    if not data.startswith(b"\xff\xd8"):
        return None
    # Segments up to a start of frame (SOF0–SOF15 but DHT, JPG and DAC), which holds the size.
    at = 2
    while True:
        while at < len(data) and data[at] != 0xFF:
            at += 1
        while at < len(data) and data[at] == 0xFF:
            at += 1
        if at >= len(data):
            return None
        marker = data[at]
        at += 1
        if marker in (0xD8, 0x01) or 0xD0 <= marker <= 0xD7:
            continue
        if at + 2 > len(data):
            return None
        length = struct.unpack(">H", data[at:at + 2])[0]
        if 0xC0 <= marker <= 0xCF and marker not in (0xC4, 0xC8, 0xCC):
            if at + 7 > len(data):
                return None
            height, width = struct.unpack(">HH", data[at + 3:at + 7])
            return width, height
        if marker in (0xD9, 0xDA) or length < 2:
            return None
        at += length

def plain(path):
    return os.path.isfile(path) and not os.path.islink(path)

icon = os.path.join(folder, "icon.png")
if os.path.lexists(icon):
    if not plain(icon):
        fail("icon.png isn't a plain file")
    data = open(icon, "rb").read()
    if not data.startswith(b"\x89PNG\r\n\x1a\n") or size(data) != (512, 512):
        fail(f"icon.png is {size(data) or 'not a PNG'}; the store wants a 512×512 PNG")
    print("- icon: 512×512")
else:
    print("- no icon.png (the store shows a generic one; add a 512×512 PNG)")

shots = os.path.join(folder, "screenshots")
if not os.path.isdir(shots) or os.path.islink(shots):
    fail("no screenshots/: the store shows them on the extension's page (1 to 10, PNG or JPEG)")
names = sorted(os.listdir(shots))
if not names:
    fail("screenshots/ is empty: add 1 to 10, PNG or JPEG")
if len(names) > MAX_SHOTS:
    fail(f"screenshots/ holds {len(names)} files; the store shows {MAX_SHOTS} at most")
allowed = set("abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789._-")
for name in names:
    path = os.path.join(shots, name)
    if name.startswith(".") or not set(name) <= allowed:
        fail(f"screenshots/{name}: name screenshots with letters, digits, dots, dashes and underscores only")
    if not name.lower().endswith((".png", ".jpg", ".jpeg")):
        fail(f"screenshots/{name}: PNG or JPEG only (.png, .jpg or .jpeg)")
    if not plain(path):
        fail(f"screenshots/{name} isn't a plain file")
    data = open(path, "rb").read()
    if len(data) > MAX_BYTES:
        fail(f"screenshots/{name} is {len(data)} bytes; at most {MAX_BYTES} (4 MB)")
    found = size(data)
    if found is None:
        fail(f"screenshots/{name} isn't a PNG or JPEG")
    width, height = found
    if not (0 < width <= MAX_SIDE and 0 < height <= MAX_SIDE):
        fail(f"screenshots/{name} is {width}×{height}; at most {MAX_SIDE} pixels a side")
    print(f"- screenshot {name}: {width}×{height}, {len(data)} bytes")
PY

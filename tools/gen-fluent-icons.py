#!/usr/bin/env python3
"""Generate MICPE-Shell Fluent icon assets (v0.6.1 stage A asset pipeline).

Source artwork: microsoft/fluentui-system-icons, pinned commit
acc9fdaa5aa29883ff9acf9b5c944c18d2eb7331, MIT License
(Copyright (c) 2020 Microsoft Corporation). See
third_party/fluentui-system-icons/PROVENANCE.json for per-file provenance.

Dependencies (build-host tools only, nothing ships into PE):
  - resvg v0.51.0 (SVG rasterizer). Default path ~/workspace/tools/resvg/resvg,
    override with --resvg or the RESVG environment variable.
  - Python 3 + Pillow (PIL) 10.2.0.
  - Network + optional GitHub token only for --fetch (GH_TOKEN env var, or the
    local token file ~/.dclawos_github_token when present; never printed).

Usage:
  gen-fluent-icons.py            # reuse SVGs already in third_party/, rebuild all outputs
  gen-fluent-icons.py --fetch    # (re)download SVGs + LICENSE from the pinned commit first

Outputs (all paths relative to the repository root, i.e. this script's parent's parent):
  third_party/fluentui-system-icons/assets/<Icon>/SVG/*.svg   (fetched sources)
  third_party/fluentui-system-icons/LICENSE                    (MIT text, upstream)
  third_party/fluentui-system-icons/PROVENANCE.json            (per-file provenance)
  common/src/fluent_data.bin                                   (alpha masks, see fluent_data.README.md)
  common/src/fluent_index.rs                                   (generated data constants only)
  common/src/fluent_data.README.md                             (bin format specification)
  shell-core/res/micpe-icons/*.ico                             (300-320, see ICO_SPECS)
  shell-core/micpe/fluent_masks.h                              (C++ menu glyph masks)
  <preview-dir>/masks-preview.png, ico-preview.png, VALIDATION.md
    (preview-dir defaults to the parent of the repo root; override with --preview-dir)

Design notes:
  - Fluent regular/filled artwork is a single #212121 fill, so masks store only the
    alpha channel; the shell tints masks with theme tokens at draw time.
  - Each Fluent size is artwork drawn for that pixel size, so rasterization always
    picks the available SVG size nearest the target pixel size.
  - ICO file-type icons are fixed-color (no theme tint). Folder/archive reuse the
    Fluent filled shape with a MICPE two-tone yellow gradient (recorded in PROVENANCE).
  - Shortcut icon: Fluent glyph body only, no arrow overlay and no synthesized bent
    arrow (user instruction 2026-12-16). shortcut.ico is the Document filled shape
    tinted accent blue so it stays distinct from the neutral-gray file.ico.
"""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
import re
import struct
import subprocess
import sys
import tempfile
import urllib.parse
import urllib.request
from pathlib import Path

from PIL import Image, ImageDraw, ImageFont

PINNED_COMMIT = "acc9fdaa5aa29883ff9acf9b5c944c18d2eb7331"
UPSTREAM_REPO = "microsoft/fluentui-system-icons"
COPYRIGHT = "Copyright (c) 2020 Microsoft Corporation"
LICENSE_NAME = "MIT"
RESVG_VERSION = "0.51.0"

# Fluent SVG sizes we archive (task scope); light variants are not used.
ARCHIVE_SIZES = (16, 20, 24, 28, 32, 48)
# Mask targets: 16/20/24/32 px, regular + filled.
MASK_SIZES = (16, 20, 24, 32)
MASK_VARIANTS = ("regular", "filled")
# ICO embedded sizes; 256 is PNG-compressed, smaller sizes are 32bpp DIB.
ICO_SIZES = (16, 24, 32, 48, 256)

# micpe_id -> Fluent icon name (ordered; numeric ids are assigned in this order).
# Mapping basis: FLUENT-RESEARCH.md section 3 (40 items) + 3.1 + task additions.
# Deviations at the pinned commit: upstream has no "Restore" icon, so restore uses
# Square Multiple; upstream has no "Display" icon, so display uses the Desktop
# (monitor) glyph; open_cmd uses Window Console (only a 20px artwork exists).
MASK_MAP: dict[str, str] = {
    "add": "Add",
    "folder_add": "Folder Add",
    "cut": "Cut",
    "copy": "Copy",
    "paste": "Clipboard Paste",
    "rename": "Rename",
    "delete": "Delete",
    "sort": "Arrow Sort",
    "view": "Content View",
    "refresh": "Arrow Clockwise",
    "props": "Document Settings",
    "back": "Arrow Left",
    "forward": "Arrow Right",
    "up": "Arrow Up",
    "search": "Search",
    "home": "Home",
    "thispc": "Desktop Tower",
    "desktop": "Desktop",
    "documents": "Folder Document",
    "downloads": "Drawer Arrow Download",
    "pictures": "Image",
    "music": "Music Note 2",
    "videos": "Movies and TV",
    "recycle": "Bin Recycle",
    "recycle_full": "Bin Recycle Full",
    "drive": "Hard Drive",
    "folder": "Folder",
    "folder_open": "Folder Open",
    "shortcut": "Document",
    "text": "Document Text",
    "image": "Image",
    "archive": "Folder Zip",
    "app": "App Generic",
    "settings": "Settings",
    "taskmgr": "Desktop Pulse",
    "close": "Dismiss",
    "minimize": "Subtract",
    "maximize": "Maximize",
    "restore": "Square Multiple",
    "more": "More Horizontal",
    "filter": "Filter",
    "group": "Group",
    "info": "Info",
    "chevron_down": "Chevron Down",
    "chevron_right": "Chevron Right",
    "chevron_left": "Chevron Left",
    "checkmark": "Checkmark",
    "history": "History",
    "star": "Star",
    "file": "Document",
    "view_grid": "Grid",
    "view_list": "Text Bullet List LTR",
    "view_details": "Apps List Detail",
    "open_cmd": "Window Console",
    "bluetooth": "Bluetooth",
    "sound": "Speaker 2",
    "display": "Desktop",
    "photo": "Image",
    "power": "Power",
    # v0.7.6 context-menu verb classes (appended: existing ids keep
    # their numbers). Open/Link were already archived as candidates;
    # Share/Pin/Paint Brush cover send-to/grant-access, pin and
    # personalize menu verbs.
    "open": "Open",
    "link": "Link",
    "share": "Share",
    "pin": "Pin",
    "personalize": "Paint Brush",
}
ICON_IDS: dict[str, int] = {mid: i + 1 for i, mid in enumerate(MASK_MAP)}

# Extra Fluent icons fetched for ICO use / candidates (not mask primaries).
FETCH_EXTRA = ["Arrow Download", "Video", "Video Clip", "Window Apps", "Link", "Open"]
# Icons whose color variant is archived when upstream provides one.
COLOR_ICONS = ["Document Text", "Image", "Video", "Settings", "History"]

# Fixed ICO gradients (top -> bottom), RGB tuples.
GRADIENTS: dict[str, tuple[tuple[int, int, int], tuple[int, int, int]]] = {
    "folder_yellow": ((0xE8, 0xA3, 0x3D), (0xF7, 0xC9, 0x48)),
    "slate": ((0x6E, 0x81, 0x99), (0xA9, 0xBC, 0xD1)),
    "slate_dark": ((0x46, 0x58, 0x6E), (0x7E, 0x93, 0xAB)),
    "green": ((0x2E, 0x9E, 0x63), (0x5C, 0xC9, 0x8A)),
    "gray_light": ((0x9A, 0xA6, 0xB4), (0xC6, 0xCF, 0xD8)),
    "indigo": ((0x55, 0x46, 0xC8), (0x8B, 0x7C, 0xF0)),
    "accent_blue": ((0x16, 0x68, 0xC4), (0x3F, 0xA0, 0xF5)),
    "teal": ((0x14, 0x91, 0x9B), (0x3E, 0xC6, 0xCF)),
    "neutral": ((0x5A, 0x6B, 0x7D), (0x93, 0xA5, 0xB8)),
}
BADGE_RGB = (0x6B, 0x44, 0x08)  # dark amber-brown, readable on the yellow folder
BADGE_RATIO = 0.45

# ICO specs: (resource_id, filename, fluent_name, variant, gradient_or_None, badge_fluent_or_None, note)
# variant "color" means: use the color variant as-is when archived, else filled+gradient.
ICO_SPECS: list[tuple[int, str, str, str, str | None, str | None, str]] = [
    (300, "folder.ico", "Folder", "filled", "folder_yellow", None, "Folder filled shape + MICPE two-tone yellow gradient"),
    (301, "drive.ico", "Hard Drive", "filled", "slate", None, "Hard Drive filled, neutral slate"),
    (302, "computer.ico", "Desktop Tower", "filled", "slate_dark", None, "Desktop Tower filled"),
    (303, "recycle.ico", "Bin Recycle", "filled", "green", None, "Bin Recycle filled (empty state)"),
    (312, "recycle-full.ico", "Bin Recycle Full", "filled", "green", None, "Bin Recycle Full filled (full state)"),
    (304, "text.ico", "Document Text", "color", "neutral", None, "Document Text color variant as-is (filled+neutral fallback)"),
    (305, "image.ico", "Image", "color", "neutral", None, "Image color variant as-is (filled+neutral fallback)"),
    (306, "archive.ico", "Folder Zip", "filled", "folder_yellow", None, "Folder Zip filled + folder gradient"),
    (307, "file.ico", "Document", "filled", "gray_light", None, "Document filled, neutral gray"),
    (308, "music.ico", "Music Note 2", "filled", "indigo", None, "Music Note 2 filled"),
    (309, "video.ico", "Video", "color", "indigo", None, "Video color variant as-is (Video Clip filled fallback handled in code)"),
    (310, "shortcut.ico", "Document", "filled", "accent_blue", None, "Document filled body in accent blue; no arrow overlay per user instruction 2026-12-16"),
    (311, "app.ico", "App Generic", "filled", "teal", None, "App Generic filled"),
    (313, "folder-documents.ico", "Folder", "filled", "folder_yellow", "Document", "folder base + Document badge (MICPE composite)"),
    (314, "folder-downloads.ico", "Folder", "filled", "folder_yellow", "Arrow Download", "folder base + Arrow Download badge (MICPE composite)"),
    (315, "folder-pictures.ico", "Folder", "filled", "folder_yellow", "Image", "folder base + Image badge (MICPE composite)"),
    (316, "folder-music.ico", "Folder", "filled", "folder_yellow", "Music Note 2", "folder base + Music Note 2 badge (MICPE composite)"),
    (317, "folder-videos.ico", "Folder", "filled", "folder_yellow", "Movies and TV", "folder base + Movies and TV badge (MICPE composite)"),
    (318, "folder-desktop.ico", "Folder", "filled", "folder_yellow", "Desktop", "folder base + Desktop badge (MICPE composite)"),
    (321, "folder-gallery.ico", "Folder", "filled", "folder_yellow", "Image", "folder base + Image badge (MICPE composite); Gallery/Libraries nav entry, system route preferred"),
    (320, "settings.ico", "Settings", "color", "slate", None, "Settings color variant as-is (filled+slate fallback); v0.7.6 built-in Settings gear for the no-SystemSettings PE route"),
]

# Fluent icons fetched only as candidates; provenance records them as not rasterized.
CANDIDATE_NOTES: dict[str, str] = {
    "Window Apps": "fetched as app-icon candidate; not rasterized (app uses App Generic, 16px rendered from its 20px artwork)",
    "Video Clip": "fetched as video candidate; rasterized only if the Video color variant is unavailable",
}

SCRIPT_DIR = Path(__file__).resolve().parent
WT = SCRIPT_DIR.parent
THIRD = WT / "third_party" / "fluentui-system-icons"
ASSETS = THIRD / "assets"
COMMON_SRC = WT / "common" / "src"
ICO_DIR = WT / "shell-core" / "res" / "micpe-icons"

SVG_NAME_RE = re.compile(r"_(\d+)_(regular|filled|color|light)\.svg$")


# ---------------------------------------------------------------- fetch

def github_token() -> str | None:
    tok = os.environ.get("GH_TOKEN")
    if tok:
        return tok.strip()
    f = Path.home() / ".dclawos_github_token"
    if f.is_file():
        return f.read_text(encoding="utf-8").strip() or None
    return None


def http_get(url: str, token: str | None) -> bytes:
    req = urllib.request.Request(url, headers={"User-Agent": "micpe-gen-fluent-icons"})
    if token:
        req.add_header("Authorization", f"Bearer {token}")
    with urllib.request.urlopen(req, timeout=60) as resp:
        return resp.read()


def fetch_all(force: bool) -> dict:
    """Download SVGs + LICENSE from the pinned commit. Returns fetch statistics."""
    stats = {"icons": 0, "files_downloaded": 0, "files_reused": 0, "missing": []}
    token = github_token()
    wanted = list(dict.fromkeys(list(MASK_MAP.values()) + FETCH_EXTRA))
    license_path = THIRD / "LICENSE"
    if force or not license_path.is_file():
        url = f"https://raw.githubusercontent.com/{UPSTREAM_REPO}/{PINNED_COMMIT}/LICENSE"
        license_path.parent.mkdir(parents=True, exist_ok=True)
        license_path.write_bytes(http_get(url, token))
        stats["files_downloaded"] += 1
    else:
        stats["files_reused"] += 1
    for name in wanted:
        dest_dir = ASSETS / name / "SVG"
        existing = sorted(dest_dir.glob("*.svg")) if dest_dir.is_dir() else []
        if existing and not force:
            stats["icons"] += 1
            stats["files_reused"] += len(existing)
            continue
        api = (
            f"https://api.github.com/repos/{UPSTREAM_REPO}/contents/assets/"
            f"{urllib.parse.quote(name)}/SVG?ref={PINNED_COMMIT}"
        )
        try:
            listing = json.loads(http_get(api, token).decode("utf-8"))
        except Exception as exc:  # 404 etc.: record and continue; hard-fail later if a mask icon is missing
            stats["missing"].append(f"{name}: {exc}")
            continue
        dest_dir.mkdir(parents=True, exist_ok=True)
        kept = 0
        for entry in listing:
            fname = entry.get("name", "")
            m = SVG_NAME_RE.search(fname)
            if not m:
                continue
            size, variant = int(m.group(1)), m.group(2)
            if size not in ARCHIVE_SIZES:
                continue
            if variant in ("regular", "filled"):
                pass
            elif variant == "color" and name in COLOR_ICONS:
                pass
            else:
                continue
            (dest_dir / fname).write_bytes(http_get(entry["download_url"], token))
            kept += 1
        stats["icons"] += 1
        stats["files_downloaded"] += kept
        print(f"fetched {name}: {kept} svg")
    return stats


def svg_index() -> dict[tuple[str, str], dict[int, Path]]:
    """Map (fluent_name, variant) -> {svg_size: path} from archived files on disk."""
    idx: dict[tuple[str, str], dict[int, Path]] = {}
    for path in sorted(ASSETS.glob("*/SVG/*.svg")):
        name = path.parent.parent.name
        m = SVG_NAME_RE.search(path.name)
        if not m:
            continue
        idx.setdefault((name, m.group(2)), {})[int(m.group(1))] = path
    return idx


def pick_svg(idx: dict, name: str, variant: str, target: int) -> tuple[Path, int]:
    """Pick the archived SVG whose artwork size is nearest the target (ties: larger)."""
    avail = idx.get((name, variant))
    if not avail:
        raise FileNotFoundError(f"no archived SVG for {name!r} variant {variant!r}")
    best = min(avail, key=lambda s: (abs(s - target), -s))
    return avail[best], best


# ---------------------------------------------------------------- rasterize

class Rasterizer:
    def __init__(self, resvg: Path, tmpdir: Path):
        self.resvg = resvg
        self.tmpdir = tmpdir
        self.n = 0

    def render(self, svg: Path, px: int) -> Image.Image:
        self.n += 1
        out = self.tmpdir / f"r{self.n}.png"
        subprocess.run(
            [str(self.resvg), "-w", str(px), "-h", str(px), str(svg), str(out)],
            check=True, capture_output=True, text=True,
        )
        return Image.open(out).convert("RGBA")

    def render_alpha(self, svg: Path, px: int) -> bytes:
        return self.render(svg, px).getchannel("A").tobytes()


def alpha_ratio(alpha: bytes) -> float:
    if not alpha:
        return 0.0
    return sum(1 for b in alpha if b > 0) / len(alpha)


# ---------------------------------------------------------------- RLE (PackBits)

def rle_encode(data: bytes) -> bytes:
    out = bytearray()
    i, n = 0, len(data)
    while i < n:
        run = 1
        while i + run < n and data[i + run] == data[i] and run < 128:
            run += 1
        if run >= 3:
            out.append(257 - run)
            out.append(data[i])
            i += run
        else:
            start = i
            i += run
            while i < n and i - start < 128:
                r2 = 1
                while i + r2 < n and data[i + r2] == data[i] and r2 < 3:
                    r2 += 1
                if r2 >= 3:
                    break
                i += 1
            lit = data[start:i]
            out.append(len(lit) - 1)
            out.extend(lit)
    return bytes(out)


def rle_decode(data: bytes, raw_len: int) -> bytes:
    out = bytearray()
    i = 0
    while i < len(data):
        ctrl = data[i]
        i += 1
        if ctrl <= 127:
            out.extend(data[i:i + ctrl + 1])
            i += ctrl + 1
        elif ctrl >= 129:
            out.extend([data[i]] * (257 - ctrl))
            i += 1
        # 128 is a no-op in PackBits; our encoder never emits it.
    if len(out) != raw_len:
        raise ValueError(f"RLE decoded {len(out)} bytes, expected {raw_len}")
    return bytes(out)



# v0.7.6: the C++ core menu surface draws the same Fluent verb glyphs
# as the Rust surface. Only the menu-relevant regular masks are
# emitted into the C++ header (alpha bytes, tinted at draw time).
CPP_MENU_ICONS = [
    "add", "folder_add", "cut", "copy", "paste", "rename", "delete",
    "sort", "view", "refresh", "props", "group", "settings", "display",
    "folder_open", "shortcut", "checkmark", "file", "folder", "info",
    "star", "view_grid", "view_list", "view_details", "open", "link",
    "share", "pin", "personalize", "chevron_right", "back", "forward",
    "close", "taskmgr",
]


def write_cpp_menu_header(entries: list[dict]) -> None:
    by_key = {(e["micpe_id"], e["size"], e["variant"]): e["alpha"] for e in entries}
    out = [
        "// SPDX-License-Identifier: GPL-3.0-or-later",
        "// Fluent verb-glyph alpha masks for the C++ context-menu surface.",
        "// GENERATED by tools/gen-fluent-icons.py -- do not edit by hand.",
        "//",
        f"// Source artwork: Microsoft Fluent UI System Icons @ {PINNED_COMMIT},",
        "// MIT License, Copyright (c) 2020 Microsoft Corporation; per-file",
        "// provenance in third_party/fluentui-system-icons/PROVENANCE.json.",
        "// Regular-variant alpha masks only; tint with the theme colour at",
        "// draw time (premultiply for AlphaBlend).",
        "",
        "#pragma once",
        "",
        "struct MicpeFluentMask {",
        "    int icon;                 // MICPE_FLUENT_* id below",
        "    int size;                 // mask is size x size pixels",
        "    const unsigned char *alpha; // size*size bytes, row-major",
        "};",
        "",
    ]
    for i, mid in enumerate(CPP_MENU_ICONS):
        out.append(f"enum {{ MICPE_FLUENT_{mid.upper()} = {i + 1} }};")
    out.append("")
    table = []
    for mid in CPP_MENU_ICONS:
        for size in MASK_SIZES:
            alpha = by_key[(mid, size, "regular")]
            name = f"kMicpeFluent_{mid}_{size}"
            out.append(f"static const unsigned char {name}[{len(alpha)}] = {{")
            for y in range(size):
                row = alpha[y * size:(y + 1) * size]
                out.append("    " + ", ".join(str(b) for b in row) + ",")
            out.append("};")
            out.append("")
            table.append(f"    {{ MICPE_FLUENT_{mid.upper()}, {size}, {name} }},")
    out.append("static const MicpeFluentMask kMicpeFluentMasks[] = {")
    out.extend(table)
    out.append("};")
    out.append("")
    out.append("static const int kMicpeFluentMaskCount =")
    out.append("    (int)(sizeof(kMicpeFluentMasks) / sizeof(kMicpeFluentMasks[0]));")
    out.append("")
    dest = WT / "shell-core" / "micpe" / "fluent_masks.h"
    dest.write_text("\n".join(out), encoding="utf-8")
    print(f"cpp menu header: {dest} ({len(table)} masks)")


# ---------------------------------------------------------------- masks -> bin + index

HEADER = struct.Struct("<8sIIIIII")   # magic, version, icon_count, entry_count, index_offset, data_offset, reserved
ENTRY = struct.Struct("<HHHBBIIII")   # icon_id, width, height, variant, encoding, offset, stored_len, raw_len, reserved
assert HEADER.size == 32 and ENTRY.size == 24


def build_masks(rz: Rasterizer, idx: dict) -> tuple[list[dict], dict]:
    """Render all masks; pack fluent_data.bin; write fluent_index.rs + README. Returns (entries, stats)."""
    entries: list[dict] = []
    payload = bytearray()
    data_offset = HEADER.size  # placeholder; fixed below once entry count is known
    rendered: dict[tuple[str, int, str], bytes] = {}
    for mid, fluent in MASK_MAP.items():
        for variant in MASK_VARIANTS:
            for target in MASK_SIZES:
                svg, src_size = pick_svg(idx, fluent, variant, target)
                alpha = rz.render_alpha(svg, target)
                rendered[(mid, target, variant)] = alpha
                enc = rle_encode(alpha)
                if len(enc) < len(alpha):
                    stored, encoding = enc, 1
                else:
                    stored, encoding = alpha, 0
                entries.append({
                    "micpe_id": mid, "fluent": fluent, "icon": ICON_IDS[mid],
                    "size": target, "variant": variant, "variant_id": 0 if variant == "regular" else 1,
                    "encoding": encoding, "stored": stored, "raw_len": len(alpha),
                    "alpha": alpha, "src_svg": svg, "src_size": src_size,
                    "ratio": alpha_ratio(alpha),
                })
    data_offset = HEADER.size + ENTRY.size * len(entries)
    offset = data_offset
    for e in entries:
        e["offset"] = offset
        payload.extend(e["stored"])
        offset += len(e["stored"])
    blob = HEADER.pack(b"MICPFLT1", 1, len(MASK_MAP), len(entries), HEADER.size, data_offset, 0)
    for e in entries:
        blob += ENTRY.pack(e["icon"], e["size"], e["size"], e["variant_id"], e["encoding"],
                           e["offset"], len(e["stored"]), e["raw_len"], 0)
    blob += bytes(payload)
    (COMMON_SRC / "fluent_data.bin").write_bytes(blob)

    # Round-trip check: decode every entry back out of the packed blob.
    for e in entries:
        chunk = blob[e["offset"]:e["offset"] + len(e["stored"])]
        back = rle_decode(chunk, e["raw_len"]) if e["encoding"] == 1 else chunk
        assert back == e["alpha"], f"round-trip mismatch {e['micpe_id']} {e['size']} {e['variant']}"

    lines = [
        "//! GENERATED by tools/gen-fluent-icons.py -- do not edit by hand.",
        "//! Fluent alpha-mask index (data constants only; drawing logic lives elsewhere).",
        f"//! Source artwork: microsoft/fluentui-system-icons @ {PINNED_COMMIT} (MIT).",
        "//! Bin format: see fluent_data.README.md in this directory.",
        "",
        '/// Slim build: the mask bin ships once as `fluent_data.bin` beside the',
        '/// component exes instead of being embedded in every Rust exe. Loaded',
        '/// once; empty when missing (callers fall back to the glyph chain).',
        "pub fn fluent_data() -> &'static [u8] {",
        '    static DATA: std::sync::OnceLock<Vec<u8>> = std::sync::OnceLock::new();',
        '    DATA.get_or_init(|| {',
        '        let mut candidates = vec![crate::exe_dir().join("fluent_data.bin"), crate::install_dir().join("fluent_data.bin")];',
        '        if let Some(p) = std::env::var_os("MICPE_FLUENT_DATA") { candidates.insert(0, p.into()); }',
        '        // cargo test / dev runs: the source copy in the repo',
        '        candidates.push(std::path::PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src/fluent_data.bin"));',
        '        for c in candidates {',
        '            if let Ok(b) = std::fs::read(&c) {',
        '                if b.starts_with(b"MICPFLT1") { return b; }',
        '            }',
        '        }',
        '        Vec::new()',
        '    })',
        '}',
        "",
        "pub const VARIANT_REGULAR: u8 = 0;",
        "pub const VARIANT_FILLED: u8 = 1;",
        "pub const ENCODING_RAW: u8 = 0;",
        "pub const ENCODING_RLE: u8 = 1;",
        f"pub const FLUENT_MASK_SIZES: [u16; {len(MASK_SIZES)}] = [{', '.join(str(s) for s in MASK_SIZES)}];",
        "",
    ]
    for mid in MASK_MAP:
        lines.append(f"pub const ICON_{mid.upper()}: u16 = {ICON_IDS[mid]};")
    lines += [
        "",
        "pub struct FluentMask {",
        "    pub icon: u16,",
        "    pub size: u16,",
        "    pub variant: u8,",
        "    pub encoding: u8,",
        "    pub offset: u32,",
        "    pub len: u32,",
        "    pub raw_len: u32,",
        "}",
        "",
        f"pub static FLUENT_MASKS: &[FluentMask] = &[",
    ]
    for e in entries:
        lines.append(
            f"    FluentMask {{ icon: ICON_{e['micpe_id'].upper()}, size: {e['size']}, "
            f"variant: {e['variant_id']}, encoding: {e['encoding']}, offset: {e['offset']}, "
            f"len: {len(e['stored'])}, raw_len: {e['raw_len']} }},"
        )
    lines += [
        "];",
        "",
        "pub static FLUENT_ICON_NAMES: &[(u16, &str)] = &[",
    ]
    for mid in MASK_MAP:
        lines.append(f'    (ICON_{mid.upper()}, "{mid}"),')
    lines += ["];", ""]
    (COMMON_SRC / "fluent_index.rs").write_text("\n".join(lines), encoding="utf-8")
    write_cpp_menu_header(entries)

    raw_total = sum(e["raw_len"] for e in entries)
    readme = f"""# fluent_data.bin format

Generated by `tools/gen-fluent-icons.py` from Microsoft Fluent UI System Icons
(pinned commit `{PINNED_COMMIT}`, MIT License; per-file provenance in
`third_party/fluentui-system-icons/PROVENANCE.json`).

Fluent regular/filled artwork is a single `#212121` fill, so this file stores only
alpha (coverage) masks. At draw time, tint a mask with the theme text/accent color:
`out_rgb = tint_rgb`, `out_alpha = mask_alpha` (premultiply if the blitter needs it).
Disabled state: scale mask alpha down at draw time; no separate asset is stored.

Per-icon tint notes:

- `shortcut` shares the Document alpha shape with `file` (no arrow overlay, per user
  instruction 2026-12-16); draw `shortcut` with the accent color and `file` with the
  neutral text color so the two stay distinct, mirroring shortcut.ico vs file.ico.
- `filled` is the selected/active shape; keep the same tint as regular unless the
  surface explicitly uses the accent color (e.g. navigation selection indicator).
- Known-folder ids (`documents`, `downloads`, `pictures`, `music`, `videos`,
  `desktop`) are plain glyphs for navigation; the folder-shaped variants live in the
  313-318 composite ICOs, not in this mask set.

## Layout (all integers little-endian)

Header, 32 bytes:

| offset | type | field |
|---|---|---|
| 0 | char[8] | magic `MICPFLT1` |
| 8 | u32 | version = 1 |
| 12 | u32 | icon_count ({len(MASK_MAP)}) |
| 16 | u32 | entry_count ({len(entries)}) |
| 20 | u32 | index_offset (= 32) |
| 24 | u32 | data_offset (= 32 + 24 * entry_count = {data_offset}) |
| 28 | u32 | reserved = 0 |

Index entry, 24 bytes each, `entry_count` entries at `index_offset`:

| offset | type | field |
|---|---|---|
| 0 | u16 | icon_id (see `ICON_*` constants in fluent_index.rs) |
| 2 | u16 | width (px, equals height) |
| 4 | u16 | height (px) |
| 6 | u8 | variant: 0 = regular, 1 = filled |
| 7 | u8 | encoding: 0 = raw, 1 = RLE |
| 8 | u32 | offset (absolute file offset of stored bytes) |
| 12 | u32 | stored_len (bytes stored in this file) |
| 16 | u32 | raw_len (= width * height) |
| 20 | u32 | reserved = 0 |

Mask data follows at `data_offset`. A decoded mask is `width * height` alpha bytes,
row-major, top row first, one byte per pixel (0 = transparent, 255 = opaque).

## RLE encoding (PackBits)

Stored bytes are a sequence of control bytes:

- `0..=127`: copy the next `control + 1` literal bytes.
- `129..=255`: repeat the next single byte `257 - control` times.
- `128`: never emitted by the generator (treat as no-op if met).

Decode until `raw_len` bytes are produced. The generator stores RLE only when it is
smaller than raw, otherwise encoding 0 (raw). Sizes here: {len(entries)} masks,
{raw_total} raw alpha bytes packed into a {len(blob)}-byte file.

## Sizes and source artwork

Mask sizes are {", ".join(str(s) for s in MASK_SIZES)} px in regular and filled variants.
Each mask was rasterized with resvg v{RESVG_VERSION} from the archived SVG whose artwork
size is nearest the target (Fluent draws each size separately; e.g. a 16px mask uses the
16px artwork when it exists, else the 20px artwork). The exact source file per mask is
listed in the generation validation report.

## Regeneration

```
python3 tools/gen-fluent-icons.py            # rebuild from archived SVGs
python3 tools/gen-fluent-icons.py --fetch    # re-download SVGs from the pinned commit first
```
"""
    (COMMON_SRC / "fluent_data.README.md").write_text(readme, encoding="utf-8")
    stats = {"bin_bytes": len(blob), "raw_bytes": raw_total, "entries": len(entries),
             "rle_entries": sum(1 for e in entries if e["encoding"] == 1)}
    return entries, stats


# ---------------------------------------------------------------- ICO

def gradient_image(alpha: bytes, px: int, grad: tuple[tuple[int, int, int], tuple[int, int, int]]) -> Image.Image:
    top, bot = grad
    img = Image.new("RGBA", (px, px))
    pxdata = []
    for y in range(px):
        t = y / max(px - 1, 1)
        r = round(top[0] + (bot[0] - top[0]) * t)
        g = round(top[1] + (bot[1] - top[1]) * t)
        b = round(top[2] + (bot[2] - top[2]) * t)
        pxdata.extend([(r, g, b, a) for a in alpha[y * px:(y + 1) * px]])
    img.putdata(pxdata)
    return img


def badge_image(rz: Rasterizer, idx: dict, fluent: str, px: int) -> Image.Image:
    """Regular badge glyph in BADGE_RGB, supersampled then downscaled for small-size legibility."""
    badge_px = max(4, round(px * BADGE_RATIO))
    svg, _ = pick_svg(idx, fluent, "regular", max(badge_px, 16))
    big = rz.render(svg, max(badge_px * 4, 64))
    alpha = big.getchannel("A").resize((badge_px, badge_px), Image.LANCZOS)
    alpha = alpha.point(lambda a: min(255, round(a * 1.35)))
    img = Image.new("RGBA", (badge_px, badge_px), BADGE_RGB + (0,))
    img.putalpha(alpha)
    return img


def ico_frame(rz: Rasterizer, idx: dict, spec: tuple, px: int) -> tuple[Image.Image, str]:
    """Render one ICO size. Returns (RGBA image, source description)."""
    _rid, _fname, fluent, variant, grad, badge, _note = spec
    desc = ""
    if variant == "color" and (fluent, "color") in idx:
        svg, src = pick_svg(idx, fluent, "color", px)
        img = rz.render(svg, px)
        desc = f"{fluent} color {src}px artwork as-is"
    else:
        use_fluent, use_variant = fluent, "filled"
        if variant == "color" and fluent == "Video" and ("Video Clip", "filled") in idx:
            use_fluent = "Video Clip"
            desc = "Video Clip filled fallback (no Video color archived)"
        svg, src = pick_svg(idx, use_fluent, use_variant, px)
        alpha = rz.render_alpha(svg, px)
        img = gradient_image(alpha, px, GRADIENTS[grad])
        if not desc:
            desc = f"{use_fluent} filled {src}px artwork + gradient {grad}"
    if badge:
        b = badge_image(rz, idx, badge, px)
        margin = max(1, round(px * 0.04))
        img.alpha_composite(b, (px - b.width - margin, px - b.height - margin))
        desc += f" + {badge} regular badge {b.width}px bottom-right"
    return img, desc


def dib_bytes(img: Image.Image) -> bytes:
    """32bpp bottom-up DIB (BITMAPINFOHEADER + BGRA XOR mask + zero AND mask) for ICO entries < 256."""
    w, h = img.size
    rgba = img.tobytes()
    xor = bytearray()
    for y in range(h - 1, -1, -1):
        row = rgba[y * w * 4:(y + 1) * w * 4]
        for x in range(w):
            r, g, b, a = row[x * 4:x * 4 + 4]
            xor.extend((b, g, r, a))
    and_row = ((w + 31) // 32) * 4
    and_mask = bytes(and_row * h)
    header = struct.pack("<IiiHHIIiiII", 40, w, h * 2, 1, 32, 0, len(xor) + len(and_mask), 0, 0, 0, 0)
    return header + bytes(xor) + and_mask


def write_ico(path: Path, frames: dict[int, Image.Image]) -> None:
    sizes = sorted(frames)
    header = struct.pack("<HHH", 0, 1, len(sizes))
    entries = b""
    payload = b""
    offset = len(header) + 16 * len(sizes)
    for px in sizes:
        img = frames[px]
        if px == 256:
            buf = io.BytesIO()
            img.save(buf, format="PNG")
            data = buf.getvalue()
        else:
            data = dib_bytes(img)
        dim = 0 if px == 256 else px
        entries += struct.pack("<BBBBHHII", dim, dim, 0, 0, 1, 32, len(data), offset)
        payload += data
        offset += len(data)
    path.write_bytes(header + entries + payload)


def parse_ico(path: Path) -> list[dict]:
    """Parse an ICO back and decode each entry's alpha coverage (validation)."""
    blob = path.read_bytes()
    _res, typ, count = struct.unpack_from("<HHH", blob, 0)
    assert typ == 1, f"{path.name}: not an icon"
    out = []
    for i in range(count):
        w, h, _cc, _r, _planes, bpp, size, off = struct.unpack_from("<BBBBHHII", blob, 6 + 16 * i)
        px = 256 if w == 0 else w
        data = blob[off:off + size]
        if data.startswith(b"\x89PNG"):
            img = Image.open(io.BytesIO(data)).convert("RGBA")
            assert img.size == (px, px), f"{path.name}: PNG entry size {img.size} != {px}"
            ratio = alpha_ratio(img.getchannel("A").tobytes())
            kind = "PNG"
        else:
            assert bpp == 32
            _hs, dw, dh = struct.unpack_from("<Iii", data, 0)
            assert dw == px and dh == px * 2, f"{path.name}: DIB dims {dw}x{dh}"
            xor = data[40:40 + px * px * 4]
            ratio = alpha_ratio(bytes(xor[3::4]))
            kind = "DIB"
        out.append({"size": px, "kind": kind, "bytes": size, "ratio": ratio})
    return out


def build_icos(rz: Rasterizer, idx: dict) -> list[dict]:
    results = []
    ICO_DIR.mkdir(parents=True, exist_ok=True)
    for spec in ICO_SPECS:
        rid, fname = spec[0], spec[1]
        frames: dict[int, Image.Image] = {}
        descs: dict[int, str] = {}
        for px in ICO_SIZES:
            frames[px], descs[px] = ico_frame(rz, idx, spec, px)
        path = ICO_DIR / fname
        write_ico(path, frames)
        parsed = parse_ico(path)
        results.append({"rid": rid, "file": fname, "path": path, "frames": frames,
                        "descs": descs, "parsed": parsed, "bytes": path.stat().st_size,
                        "note": spec[6]})
        print(f"ico {rid} {fname}: {path.stat().st_size} bytes")
    return results


# ---------------------------------------------------------------- provenance

def fluent_micpe_ids() -> dict[str, list[str]]:
    """Fluent name -> micpe ids it serves (mask ids first, then ICO/badge/candidate roles)."""
    m: dict[str, list[str]] = {}
    for mid, fluent in MASK_MAP.items():
        m.setdefault(fluent, []).append(f"icon.{mid}")
    extra = {
        "Video": ["icon.video"],
        "Video Clip": ["icon.video"],
        "Arrow Download": ["icon.folder-downloads"],
        "Window Apps": ["icon.app"],
        "Document": ["icon.folder-documents"],
        "Image": ["icon.folder-pictures", "icon.folder-gallery"],
        "Music Note 2": ["icon.folder-music"],
        "Movies and TV": ["icon.folder-videos"],
        "Desktop": ["icon.folder-desktop"],
    }
    for fluent, ids in extra.items():
        for i in ids:
            if i not in m.setdefault(fluent, []):
                m[fluent].append(i)
    return m


def modifications_for(fluent: str, variant: str) -> str:
    if fluent in CANDIDATE_NOTES and variant != "color":
        base = CANDIDATE_NOTES[fluent]
    elif variant == "color":
        if fluent in ("Document Text", "Image", "Video"):
            base = "rasterized as-is (color variant, no recolor) into ICO at build time"
        else:
            base = "color variant archived at pinned commit; not rasterized (masks use mono regular/filled)"
    elif fluent in ("Folder", "Folder Zip") and variant == "filled":
        base = ("alpha mask extracted from mono fill #212121 (runtime tint); ICO recolor: "
                "MICPE two-tone yellow gradient #E8A33D->#F7C948 over the Fluent filled shape; "
                "known-folder ICOs composite a regular badge glyph at 45% bottom-right (MICPE composite)")
    elif fluent == "Document":
        base = ("alpha mask extracted from mono fill #212121 (runtime tint); ICO recolor: neutral gray "
                "for file.ico, accent blue for shortcut.ico (Document body only, no arrow overlay, "
                "per user instruction 2026-12-16); also composited as folder-documents badge")
    elif fluent in ("Arrow Download", "Image", "Music Note 2", "Movies and TV", "Desktop") and variant == "regular":
        base = ("alpha mask extracted from mono fill #212121 (runtime tint); also composited as a "
                "known-folder ICO badge glyph at 45% bottom-right (MICPE composite)")
    else:
        base = ("alpha mask extracted from mono fill #212121 (runtime tint); rasterized with "
                f"resvg v{RESVG_VERSION}; ICO use recolors the filled shape with a fixed MICPE gradient where applicable")
    return base


def build_provenance() -> list[dict]:
    ids_map = fluent_micpe_ids()
    records = []
    for path in sorted(ASSETS.glob("*/SVG/*.svg")):
        fluent = path.parent.parent.name
        m = SVG_NAME_RE.search(path.name)
        variant = m.group(2) if m else "?"
        ids = ids_map.get(fluent, [])
        records.append({
            "micpe_id": ids[0] if ids else "",
            "also_micpe_ids": ids[1:],
            "fluent_name": fluent,
            "source_path": f"assets/{fluent}/SVG/{path.name}",
            "source_sha256": hashlib.sha256(path.read_bytes()).hexdigest(),
            "pinned_commit": PINNED_COMMIT,
            "license": LICENSE_NAME,
            "copyright": COPYRIGHT,
            "modifications": modifications_for(fluent, variant),
        })
    doc = {
        "upstream": f"https://github.com/{UPSTREAM_REPO}",
        "pinned_commit": PINNED_COMMIT,
        "license": LICENSE_NAME,
        "copyright": COPYRIGHT,
        "generated_by": "tools/gen-fluent-icons.py",
        "files": records,
    }
    (THIRD / "PROVENANCE.json").write_text(json.dumps(doc, indent=2, ensure_ascii=False) + "\n", encoding="utf-8")
    return records


def check_provenance(records: list[dict]) -> tuple[bool, str]:
    files = sorted(ASSETS.glob("*/SVG/*.svg"))
    if len(records) != len(files):
        return False, f"PROVENANCE entries {len(records)} != SVG files {len(files)}"
    for rec in records:
        p = THIRD / rec["source_path"]
        if not p.is_file():
            return False, f"missing file for {rec['source_path']}"
        if hashlib.sha256(p.read_bytes()).hexdigest() != rec["source_sha256"]:
            return False, f"hash mismatch {rec['source_path']}"
        if rec["pinned_commit"] != PINNED_COMMIT or rec["license"] != LICENSE_NAME or rec["copyright"] != COPYRIGHT:
            return False, f"metadata mismatch {rec['source_path']}"
    lic = (THIRD / "LICENSE").read_text(encoding="utf-8", errors="replace")
    if COPYRIGHT not in lic or "MIT License" not in lic:
        return False, "LICENSE file missing MIT text or copyright line"
    return True, f"{len(records)} entries, all hashes recompute, LICENSE ok"


# ---------------------------------------------------------------- previews

def load_font(size: int, bold: bool = False) -> ImageFont.ImageFont:
    names = ["DejaVuSans-Bold.ttf" if bold else "DejaVuSans.ttf",
             "NotoSans-Bold.ttf" if bold else "NotoSans-Regular.ttf"]
    for base in ("/usr/share/fonts/truetype/dejavu", "/usr/share/fonts/truetype/noto",
                 "/usr/share/fonts/truetype/liberation"):
        for n in names:
            p = Path(base) / n
            if p.is_file():
                return ImageFont.truetype(str(p), size)
    return ImageFont.load_default()


def tint(alpha: bytes, px: int, rgb: tuple[int, int, int]) -> Image.Image:
    img = Image.new("RGBA", (px, px), rgb + (0,))
    img.putalpha(Image.frombytes("L", (px, px), alpha))
    return img


def masks_preview(entries: list[dict], out: Path) -> None:
    by_key = {(e["micpe_id"], e["size"], e["variant"]): e["alpha"] for e in entries}
    cols, cell_w, cell_h = 6, 196, 122
    rows = (len(MASK_MAP) + cols - 1) // cols
    title_h = 44
    W = cols * cell_w + 16
    H = 2 * (title_h + rows * cell_h) + 16
    img = Image.new("RGB", (W, H), (255, 255, 255))
    d = ImageDraw.Draw(img)
    f_title, f_label, f_small = load_font(20, True), load_font(13, True), load_font(11)
    for sec, (bg, fg, name) in enumerate([
            ((247, 247, 247), (33, 33, 33), "LIGHT background, tint #212121"),
            ((31, 31, 31), (242, 242, 242), "DARK background, tint #F2F2F2")]):
        y0 = 8 + sec * (title_h + rows * cell_h)
        d.rectangle([8, y0, W - 8, y0 + title_h + rows * cell_h - 4], fill=bg)
        d.text((18, y0 + 10), f"Fluent alpha masks -- {name}   (per icon: 32 regular | 32 filled | 16 regular)",
               fill=fg, font=f_title)
        for i, (mid, fluent) in enumerate(MASK_MAP.items()):
            cx = 16 + (i % cols) * cell_w
            cy = y0 + title_h + (i // cols) * cell_h
            d.text((cx, cy + 2), mid, fill=fg, font=f_label)
            d.text((cx, cy + 20), fluent, fill=fg, font=f_small)
            x = cx
            for size, variant, disp in ((32, "regular", 48), (32, "filled", 48), (16, "regular", 48)):
                a = by_key[(mid, size, variant)]
                icon = tint(a, size, fg).resize((disp, disp), Image.NEAREST) if size == 16 else tint(a, size, fg).resize((disp, disp), Image.LANCZOS)
                img.paste(icon, (x, cy + 44), icon)
                d.text((x, cy + 44 + disp + 4), f"{size}{variant[0]}", fill=fg, font=f_small)
                x += disp + 12
    img.save(out)


def ico_preview(icos: list[dict], out: Path) -> None:
    cols, cell_w, cell_h = 2, 580, 176
    rows = (len(icos) + cols - 1) // cols
    title_h = 44
    W = cols * cell_w + 16
    H = 2 * (title_h + rows * cell_h) + 16
    img = Image.new("RGB", (W, H), (255, 255, 255))
    d = ImageDraw.Draw(img)
    f_title, f_label, f_small = load_font(20, True), load_font(14, True), load_font(11)
    for sec, (bg, fg, name) in enumerate([
            ((247, 247, 247), (33, 33, 33), "LIGHT background"),
            ((31, 31, 31), (242, 242, 242), "DARK background")]):
        y0 = 8 + sec * (title_h + rows * cell_h)
        d.rectangle([8, y0, W - 8, y0 + title_h + rows * cell_h - 4], fill=bg)
        d.text((18, y0 + 10), f"ICO file icons -- {name}   (sizes: 256 shown at 96px, then 48/32/24/16 native)",
               fill=fg, font=f_title)
        for i, ico in enumerate(icos):
            cx = 16 + (i % cols) * cell_w
            cy = y0 + title_h + (i // cols) * cell_h
            d.text((cx, cy + 2), f"{ico['rid']}  {ico['file']}", fill=fg, font=f_label)
            x = cx
            for px, disp in ((256, 96), (48, 48), (32, 32), (24, 24), (16, 16)):
                frame = ico["frames"][px]
                shown = frame.resize((disp, disp), Image.LANCZOS) if px == 256 else frame
                img.paste(shown, (x, cy + 28 + (96 - disp)), shown)
                d.text((x, cy + 128), str(px), fill=fg, font=f_small)
                x += disp + 18
    img.save(out)


# ---------------------------------------------------------------- validation + main

def main() -> int:
    ap = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    ap.add_argument("--fetch", action="store_true", help="re-download SVGs from the pinned commit")
    ap.add_argument("--resvg", default=os.environ.get("RESVG", str(Path.home() / "workspace/tools/resvg/resvg")))
    ap.add_argument("--preview-dir", default=str(WT.parent))
    args = ap.parse_args()

    resvg = Path(args.resvg)
    if not resvg.is_file():
        print(f"ERROR: resvg not found at {resvg}", file=sys.stderr)
        return 2
    ver = subprocess.run([str(resvg), "--version"], capture_output=True, text=True).stdout.strip()
    print(f"resvg {ver}; PIL {Image.__version__ if hasattr(Image, '__version__') else 'ok'}")
    preview_dir = Path(args.preview_dir)
    preview_dir.mkdir(parents=True, exist_ok=True)

    fetch_stats = fetch_all(args.fetch)
    print(f"fetch: {fetch_stats}")
    idx = svg_index()
    n_svg = sum(len(v) for v in idx.values())
    print(f"archived SVGs: {n_svg} across {len({k[0] for k in idx})} fluent icons")

    failures: list[str] = []
    with tempfile.TemporaryDirectory(prefix="fluent-gen-") as td:
        rz = Rasterizer(resvg, Path(td))
        entries, mask_stats = build_masks(rz, idx)
        print(f"masks: {mask_stats}")
        icos = build_icos(rz, idx)

    records = build_provenance()
    prov_ok, prov_msg = check_provenance(records)
    print(f"provenance: {'PASS' if prov_ok else 'FAIL'} {prov_msg}")
    if not prov_ok:
        failures.append(f"provenance: {prov_msg}")

    for e in entries:
        if e["ratio"] <= 0.005:
            failures.append(f"mask blank: {e['micpe_id']} {e['size']} {e['variant']} ratio={e['ratio']:.4%}")
    for ico in icos:
        if len(ico["parsed"]) != len(ICO_SIZES):
            failures.append(f"ico {ico['file']}: {len(ico['parsed'])} entries != {len(ICO_SIZES)}")
        for p in ico["parsed"]:
            if p["ratio"] <= 0.005:
                failures.append(f"ico blank: {ico['file']} {p['size']}px ratio={p['ratio']:.4%}")

    masks_preview(entries, preview_dir / "masks-preview.png")
    ico_preview(icos, preview_dir / "ico-preview.png")

    L: list[str] = []
    L.append("# MICPE-Shell v0.6.1 Fluent 图标阶段 A 校验清单")
    L.append("")
    L.append(f"- 上游钉版 commit：`{PINNED_COMMIT}`（microsoft/fluentui-system-icons，MIT）")
    L.append(f"- resvg {ver}；PIL 光栅化后处理")
    L.append(f"- 取图：{len({k[0] for k in idx})} 个 Fluent 图标组、{n_svg} 个 SVG 文件（fetch 统计 {fetch_stats}）")
    L.append(f"- PROVENANCE：{'PASS' if prov_ok else 'FAIL'} — {prov_msg}")
    L.append(f"- 掩码：{mask_stats['entries']} 条（{len(MASK_MAP)} 图标 × {len(MASK_SIZES)} 档 × 2 变体），"
             f"fluent_data.bin {mask_stats['bin_bytes']} 字节（原始 alpha {mask_stats['raw_bytes']} 字节，RLE 条目 {mask_stats['rle_entries']}）")
    L.append(f"- ICO：{len(icos)} 个文件，合计 {sum(i['bytes'] for i in icos)} 字节")
    L.append(f"- 总判定：{'PASS（全部非空白、结构与哈希校验通过）' if not failures else 'FAIL：' + '; '.join(failures)}")
    L.append("")
    L.append("## 掩码逐项校验（alpha 非零占比须 > 0.5%）")
    L.append("")
    L.append("| micpe_id | Fluent | 档位 | 变体 | 源 SVG 档位 | alpha 非零占比 | 编码 | 判定 |")
    L.append("|---|---|---|---|---|---|---|---|")
    for e in entries:
        L.append(f"| {e['micpe_id']} | {e['fluent']} | {e['size']} | {e['variant']} | {e['src_size']} | "
                 f"{e['ratio']:.2%} | {'RLE' if e['encoding'] else 'RAW'} | {'PASS' if e['ratio'] > 0.005 else 'FAIL'} |")
    L.append("")
    L.append("## ICO 逐项校验（每档 alpha 非零占比须 > 0.5%）")
    L.append("")
    L.append("| 资源 ID | 文件 | 文件字节 | 档位 | 入口类型 | 入口字节 | alpha 非零占比 | 来源 | 判定 |")
    L.append("|---|---|---|---|---|---|---|---|---|")
    for ico in icos:
        for p in ico["parsed"]:
            L.append(f"| {ico['rid']} | {ico['file']} | {ico['bytes']} | {p['size']} | {p['kind']} | {p['bytes']} | "
                     f"{p['ratio']:.2%} | {ico['descs'][p['size']]} | {'PASS' if p['ratio'] > 0.005 else 'FAIL'} |")
    L.append("")
    L.append("## 与调研报告的偏差与说明")
    L.append("")
    L.append("- 快捷方式：按用户 2026-12-16 指令不做箭头叠加、不合成弯箭头；310 shortcut.ico 与 shortcut 掩码均用 Document 本体（ICO 强调蓝着色与 307 中性灰区分），取代报告第 4 节自绘弯箭头方案。Link/Open 自 v0.7.6 起光栅化为菜单动词掩码（link/open）；shortcut 仍用 Document 本体。")
    L.append("- restore：上游钉版无 Restore 图标，用 Square Multiple（任务允许的等价项）。")
    L.append("- display：上游钉版无 Display 图标，用 Desktop 监视器字形（与 desktop 已知文件夹同字形、不同上下文）。")
    L.append("- open_cmd：Window Console 仅有 20 档 artwork，16/24/32 掩码均由 20 档矢量光栅化。")
    L.append("- documents 掩码用 Folder Document（报告主选）；file 用 Document、text 用 Document Text，三者形状可区分。")
    L.append("- 掩码方案按任务定版为 alpha 掩码运行时染色（报告 5.1 的构建期浅/深两套位图方案由 alpha 掩码等价替代：染色在绘制时按主题 token 做，不需双套位图）。")
    L.append("")
    (preview_dir / "VALIDATION.md").write_text("\n".join(L) + "\n", encoding="utf-8")

    print(f"previews + VALIDATION.md -> {preview_dir}")
    if failures:
        print("FAILURES:", file=sys.stderr)
        for f in failures:
            print(" -", f, file=sys.stderr)
        return 1
    print("ALL CHECKS PASS")
    return 0


if __name__ == "__main__":
    raise SystemExit(main())

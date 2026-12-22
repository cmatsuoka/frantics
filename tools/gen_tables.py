#!/usr/bin/env python3
"""Generate the built-in content table blob embedded in tables.rs."""
import argparse
import struct
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
DEFAULT_DATA = ROOT.parent / "castaway" / "specs" / "data"
DEFAULT_TABLES = ROOT / "crates" / "runtime" / "src" / "tables.rs"
BEGIN = "// BEGIN GENERATED TABLES"
END = "// END GENERATED TABLES"


def rows(path):
    out = []
    header = True
    for line in path.read_text().splitlines():
        if not line or line.startswith("#"):
            continue
        if header:
            header = False
            continue
        out.append(line.split("\t"))
    return out


def section_recipes(data):
    out = bytearray()
    for c in rows(data / "recipe-pool.tsv"):
        raw = bytes.fromhex(c[16])
        assert len(raw) == 17, c
        out += raw
    return bytes(out)


def section_transition(data):
    lists = rows(data / "option-lists.tsv")
    index = {c[0]: i + 1 for i, c in enumerate(lists)}
    out = bytearray()
    for c in rows(data / "transition-matrix.tsv"):
        out += struct.pack("<H", index.get(c[2], 0))
    assert len(out) == 36 * 2
    return bytes(out)


def section_option_lists(data):
    lists = rows(data / "option-lists.tsv")
    out = bytearray(struct.pack("<H", len(lists)))
    for c in lists:
        words = [int(w, 16) for w in c[2].split()]
        out += struct.pack("<H", len(words))
        for w in words:
            out += struct.pack("<H", w)
    return bytes(out)


def section_wipe_params(data):
    out = bytearray()
    for c in rows(data / "wipe-params.tsv"):
        out += bytes(int(x) for x in c[1:4])
    assert len(out) == 35 * 3
    return bytes(out)


def section_wipe_rows(data):
    tables = {}
    for c in rows(data / "wipe-row-tables.tsv"):
        wid = int(c[0])
        tables.setdefault(wid, []).append(
            (int(c[2]), int(c[3], 16), int(c[4]) != 0, int(c[5]), int(c[6]))
        )
    out = bytearray()
    for wid in range(35):
        entries = tables.get(wid, [])
        entries.sort(key=lambda e: e[0])
        assert [e[0] for e in entries] == list(range(len(entries))), wid
        out += struct.pack("<H", len(entries))
        for _, obj, mirror, dx, dy in entries:
            word = (obj & 0x7FFF) | (0x8000 if mirror else 0)
            out += struct.pack("<Hhh", word, dx, dy)
    return bytes(out)


def section_scene_wipe_ids(data):
    out = bytearray()
    for c in rows(data / "scene-wipe-ids.tsv"):
        out += bytes((int(c[1]), int(c[2])))
    assert len(out) == 12
    return bytes(out)


def section_ads_registry(data):
    entries = rows(data / "ads-registry.tsv")
    out = bytearray(struct.pack("<H", len(entries)))
    for c in entries:
        name = c[2].encode("ascii")
        assert len(name) <= 13
        out += struct.pack("<H", int(c[1], 16))
        out += name.ljust(13, b"\0")
    return bytes(out)


def section_holiday_rects(data):
    entries = []
    for c in rows(data / "holiday-anchor-rects.tsv"):
        entries.append(
            (
                int(c[0]),
                int(c[1]),
                int(c[2], 16),
                int(c[3], 16),
                int(c[4]),
                int(c[5]),
            )
        )
    entries.sort()
    assert [e[0] for e in entries] == [1, 2, 3, 4]
    out = bytearray()
    for _, sprite, dx, dy, w, h in entries:
        out += struct.pack("<5H", sprite, dx, dy, w, h)
    return bytes(out)


MOVIE_ROLES = {
    "ocean_random_0": 0,
    "ocean_random_1": 1,
    "ocean_random_2": 2,
    "night": 3,
    "intro_startup": 4,
}


def section_background_movies(data):
    entries = []
    for c in rows(data / "background-movies.tsv"):
        role = MOVIE_ROLES[c[0]]
        name = c[2].encode("ascii")
        entries.append((role, name))
    entries.sort()
    out = bytearray(bytes((len(entries),)))
    for role, name in entries:
        out += bytes((role, len(name))) + name
    return bytes(out)


def section_wave_frame_tracks(data):
    out = bytearray()
    for c in rows(data / "wave-frame-tracks.tsv"):
        frames = [int(x) for x in c[2].split(",")]
        assert len(frames) == 8
        out += bytes(v & 0xFF for v in frames)
    assert len(out) == 24
    return bytes(out)


def section_default_palette(data):
    colors = [None] * 16
    for c in rows(data / "default-palette.tsv"):
        colors[int(c[0])] = (int(c[1]), int(c[2]), int(c[3]))
    assert all(c is not None for c in colors)
    out = bytearray()
    for r, g, b in colors:
        out += bytes((r, g, b))
    return bytes(out)


def section_gray_ramp(data):
    values = [None] * 64
    for c in rows(data / "gray-ramp.tsv"):
        values[int(c[0])] = int(c[1])
    assert all(v is not None for v in values)
    return bytes(values)


SECTIONS = [
    (b"ADSR", section_ads_registry),
    (b"BMOV", section_background_movies),
    (b"DPAL", section_default_palette),
    (b"GRAM", section_gray_ramp),
    (b"HOLR", section_holiday_rects),
    (b"OPTL", section_option_lists),
    (b"RECP", section_recipes),
    (b"SWID", section_scene_wipe_ids),
    (b"TRAN", section_transition),
    (b"WFRM", section_wave_frame_tracks),
    (b"WPAR", section_wipe_params),
    (b"WROW", section_wipe_rows),
]


def build_blob(data):
    sections = sorted((tag, fn(data)) for tag, fn in SECTIONS)
    out = bytearray(b"ATBL")
    out += struct.pack("<HH", 1, len(sections))
    for tag, payload in sections:
        out += tag
        out += struct.pack("<I", len(payload))
        out += payload
    return bytes(out)


def format_blob(blob):
    lines = [BEGIN, "const DEFAULT_TABLE_BLOB: &[u8] = &["]
    for i in range(0, len(blob), 16):
        chunk = blob[i:i + 16]
        lines.append("    " + ", ".join(f"0x{b:02x}" for b in chunk) + ",")
    lines.append("];")
    lines.append(END)
    return "\n".join(lines)


def main():
    parser = argparse.ArgumentParser()
    parser.add_argument("--data", type=Path, default=DEFAULT_DATA)
    parser.add_argument("--tables", type=Path, default=DEFAULT_TABLES)
    parser.add_argument("--check", action="store_true")
    args = parser.parse_args()
    block = format_blob(build_blob(args.data))
    text = args.tables.read_text()
    start = text.index(BEGIN)
    end = text.index(END, start) + len(END)
    updated = text[:start] + block + text[end:]
    if args.check:
        if updated != text:
            print("tables.rs is out of date", file=sys.stderr)
            return 1
        return 0
    args.tables.write_text(updated)
    return 0


if __name__ == "__main__":
    sys.exit(main())

#!/usr/bin/env python3
"""Regenerate web/board.js, the tube board drawn on the settings page, from the KiCad
design in the repository root (nixiesp.kicad_pcb). Plain Python: no KiCad needed.

The clock is seen from the board's B side, where the tubes and chips sit, so x is
mirrored from KiCad's top view and B.Cu is the copper in front. Coordinates are in
millimetres from the tube board's top-left corner as seen from the front.
`--check` fails if the committed file is stale (run by `make check`).
"""
import argparse, json, math, re, sys
from pathlib import Path

ROOT = Path(__file__).resolve().parent.parent
PCB = ROOT.parent.parent / "nixiesp.kicad_pcb"
OUTPUT = ROOT / "web/board.js"


def parse(text):
    tokens = re.findall(r'\(|\)|"(?:[^"\\]|\\.)*"|[^\s()]+', text)
    stack = [[]]
    for t in tokens:
        if t == "(":
            stack.append([])
        elif t == ")":
            node = stack.pop()
            stack[-1].append(node)
        else:
            stack[-1].append(t[1:-1] if t.startswith('"') else t)
    return stack[0][0]


def find(node, key):
    return [c for c in node if isinstance(c, list) and c and c[0] == key]


def one(node, key):
    found = find(node, key)
    return found[0] if found else None


def xy(node):
    return float(node[1]), float(node[2])


def build(pcb):
    # The tube board is the outline rectangle that contains the tubes.
    edges = [(*xy(one(l, "start")), *xy(one(l, "end"))) for l in find(pcb, "gr_line") if one(l, "layer")[1] == "Edge.Cuts"]
    modules = []
    for m in find(pcb, "module"):
        ref = next(c[2] for c in find(m, "fp_text") if c[1] == "reference")
        at = one(m, "at")
        x, y = xy(at)
        rotation = float(at[3]) if len(at) > 3 else 0.0
        pads = []
        for p in find(m, "pad"):
            pa = one(p, "at")
            px, py = xy(pa)
            # KiCad: angles are counter-clockwise on a y-down board.
            r = math.radians(rotation)
            gx = x + px * math.cos(r) + py * math.sin(r)
            gy = y - px * math.sin(r) + py * math.cos(r)
            size = one(p, "size")
            drill = one(p, "drill")
            pads.append((gx, gy, p[3], float(size[1]), float(size[2]), float(drill[1]) if drill and len(drill) > 1 and drill[1] != "oval" else 0.0,
                         (float(pa[3]) if len(pa) > 3 else 0.0)))
        modules.append(dict(ref=ref, kind=m[1].split(":")[-1], x=x, y=y, rotation=rotation, pads=pads))
    tubes = [m for m in modules if m["kind"] == "russian-nixies-IN-12"]
    ys = sorted({e[1] for e in edges} | {e[3] for e in edges})
    top = max(y for y in ys if y <= min(t["y"] for t in tubes))
    bottom = min(y for y in ys if y > max(t["y"] for t in tubes))
    xs = [e[0] for e in edges] + [e[2] for e in edges]
    left, right = min(xs), max(xs)
    inside = lambda x, y: left <= x <= right and top <= y <= bottom
    view = lambda x, y: (round(right - x, 2), round(y - top, 2))
    tracks = {"front": [], "back": []}
    for s in find(pcb, "segment"):
        x1, y1 = xy(one(s, "start"))
        x2, y2 = xy(one(s, "end"))
        if not (inside(x1, y1) and inside(x2, y2)):
            continue
        side = "front" if one(s, "layer")[1] == "B.Cu" else "back"
        tracks[side].append([*view(x1, y1), *view(x2, y2), float(one(s, "width")[1])])
    parts = {}
    pads = []
    for m in modules:
        if not inside(m["x"], m["y"]):
            continue
        kind = {"russian-nixies-IN-12": "tubes", "russian-nixies-IN-6": "colons", "DIP-16_W7.62mm": "chips",
                "TO-92_Inline_Wide": "transistors"}.get(m["kind"])
        if m["kind"].startswith("R_Axial"):
            kind = "resistors"
        elif m["kind"].startswith("Pin_Header_Angled"):
            kind = "headers"
        if kind:
            if kind in ("tubes", "colons"):
                # The footprint origin is the centre of the tube's pin circle.
                parts.setdefault(kind, []).append([*view(m["x"], m["y"]), m["ref"]])
            else:
                # Centre of the part's pads, and whether its pins run top to bottom.
                xs = [p[0] for p in m["pads"]]
                ys = [p[1] for p in m["pads"]]
                centre = view((min(xs) + max(xs)) / 2, (min(ys) + max(ys)) / 2)
                vertical = max(ys) - min(ys) > max(xs) - min(xs)
                parts.setdefault(kind, []).append([*centre, m["ref"], vertical])
        for p in m["pads"]:
            if inside(p[0], p[1]):
                w, h = (p[4], p[3]) if (m["rotation"] + p[6]) % 180 else (p[3], p[4])
                pads.append([*view(p[0], p[1]), p[2][0], round(w, 2), round(h, 2), round(p[5], 2)])
    # Upright socket strips on the driver board below, taking the headers' bent pins:
    # their centre across the front and their pin count.
    for m in modules:
        if m["kind"].startswith("Socket_Strip_Straight_1x") and m["y"] > bottom:
            xs = [p[0] for p in m["pads"]]
            parts.setdefault("sockets", []).append([round(right - (min(xs) + max(xs)) / 2, 2), len(m["pads"])])
    for kind in parts:
        parts[kind].sort(key=lambda p: (p[0], p[1]))
    return dict(width=round(right - left, 2), height=round(bottom - top, 2), tracks=tracks, pads=pads, parts=parts)


def render(board):
    body = json.dumps(board, separators=(",", ":"), ensure_ascii=False)
    return ("'use strict';\n// Generated by tools/board.py from nixiesp.kicad_pcb; do not edit.\n"
            f"window.BOARD = {body};\n")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    parser.add_argument("--check", action="store_true", help="fail if web/board.js is out of date")
    args = parser.parse_args()
    board = build(parse(PCB.read_text()))
    text = render(board)
    if args.check:
        if not OUTPUT.exists() or OUTPUT.read_text() != text:
            sys.exit("web/board.js is out of date: run tools/board.py")
        return
    OUTPUT.write_text(text)
    print(f"{len(board['tracks']['front'])} front and {len(board['tracks']['back'])} back tracks, "
          f"{len(board['pads'])} pads -> {OUTPUT.relative_to(ROOT)}")


if __name__ == "__main__":
    main()

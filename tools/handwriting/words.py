"""Writes the first-run flow's hand-written words for the UI page.

Each word is set in a script font and kept twice: its outline, which the page fills,
and the pen's path through it, which the page draws to uncover the outline as if the
word were being written. The pen's path is each letter's skeleton, one letter after
the other, walked from its left end, closing loops first and turning the least at
each crossing; dots come last in their letter.

    python tools/handwriting/words.py <font.woff or .ttf> > crates/app/ui/src/settings/handwriting.ts

The font is Sacramento (SIL Open Font License 1.1), from the @fontsource/sacramento
npm package. Needs fontTools, Pillow, NumPy, SciPy and scikit-image.
"""

import io
import math
import sys

import numpy as np
from scipy import ndimage
from fontTools.pens.boundsPen import BoundsPen
from fontTools.pens.svgPathPen import SVGPathPen
from fontTools.pens.transformPen import TransformPen
from fontTools.ttLib import TTFont
from PIL import Image, ImageDraw, ImageFont
from skimage.morphology import skeletonize

# The words, in the order the flow shows them; the last one says goodbye.
WORDS = ["welcome", "passwords", "import", "look", "startup", "privacy", "enjoy"]
# Pixels per em while finding the skeleton: strokes are about 14 px wide there.
EM_PX = 400
# Branches of the skeleton shorter than this (px) are the outline's corners, not strokes.
SPUR_PX = 10
# Strokes shorter than this (px) are dropped unless they stand alone; the page shows the
# whole word at the end.
MIN_STROKE_PX = 6
# A stroke starting farther than this (font units) from where the last one ended needs
# the pen lifted and moved.
LIFT_UNITS = 120
# The pen's width in font units, as the page draws it (.onboarding-pen).
PEN_UNITS = 150
# Skeleton pieces with fewer pixels than this, standing alone, are dots.
DOT_PX = 150
# How far right of the leftmost ink (px) a free end may be and still start the stroke.
START_SLACK_PX = 60
# How far (px) a branch is followed to see whether it closes a loop.
LOOP_PX = 260


# Room around the ink for the stroke the page thickens it with, in font units.
INK_MARGIN = 30


def fmt(v):
    """Whole font units: at 2048 to the em, finer is invisible on any screen."""
    return str(round(v))


def outline(font, word):
    """The word's outline as SVG path data (y down), its advance and its ink's bounds."""
    glyphs, cmap, hmtx = font.getGlyphSet(), font.getBestCmap(), font["hmtx"]
    pen = SVGPathPen(glyphs, fmt)
    bounds = BoundsPen(glyphs)
    x = 0
    for ch in word:
        name = cmap[ord(ch)]
        glyphs[name].draw(TransformPen(pen, (1, 0, 0, -1, x, 0)))
        glyphs[name].draw(TransformPen(bounds, (1, 0, 0, -1, x, 0)))
        x += hmtx[name][0]
    return pen.getCommands(), x, bounds.bounds


def bitmaps(ttf, font, word, upm, advance):
    """The word's ink, and each letter's ink on its own at its place in the word."""
    face = ImageFont.truetype(io.BytesIO(ttf), EM_PX)
    cmap, hmtx = font.getBestCmap(), font["hmtx"]
    scale = EM_PX / upm
    pad = int(EM_PX * 0.2)
    width = int(advance * scale) + 2 * pad
    height = int(EM_PX * 1.7) + 2 * pad
    baseline = pad + int(EM_PX * 1.1)
    letters, x = [], 0
    for ch in word:
        image = Image.new("L", (width, height), 0)
        ImageDraw.Draw(image).text((pad + x * scale, baseline), ch, font=face, fill=255, anchor="ls")
        letters.append(np.array(image) > 127)
        x += hmtx[cmap[ord(ch)]][0]
    return np.logical_or.reduce(letters), letters, pad, baseline, scale


def neighbours(p, pixels):
    y, x = p
    for dy in (-1, 0, 1):
        for dx in (-1, 0, 1):
            q = (y + dy, x + dx)
            if q != p and q in pixels:
                yield q


def prune(pixels):
    """Removes short dead-end branches, which skeletons grow at the outline's corners."""
    for _ in range(3):
        ends = [p for p in pixels if sum(1 for _ in neighbours(p, pixels)) == 1]
        for end in ends:
            branch, p = [end], end
            while True:
                nxt = [q for q in neighbours(p, pixels) if q not in branch]
                if len(nxt) != 1 or len(branch) > SPUR_PX:
                    break
                p = nxt[0]
                if sum(1 for _ in neighbours(p, pixels)) > 2:
                    break
                branch.append(p)
            if len(branch) <= SPUR_PX and len(pixels) > len(branch) * 4:
                pixels.difference_update(branch[:-1] if len(branch) > 1 else branch)
    return pixels


def turn_from(stroke, p, q):
    """How sharply going from p to q turns away from the stroke's recent heading."""
    back = stroke[max(0, len(stroke) - 6)]
    heading = math.atan2(p[0] - back[0], p[1] - back[1])
    a = math.atan2(q[0] - p[0], q[1] - p[1]) - heading
    return abs((a + math.pi) % (2 * math.pi) - math.pi)


def walk(pixels):
    """The skeleton as strokes, in the order a hand writes them.

    A stroke starts at the leftmost free end and goes on turning the least, except at a
    crossing where one branch comes back round to it: that is a letter's loop (e, l, o),
    which a hand closes before it moves on. Pieces left over, such as dots and the bars
    of t, come after, each from its own left end.
    """
    used = set()

    def free(p):
        return [q for q in neighbours(p, pixels) if frozenset((p, q)) not in used]

    def comes_back(stroke, p, q):
        """Whether following q, turning the least, returns near p: a loop."""
        trail, seen, cur = stroke + [p, q], {frozenset((p, q))}, q
        for step in range(LOOP_PX):
            options = [r for r in neighbours(cur, pixels)
                       if frozenset((cur, r)) not in used and frozenset((cur, r)) not in seen]
            if not options:
                return False
            r = min(options, key=lambda r: turn_from(trail, cur, r))
            seen.add(frozenset((cur, r)))
            trail.append(r)
            cur = r
            if step > 8 and max(abs(cur[0] - p[0]), abs(cur[1] - p[1])) <= 2:
                return True
        return False

    # Pieces of a few pixels standing alone (dots) wait until the rest is written.
    small, seen = set(), set()
    for p in pixels:
        if p in seen:
            continue
        piece, todo = {p}, [p]
        while todo:
            for q in neighbours(todo.pop(), pixels):
                if q not in piece:
                    piece.add(q)
                    todo.append(q)
        seen |= piece
        if len(piece) < DOT_PX:
            small |= piece

    strokes, done = [], set()
    while True:
        open_ = [p for p in pixels if free(p)]
        open_ = [p for p in open_ if p not in small] or open_
        if not open_:
            return strokes
        # The leftmost ink, or a free end close to it: a letter that begins in a loop
        # (e) has no end of its own, and starting at the next end along (j) would be
        # writing out of order.
        leftmost = min(open_, key=lambda p: (p[1], p[0]))
        ends = [p for p in open_ if len(free(p)) == 1 and p[1] - leftmost[1] <= START_SLACK_PX]
        start = min(ends, key=lambda p: (p[1], p[0])) if ends else leftmost
        stroke, p = [start], start
        while True:
            options = free(p)
            if not options:
                break
            if len(stroke) >= 2:
                if len(options) > 1:
                    loops = [q for q in options if comes_back(stroke, p, q)]
                    if loops:
                        options = loops
                q = min(options, key=lambda q: turn_from(stroke, p, q))
            else:
                q = min(options, key=lambda q: (q[1], q[0]))
            used.add(frozenset((p, q)))
            stroke.append(q)
            p = q
        if len(stroke) >= MIN_STROKE_PX or not any(
            q in done for p in stroke for q in neighbours(p, pixels)
        ):
            # Short pieces are kept only when they stand alone: the dot of an i.
            strokes.append(stroke)
        done.update(stroke)


def simplify(points, epsilon=1.2):
    """Ramer-Douglas-Peucker on (x, y) points."""
    if len(points) < 3:
        return points
    (x1, y1), (x2, y2) = points[0], points[-1]
    length = math.hypot(x2 - x1, y2 - y1) or 1e-9
    far, index = 0.0, 0
    for i, (x, y) in enumerate(points[1:-1], 1):
        d = abs((y2 - y1) * x - (x2 - x1) * y + x2 * y1 - y2 * x1) / length
        if d > far:
            far, index = d, i
    if far <= epsilon:
        return [points[0], points[-1]]
    return simplify(points[: index + 1], epsilon)[:-1] + simplify(points[index:], epsilon)


def main():
    # The generated file is committed with LF line ends on every system.
    sys.stdout.reconfigure(newline="\n")
    source = TTFont(sys.argv[1])
    source.flavor = None
    buffer = io.BytesIO()
    source.save(buffer)
    ttf = buffer.getvalue()
    font = TTFont(io.BytesIO(ttf))
    upm = font["head"].unitsPerEm

    print("// Generated by tools/handwriting/words.py from Sacramento (Brian J. Bonislawsky,")
    print("// SIL Open Font License 1.1, licenses/Sacramento-OFL-1.1.txt). Do not edit by hand.")
    print("")
    print("/** A word written by hand: its outline, and the pen's strokes through it, in order. */")
    print("export interface Handwriting {")
    print("  viewBox: string;")
    print("  outline: string;")
    print("  /** `lift`: the pen leaves the paper before this stroke, away from where the last ended. */")
    print("  strokes: { d: string; length: number; lift?: boolean }[];")
    print("}")
    print("")
    # Every word shares one top, so the page can size them all alike from their heights;
    # each keeps its own bottom, below the baseline only where a letter descends.
    shapes = {word: outline(font, word) for word in WORDS}
    top = min(b[1] for _, _, b in shapes.values()) - INK_MARGIN
    print("export const HANDWRITING: Record<string, Handwriting> = {")
    for word in WORDS:
        path, advance, (left, _, right, low) = shapes[word]
        bottom = max(low, 0) + INK_MARGIN
        ink, letters, pad, baseline, scale = bitmaps(ttf, font, word, upm, advance)
        # Letter by letter: each one is written whole, its loops, dot and bar too,
        # before the pen goes on to the next.
        walked = []
        for letter in letters:
            pixels = prune({(int(y), int(x)) for y, x in zip(*np.nonzero(skeletonize(letter)))})
            labels, _ = ndimage.label(letter, structure=np.ones((3, 3)))
            walked += [(stroke, labels) for stroke in walk(pixels)]
        strokes = []
        for stroke, labels in walked:
            points = [((x - pad) / scale, (y - baseline) / scale) for y, x in stroke]
            points = simplify(points, 1.2 / scale)
            d = "M" + " L".join(f"{fmt(x)} {fmt(y)}" for x, y in points)
            length = sum(math.dist(a, b) for a, b in zip(points, points[1:]))
            cy, cx = stroke[len(stroke) // 2]
            blob = labels == labels[cy, cx]
            if blob.sum() < (PEN_UNITS * scale) ** 2 * 3:
                # A dot: a small ring the pen goes round, as wide as the dot's ink.
                radius = max(math.sqrt(blob.sum() / math.pi) / scale - PEN_UNITS / 2 + 10, 1)
                cy, cx = ndimage.center_of_mass(blob)
                x, y = (cx - pad) / scale, (cy - baseline) / scale
                ring = [(x + radius * math.cos(t / 8 * math.tau), y + radius * math.sin(t / 8 * math.tau)) for t in range(9)]
                d = "M" + " L".join(f"{fmt(px)} {fmt(py)}" for px, py in ring)
                length = math.tau * radius
            strokes.append((d, length))
        # How much ink the pen misses: the page shows it only once the last stroke ends.
        cover = Image.new("L", (ink.shape[1], ink.shape[0]), 0)
        draw = ImageDraw.Draw(cover)
        for d, _ in strokes:
            pts = [tuple(map(float, p.split())) for p in d[1:].split(" L")]
            pts = [(x * scale + pad, y * scale + baseline) for x, y in pts]
            w = max(1, round(PEN_UNITS * scale))
            draw.line(pts, fill=255, width=w, joint="curve")
            for x, y in pts:
                draw.ellipse((x - w / 2, y - w / 2, x + w / 2, y + w / 2), fill=255)
        missed = int((ink & ~(np.array(cover) > 127)).sum())
        print(f"{word}: {len(strokes)} strokes, {missed} of {int(ink.sum())} ink px missed", file=sys.stderr)
        x0 = round(left) - INK_MARGIN
        print(f"  {word}: {{")
        print(f'    viewBox: "{x0} {round(top)} {round(right) + INK_MARGIN - x0} {round(bottom - top)}",')
        print(f'    outline: "{path}",')
        print("    strokes: [")
        end = None
        for d, length in strokes:
            pts = [tuple(map(float, p.split())) for p in d[1:].split(" L")]
            lift = end is not None and math.dist(end, pts[0]) > LIFT_UNITS
            end = pts[-1]
            extra = ", lift: true" if lift else ""
            print(f'      {{ d: "{d}", length: {round(length)}{extra} }},')
        print("    ],")
        print("  },")
    print("};")


if __name__ == "__main__":
    main()

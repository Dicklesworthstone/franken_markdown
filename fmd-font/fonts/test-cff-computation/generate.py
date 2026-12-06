#!/usr/bin/env python3
"""Original CFF computation fixtures, independently checked by FreeType.

The companion contains only literal drawing operands. Pillow's installed
FreeType executes both complete fonts and compares glyph advances, bounds and
pixels at several scales before either artifact is written. No first-party
Rust decoder or arithmetic evaluator participates in that comparison.
"""

from io import BytesIO
from pathlib import Path
import hashlib
import struct

HERE = Path(__file__).resolve().parent

# Each source expression has one independently specified result. Its value
# becomes the left edge of a 10-by-20 rectangle. An explicit width remains
# below expressions except roll: older FreeType versions roll the bottom N
# operands instead of the top N (upstream fix 1ec3406). These roll fixtures
# compute before pushing the width. Rust unit tests separately cover roll
# with a pending width beneath the selected top-of-stack operands.
CASES = [
    ("-90 abs", 90),
    ("40 60 add", 100),
    ("150 25 sub", 125),
    ("7 4 div", 1.75),
    ("-85 neg", 85),
    ("25 4 mul", 100),
    ("81 sqrt", 9),
    ("-2 4 and", 1),
    ("0 -5 or", 1),
    ("0 not", 1),
    ("3 3 eq", 1),
    ("70 150 3 4 ifelse", 70),
    ("70 150 4 3 ifelse", 150),
    ("70 150 3 3 ifelse", 70),
    ("75 990 drop", 75),
    ("45 dup add", 90),
    ("100 20 exch sub", -80),
    ("30 80 1 index add add", 140),
    ("45 -1 index add", 90),
    ("10 20 30 3 1 roll sub sub", 40),
    ("10 20 30 3 -1 roll sub sub", 0),
    ("30 0 8 roll", 30),
    ("95 31 put 31 get", 95),
    ("60 0 put 40 -107 callsubr", 200),
]

ESCAPED = {
    "and": 3, "or": 4, "not": 5, "abs": 9, "add": 10,
    "sub": 11, "div": 12, "neg": 14, "eq": 15, "drop": 18,
    "put": 20, "get": 21, "ifelse": 22, "mul": 24, "sqrt": 26,
    "dup": 27, "exch": 28, "index": 29, "roll": 30,
}
SINGLE = {"rmoveto": 21, "rlineto": 5, "endchar": 14,
          "callsubr": 10, "callgsubr": 29, "return": 11}


def cs(source):
    out = bytearray()
    for token in source.split():
        if token in ESCAPED:
            out.extend([12, ESCAPED[token]])
        elif token in SINGLE:
            out.append(SINGLE[token])
        else:
            value = float(token)
            if value.is_integer():
                out.extend(b"\x1c" + struct.pack(">h", int(value)))
            else:
                fixed = int(value * 65536)
                assert fixed / 65536 == value
                out.extend(b"\xff" + struct.pack(">i", fixed))
    return bytes(out)


def integer(value):
    return b"\x1d" + struct.pack(">i", value)


def index(objects):
    if not objects:
        return b"\0\0"
    offsets = [1]
    for obj in objects:
        offsets.append(offsets[-1] + len(obj))
    return (struct.pack(">H", len(objects)) + b"\4" +
            b"".join(struct.pack(">I", n) for n in offsets) + b"".join(objects))


def make_cff(computed):
    names = index([b"FmdComputationFixture"])
    strings = index([f"test{i}".encode("ascii") for i in range(len(CASES))])
    global_subrs = index([cs("2 mul 31 put 31 get return")] if computed else [])
    local_subrs = index([cs("0 get add -107 callgsubr return")] if computed else [])
    programs = [cs("endchar")]
    for expression, expected in CASES:
        value = expression if computed else str(expected)
        prefix = f"{value} 500 exch" if computed and "roll" in expression else f"500 {value}"
        programs.append(cs(f"{prefix} 50 rmoveto 10 0 0 20 -10 0 rlineto endchar"))
    chars = index(programs)
    charset = b"\0" + b"".join(struct.pack(">H", 391 + i) for i in range(len(CASES)))
    private = integer(600) + b"\x14" + integer(100) + b"\x15" + integer(18) + b"\x13"

    def top(charset_at, chars_at, private_at):
        return index([
            b"".join(integer(n) for n in [-100, 0, 300, 100]) + b"\5" +
            integer(charset_at) + b"\x0f" + integer(chars_at) + b"\x11" +
            integer(len(private)) + integer(private_at) + b"\x12"
        ])

    charset_at = 4 + len(names) + len(top(0, 0, 0)) + len(strings) + len(global_subrs)
    chars_at = charset_at + len(charset)
    private_at = chars_at + len(chars)
    return (b"\1\0\4\4" + names + top(charset_at, chars_at, private_at) +
            strings + global_subrs + charset + chars + private + local_subrs)


def checksum(data):
    padded = data + b"\0" * (-len(data) % 4)
    return sum(struct.unpack(">" + "I" * (len(padded) // 4), padded)) & 0xffffffff


def make_font(computed):
    count = len(CASES) + 1
    head = bytearray(54)
    struct.pack_into(">IIIIHH", head, 0, 0x10000, 0x10000, 0, 0x5f0f3cf5, 0, 1000)
    struct.pack_into(">QQhhhhHHhhh", head, 20, 2082844800, 2082844800,
                     -100, 0, 300, 100, 0, 8, 2, 0, 0)
    hhea = bytearray(36)
    struct.pack_into(">IhhhHhhh", hhea, 0, 0x10000, 800, -200, 0, 600, -100, 0, 300)
    struct.pack_into(">h", hhea, 18, 1)
    struct.pack_into(">H", hhea, 34, count)
    cmap = struct.pack(">HHHHIHHIIIIII", 0, 1, 3, 10, 12,
                       12, 0, 28, 0, 1, 65, 64 + len(CASES), 1)
    name = "FmdComputationFixture".encode("utf-16be")
    name = struct.pack(">HHHHHHHHH", 0, 1, 18, 3, 1, 0x409, 6, len(name), 0) + name
    tables = {
        b"CFF ": make_cff(computed), b"cmap": cmap, b"head": bytes(head),
        b"hhea": bytes(hhea), b"hmtx": struct.pack(">Hh", 600, 0) * count,
        b"maxp": struct.pack(">IH", 0x5000, count), b"name": name,
        b"post": struct.pack(">I", 0x30000) + bytes(28),
    }
    n = len(tables)
    power = 1 << (n.bit_length() - 1)
    out = bytearray(b"OTTO" + struct.pack(">HHHH", n, power * 16,
                                          power.bit_length() - 1, (n - power) * 16))
    out.extend(bytes(n * 16))
    for i, (tag, payload) in enumerate(sorted(tables.items())):
        out.extend(bytes(-len(out) % 4))
        start = len(out)
        struct.pack_into(">4sIII", out, 12 + i * 16, tag, checksum(payload), start, len(payload))
        out.extend(payload)
        if tag == b"head":
            head_at = start
    out.extend(bytes(-len(out) % 4))
    struct.pack_into(">I", out, head_at + 8, (0xb1b0afba - checksum(bytes(out))) & 0xffffffff)
    return bytes(out)


def verify_with_freetype(computed, literal):
    from PIL import ImageFont, features

    checked = 0
    for size in [64, 257, 1000, 4000]:
        left = ImageFont.truetype(BytesIO(computed), size, layout_engine=ImageFont.Layout.BASIC)
        right = ImageFont.truetype(BytesIO(literal), size, layout_engine=ImageFont.Layout.BASIC)
        for i, (expression, _) in enumerate(CASES):
            text = chr(65 + i)
            context = (text, expression, size)
            assert left.getbbox(text) == right.getbbox(text), context
            assert left.getlength(text) == right.getlength(text), context
            left_mask, right_mask = left.getmask(text), right.getmask(text)
            assert left_mask.size == right_mask.size, context
            assert bytes(left_mask) == bytes(right_mask), context
            checked += 1
    print(f"FreeType {features.version_module('freetype2')}: {checked} glyph/size pairs match")


if __name__ == "__main__":
    computed, literal = make_font(True), make_font(False)
    verify_with_freetype(computed, literal)
    for name, data in [("FmdComputed.otf", computed), ("FmdLiteral.otf", literal)]:
        (HERE / name).write_bytes(data)
        print(name, len(data), hashlib.sha256(data).hexdigest())

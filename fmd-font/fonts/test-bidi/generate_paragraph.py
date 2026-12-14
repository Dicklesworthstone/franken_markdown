"""Independent wrapped-paragraph vectors. Requires system FriBidi for generation.

Run from any directory. This does not change the font or single-line oracles.
Paragraph resolution precedes line selection, unlike fribidi_log2vis on each
substring. Reorder flags are zero because these vectors have no combining marks.
"""
import ctypes as C
from pathlib import Path

fb = C.CDLL("libfribidi.so.0")
U32 = C.POINTER(C.c_uint32)
U8 = C.POINTER(C.c_uint8)
signatures = {
    "fribidi_get_bidi_type": (C.c_uint32, [C.c_uint32]),
    "fribidi_get_bidi_types": (None, [U32, C.c_int, U32]),
    "fribidi_get_bracket_types": (None, [U32, C.c_int, U32, U32]),
    "fribidi_get_par_embedding_levels_ex": (C.c_uint8, [U32, U32, C.c_int, U32, U8]),
    "fribidi_reorder_line": (C.c_uint8, [C.c_uint32, U32, C.c_int, C.c_int,
                                       C.c_uint32, U8, U32, C.POINTER(C.c_int)]),
}
for name, (result, args) in signatures.items():
    fn = getattr(fb, name)
    fn.restype, fn.argtypes = result, args

version = C.c_char_p.in_dll(fb, "fribidi_version_info").value.decode().splitlines()[0]
rows = [f"# {version}; paragraph resolution, then reorder_line(flags=0)",
        "# base, text, scalar start/end, paragraph levels, line levels, visual-to-logical scalars"]
texts = [
    "a ب 12,34 b", "ب 12 34 a", "ب a   b ب", "a ب   ب b",
    "a (ب 12) ب", "ب (a 12) a", "a [ب (a) ب] b", "ب [a (ب) a] ب",
    "ب ١٢.٣ a", "a ١٢ b ٣٤", "ب $12% ab ", "a+12 ب-34 a",
    "  a ب  ", "  ب a  ", "a(ب]a", "ب(a]ب", "a <> ب", "ب <> a",
]
for text in texts:
    n = len(text)
    source = (C.c_uint32 * n)(*map(ord, text))
    types, brackets = (C.c_uint32 * n)(), (C.c_uint32 * n)()
    fb.fribidi_get_bidi_types(source, n, types)
    fb.fribidi_get_bracket_types(source, n, types, brackets)
    for base, scalar in [("ltr", "a"), ("rtl", "ب")]:
        direction = C.c_uint32(fb.fribidi_get_bidi_type(ord(scalar)))
        paragraph = (C.c_uint8 * n)()
        assert fb.fribidi_get_par_embedding_levels_ex(types, brackets, n,
                                                      C.byref(direction), paragraph)
        for split in range(1, n):
            for start, end in [(0, split), (split, n)]:
                levels = (C.c_uint8 * n)(*paragraph)
                order = (C.c_int * n)(*range(n))
                assert fb.fribidi_reorder_line(0, types, end - start, start,
                                               direction.value, levels, None, order)
                rows.append("\t".join([base, text, str(start), str(end),
                    "".join(map(str, paragraph)), "".join(map(str, levels[start:end])),
                    ",".join(map(str, order[start:end]))]))
Path(__file__).with_name("paragraph-reference.tsv").write_text("\n".join(rows) + "\n")
print(f"Wrote {len(rows) - 2} independent wrapped-line cases using {version}.")

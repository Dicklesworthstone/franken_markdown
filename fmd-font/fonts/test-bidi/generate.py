"""Original OFL fixture plus independent FriBidi/HarfBuzz references.

Requires FontTools and system libfribidi/libharfbuzz, only when regenerating.
Never changes the existing test-shaping face or its saved references.
"""
import ctypes as C
from pathlib import Path
from fontTools.ttLib import TTFont
from fontTools.pens.ttGlyphPen import TTGlyphPen
from fontTools.feaLib.builder import addOpenTypeFeaturesFromString

HERE = Path(__file__).resolve().parent
SOURCE = HERE.parent / "test-shaping"
font = TTFont(SOURCE / "FmdShaping.ttf", recalcTimestamp=False)
order = font.getGlyphOrder()
cmap = font.getBestCmap().copy()
characters = "()[]{}<>0123456789.,/:+-$%#!&٠١٢٣٤٥٦٧٨٩"
for char in characters:
    cp, name = ord(char), f"uni{ord(char):04X}"
    pen = TTGlyphPen(None)
    # Asymmetric original outlines and unequal advances expose wrong mirroring.
    width = 280 + cp % 7 * 20
    if char in "([{<":
        points = [(width - 30, 0), (20, 240), (width - 30, 500),
                  (width - 70, 500), (60, 240), (width - 70, 0)]
    elif char in ")]}>":
        points = [(30, 0), (width - 20, 240), (30, 500),
                  (70, 500), (width - 60, 240), (70, 0)]
    else:
        points = [(20, 0), (width - 20, 0), (width - 40, 350 + cp % 5 * 25)]
    pen.moveTo(points[0])
    for point in points[1:]:
        pen.lineTo(point)
    pen.closePath()
    font["glyf"].glyphs[name] = pen.glyph()
    font["hmtx"].metrics[name] = (width, 20)
    order.append(name)
    cmap[cp] = name
font.setGlyphOrder(order)
for table in font["cmap"].tables:
    if table.isUnicode():
        table.cmap.update(cmap)
features = (SOURCE / "features.fea").read_text().replace(
    "pos beh.init beh.fina -40;",
    "pos beh.init beh.fina -40; pos uni0661 uni0662 -35; "
    "pos uni0662 uni002E -15; pos uni002E uni0663 -20;")
addOpenTypeFeaturesFromString(font, features)
for record in font["name"].names:
    if record.nameID in (1, 3, 4, 6):
        record.string = "FmdBidiFixture".encode(record.getEncoding())
font["head"].created = font["head"].modified = 0
font.save(HERE / "FmdBidi.ttf")

fribidi = C.CDLL("libfribidi.so.0")
fribidi.fribidi_get_bidi_type.argtypes = [C.c_uint32]
fribidi.fribidi_get_bidi_type.restype = C.c_uint32
fribidi.fribidi_log2vis.argtypes = [C.POINTER(C.c_uint32), C.c_int,
    C.POINTER(C.c_uint32), C.POINTER(C.c_uint32), C.POINTER(C.c_int),
    C.POINTER(C.c_int), C.POINTER(C.c_uint8)]
fribidi.fribidi_log2vis.restype = C.c_uint8
version = C.c_char_p.in_dll(fribidi, "fribidi_version_info").value.decode().splitlines()[0]
lines = [f"# {version}; base, text, resolved levels, visual-to-logical scalar order"]
texts = [
    "a(ب)b", "ب(a)ب", "a(ب)ب", "ب(a)a", "ب(ب)a", "a(a)ب", "ب(aب)ب",
    "(a)", "(ب)", "()ب", "a([])ب", "ب(a[b]!)a", "ب(a[ب]!)a",
    "a[ب(aa)]ب", "ب[ a{ب} ]a", "a (ب [a] ب) b", "ب(١٢)a", "a(١٢)ب",
    "a١٢b", "١٢a٣٤", "ب١٢.٣٤a", "a١,٢b", "a(12)ب", "ب(12)a",
    "ب<ab>ب", "a<ب>b", "ب ١+٢ a", "a ١/٢ b", "ب 12+34 a",
    "a(ب]a", "ب(a]ب", "a([ب)a]b", "ب([a)ب]a", "a)ب(b", "ب]a[ب",
    "[a][ب]١", "a (ب) ", " ب(aa) ", "ب {١٢.٣٤} a",
]
for text in texts:
    length = len(text)
    source = (C.c_uint32 * length)(*map(ord, text))
    for base, char in [("ltr", "a"), ("rtl", "א")]:
        direction = C.c_uint32(fribidi.fribidi_get_bidi_type(ord(char)))
        levels, visual = (C.c_uint8 * length)(), (C.c_int * length)()
        assert fribidi.fribidi_log2vis(source, length, C.byref(direction),
                                     None, None, visual, levels)
        lines.append("\t".join([base, text, "".join(map(str, levels)),
                                ",".join(map(str, visual))]))
(HERE / "fribidi-reference.tsv").write_text("\n".join(lines) + "\n")

class Info(C.Structure):
    _fields_ = [(name, C.c_uint32) for name in ("glyph", "mask", "cluster", "v1", "v2")]

class Position(C.Structure):
    _fields_ = [(name, C.c_int32) for name in ("xa", "ya", "xo", "yo")] + [("v", C.c_uint32)]

hb = C.CDLL("libharfbuzz.so.0")
signatures = {
    "hb_version_string": (C.c_char_p, []),
    "hb_blob_create": (C.c_void_p, [C.c_char_p, C.c_uint, C.c_int, C.c_void_p, C.c_void_p]),
    "hb_face_create": (C.c_void_p, [C.c_void_p, C.c_uint]),
    "hb_font_create": (C.c_void_p, [C.c_void_p]),
    "hb_ot_font_set_funcs": (None, [C.c_void_p]),
    "hb_font_set_scale": (None, [C.c_void_p, C.c_int, C.c_int]),
    "hb_buffer_create": (C.c_void_p, []),
    "hb_buffer_add_utf8": (None, [C.c_void_p, C.c_char_p, C.c_int, C.c_uint, C.c_int]),
    "hb_buffer_set_direction": (None, [C.c_void_p, C.c_int]),
    "hb_script_from_string": (C.c_uint32, [C.c_char_p, C.c_int]),
    "hb_buffer_set_script": (None, [C.c_void_p, C.c_uint32]),
    "hb_shape": (None, [C.c_void_p, C.c_void_p, C.c_void_p, C.c_uint]),
    "hb_buffer_get_glyph_infos": (C.POINTER(Info), [C.c_void_p, C.POINTER(C.c_uint)]),
    "hb_buffer_get_glyph_positions": (C.POINTER(Position), [C.c_void_p, C.POINTER(C.c_uint)]),
    "hb_buffer_destroy": (None, [C.c_void_p]),
    "hb_font_destroy": (None, [C.c_void_p]),
    "hb_face_destroy": (None, [C.c_void_p]),
    "hb_blob_destroy": (None, [C.c_void_p]),
}
for name, (result, args) in signatures.items():
    function = getattr(hb, name)
    function.restype, function.argtypes = result, args
data = (HERE / "FmdBidi.ttf").read_bytes()
blob = hb.hb_blob_create(data, len(data), 0, None, None)
face = hb.hb_face_create(blob, 0)
shaper = hb.hb_font_create(face)
hb.hb_ot_font_set_funcs(shaper)
hb.hb_font_set_scale(shaper, 1000, 1000)
lines = [f"# HarfBuzz {hb.hb_version_string().decode()}; script, direction, text, "
         "glyph records (gid, UTF8 start/end, x/y advance, x/y offset)"]
cases = [("arab", "rtl", text) for text in ["(بَب)", "[ب]", "{ب}", "<ب>",
    "([{ب}])", "(", ")", "[", "]", "{", "}", "<", ">"]]
cases += [("arab", "ltr", "١٢.٣"), ("arab", "ltr", "٠١٢٣٤٥٦٧٨٩"),
          ("latn", "ltr", "(ab)")]
for script, direction, text in cases:
    buffer = hb.hb_buffer_create()
    source = text.encode()
    hb.hb_buffer_add_utf8(buffer, source, len(source), 0, len(source))
    hb.hb_buffer_set_direction(buffer, 4 if direction == "ltr" else 5)
    hb.hb_buffer_set_script(buffer, hb.hb_script_from_string(script.encode(), -1))
    hb.hb_shape(shaper, buffer, None, 0)
    length = C.c_uint()
    infos = hb.hb_buffer_get_glyph_infos(buffer, C.byref(length))
    positions = hb.hb_buffer_get_glyph_positions(buffer, C.byref(length))
    starts = sorted({infos[i].cluster for i in range(length.value)} | {len(source)})
    ends = dict(zip(starts, starts[1:]))
    records = []
    for index in range(length.value):
        info, p = infos[index], positions[index]
        records.append(",".join(map(str, [info.glyph, info.cluster, ends[info.cluster],
                                           p.xa, p.ya, p.xo, p.yo])))
    lines.append("\t".join([script, direction, text, ";".join(records)]))
    hb.hb_buffer_destroy(buffer)
(HERE / "harfbuzz-reference.tsv").write_text("\n".join(lines) + "\n")
hb.hb_font_destroy(shaper)
hb.hb_face_destroy(face)
hb.hb_blob_destroy(blob)
print(f"Wrote {len(data)}-byte face, {len(texts) * 2} FriBidi cases and {len(cases)} HarfBuzz cases.")

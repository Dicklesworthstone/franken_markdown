"""Record independent HarfBuzz output for the unchanged Noto Naskh Arabic face.

Run with Python 3 and libharfbuzz 10.2.0. The Rust tests consume the committed
TSV and font directly and do not need Python, HarfBuzz, or a system font.
This script never modifies or subsets the font and never disables features.
"""

import argparse
import ctypes as C
import hashlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
FACE = HERE / "NotoNaskhArabic-Regular.ttf"
FONT_SHA256 = "8c67eaa2f0086872628fc3f7f760386f83c8be5c5e9a1ba3a38891237b2ac7cb"
HB_VERSION = "10.2.0"

# Naskh has no Latin letters or ASCII brackets. Missing coverage is kept
# explicit; this original face retains all of its contextual/multiple lookups.
CASES = [
    ('isolated_beh', 'rtl', 'ب'),
    ('dual_joining', 'rtl', 'ببب'),
    ('right_joining_break', 'rtl', 'بابباب'),
    ('common_words', 'rtl', 'اللغة العربية'),
    ('greeting', 'rtl', 'السلام عليكم'),
    ('salutation_word', 'rtl', 'سلام'),
    ('lam_alef', 'rtl', 'لا'),
    ('repeated_lam_alef', 'rtl', 'لالالا'),
    ('joined_lam_alef', 'rtl', 'بلا'),
    ('lam_alef_hamza', 'rtl', 'لأ لإ لآ'),
    ('precomposed_hamza_above', 'rtl', 'أ'),
    ('precomposed_hamza_below', 'rtl', 'إ'),
    ('precomposed_hamza_fatha', 'rtl', 'أَ'),
    ('precomposed_hamza_kasra', 'rtl', 'إِ'),
    ('joined_hamza_above', 'rtl', 'بأ'),
    ('joined_hamza_below', 'rtl', 'بإ'),
    ('decomposed_hamza_above', 'rtl', 'أ'),
    ('decomposed_hamza_below', 'rtl', 'إ'),
    ('fatha_on_first_component', 'rtl', 'لَا'),
    ('fatha_on_last_component', 'rtl', 'لاَ'),
    ('lam_hamza_fatha', 'rtl', 'لأَ'),
    ('lam_hamza_kasra', 'rtl', 'لإِ'),
    ('both_ligature_components', 'rtl', 'لَاِ'),
    ('lam_alef_two_marks', 'rtl', 'لَاَ'),
    ('mark_before_joined_ligature', 'rtl', 'بِلَا'),
    ('mark_after_joined_ligature', 'rtl', 'بلاَ'),
    ('joined_ligature_both_components', 'rtl', 'بلَاِ'),
    ('joined_ligature_stacked_first_component', 'rtl', 'بلَّا'),
    ('joined_ligature_stacked_last_component', 'rtl', 'بلاَّ'),
    ('joined_ligature_reordered_last_component', 'rtl', 'بلاَّ'),
    ('base_fatha', 'rtl', 'بَب'),
    ('base_damma', 'rtl', 'بُب'),
    ('base_kasra', 'rtl', 'بِب'),
    ('base_sukun', 'rtl', 'بْب'),
    ('stacked_above', 'rtl', 'بََب'),
    ('stacked_below', 'rtl', 'بِِب'),
    ('upper_lower_filtering', 'rtl', 'بََِب'),
    ('shadda_then_fatha', 'rtl', 'بَّب'),
    ('fatha_then_shadda', 'rtl', 'بَّب'),
    ('shadda_then_kasra', 'rtl', 'بِّب'),
    ('kasra_then_shadda', 'rtl', 'بِّب'),
    ('dagger_alef', 'rtl', 'بٰب'),
    ('allah_word', 'rtl', 'الله'),
    ('allah_shadda_dagger', 'rtl', 'اللّٰه'),
    ('allah_dagger_shadda', 'rtl', 'اللّٰه'),
    ('marked_words', 'rtl', 'اَلْعَرَبِيَّةُ'),
    ('marked_greeting', 'rtl', 'السَّلَامُ عَلَيْكُمْ'),
    ('arabic_comma', 'rtl', 'مرحبا، بكم'),
    ('arabic_semicolon', 'rtl', 'نعم؛ نعم'),
    ('arabic_question', 'rtl', 'كيف الحال؟'),
    ('arabic_indic_numbers', 'ltr', '٠١٢٣٤٥٦٧٨٩'),
    ('western_numbers', 'ltr', '0123456789'),
    ('mixed_numbers', 'ltr', '١٢ 34 ٥٦'),
    ('numeral_comma', 'ltr', '١٢،٣٤'),
    ('precomposed_upper_lower', 'rtl', 'أِ'),
    ('precomposed_lower_upper', 'rtl', 'إَ'),
    ('decomposed_hamza_upper_stacked', 'rtl', 'أَّ'),
    ('decomposed_hamza_lower_stacked', 'rtl', 'إِّ'),
    ('ascii_exclamation', 'rtl', 'ب!'),
    ('ascii_numeral_comma', 'ltr', '١٢,٣٤'),
]


class Info(C.Structure):
    _fields_ = [(name, C.c_uint32) for name in ("glyph", "mask", "cluster", "v1", "v2")]


class Position(C.Structure):
    _fields_ = [(name, C.c_int32) for name in ("xa", "ya", "xo", "yo")] + [("v", C.c_uint32)]


TraceCallback = C.CFUNCTYPE(C.c_int, C.c_void_p, C.c_void_p, C.c_char_p, C.c_void_p)
TRACE_CASES = {
    "precomposed_hamza_above", "precomposed_hamza_below", "lam_alef",
    "joined_lam_alef", "allah_shadda_dagger",
}


def references(trace=False):
    data = FACE.read_bytes()
    if hashlib.sha256(data).hexdigest() != FONT_SHA256:
        raise SystemExit("The original font checksum changed; do not regenerate against another face.")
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
        "hb_buffer_set_cluster_level": (None, [C.c_void_p, C.c_int]),
        "hb_script_from_string": (C.c_uint32, [C.c_char_p, C.c_int]),
        "hb_buffer_set_script": (None, [C.c_void_p, C.c_uint32]),
        "hb_buffer_set_message_func": (None, [C.c_void_p, TraceCallback, C.c_void_p, C.c_void_p]),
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
    version = hb.hb_version_string().decode()
    if version != HB_VERSION:
        raise SystemExit(f"Expected HarfBuzz {HB_VERSION}, found {version}; qualify a changed oracle explicitly.")
    blob = hb.hb_blob_create(data, len(data), 0, None, None)
    face = hb.hb_face_create(blob, 0)
    shaper = hb.hb_font_create(face)
    hb.hb_ot_font_set_funcs(shaper)
    hb.hb_font_set_scale(shaper, 1000, 1000)
    lines = [
        f"# HarfBuzz {version}; unchanged NotoNaskhArabic-Regular.ttf SHA256 {FONT_SHA256}",
        "# Arabic script; default language and features; monotone-grapheme clusters; scale 1000/1000",
        "# case, script, direction, original text, glyph records (gid, UTF8 start/end, x/y advance, x/y offset)",
    ]
    try:
        for name, direction, text in CASES:
            buffer = hb.hb_buffer_create()
            try:
                if trace and name in TRACE_CASES:
                    starts, table = {}, ""

                    @TraceCallback
                    def trace_message(current, _font, message, _user_data):
                        nonlocal table
                        message = message.decode()
                        length = C.c_uint()
                        infos = hb.hb_buffer_get_glyph_infos(current, C.byref(length))
                        glyphs = [infos[i].glyph for i in range(length.value)]
                        if message.startswith("start table "):
                            table = message.split()[2]
                        if message.startswith("start lookup "):
                            starts[message.split()[2]] = glyphs
                        elif message.startswith("end lookup "):
                            lookup = message.split()[2]
                            before = starts.get(lookup)
                            if before is not None and before != glyphs:
                                print(f"{name}\t{table}\tlookup {lookup}\t{before} -> {glyphs}")
                        elif table == "GSUB" and message.startswith("recursing to lookup "):
                            print(f"{name}\t{table}\t{message}")
                        # Returning true observes the unchanged default pipeline;
                        # false would skip an operation and invalidate the oracle.
                        return 1

                    hb.hb_buffer_set_message_func(buffer, trace_message, None, None)
                source = text.encode("utf-8")
                hb.hb_buffer_add_utf8(buffer, source, len(source), 0, len(source))
                hb.hb_buffer_set_direction(buffer, 4 if direction == "ltr" else 5)
                hb.hb_buffer_set_cluster_level(buffer, 0)
                hb.hb_buffer_set_script(buffer, hb.hb_script_from_string(b"arab", 4))
                hb.hb_shape(shaper, buffer, None, 0)
                length = C.c_uint()
                infos = hb.hb_buffer_get_glyph_infos(buffer, C.byref(length))
                positions = hb.hb_buffer_get_glyph_positions(buffer, C.byref(length))
                assert length.value and all(infos[i].glyph for i in range(length.value)), name
                starts = sorted({infos[i].cluster for i in range(length.value)} | {len(source)})
                ends = dict(zip(starts, starts[1:]))
                records = []
                for index in range(length.value):
                    info, p = infos[index], positions[index]
                    records.append(",".join(map(str, [info.glyph, info.cluster, ends[info.cluster],
                                                   p.xa, p.ya, p.xo, p.yo])))
                lines.append("\t".join([name, "arab", direction, text, ";".join(records)]))
            finally:
                hb.hb_buffer_destroy(buffer)
    finally:
        hb.hb_font_destroy(shaper)
        hb.hb_face_destroy(face)
        hb.hb_blob_destroy(blob)
    return ("\n".join(lines) + "\n").encode("utf-8")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--check", action="store_true", help="compare without changing the committed TSV")
    parser.add_argument("--trace", action="store_true", help="print actual lookup changes for the focused contextual/multiple cases")
    args = parser.parse_args()
    expected = references(trace=args.trace)
    target = HERE / "harfbuzz-reference.tsv"
    if args.check:
        if target.read_bytes() != expected:
            raise SystemExit("Independent HarfBuzz reference differs from the committed TSV.")
    else:
        target.write_bytes(expected)
    print(f"{'Checked' if args.check else 'Wrote'} {len(CASES)} independent cases; SHA256 {hashlib.sha256(expected).hexdigest()}")

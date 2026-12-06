//! Whole-charstring regressions: expected outlines are literal geometry,
//! independent of the VM's computational helpers.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use super::tests::{program_font, program_font_with_globals};
use super::*;

fn code(source: &str) -> Vec<u8> {
    let mut out = Vec::new();
    for token in source.split_whitespace() {
        let escaped = match token {
            "and" => Some(3),
            "or" => Some(4),
            "not" => Some(5),
            "abs" => Some(9),
            "add" => Some(10),
            "sub" => Some(11),
            "div" => Some(12),
            "neg" => Some(14),
            "eq" => Some(15),
            "drop" => Some(18),
            "put" => Some(20),
            "get" => Some(21),
            "ifelse" => Some(22),
            "random" => Some(23),
            "mul" => Some(24),
            "sqrt" => Some(26),
            "dup" => Some(27),
            "exch" => Some(28),
            "index" => Some(29),
            "roll" => Some(30),
            _ => None,
        };
        if let Some(op) = escaped {
            out.extend_from_slice(&[12, op]);
            continue;
        }
        let single = match token {
            "hstem" => Some(1),
            "rlineto" => Some(5),
            "callsubr" => Some(10),
            "return" => Some(11),
            "endchar" => Some(14),
            "rmoveto" => Some(21),
            "callgsubr" => Some(29),
            _ => None,
        };
        if let Some(op) = single {
            out.push(op);
        } else {
            cs_num(&mut out, token.parse().unwrap()).unwrap();
        }
    }
    out
}

fn rectangle_at(x: f64, y: f64) -> Vec<Command> {
    vec![
        Command::Move(Point { x, y }),
        Command::Line(Point { x: x + 10.0, y }),
        Command::Line(Point {
            x: x + 10.0,
            y: y + 20.0,
        }),
        Command::Line(Point { x, y: y + 20.0 }),
        Command::Close,
    ]
}

fn outlined_expression(expression: &str) -> CffOutline {
    let source = format!("500 {expression} 50 rmoveto 10 0 0 20 -10 0 rlineto endchar");
    program_font(code(&source), &[]).cff_outline(0).unwrap()
}

#[test]
fn arithmetic_and_conditionals_produce_expected_geometry() {
    for (expression, x) in [
        ("-90 abs", 90.0),
        ("40 60 add", 100.0),
        ("150 25 sub", 125.0),
        ("7 4 div", 1.75),
        ("-85 neg", 85.0),
        ("25 4 mul", 100.0),
        ("81 sqrt", 9.0),
        ("0 sqrt", 0.0),
        ("-2 4 and", 1.0),
        ("0 4 and", 0.0),
        ("0 -5 or", 1.0),
        ("0 0 or", 0.0),
        ("0 not", 1.0),
        ("-5 not", 0.0),
        ("3 3 eq", 1.0),
        ("3 4 eq", 0.0),
        ("70 150 3 4 ifelse", 70.0),
        ("70 150 4 3 ifelse", 150.0),
        ("70 150 3 3 ifelse", 70.0),
    ] {
        assert_eq!(
            outlined_expression(expression).commands,
            rectangle_at(x, 50.0),
            "{expression}"
        );
    }
}

#[test]
fn stack_and_storage_operators_preserve_lower_operands() {
    for (expression, x) in [
        ("75 990 drop", 75.0),
        ("45 dup add", 90.0),
        ("100 20 exch sub", -80.0),
        ("30 80 1 index add add", 140.0),
        ("45 -1 index add", 90.0),
        ("45 -32768 index add", 90.0),
        ("10 20 30 3 1 roll sub sub", 40.0),
        ("10 20 30 3 -1 roll sub sub", 0.0),
        ("10 20 30 3 7 roll sub sub", 40.0),
        ("10 20 30 3 -7 roll sub sub", 0.0),
        ("30 0 8 roll", 30.0),
        ("30 1 -8 roll", 30.0),
        ("95 31 put 31 get", 95.0),
        ("60 0 put 40 31 put 0 get 31 get add", 100.0),
    ] {
        assert_eq!(
            outlined_expression(expression).commands,
            rectangle_at(x, 50.0),
            "{expression}"
        );
    }
    // 2^40 - 2 is exact in f64 and exceeds even a signed 32-bit host index.
    // Its remainder modulo three is two, giving [20, 30, 10] on top.
    assert_eq!(
        outlined_expression("10 20 30 3 32767 1 add dup mul 1024 mul 2 sub roll sub sub").commands,
        rectangle_at(0.0, 50.0)
    );
}

#[test]
fn subroutines_share_pending_operands_and_transient_storage() {
    let main = code("500 60 0 put 40 -107 callsubr 50 rmoveto 10 0 0 20 -10 0 rlineto endchar");
    let local = code("0 get add -107 callgsubr return");
    let global = code("2 mul 31 put 31 get return");
    let font = program_font_with_globals(main, &[local], &[global]);
    assert_eq!(
        font.cff_outline(0).unwrap().commands,
        rectangle_at(200.0, 50.0)
    );

    // The conditional's result is a biased subroutine index, as in Type 2's
    // documented use case; equality must choose the first candidate.
    for (comparison, x) in [("1 2", 80.0), ("2 1", 160.0), ("2 2", 80.0)] {
        let main = code(&format!(
            "500 -107 -106 {comparison} ifelse callsubr 50 rmoveto 10 0 0 20 -10 0 rlineto endchar"
        ));
        let font = program_font(main, &[code("80 return"), code("160 return")]);
        assert_eq!(font.cff_outline(0).unwrap().commands, rectangle_at(x, 50.0));
    }
}

#[test]
fn computed_widths_are_consumed_without_replacing_open_type_metrics() {
    // OpenType hmtx is authoritative. The VM consumes optional widths at the
    // first stem/move/endchar, but does not use them as returned advances.
    let large_finite_width = format!("32767{}", " dup mul".repeat(6));
    for width in ["200 100 add", large_finite_width.as_str()] {
        for prefix in [width.to_owned(), format!("{width} 10 20 hstem")] {
            let source = format!("{prefix} 90 50 rmoveto 10 0 0 20 -10 0 rlineto endchar");
            let outline = program_font(code(&source), &[]).cff_outline(0).unwrap();
            assert_eq!(outline.commands, rectangle_at(90.0, 50.0));
            assert_eq!(outline.advance, 500);
        }
        let empty = program_font(code(&format!("{width} endchar")), &[])
            .cff_outline(0)
            .unwrap();
        assert!(empty.commands.is_empty());
        assert_eq!(empty.advance, 500);
    }
    // Computing a stem operand must leave the explicit width beneath it.
    let source = "500 5 5 add 20 hstem 90 50 rmoveto 10 0 0 20 -10 0 rlineto endchar";
    assert_eq!(
        program_font(code(source), &[])
            .cff_outline(0)
            .unwrap()
            .commands,
        rectangle_at(90.0, 50.0)
    );
}

#[test]
fn every_computational_operator_reports_operand_underflow() {
    for (op, prefix) in [
        ("and", "1"),
        ("or", "1"),
        ("not", ""),
        ("abs", ""),
        ("add", "1"),
        ("sub", "1"),
        ("div", "1"),
        ("neg", ""),
        ("eq", "1"),
        ("drop", ""),
        ("put", "1"),
        ("get", ""),
        ("ifelse", "1 2 3"),
        ("mul", "1"),
        ("sqrt", ""),
        ("dup", ""),
        ("exch", "1"),
        ("index", "0"),
        ("roll", "0"),
    ] {
        let at = code(prefix).len();
        let font = program_font(code(&format!("{prefix} {op} endchar")), &[]);
        let error = font.cff_outline(0).unwrap_err();
        assert_eq!(error.kind, Kind::Malformed, "{op}");
        assert_eq!(error.table, *b"CFF ", "{op}");
        assert_eq!(error.glyph, Some(0), "{op}");
        assert_eq!(error.offset, Some(at), "{op}");
    }
}

#[test]
fn undefined_arithmetic_and_invalid_indices_are_typed_errors() {
    for expression in [
        "1 0 div",
        "0 0 div",
        "-1 sqrt",
        "0 get",
        "1 -1 put",
        "1 32 put",
        "1 1.5 put",
        "-1 get",
        "32 get",
        "1.5 get",
        "10 1 index",
        "10 1.5 index",
        "10 -0.5 index",
        "10 32767 1 add dup mul 4 mul 1 sub index",
        "10 -1 0 roll",
        "10 2 0 roll",
        "10 1 0.5 roll",
        "10 1.5 1 roll",
    ] {
        let mut program = code(expression);
        let at = program.len() - 2;
        program.extend(code("drop endchar"));
        let error = program_font(program, &[]).cff_outline(0).unwrap_err();
        assert_eq!(error.kind, Kind::Malformed, "{expression}");
        assert_eq!(error.table, *b"CFF ", "{expression}");
        assert_eq!(error.glyph, Some(0), "{expression}");
        assert_eq!(error.offset, Some(at), "{expression}");
    }
    // The seventh squaring overflows f64. A following drop must not hide it.
    let expression = format!("32767{}", " dup mul".repeat(7));
    let at = code(&expression).len() - 2;
    let font = program_font(code(&format!("{expression} drop endchar")), &[]);
    let error = font.cff_outline(0).unwrap_err();
    assert_eq!(error.kind, Kind::Malformed);
    assert_eq!(error.offset, Some(at));
}

#[test]
fn computational_stack_growth_and_instruction_fuel_stay_bounded() {
    let accepted = format!("1{}{} endchar", " dup".repeat(47), " drop".repeat(48));
    assert!(program_font(code(&accepted), &[]).cff_outline(0).is_ok());
    let overflow = format!("1{} endchar", " dup".repeat(48));
    assert_eq!(
        program_font(code(&overflow), &[])
            .cff_outline(0)
            .unwrap_err()
            .kind,
        Kind::BudgetExceeded
    );
    let exhausted = format!("{}endchar", "0 drop ".repeat(50_000));
    assert_eq!(
        program_font(code(&exhausted), &[])
            .cff_outline(0)
            .unwrap_err()
            .kind,
        Kind::BudgetExceeded
    );
}

#[test]
fn random_reserved_seac_and_truncated_escape_stay_explicit_errors() {
    for program in [
        code("random endchar"),
        vec![12, 0, 14],
        code("0 0 65 66 endchar"),
    ] {
        let error = program_font(program, &[]).cff_outline(0).unwrap_err();
        assert_eq!(error.kind, Kind::UnsupportedOperator);
        assert_eq!(error.table, *b"CFF ");
        assert_eq!(error.glyph, Some(0));
    }
    let error = program_font(vec![12], &[]).cff_outline(0).unwrap_err();
    assert_eq!(error.kind, Kind::Malformed);
    assert_eq!(error.offset, Some(1));
}

//! Narrow recovery for an impossible heading or short-introduction keep in best-effort PDF.
//!
//! The hard planner always runs first. Measure the chain of headings and short
//! introductions, then the smallest legal first fragment of their subject.
//! Include source-owned keeps on either side of an introduction. If the chain
//! is too tall, partition it between whole groups. At each admitted break both
//! parts fit separately. Only the preceding keep becomes a priced preference.
//! One bounded replan covers all admitted boundaries. Strict requests never
//! enter this recovery path. With continued notes, only mandatory fresh note
//! fragments count toward admission, and the retry shares the initial budgets.

use super::*;
use crate::pagination::height::{BlockPolicy, BlockVariant};

#[derive(Clone, Copy, Default)]
struct Measured {
    height: i64,
    reserved: i64,
}

impl Measured {
    fn prefix(variant: &BlockVariant, count: usize) -> Option<Self> {
        let sum = |values: &[LayoutUnit]| {
            values.iter().take(count).try_fold(0i64, |total, value| {
                let value = i64::from(value.milli_points());
                if value < 0 {
                    None
                } else {
                    total.checked_add(value)
                }
            })
        };
        Some(Self {
            height: sum(&variant.fragment_heights)?,
            reserved: sum(&variant.fragment_reservations)?,
        })
    }

    fn add(self, other: Self) -> Option<Self> {
        Some(Self {
            height: self.height.checked_add(other.height)?,
            reserved: self.reserved.checked_add(other.reserved)?,
        })
    }

    fn occupied(self, prefix: i64) -> Option<i64> {
        self.height
            .checked_add(self.reserved)?
            .checked_add(if self.reserved == 0 { 0 } else { prefix })
    }
}

/// Earliest internal break that preserves the block's hard split rules and
/// leaves enough rows for a legal continuation. This is a lower bound. The
/// full planner must still find and validate all subsequent pages.
fn first_fragment_len(variant: &BlockVariant, policy: BlockPolicy) -> usize {
    let total = variant.fragment_heights.len();
    if policy.keep_together {
        return total;
    }
    (1..total)
        .find(|&count| {
            (policy.before_break_penalty.is_some() || count >= policy.min_before_break)
                && (policy.after_break_penalty.is_some() || total - count >= policy.min_after_break)
                && (variant.split_costs.is_empty() || variant.split_costs[count - 1].is_some())
        })
        .unwrap_or(total)
}

/// Partition one measured chain at legal boundaries. Each unit includes every
/// adjacent block joined by an independent hard association. Its index names
/// the last block, whose own keep can be relaxed at the following boundary.
fn relax_chain(
    units: &[(usize, Measured)],
    capacity: i64,
    prefix: i64,
    relaxed: &mut Vec<usize>,
) -> Option<()> {
    for &(_, unit) in units {
        if unit.occupied(prefix)? > capacity {
            // No allowed partition can fit this chain. Keep the hard failure.
            return Some(());
        }
    }
    let (&(mut last, mut packed), rest) = units.split_first()?;
    for &(end, unit) in rest {
        let combined = packed.add(unit)?;
        if combined.occupied(prefix)? > capacity {
            relaxed.push(last);
            packed = unit;
        } else {
            packed = combined;
        }
        last = end;
    }
    Some(())
}

/// Fixed-point admission uses the production variants, including final gaps,
/// baseline-grid heights and page-foot reserves. Each block is visited once;
/// only the current chain of introductions is retained.
fn boundaries(
    lines: &[Line],
    page: PageGeom,
    reservation_prefix: LayoutUnit,
    reserve: impl Fn(usize) -> f32,
) -> Option<Vec<usize>> {
    measured_boundaries(
        lines,
        page,
        i64::from(reservation_prefix.milli_points()),
        reserve,
        |_, variant, count| Measured::prefix(variant, count),
    )
}

fn measured_boundaries(
    lines: &[Line],
    page: PageGeom,
    prefix: i64,
    reserve: impl Fn(usize) -> f32,
    measure: impl Fn(usize, &BlockVariant, usize) -> Option<Measured>,
) -> Option<Vec<usize>> {
    let capacity = i64::from(joint_pagination::options(page).page_capacity.milli_points());
    let mut result = Vec::new();
    let mut units = Vec::<(usize, Measured)>::new();
    let mut start = 0;
    while start < lines.len() {
        let end = pdf_height_block_end(lines, start);
        let policy = joint_pagination::block_policy(lines, start);
        let introduces = matches!(
            lines[start].flow.kind,
            FlowKind::Heading | FlowKind::Paragraph
        ) && policy.keep_together
            && policy.keep_with_next;
        // A detached label can precede the heading itself. A definition
        // following it can span terms, aliases and a description. Neither
        // bond is independently relaxable: measure through every protected
        // seam, but stop at the first legal split inside a block.
        let protected = policy.keep_with_next && pdf_split_is_hard_forbidden(lines, end);
        if introduces || protected || !units.is_empty() {
            let variant = joint_pagination::block_variant(lines, start, end, 0, &reserve);
            let count = first_fragment_len(&variant, policy);
            let measured = measure(start, &variant, count)?;
            if pdf_split_is_hard_forbidden(lines, start)
                && let Some((last, unit)) = units.last_mut()
            {
                *last = start;
                *unit = unit.add(measured)?;
            } else {
                units.push((start, measured));
            }
            if !(introduces || protected)
                || count < end - start
                || end == lines.len()
                || lines[end].page_break_before
            {
                relax_chain(&units, capacity, prefix, &mut result)?;
                units.clear();
            }
        }
        start = end;
    }
    Some(result)
}

/// Failure keeps the original hard-planner reason and its existing fallback.
/// Optional recovery must never advertise an incomplete or unchecked plan.
pub(super) fn plan(
    lines: &[Line],
    page: PageGeom,
    reservation_prefix: LayoutUnit,
    reserve: impl Fn(usize) -> f32,
) -> Option<PageBreakPlan> {
    let relaxed = boundaries(lines, page, reservation_prefix, &reserve)?;
    if relaxed.is_empty() {
        return None;
    }
    height_page_breaks_reserving(lines, page, reservation_prefix, reserve, &relaxed).ok()
}

/// A continued note's reservation depends on pending fragments, so it cannot
/// use the indivisible-note accounting above. A first citation always owns its
/// mandatory initial rows, regardless of pending notes on earlier pages.
/// The continuation planner still has to fit every actual mandatory fragment,
/// keep all note/body rules and certify the final physical allocations.
pub(super) fn plan_continued(
    lines: &[Line],
    notes: &PageNotes,
    page: PageGeom,
    used: crate::pagination::continuation::Usage,
) -> Option<PageBreakPlan> {
    let body = &lines[..notes.body_end];
    let prefix = split_footnotes::exact::separator_height(lines, notes).ok()?;
    let relaxed = measured_boundaries(
        body,
        page,
        prefix,
        |_| 0.0,
        |start, _, count| {
            let (height, reserved) =
                split_footnotes::exact::mandatory_heights(lines, notes, start..start + count)?;
            Some(Measured { height, reserved })
        },
    )?;
    if relaxed.is_empty() {
        return None;
    }
    split_footnotes::exact::recover_keeps(lines, notes, page, &relaxed, used)
}

#[cfg(test)]
mod tests {
    #![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

    use super::*;

    fn page(capacity: f32) -> PageGeom {
        PageGeom {
            width: 400.0,
            height: capacity,
            left: 0.0,
            right: 0.0,
            top: 0.0,
            bottom: 0.0,
            content_w: 400.0,
            grid: None,
        }
    }

    fn line(kind: FlowKind, group: u32, height: f32) -> Line {
        Line {
            size: height,
            gap_after: 0.0,
            rule: false,
            rule_x: 0.0,
            quote_bars: Vec::new(),
            bg: 0,
            shade: false,
            flow: FlowMark {
                kind,
                group,
                ..FlowMark::default()
            },
            page_break_before: false,
            list_path: Vec::new(),
            table_cols: Vec::new(),
            table_source_row: None,
            table_footing: Vec::new(),
            heading_source: None,
            text_ink: (0.0, 0.0),
            spacing: spacing::LineSpacing {
                leading: Some(1.0),
                ..Default::default()
            },
            grid: None,
            hyphenated: false,
            right_protrusion: 0.0,
            segs: Vec::new(),
            image: None,
        }
    }

    fn fixture() -> Vec<Line> {
        let mut lines = vec![
            line(FlowKind::Heading, 1, 20.0),
            line(FlowKind::Heading, 2, 20.0),
            line(FlowKind::Image, 3, 70.0),
        ];
        lines.extend((0..10).map(|index| {
            let mut row = line(FlowKind::Paragraph, 4, 10.0);
            row.flow.index = index;
            row.flow.count = 10;
            row
        }));
        lines
    }

    #[test]
    fn impossible_heading_chain_recovers_without_relaxing_paragraph_fragments() {
        let lines = fixture();
        let page = page(100.0);
        assert!(exact_height_page_breaks(&lines, page).is_err());
        assert_eq!(
            boundaries(&lines, page, LayoutUnit::ZERO, |_| 0.0),
            Some(vec![1])
        );
        let opts = PdfOptions {
            optimal_pagination: true,
            ..PdfOptions::default()
        };
        let (plan, report) = validated_page_break_plan(&lines, page, &opts).unwrap();
        let plan = plan.unwrap();
        assert_eq!(report.strategy, PdfPaginationStrategy::RelaxedHeight);
        assert!(!report.is_exact());
        assert_eq!(report.strategy.as_str(), "relaxed_height");
        assert!(matches!(
            report.fallback,
            Some(PdfPaginationFailure::Planner(
                crate::pagination::height::HeightPaginationError::NoFeasibleLayout { .. }
            ))
        ));
        assert_eq!(plan.ends[0], 2, "both headings remain together");
        let mut start = 0;
        for &end in &plan.ends {
            let height: i32 = lines[start..end]
                .iter()
                .map(|line| lu_from_points_f32(line_leading(line)).milli_points())
                .sum();
            assert!(height <= 100_000, "{start}..{end}: {height}");
            let paragraph_count = lines[start..end]
                .iter()
                .filter(|line| line.flow.kind == FlowKind::Paragraph)
                .count();
            assert!(paragraph_count == 0 || paragraph_count >= 2);
            start = end;
        }
        assert_eq!(start, lines.len());
        assert_eq!(
            plan.ends,
            validated_page_break_plan(&lines, page, &opts)
                .unwrap()
                .0
                .unwrap()
                .ends
        );
    }

    #[test]
    fn strict_requests_keep_the_original_typed_infeasibility() {
        let lines = fixture();
        let page = page(100.0);
        let original = exact_height_page_breaks(&lines, page).err().unwrap();
        let opts = PdfOptions {
            strict_pagination: true,
            ..PdfOptions::default()
        };
        assert!(matches!(
            validated_page_break_plan(&lines, page, &opts),
            Err(RenderError::Pagination(reason)) if reason == original
        ));
    }

    #[test]
    fn feasible_keeps_and_explicit_boundaries_are_unchanged() {
        let mut lines = fixture();
        lines[2].size = 60.0;
        let page = page(100.0);
        assert!(
            boundaries(&lines, page, LayoutUnit::ZERO, |_| 0.0)
                .unwrap()
                .is_empty()
        );
        let exact = exact_height_page_breaks(&lines, page).unwrap();
        let opts = PdfOptions {
            optimal_pagination: true,
            ..PdfOptions::default()
        };
        let (actual, report) = page_break_plan_and_report(&lines, page, &opts);
        assert!(report.is_exact());
        assert_eq!(actual.unwrap().ends, exact.ends);

        lines[2].size = 70.0;
        lines[2].page_break_before = true;
        assert!(
            boundaries(&lines, page, LayoutUnit::ZERO, |_| 0.0)
                .unwrap()
                .is_empty()
        );
        assert!(page_break_plan_and_report(&lines, page, &opts).1.is_exact());
    }

    #[test]
    fn single_millipoint_and_note_separator_reservations_use_exact_admission() {
        let lines = vec![
            line(FlowKind::Heading, 1, 20.0),
            line(FlowKind::Image, 2, 80.0),
        ];
        let page = page(100.0);
        assert!(
            boundaries(&lines, page, LayoutUnit::ZERO, |_| 0.0)
                .unwrap()
                .is_empty()
        );
        assert_eq!(
            boundaries(&lines, page, LayoutUnit::ZERO, |index| {
                if index == 1 { 0.001 } else { 0.0 }
            }),
            Some(vec![0])
        );
        let prefix = LayoutUnit::from_points(5);
        let reserved = |index| if index == 0 { 10.0 } else { 0.0 };
        assert_eq!(boundaries(&lines, page, prefix, reserved), Some(vec![0]));
        let recovered = plan(&lines, page, prefix, reserved).unwrap();
        assert_eq!(recovered.ends, [1, 2]);
        assert!(
            boundaries(&lines, page, prefix, |index| {
                if index == 1 { 16.0 } else { 0.0 }
            })
            .unwrap()
            .is_empty(),
            "a subject that cannot fit even alone must retain the original fallback"
        );
    }

    #[test]
    fn definition_keeps_charge_only_the_required_description_rows_and_their_notes() {
        let mut lines = vec![
            line(FlowKind::Heading, 1, 40.0),
            line(FlowKind::Paragraph, 2, 20.0),
            line(FlowKind::Paragraph, 3, 15.0),
        ];
        for term in &mut lines[1..] {
            term.flow.note_definition_keep_next = Some(true);
        }
        lines.extend((0..4).map(|index| {
            let mut row = line(FlowKind::Paragraph, 4, 10.0);
            row.flow.index = index;
            row.flow.count = 4;
            row
        }));
        let page = page(100.0);
        let prefix = LayoutUnit::from_points(4);
        // The heading, terms, two description rows (95pt), separator (4pt)
        // and both notes (1pt total) fit exactly. No keep may be relaxed.
        let reserve = |index| if matches!(index, 1 | 4) { 0.5 } else { 0.0 };
        assert_eq!(boundaries(&lines, page, prefix, reserve), Some(vec![]));
        // A note on the third line is optional on this page.
        assert_eq!(
            boundaries(&lines, page, prefix, |i| if i == 5 {
                5.0
            } else {
                reserve(i)
            }),
            Some(vec![])
        );
        let more = |i| if i == 4 { 0.501 } else { reserve(i) };
        assert_eq!(boundaries(&lines, page, prefix, more), Some(vec![0]));
        assert_eq!(plan(&lines, page, prefix, more).unwrap().ends, [1, 7]);
        // Making the protected subject itself too tall must not free an alias.
        lines[2].size = 61.0;
        assert_eq!(boundaries(&lines, page, prefix, more), Some(vec![]));
    }

    #[test]
    fn other_hard_associations_and_fitting_first_fragments_are_never_relaxed() {
        let page = page(100.0);
        let mut cases = Vec::new();
        let mut oversized = fixture();
        oversized[2].size = 101.0;
        cases.push(oversized);
        let mut headings = fixture();
        headings[0].size = 101.0;
        cases.push(headings);
        let mut definition = fixture();
        definition[0].flow.note_definition_keep_next = Some(true);
        definition[1].flow.note_definition_keep_next = Some(true);
        cases.push(definition);
        let mut hyphen = fixture();
        hyphen[0].hyphenated = true;
        hyphen[1].hyphenated = true;
        cases.push(hyphen);
        let mut code = fixture();
        code[2].flow.kind = FlowKind::Code;
        code[2].size = 60.0;
        code[2].flow.count = 2;
        let mut continuation = code[2].clone();
        continuation.flow.index = 1;
        code.insert(3, continuation);
        cases.push(code);
        for (case, lines) in cases.iter().enumerate() {
            assert_eq!(
                boundaries(lines, page, LayoutUnit::ZERO, |_| 0.0),
                Some(Vec::new()),
                "case {case}"
            );
            assert!(
                plan(lines, page, LayoutUnit::ZERO, |_| 0.0).is_none(),
                "case {case}"
            );
        }
        // A short introduction such as a caption that cannot share a page
        // with its subject is recovered like a heading since 15825d19.
        let mut caption = fixture();
        caption[0].flow.kind = FlowKind::Paragraph;
        caption.remove(1);
        caption[1].size = 90.0;
        assert_eq!(
            boundaries(&caption, page, LayoutUnit::ZERO, |_| 0.0),
            Some(vec![0])
        );
        assert!(plan(&caption, page, LayoutUnit::ZERO, |_| 0.0).is_some());
    }

    #[test]
    fn oversized_heading_prefix_restarts_at_a_legal_boundary() {
        let mut lines = fixture();
        lines[0].size = 81.0;
        let page = page(100.0);
        assert_eq!(
            boundaries(&lines, page, LayoutUnit::ZERO, |_| 0.0),
            Some(vec![0])
        );
        let recovered = plan(&lines, page, LayoutUnit::ZERO, |_| 0.0).unwrap();
        assert_eq!(recovered.ends[0], 1);
        assert!(recovered.ends[1] >= 3, "second title stays with its figure");

        lines[0].hyphenated = true;
        assert!(plan(&lines, page, LayoutUnit::ZERO, |_| 0.0).is_none());
    }

    #[test]
    fn protected_heading_seam_moves_the_complete_group_to_the_next_page() {
        let mut lines = vec![
            line(FlowKind::Heading, 1, 50.0),
            line(FlowKind::Heading, 2, 25.0),
            line(FlowKind::Heading, 3, 40.0),
            line(FlowKind::Image, 4, 30.0),
        ];
        let page = page(100.0);
        // A source-owned definition association forbids a break between
        // the second and third titles even when the first page fills there.
        lines[1].flow.note_definition_keep_next = Some(true);
        assert!(exact_height_page_breaks(&lines, page).is_err());
        assert_eq!(
            boundaries(&lines, page, LayoutUnit::ZERO, |_| 0.0),
            Some(vec![0])
        );
        let recovered = plan(&lines, page, LayoutUnit::ZERO, |_| 0.0).unwrap();
        assert_eq!(recovered.ends, [1, 4]);

        // Without enough room for the indivisible pair, relaxing a different
        // title's keep cannot recover a valid layout.
        lines[2].size = 76.0;
        assert!(plan(&lines, page, LayoutUnit::ZERO, |_| 0.0).is_none());
    }

    #[test]
    fn recovery_keeps_the_table_header_and_wrapped_first_row_together() {
        let mut lines = vec![
            line(FlowKind::Heading, 1, 40.0),
            line(FlowKind::TableHeader, 2, 15.0),
            line(FlowKind::TableRule, 2, 5.0),
            line(FlowKind::TableRow, 2, 25.0),
            line(FlowKind::TableRow, 2, 25.0),
            line(FlowKind::TableRow, 2, 25.0),
        ];
        lines[3].flow.count = 2;
        lines[4].flow.count = 2;
        lines[4].flow.index = 1;
        let opts = PdfOptions {
            optimal_pagination: true,
            ..PdfOptions::default()
        };
        let (plan, report) = validated_page_break_plan(&lines, page(100.0), &opts).unwrap();
        assert_eq!(report.strategy, PdfPaginationStrategy::RelaxedHeight);
        assert_eq!(plan.unwrap().ends, [1, 6]);

        // At exactly 110pt the first complete table fragment fits with its
        // heading, even though the whole table still needs another page.
        assert!(
            boundaries(&lines, page(110.0), LayoutUnit::ZERO, |_| 0.0)
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn unrelated_infeasibility_still_uses_the_original_fallback() {
        let mut lines = fixture();
        lines.truncate(6);
        for (index, row) in lines[3..].iter_mut().enumerate() {
            row.size = 40.0;
            row.flow.index = index;
            row.flow.count = 3;
        }
        let opts = PdfOptions {
            optimal_pagination: true,
            ..PdfOptions::default()
        };
        let (plan, report) = page_break_plan_and_report(&lines, page(100.0), &opts);
        assert!(plan.is_some());
        assert_eq!(report.strategy, PdfPaginationStrategy::Legacy);
        assert!(!report.is_exact());
        assert!(report.fallback.is_some());
    }
}

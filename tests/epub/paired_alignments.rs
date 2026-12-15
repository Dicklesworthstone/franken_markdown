use super::*;

#[test]
fn paired_equations_keep_semantic_alignment_and_tags_in_single_and_book_epubs() {
    let source = concat!(
        "# Equations\n\n$$\n",
        "\\begin{alignedat}{2}a&=b&\\quad c&=d\\\\u&=v&w&=z\\end{alignedat}\n$$\n\n",
        "$$\n\\begin{alignat*}{1}x&=y+z\\\\x+y&=z\\end{alignat*}\\tag*{Energy}\n$$\n\n",
        "$$\n\\begin{equation*}\\begin{split}a&=b+c\\\\&=d\\end{split}\\end{equation*}\n$$\n",
    );
    let document = parse_markdown(source);
    let book = franken_markdown::build_book(&[franken_markdown::BookInput {
        path: "equations.md".into(),
        source: source.into(),
    }])
    .unwrap();
    for options in [
        HtmlOptions::default(),
        HtmlOptions {
            custom_css: Some(String::new()),
            ..HtmlOptions::default()
        },
    ] {
        for archive in [
            epub::render_epub(&document, &options).unwrap(),
            epub::render_book_epub(&book, &options).unwrap(),
        ] {
            let chapter = entry_text(&archive, "OEBPS/chapter-1.xhtml");
            assert_well_formed_xml(&chapter);
            assert_eq!(
                chapter
                    .matches("<mstyle displaystyle=\"true\" scriptlevel=\"0\">")
                    .count(),
                3
            );
            assert_eq!(
                chapter
                    .matches(
                        "columnspacing=\"0em\" rowspacing=\"0.3em\" style=\"border-spacing:0\""
                    )
                    .count(),
                3
            );
            assert_eq!(
                chapter
                    .matches("<mtable columnalign=\"right left right left\"")
                    .count(),
                1
            );
            assert_eq!(
                chapter
                    .matches("<mtable columnalign=\"right left\"")
                    .count(),
                2
            );
            for align in ["right", "left"] {
                assert_eq!(
                    chapter.matches(&format!(
                        "<mtd columnalign=\"{align}\" style=\"text-align:{align};padding:0.15em 0\">"
                    )).count(),
                    8
                );
            }
            assert_eq!(chapter.matches("class=\"fmd-equation-tag\"").count(), 1);
            assert!(chapter.contains("Energy"));
            assert!(!chapter.contains("<span class=\"math display\">\\["));
            let opf = entry_text(&archive, "OEBPS/content.opf");
            assert_well_formed_xml(&opf);
            assert!(opf.contains("properties=\"mathml\""));
        }
    }
}

#[test]
fn rejected_pair_grids_keep_complete_source_without_a_false_mathml_manifest_property() {
    let formula = r"\begin{alignedat}{1}a&=b&c\end{alignedat}";
    let source = format!("# Invalid equation\n\n$$\n{formula}\n$$\n");
    let document = parse_markdown(&source);
    let book = franken_markdown::build_book(&[franken_markdown::BookInput {
        path: "invalid.md".into(),
        source,
    }])
    .unwrap();
    for archive in [
        epub::render_epub(&document, &HtmlOptions::default()).unwrap(),
        epub::render_book_epub(&book, &HtmlOptions::default()).unwrap(),
    ] {
        let chapter = entry_text(&archive, "OEBPS/chapter-1.xhtml");
        assert_well_formed_xml(&chapter);
        assert!(chapter.contains(&formula.replace('&', "&amp;")));
        assert!(!chapter.contains("<math ") && !chapter.contains("<mtable"));
        let opf = entry_text(&archive, "OEBPS/content.opf");
        assert_well_formed_xml(&opf);
        assert!(!opf.contains("properties=\"mathml\""));
    }
}

#[test]
fn tagged_side_scripts_and_cancellation_survive_single_and_book_epubs() {
    let source = concat!(
        "# Operator attachments\n\n",
        "Inline $\\sideset{_a^b}{_c^d}\\sum$ and $\\cancelto{0}{x}$.\n\n",
        "$$\n\\sideset{_a^b}{_c^d}\\sum_i^n\\cancelto{0}{x}\\tag{7}\n$$\n",
    );
    let document = parse_markdown(source);
    let book = franken_markdown::build_book(&[franken_markdown::BookInput {
        path: "attachments.md".into(),
        source: source.into(),
    }])
    .unwrap();
    for archive in [
        epub::render_epub(&document, &HtmlOptions::default()).unwrap(),
        epub::render_book_epub(&book, &HtmlOptions::default()).unwrap(),
    ] {
        let chapter = entry_text(&archive, "OEBPS/chapter-1.xhtml");
        assert_well_formed_xml(&chapter);
        assert_eq!(chapter.matches("<mmultiscripts>").count(), 2);
        assert_eq!(chapter.matches("<mprescripts></mprescripts>").count(), 2);
        assert_eq!(chapter.matches("<munderover>").count(), 1);
        assert_eq!(
            chapter
                .matches("<menclose notation=\"updiagonalarrow\">")
                .count(),
            2
        );
        assert_eq!(chapter.matches("class=\"fmd-equation-tag\"").count(), 1);
        assert!(chapter.contains("<mtext>(</mtext>") && chapter.contains("<mtext>7</mtext>"));
        assert!(!chapter.contains("<span class=\"math display\">\\["));
        let opf = entry_text(&archive, "OEBPS/content.opf");
        assert_well_formed_xml(&opf);
        assert!(opf.contains("properties=\"mathml\""));
    }
}

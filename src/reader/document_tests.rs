use super::{
    article::{self, Article, Block, Kind, Note, Style, Words},
    atlas::{Atlas, Edit, GUIDE_LABELLED, Remote},
    galley::{self, Column, Galley, Scale, Setter},
    markdown::{self, COLUMNS, DEPTH, PIECES, ROWS, WORDS},
    page::{Page, UNCHANGED, View},
    pieces::{Form, Marker, Prose, Role},
    places,
    target::{self, Spot, Target},
    *,
};
use crate::repository::{
    ChangedFile,
    tests::{opened, private_command},
};
use std::{
    path::{Path, PathBuf},
    time::{Duration, Instant},
};

const CELL: f32 = 7.;

struct Even;

impl Setter for Even {
    fn breaks(&self, words: &Words, _: Role, width: f32) -> Vec<usize> {
        let most = ((width / CELL) as usize).max(1);
        let (mut cuts, mut start, mut space) = (Vec::new(), 0, None);
        for (at, c) in words.text.char_indices() {
            if c == '\n' {
                (start, space) = (at + 1, None);
                cuts.push(start);
                continue;
            }
            if words.text[start..at].chars().count() >= most {
                start = space.take().unwrap_or(at);
                cuts.push(start);
            }
            if c == ' ' {
                space = Some(at + 1);
            }
        }
        cuts
    }

    fn width(&self, words: &Words, _: Role) -> f32 {
        words.text.split('\n').map(|line| line.chars().count()).max().unwrap_or(0) as f32 * CELL
    }
}

fn scale(measure: f32) -> Scale {
    Scale { body: 14., code: 13., code_line: 20., cell: CELL, tab: 4, measure, wide: measure + 200., zoom: 1. }
}

fn prose(source: &str) -> Prose {
    Prose::compose(&markdown::read(source), source, &[])
}

fn texts(prose: &Prose) -> Vec<(Role, &str)> {
    prose.units.iter().map(|unit| (unit.role, &*unit.words.text)).collect()
}

fn nested(blocks: &[Block]) -> usize {
    let within = |block: &Block| match &block.kind {
        Kind::Quote { blocks, .. } => 1 + nested(blocks),
        Kind::List { items, .. } => 1 + items.iter().map(|item| nested(&item.blocks)).max().unwrap_or(0),
        _ => 0,
    };
    blocks.iter().map(within).max().unwrap_or(0)
}

fn counted(blocks: &[Block]) -> usize {
    let within = |block: &Block| match &block.kind {
        Kind::Quote { blocks, .. } => counted(blocks),
        Kind::List { items, .. } => items.iter().map(|item| counted(&item.blocks)).sum(),
        _ => 0,
    };
    blocks.iter().map(|block| 1 + within(block)).sum()
}

#[test]
fn a_document_becomes_blocks_that_hold_blocks() {
    let source = concat!(
        "# Top *note*\n\nPlain **bold** `code` ~~gone~~ [a link](b.md).\n\n",
        "> Quoted\n>\n> - one\n> - two\n>\n>   ```rust\n>   let a = 1;\n>   ```\n\n",
        "3. [x] done\n4. [ ] open\n\n",
        "| A | B |\n| :-: | --: |\n| 1 | `2` |\n\n---\n\n![A hill](hill.png)\n",
    );
    let article = markdown::read(source);
    let kinds: Vec<_> = article.blocks.iter().map(|block| std::mem::discriminant(&block.kind)).collect();
    assert_eq!(kinds.len(), 7);
    let Kind::Heading { level: 1, words } = &article.blocks[0].kind else { panic!("{:?}", article.blocks[0]) };
    assert_eq!((&*words.text, &words.styles), ("Top note", &vec![(4..8, Style { slanted: true, ..Style::default() })]));
    let Kind::Paragraph(words) = &article.blocks[1].kind else { panic!("{:?}", article.blocks[1]) };
    assert_eq!(&*words.text, "Plain bold code gone a link.");
    let styled: Vec<_> = words.styles.iter().map(|(range, style)| (&words.text[range.clone()], style.strong, style.code, style.struck)).collect();
    assert_eq!(styled, [("bold", true, false, false), ("code", false, true, false), ("gone", false, false, true)]);
    assert_eq!((&words.text[words.links[0].range.clone()], words.links[0].to.as_str()), ("a link", "b.md"));
    let Kind::Quote { note: None, blocks } = &article.blocks[2].kind else { panic!("{:?}", article.blocks[2]) };
    let Kind::List { first: None, items, .. } = &blocks[1].kind else { panic!("{:?}", blocks[1]) };
    let Kind::Code { language, from, text } = &items[1].blocks[1].kind else { panic!("{:?}", items[1].blocks) };
    assert_eq!((language.as_deref(), *from, &**text), (Some("rust"), 11, "let a = 1;"));
    let Kind::List { first: Some(3), items, .. } = &article.blocks[3].kind else { panic!("{:?}", article.blocks[3]) };
    assert_eq!(items.iter().map(|item| item.done).collect::<Vec<_>>(), [Some(true), Some(false)]);
    let Kind::Table { aligned, rows } = &article.blocks[4].kind else { panic!("{:?}", article.blocks[4]) };
    assert_eq!((aligned.as_slice(), rows.len()), (&[article::Align::Centre, article::Align::Right][..], 2));
    assert_eq!(article.blocks[5].kind, Kind::Rule);
    let Kind::Picture(words) = &article.blocks[6].kind else { panic!("{:?}", article.blocks[6]) };
    assert_eq!((&*words.text, words.links[0].to.as_str()), ("A hill", "hill.png"));
}

#[test]
fn every_block_knows_the_lines_it_was_written_on() {
    let source = concat!(
        "\u{feff}# L1\r\n\r\nL3\r\nmore\r\n\r\n- L6\r\n  - L7\r\n\r\n    L9\r\n- L10\r\n\r\n> L12\r\n> more\r\n>\r\n> > L15\r\n\r\n",
        "| L17 | x |\r\n|---|---|\r\n| L19 | y |\r\n| L20 | z |\r\n\r\n```\r\nL23\r\nL24\r\n```\r\n\r\n    L27\r\n\r\nL29\r\n===\r\n",
    );
    let prose = prose(source);
    let mut seen = 0;
    for piece in &prose.pieces {
        let words = prose.text(piece.units.start).unwrap();
        let line: u32 = words.split([' ', '\n']).next().unwrap().strip_prefix('L').unwrap().parse().unwrap();
        assert_eq!(if piece.form == Form::Code { piece.from } else { piece.lines.start }, line, "{words}");
        assert!(source.split('\n').nth(line as usize - 1).unwrap().contains(&format!("L{line}")), "{words}");
        seen += 1;
    }
    assert_eq!(seen, 14);
    for line in 1..=30 {
        let at = prose.piece_at(line).unwrap();
        let near = &prose.pieces[at].lines;
        assert!(near.contains(&line) || prose.pieces.iter().all(|piece| !piece.lines.contains(&line)), "line {line} is in {near:?}");
    }
}

#[test]
fn html_is_shown_as_written_and_pictures_by_their_words() {
    let source = concat!(
        "<script>alert('x')</script>\n\n<div onclick=\"go()\">\n\n**kept** <b onmouseover=x>raw</b>\n\n</div>\n\n",
        "![](https://img.example.invalid/a/b.svg?x=1)\n\n[![Build](https://img.example.invalid/s.svg)](https://ci.example.invalid/)\n\n",
        "<!-- a note -->\n\n<details>\n<summary>More</summary>\n</details>\n",
    );
    let prose = prose(source);
    let shown = texts(&prose);
    assert_eq!(shown, [
        (Role::Raw, "<script>alert('x')</script>"),
        (Role::Raw, "<div onclick=\"go()\">"),
        (Role::Body, "kept <b onmouseover=x>raw</b>"),
        (Role::Raw, "</div>"),
        (Role::Caption, "b.svg"),
        (Role::Body, "Build"),
        (Role::Raw, "<!-- a note -->"),
        (Role::Raw, "<details>\n<summary>More</summary>\n</details>"),
    ]);
    let links: Vec<_> = prose.links().map(|(unit, link)| prose.units[unit].words.links[link].to.as_str()).collect();
    assert_eq!(links, ["https://img.example.invalid/a/b.svg?x=1", "https://ci.example.invalid/"]);
}

#[test]
fn alerts_front_matter_and_tasks_keep_their_meaning() {
    let prose = prose("---\ntitle: Map\n---\n\n> [!CAUTION]\n> Mind the edge.\n\n- [x] drawn\n- plain\n\n7. seven\n8. eight\n");
    assert_eq!(texts(&prose), [
        (Role::Code, "title: Map"),
        (Role::Label, Note::Caution.title()),
        (Role::Body, "Mind the edge."),
        (Role::Body, "drawn"),
        (Role::Body, "plain"),
        (Role::Body, "seven"),
        (Role::Body, "eight"),
    ]);
    let markers: Vec<_> = prose.pieces.iter().flat_map(|piece| piece.markers.iter().map(|(_, marker)| *marker)).collect();
    assert_eq!(markers, [Marker::Done(true), Marker::Bullet, Marker::Number(7), Marker::Number(8)]);
}

#[test]
fn a_hostile_document_is_bounded_in_depth_size_and_time() {
    let deep = |mark: &str| mark.repeat(5_000) + "end\n";
    let lists: String = (0..400).map(|depth| format!("{}- item\n", "  ".repeat(depth))).collect();
    let wide = format!("{}\n{}\n{}\n", "|a".repeat(5_000), "|-".repeat(5_000), "|b".repeat(5_000));
    let tall = format!("|a|b|\n|-|-|\n{}", "|1|2|\n".repeat(100_000));
    let mega = 1024 * 1024;
    let many = "one\n\n".repeat(PIECES + 5_000);
    let sources = [
        deep("> "),
        lists,
        wide,
        tall,
        many,
        "[".repeat(mega),
        "![".repeat(mega / 2),
        "*a **b _c ".repeat(mega / 10),
        "`".repeat(mega),
        "`a ``b ```c ".repeat(mega / 12),
        "<a ".repeat(mega / 3),
        "<!-- ".repeat(mega / 5),
        "[a](".repeat(mega / 4),
        "[a]: b\n".repeat(mega / 7),
        "word ".repeat(mega / 5),
        "# ".repeat(mega / 2),
        "**a**".repeat(mega / 5),
    ];
    for source in &sources {
        let started = Instant::now();
        let article = markdown::read(source);
        let prose = Prose::compose(&article, source, &[]);
        let mut galley = Galley::default();
        galley.renew(&prose, 1, scale(460.));
        galley.show(&prose, 0., 900., &Even);
        let (took, about) = (started.elapsed(), &source[..source.len().min(12)]);
        assert!(took < Duration::from_secs(6), "{about:?} took {took:?}");
        assert!(nested(&article.blocks) <= DEPTH, "{about:?} nests {}", nested(&article.blocks));
        assert!(counted(&article.blocks) <= PIECES + DEPTH * 2 + 1, "{about:?} has {} blocks", counted(&article.blocks));
        for piece in &prose.pieces {
            let verbatim = piece.form == Form::Code;
            assert!(verbatim || piece.units.len() <= COLUMNS, "{about:?} has a row of {} cells", piece.units.len());
            assert!(verbatim || piece.units.clone().all(|unit| prose.text(unit).unwrap().len() <= WORDS * 2), "{about:?} has a long text");
        }
    }
    let tables = |source: &str| {
        let blocks = markdown::read(source).blocks;
        blocks.iter().filter(|block| matches!(block.kind, Kind::Table { .. })).count()
    };
    let table = |rows: usize| format!("|a|b|\n|-|-|\n{}", "|1|2|\n".repeat(rows));
    assert_eq!((tables(&table(ROWS - 2)), tables(&table(ROWS + 1))), (1, 0));
    let whole = markdown::read(&table(ROWS + 1));
    assert!(matches!(&whole.blocks[0].kind, Kind::Source(text) if **text == *table(ROWS + 1).trim_end()));
    assert!(markdown::read(&sources[4]).cut && !markdown::read("one\n\ntwo\n").cut);
}

#[test]
fn a_link_leads_only_to_headings_files_and_pages() {
    let from = Path::new("docs/guide.md");
    let file = |path: &str, spot| Target::File { path: PathBuf::from(path), spot };
    for (to, wanted) in [
        ("#contours", Target::Here(Spot::Heading("contours".into()))),
        ("../src/contours.rs", file("src/contours.rs", Spot::Start)),
        ("legend.md#blue%20lines", file("docs/legend.md", Spot::Heading("blue lines".into()))),
        ("./a/../legend.md?plain=1#L12-L14", file("docs/legend.md", Spot::Line(12))),
        ("/README.md", file("README.md", Spot::Start)),
        ("reading%20a%20sheet.md", file("docs/reading a sheet.md", Spot::Start)),
        ("https://maps.example.invalid/a?b#c", Target::Web("https://maps.example.invalid/a?b#c".into())),
        ("//maps.example.invalid/a", Target::Web("https://maps.example.invalid/a".into())),
        ("http://maps.example.invalid", Target::Web("http://maps.example.invalid/".into())),
    ] {
        assert_eq!(target::of(to, from), wanted, "{to}");
    }
    for to in [
        "../../etc/passwd", "..%2f..%2f..%2fetc/passwd", "/../secret", "file:///etc/passwd", "javascript:alert(1)", "JaVaScRiPt:alert(1)",
        "data:text/html,x", "mailto:a@example.invalid", "ssh://host/x", "vscode://open", "x-apple.systempreferences:", "", "?x", "a%00b", "https://",
    ] {
        assert!(matches!(target::of(to, from), Target::Refused(_)), "{to} leads to {:?}", target::of(to, from));
    }
}

#[test]
fn an_anchor_stays_with_its_words_when_lines_move() {
    let before = prose("# Map\n\nSame\n\nA\n\nSame\n\n- one\n- two\n");
    let after = prose("# Map\n\nNew words.\n\nSame\n\nA\n\nMore.\n\nSame\n\n- one\n- two\n");
    for (at, line) in [(0, 1), (1, 5), (2, 7), (3, 11), (4, 13)] {
        let piece = after.anchored(before.pieces[at].anchor).unwrap();
        assert_eq!(after.pieces[piece].lines.start, line, "piece {at}");
    }
    assert!(after.anchored(prose("Gone\n").pieces[0].anchor).is_none());
    let anchors = |blocks: &[Block]| blocks.iter().map(|block| block.anchor).collect::<std::collections::HashSet<_>>().len();
    let repeated: Article = markdown::read("Same\n\nSame\n\nSame\n");
    assert_eq!(anchors(&repeated.blocks), 3);
}

#[test]
fn headings_are_found_by_the_names_links_use() {
    let prose = prose("# Reading & folding\n\n## The *Scale* bar!\n\n## Notes\n\n> ## Notes\n\n## 日本の地図\n");
    let line = |name: &str| prose.named(article::print(&article::slug(name))).map(|piece| prose.pieces[piece].lines.start);
    assert_eq!(line("reading--folding"), Some(1));
    assert_eq!(line("the-scale-bar"), Some(3));
    assert_eq!((line("notes"), line("notes-1")), (Some(5), Some(7)));
    assert_eq!((line("日本の地図"), line("nothing")), (Some(9), None));
}

fn joined(text: &str, column: &Column) -> String {
    let rows = column.rows();
    let mut whole = String::new();
    for row in 0..rows {
        let range = column.range(text, row);
        assert_eq!(column.row_of(range.start), row);
        whole.push_str(&text[range.clone()]);
        if row + 1 < rows && text.as_bytes().get(range.end) == Some(&b'\n') && column.range(text, row + 1).start == range.end + 1 {
            whole.push('\n');
        }
    }
    whole
}

#[test]
fn laid_out_text_keeps_every_character() {
    let long = "Lines join places of the same height and never cross. ".repeat(9);
    let source = format!(
        "# {long}\n\n{long}  \nbroken 日本語の地図 émigré\n\n- {long}\n\n> {long}\n\n```\n\n\tlet {} = 1;\n\n  end\n```\n\n| {long} | b |\n|---|--:|\n| c | {long} |\n\n![{long}](a.png)\n",
        "x".repeat(300)
    );
    let prose = prose(&source);
    for measure in [140., 333., 460.] {
        let mut galley = Galley::default();
        galley.renew(&prose, 1, scale(measure));
        galley.around(&prose, 0, f32::MAX, &Even);
        for (index, piece) in prose.pieces.iter().enumerate() {
            let laid = galley.laid(index).unwrap();
            assert_eq!(laid.columns.len(), piece.units.len());
            for (column, unit) in laid.columns.iter().zip(piece.units.clone()) {
                let text = prose.text(unit).unwrap();
                assert_eq!(joined(text, column), text);
                assert!(column.y + column.height() <= laid.height && column.x + column.width <= laid.left + laid.width + 0.5);
            }
            assert!(index == 0 || galley.top(index) >= galley.top(index - 1) + galley.tall(index - 1));
        }
    }
}

#[test]
fn a_page_stays_still_while_what_is_above_it_is_measured() {
    let source: String = (0..400).map(|nth| format!("{}\n\n", "words ".repeat(1 + nth * 37 % 190))).collect();
    let prose = prose(&source);
    let mut galley = Galley::default();
    galley.renew(&prose, 1, scale(460.));
    galley.around(&prose, 200, 600., &Even);
    let mut top = galley.top(200) - 100.;
    for _ in 0..60 {
        top -= 170.;
        let held = galley.within(top, top + 600.).find(|&index| galley.laid(index).is_some()).unwrap();
        let y = galley.top(held) - top;
        top += galley.show(&prose, top, 600., &Even);
        assert!((galley.top(held) - top - y).abs() < 0.01, "piece {held} moved");
        assert!(galley.within(top, top + 600.).all(|index| galley.laid(index).is_some()));
    }
}

#[test]
fn a_line_of_the_source_is_found_again_where_it_was_drawn() {
    let source = format!("# Map\n\nOne.\n\n```\n{}```\n\nTwo\nthree\nfour\n\n| a | b |\n|---|---|\n| 1 | 2 |\n| 3 | 4 |\n", "let a = 1;\n".repeat(60));
    let prose = prose(&source);
    let mut galley = Galley::default();
    galley.renew(&prose, 1, scale(460.));
    galley.around(&prose, 0, f32::MAX, &Even);
    let mut last = 0.;
    for line in (1..=source.lines().count() as u32).filter(|line| !source.lines().nth(*line as usize - 1).unwrap().is_empty()) {
        let y = galley.line_y(&prose, line).unwrap();
        assert!(y >= last, "line {line} is above the one before it");
        last = y;
        if (6..66).contains(&line) {
            assert_eq!(galley.line_at(&prose, y), Some(line));
        }
    }
    let heading = galley.line_at(&prose, 0.);
    assert_eq!((heading, galley.line_at(&prose, f32::MAX).map(|line| line >= 72)), (Some(1), Some(true)));
}

#[test]
fn columns_share_the_room_without_starving_the_narrow_ones() {
    assert_eq!(galley::shared(&[50., 60.], 200., 44.), [50., 60.]);
    assert_eq!(galley::shared(&[50., 900., 60.], 400., 44.), [50., 290., 60.]);
    assert_eq!(galley::shared(&[500., 900.], 400., 44.), [200., 200.]);
    assert_eq!(galley::shared(&[30., 900., 900.], 60., 44.), [30., 44., 44.][..1].iter().copied().chain([44., 44.]).collect::<Vec<_>>());
}

fn section<'a>(text: &'a str, heading: &str, until: &str) -> &'a str {
    let start = text.find(heading).unwrap();
    let end = text[start..].find(until).map_or(text.len(), |end| start + end);
    text[start..end].trim_end()
}

#[test]
fn a_section_is_copied_as_it_was_written() {
    let source = "Intro.\n\n# Map\n\nA *b*\\\nc\n\n## One\n\n\ttab `x`\n\n```\n# not a heading\n```\n\n### Deep\n\nEnd.  \n\n## Two\n\nLast.\n\n# Next\n";
    let prose = prose(source);
    let piece = |line: u32| prose.pieces.iter().position(|piece| piece.lines.start == line).unwrap();
    assert_eq!(prose.section_text(piece(1)), "Intro.");
    assert_eq!(prose.section_text(piece(3)), section(source, "# Map", "\n# Next"));
    assert_eq!(prose.section_text(piece(8)), section(source, "## One", "\n## Two"));
    assert_eq!(prose.section_text(piece(10)), section(source, "## One", "\n## Two"));
    assert_eq!(prose.section_text(piece(16)), section(source, "### Deep", "\n## Two"));
    assert_eq!(prose.section_text(piece(22)), section(source, "## Two", "\n# Next"));
    let heads: Vec<u32> = prose.pieces.iter().enumerate().filter(|(index, _)| prose.heads(*index)).map(|(_, piece)| piece.lines.start).collect();
    assert_eq!(heads, [3, 8, 16, 20, 24]);
}

fn atlas() -> (tempfile::TempDir, Atlas, Local) {
    let dir = tempfile::tempdir().unwrap();
    let atlas = Atlas::build(dir.path(), Remote::Absent, private_command).unwrap();
    let local = Local::of(&opened(&atlas.root).unwrap());
    (dir, atlas, local)
}

fn read(local: &Local, from: &str, to: &str, path: &str, status: &'static str) -> Page {
    let change = Change { from: from.to_owned(), to: to.to_owned() };
    Page::read(local, &change, &ChangedFile { path: path.into(), status, from: None, submodule: None }, false)
}

#[test]
fn a_preview_holds_the_text_git_keeps_and_never_the_one_on_disk() {
    let (_dir, atlas, local) = atlas();
    std::fs::write(atlas.root.join("docs/guide.md"), "# On disk\n").unwrap();
    let page = read(&local, &atlas.start, &atlas.guide, "docs/guide.md", "Modified");
    let kept = atlas.git(&["show", &format!("{}:docs/guide.md", atlas.guide)]).unwrap();
    let prose = page.prose.as_ref().unwrap();
    assert_eq!((&*prose.source, kept.as_str()), (kept.as_str(), GUIDE_LABELLED));
    assert_eq!((page.shown(View::File, false), page.shown(View::File, true), page.shown(View::Diff, false)), (View::Preview, View::File, View::Diff));
    let contours = prose.named(article::print("contours")).unwrap();
    assert_eq!(prose.section_text(contours), section(&kept, "## Contours", "\n# "));

    let numbered = atlas.git(&["diff", "--unified=0", &atlas.start, &atlas.guide, "--", "docs/guide.md"]).unwrap();
    let starts = numbered.lines().filter_map(|line| line.strip_prefix("@@ ")?.split(' ').nth(1)?.strip_prefix('+'));
    let starts: Vec<u32> = starts.map(|start| start.split(',').next().unwrap().parse().unwrap()).collect();
    let doc = &page.text.as_ref().unwrap().doc;
    let lines: Vec<u32> = page.changes.iter().map(|change| places::row_of(doc, *change).unwrap() as u32 + 1).collect();
    assert_eq!(lines, starts);
    for line in starts {
        assert!(prose.pieces[prose.piece_at(line).unwrap()].mark.is_some(), "line {line} is not marked");
    }
    assert!(prose.pieces[0].mark.is_none());

    let code = read(&local, &atlas.start, &atlas.guide, "src/contours.rs", "Modified");
    assert!(code.prose.is_none() && code.shown(View::Preview, false) == View::File);
}

#[test]
fn a_deleted_document_and_one_left_alone_are_previewed_at_their_revision() {
    let (_dir, atlas, local) = atlas();
    let gone = atlas.commit(80, &[&atlas.guide], &[Edit::remove("docs/guide.md")], "Remove the guide").unwrap();
    let page = read(&local, &atlas.guide, &gone, "docs/guide.md", "Deleted");
    assert_eq!(&*page.prose.as_ref().unwrap().source, atlas.git(&["show", &format!("{}:docs/guide.md", atlas.guide)]).unwrap());
    let other = atlas.commit(83, &[&atlas.guide], &[Edit::write("src/shading.rs", "fn shade() {}\n")], "Shade the hills").unwrap();
    let page = read(&local, &atlas.guide, &other, "docs/guide.md", UNCHANGED);
    assert_eq!(&*page.prose.as_ref().unwrap().source, atlas.git(&["show", &format!("{other}:docs/guide.md")]).unwrap());
    assert_eq!(page.diff.as_ref().unwrap().said.as_deref(), Some("These changes leave this file as it was."));
    assert!(page.changes.is_empty());
    let blank = atlas.commit(81, &[&atlas.guide], &[Edit::write("docs/blank.md", "\n\n"), Edit::write("docs/empty.md", "")], "Add blank pages").unwrap();
    for path in ["docs/blank.md", "docs/empty.md"] {
        let page = read(&local, &atlas.guide, &blank, path, "Added");
        assert!(page.prose.is_none() && page.text.is_ok(), "{path}");
    }
}

#[test]
fn a_very_long_document_says_where_it_goes_on() {
    let (_dir, atlas, local) = atlas();
    let long: String = (0..90_000).map(|row| format!("Line {row}.  \n")).collect();
    let added = atlas.commit(82, &[&atlas.guide], &[Edit::write("docs/long.md", &long)], "Add a long page").unwrap();
    let page = read(&local, &atlas.guide, &added, "docs/long.md", "Added");
    let (sheet, prose) = (page.text.as_ref().unwrap(), page.prose.as_ref().unwrap());
    assert!(sheet.partial && long.starts_with(&*prose.source) && prose.source.ends_with(".  \n"));
    assert_eq!(prose.source.lines().count(), sheet.doc.lines.len());
}

#[test]
fn a_heading_keeps_its_distance_from_all_but_the_heading_above_it() {
    let prose = prose("Text.\n\n## After text\n\n### After a heading\n\nText.\n\n---\n\n### After a rule\n\n```\ncode\n```\n\nText.\n");
    let gap = |line: u32| prose.pieces[prose.piece_at(line).unwrap()].gap;
    assert!(gap(3) > gap(5) && gap(11) > gap(5), "{} {} {}", gap(3), gap(5), gap(11));
    assert!(gap(13) < gap(17) && gap(1) == 0.);
}

#[test]
fn markdown_is_told_by_its_ending() {
    for path in ["a.md", "docs/B.MD", "c.markdown", "d.mkd"] {
        assert!(markdown::written_in(Path::new(path)), "{path}");
    }
    for path in ["md", "a.mdx", "a.txt", "a.md.bak", "README"] {
        assert!(!markdown::written_in(Path::new(path)), "{path}");
    }
}

use super::{
    article::{Cutout, To, Words},
    atlas::{self, Atlas, Edit, Remote},
    breaks,
    brief::Format,
    citing::Reference,
    courier::{Means, Rehearsal},
    galley::{Galley, Scale, Setter},
    html,
    courier::Help,
    limits::LIMITS,
    manifest::Origin,
    material::Material,
    pieces::{Form, Holder, Prose, Role, Seat, Spread},
    places::Side,
    request::{Outgoing, Request},
    story, unseen,
    walkthrough::{Errand, Fault, Walkthrough},
    *,
};
use crate::{
    diff_doc,
    repository::tests::{opened, private_command},
};
use std::{
    path::Path,
    sync::atomic::AtomicBool,
    time::{Duration, Instant},
};

const CELL: f32 = 7.;
const PAYLOAD: &str = "lighthouse";

pub(super) struct Desk {
    _dir: tempfile::TempDir,
    atlas: Atlas,
    local: Local,
}

struct Even;

impl Setter for Even {
    fn breaks(&self, words: &Words, _: Role, width: f32) -> Vec<usize> {
        let (mut cuts, mut start) = (Vec::new(), 0);
        for line in words.text.split('\n') {
            cuts.extend((start > 0).then_some(start));
            let reach = breaks::reach(line, line.char_indices().map(|(at, _)| (at, CELL)));
            cuts.extend(breaks::cuts(line, &reach, width).into_iter().map(|at| start + at));
            start += line.len() + 1;
        }
        cuts
    }

    fn widths(&self, words: &Words, _: Role) -> (f32, f32) {
        let word = words.text.split_whitespace().map(|word| word.chars().count()).max().unwrap_or(0);
        (words.text.chars().count() as f32 * CELL, word as f32 * CELL)
    }
}

impl Desk {
    pub(super) fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let atlas = Atlas::build(dir.path(), Remote::Absent, private_command).unwrap();
        let local = Local::of(&opened(&atlas.root).unwrap());
        Self { _dir: dir, atlas, local }
    }

    pub(super) fn request(&self, format: Format) -> Request {
        self.asked(&Scope::Branch { branch: atlas::FEATURE.into(), base: Base::Ref("refs/heads/main".into()) }, format)
    }

    fn asked(&self, scope: &Scope, format: Format) -> Request {
        let resolved = self.local.resolve(scope, None).unwrap();
        let material = Material::read(&self.local, scope, &resolved, &LIMITS).unwrap();
        let all = material.parts.iter().map(|part| part.key.clone()).collect();
        Outgoing::new(&material, &all, format, &LIMITS).addressed(scope, &resolved, &Rehearsal::pretend(Means::Plan), &material, &LIMITS)
    }

    fn read(&self, request: &Request, text: &str) -> Result<Walkthrough, Fault> {
        Walkthrough::read(&self.local, text, &request.basis(), &AtomicBool::new(false))
    }

    pub(super) fn told(&self, request: &Request) -> Walkthrough {
        self.read(request, &story::atlas(request)).unwrap()
    }

    fn lines(&self, origin: &Origin) -> Vec<String> {
        let text = match origin {
            Origin::Message { oid } => self.atlas.git(&["log", "-1", "--format=%B", oid]),
            Origin::File { side: Side::Old, .. } => self.atlas.git(&["show", &format!("{}:{}", self.atlas.lines, origin.path().unwrap().display())]),
            Origin::File { side: Side::New, .. } => self.atlas.git(&["show", &format!("{}:{}", atlas::FEATURE, origin.path().unwrap().display())]),
        };
        text.unwrap().lines().map(str::to_owned).collect()
    }
}

fn source(request: &Request, path: &str, side: Side) -> String {
    let held = request.manifest.sources().iter().find(|source| source.origin.path() == Some(Path::new(path)) && source.origin.side() == Some(side));
    held.unwrap().id.clone()
}

fn written(article: &str) -> Vec<(String, Option<(usize, usize)>)> {
    let marks = ["source=\"", "(source:"];
    let mut found: Vec<(usize, &str)> = marks.iter().flat_map(|mark| article.match_indices(mark).map(|(at, _)| (at, &article[at + mark.len()..]))).collect();
    found.sort_by_key(|(at, _)| *at);
    let read = |rest: &str| {
        let held = rest.split(['"', ')']).next().unwrap().to_owned();
        let (id, lines) = held.split_once('#').map_or((held.as_str(), None), |(id, lines)| (id, Some(lines)));
        let number = |text: &str| text.trim_start_matches('L').parse::<usize>().unwrap();
        (id.to_owned(), lines.map(|lines| lines.split_once('-').map_or_else(|| (number(lines), number(lines)), |(from, to)| (number(from), number(to)))))
    };
    found.into_iter().map(|(_, rest)| read(rest)).collect()
}

fn texts(prose: &Prose) -> Vec<(Role, &str)> {
    prose.units.iter().map(|unit| (unit.role, &*unit.words.text)).collect()
}

fn page(prose: &Prose) -> String {
    texts(prose).into_iter().map(|(_, text)| text).collect::<Vec<_>>().join("\n")
}

fn inert(told: &Walkthrough) {
    for link in told.prose.units.iter().flat_map(|unit| &unit.words.links) {
        assert!(matches!(link.to, To::Cite(_) | To::Source(_)), "{:?}", link.to);
        assert!(!link.picture);
    }
}

fn citations(told: &Walkthrough) -> Vec<usize> {
    told.prose.links().filter_map(|(unit, link)| told.cite_at(unit, link)).collect()
}

fn shown(told: &mut Walkthrough, occurrence: usize) -> Vec<(Option<(diff_doc::Kind, u32)>, String)> {
    assert_eq!(told.toggle(occurrence), Some(true));
    let panel = told.prose.panels.iter().find(|panel| panel.holder == Holder::Evidence).unwrap().pieces.clone();
    let mut rows = Vec::new();
    for piece in &told.prose.pieces[panel] {
        let text = told.prose.text(piece.units.start).unwrap();
        match told.prose.passages.get(&piece.units.start) {
            Some(passage) => rows.extend(passage.rows.iter().zip(text.lines()).map(|((kind, number), line)| (Some((*kind, number.unwrap())), line.to_owned()))),
            None if !piece.insets.is_empty() && told.prose.units[piece.units.start].role == Role::Body => rows.extend(text.lines().map(|line| (None, line.to_owned()))),
            None => {}
        }
    }
    assert_eq!(told.toggle(occurrence), Some(false));
    rows
}

#[test]
fn every_citation_in_both_articles_shows_the_lines_git_has() {
    let desk = Desk::new();
    let articles: [(Format, fn(&Request) -> String); 3] = [(Format::Html, story::atlas), (Format::Html, story::other), (Format::Markdown, story::atlas)];
    for (format, article) in articles {
        let request = desk.request(format);
        let article = article(&request);
        let mut told = desk.read(&request, &article).unwrap();
        let cited = citations(&told);
        let references = written(&article);
        assert!(!told.cut && !page(&told.prose).contains("unavailable"), "{format:?}");
        assert_eq!(cited.len(), references.len());
        assert!(cited.len() >= 10, "{format:?} cites {}", cited.len());
        for (occurrence, (id, lines)) in cited.into_iter().zip(references) {
            let source = request.manifest.sources().iter().find(|source| source.id == id).unwrap();
            let (from, to) = lines.unwrap();
            let git = desk.lines(&source.origin);
            let gone = if source.origin.side() == Some(Side::Old) { diff_doc::Kind::Added } else { diff_doc::Kind::Deleted };
            let rows = shown(&mut told, occurrence);
            let kept: Vec<_> = rows.into_iter().filter(|(row, _)| row.is_none_or(|(kind, _)| kind != gone)).collect();
            let numbers: Vec<u32> = kept.iter().filter_map(|(row, _)| row.map(|(_, number)| number)).collect();
            assert!(numbers.is_empty() || numbers.into_iter().eq(from as u32..=to as u32), "{id} {from} to {to}");
            assert_eq!(kept.into_iter().map(|(_, text)| text).collect::<Vec<_>>(), git[from - 1..to], "{id} {from} to {to}");
        }
    }
}

#[test]
fn both_articles_have_three_sections_and_the_designed_one_is_richer() {
    let desk = Desk::new();
    let [html, markdown] = Format::ALL.map(|format| desk.told(&desk.request(format)));
    let named = ["Which contours get a label?", "What is tested, and what is only likely", "The map explains itself"];
    for told in [&html, &markdown] {
        assert_eq!(told.sections.iter().map(|section| section.title.as_str()).collect::<Vec<_>>(), named);
        let cited: Vec<usize> = citations(told);
        assert!(cited.is_sorted(), "citations are counted in reading order");
        inert(told);
    }
    let holders: Vec<Holder> = html.prose.panels.iter().map(|panel| panel.holder).collect();
    assert_eq!(holders, [Cutout::Key, Cutout::Example, Cutout::Inference, Cutout::Gap, Cutout::Pull].map(Holder::Cutout));
    assert_eq!(html.prose.groups.iter().map(|group| (group.spread, group.lanes)).collect::<Vec<_>>(), [(Spread::Facts, 4), (Spread::Compared, 2), (Spread::Columns, 2)]);
    assert!(markdown.prose.panels.is_empty() && markdown.prose.groups.is_empty());
    let roles = |told: &Walkthrough| told.prose.units.iter().map(|unit| format!("{:?}", unit.role)).collect::<std::collections::BTreeSet<_>>().len();
    assert!(roles(&html) >= roles(&markdown) + 6, "{} and {}", roles(&html), roles(&markdown));
}

#[test]
fn the_before_side_is_quoted_from_before_and_the_after_side_from_after() {
    let desk = Desk::new();
    let request = desk.request(Format::Html);
    let (old, new) = (source(&request, "src/contours.rs", Side::Old), source(&request, "src/contours.rs", Side::New));
    let told = desk.read(&request, &format!("<figure class=\"compare\"><div><pre data-source=\"{old}#L9-L12\"></pre></div><div><pre data-source=\"{new}#L11-L14\">ignored {PAYLOAD}</pre></div></figure>")).unwrap();
    let code: Vec<&str> = told.prose.pieces.iter().filter(|piece| piece.form == Form::Excerpt).map(|piece| told.prose.text(piece.units.start).unwrap()).collect();
    let git = |at: &str, from: usize, to: usize| desk.atlas.git(&["show", &format!("{at}:src/contours.rs")]).unwrap().lines().skip(from - 1).take(to + 1 - from).collect::<Vec<_>>().join("\n");
    assert_eq!(code, [git(&desk.atlas.lines, 9, 12), git(atlas::FEATURE, 11, 14)]);
    assert!(!page(&told.prose).contains(PAYLOAD));
    let tips: Vec<String> = citations(&told).into_iter().map(|at| told.tip(&To::Cite(at)).unwrap()).collect();
    assert_eq!(tips, ["src/contours.rs, lines 9 to 12, before these changes", "src/contours.rs, lines 11 to 14, after these changes"]);
}

#[test]
fn an_opened_citation_leads_to_the_side_it_names() {
    let desk = Desk::new();
    let request = desk.request(Format::Markdown);
    let (old, new) = (source(&request, "src/contours.rs", Side::Old), source(&request, "src/contours.rs", Side::New));
    let guide = source(&request, "docs/guide.md", Side::New);
    let mut told = desk.read(&request, &format!("[a](source:{old}#L10) [b](source:{new}#L12-L13) [c](source:{guide}#L7)")).unwrap();
    let mut seen = Vec::new();
    for occurrence in 0..3 {
        told.toggle(occurrence);
        let mut errands = Vec::new();
        for (unit, link) in told.prose.links().collect::<Vec<_>>() {
            let held = &told.prose.units[unit].words;
            if let To::Source(at) = held.links[link].to {
                let Errand::Read { at, file, view, place, .. } = told.errand(at).unwrap();
                assert_eq!(*at, At::Together);
                errands.push((held.text[held.links[link].range.clone()].to_owned(), file.clone().unwrap().display().to_string(), *view, *place));
            }
        }
        seen.push(errands);
        told.toggle(occurrence);
    }
    let row = |label: &str, path: &str, view, line, old| (label.to_owned(), path.to_owned(), view, Some(places::Place::at(line, old)));
    assert_eq!(seen[0], [row("Read the diff", "src/contours.rs", View::Diff, 10, true)]);
    assert_eq!(seen[1], [row("Read the file", "src/contours.rs", View::File, 12, false), row("Read the diff", "src/contours.rs", View::Diff, 12, false)]);
    assert_eq!(seen[2], [row("Open the document", "docs/guide.md", View::File, 7, false), row("Read the diff", "docs/guide.md", View::Diff, 7, false)]);
}

#[test]
fn a_made_up_citation_is_unavailable_and_leads_nowhere() {
    let desk = Desk::new();
    for format in Format::ALL {
        let request = desk.request(format);
        let good = source(&request, "src/contours.rs", Side::New);
        let other = {
            let picks = desk.asked(&Scope::Commits([desk.atlas.start.clone()].into_iter().collect()), format);
            let known: Vec<&str> = request.manifest.sources().iter().map(|source| source.id.as_str()).collect();
            picks.manifest.sources().iter().map(|source| source.id.clone()).find(|id| !known.contains(&id.as_str())).unwrap()
        };
        let cases = [
            (format!("{good}#L12"), None),
            ("src/contours.rs#L12".to_owned(), Some("The article names a source that was never handed out.")),
            (format!("{good}#Ltwelve"), Some("The article names a source that was never handed out.")),
            (format!("{good}#L12-"), Some("The article names a source that was never handed out.")),
            (format!("{other}#L1"), Some("The article names a source that was not part of what was sent.")),
            (format!("{good}#L400"), Some("The article names lines that were not part of what was sent.")),
            (format!("{good}#L14-L12"), Some("The article names lines that were not part of what was sent.")),
        ];
        let text: String = cases.iter().map(|(to, _)| match format {
            Format::Html => format!("<p>A claim.<cite source=\"{to}\"></cite></p>"),
            Format::Markdown => format!("[A claim](source:{to}).\n\n"),
        }).collect();
        let mut told = desk.read(&request, &text).unwrap();
        let cited = citations(&told);
        assert_eq!(cited.len(), cases.len());
        let before = page(&told.prose);
        assert_eq!((before.matches("[1]").count(), before.matches("[unavailable]").count()), (1, cases.len() - 1));
        for (occurrence, (to, mistake)) in cited.into_iter().zip(cases) {
            assert_eq!(told.mistake(occurrence), mistake, "{to}");
            if mistake.is_some() {
                assert_eq!(told.toggle(occurrence), None);
                assert!(told.tip(&To::Cite(occurrence)).unwrap().starts_with("This source is unavailable."));
                assert_eq!(page(&told.prose), before);
            }
        }
    }
}

#[test]
fn an_answer_that_cannot_be_shown_is_refused_with_its_reason() {
    let desk = Desk::new();
    let [html, markdown] = Format::ALL.map(|format| desk.request(format));
    let id = source(&html, "src/contours.rs", Side::New);
    let cite = format!("<cite source=\"{id}#L12\"></cite>");
    let long = "word ".repeat(450);
    let cases = [
        (&html, " \n\u{feff}".to_owned(), Fault::Empty),
        (&html, "```html\n\n```".to_owned(), Fault::Empty),
        (&html, "<article><script>alert(1)</script></article>".to_owned(), Fault::Empty),
        (&html, format!("# A title\n\n[A claim](source:{id}#L12)"), Fault::Wrong(Format::Html)),
        (&html, "I cannot help with that.".to_owned(), Fault::Wrong(Format::Html)),
        (&html, "{\"title\": \"A title\"}".to_owned(), Fault::Wrong(Format::Html)),
        (&html, format!("<article><p>A claim.{cite}</p>"), Fault::Cut),
        (&html, format!("<p>A claim.{cite}</p><p cla"), Fault::Cut),
        (&html, format!("```html\n<p>A claim.{cite}</p>"), Fault::Cut),
        (&html, format!("<p>{}{cite}</p>", "x".repeat(LIMITS.article)), Fault::Large),
        (&html, format!("<p>A claim.{cite}</p>{}", "<p>a".repeat(10_500)), Fault::Large),
        (&html, format!("<p>{long}{cite}</p>"), Fault::Shapeless),
        (&html, "<h1>A title</h1><p>A claim.</p>".to_owned(), Fault::Ungrounded(0)),
        (&html, "<h1>A title</h1><p>A claim.<cite source=\"a1b2c#L1\"></cite></p>".to_owned(), Fault::Ungrounded(1)),
        (&markdown, String::new(), Fault::Empty),
        (&markdown, format!("<article><p>A claim.{cite}</p></article>"), Fault::Wrong(Format::Markdown)),
        (&markdown, format!("<!DOCTYPE html><p>A claim.{cite}</p>"), Fault::Wrong(Format::Markdown)),
        (&markdown, format!("[A claim](source:{id}#L12)\n\n```rust\nlet a = 1;"), Fault::Cut),
        (&markdown, "# A title\n\nA claim.".to_owned(), Fault::Ungrounded(0)),
        (&markdown, format!("# A title\n\n`[A claim](source:{id}#L12)`"), Fault::Ungrounded(0)),
    ];
    for (request, text, fault) in cases {
        let told = desk.read(request, &text);
        assert_eq!(told.err(), Some(fault), "{}", text.chars().take(80).collect::<String>());
        let told = fault.told(&text);
        assert!(told.text.starts_with("No article can be shown. ") && told.text.contains("toward your usage") && told.text.contains("another model"), "{}", told.text);
        assert_eq!((told.help, told.answer.as_deref()), (Some(Help::Model), Some(&*text).filter(|text| text.contains(|c: char| c.is_ascii()) && !text.trim_matches([' ', '\n', '\u{feff}']).is_empty())));
    }
    let key = format!("sk-proj-{}", "a1".repeat(30));
    let told = Fault::Wrong(Format::Html).told(&format!("I cannot see\n any changes. {key} {}", "word ".repeat(100)));
    assert!(told.text.contains("It begins: “I cannot see any changes. [hidden] word"), "{}", told.text);
    assert!(told.text.chars().count() < 600 && told.text.contains("…”"), "{}", told.text);
    assert!(Fault::Ungrounded(3).text().contains("3 references, and none of them matches"));
}

#[test]
fn one_fence_around_the_whole_answer_is_taken_off() {
    let desk = Desk::new();
    for (format, names) in [(Format::Html, ["html", "HTML", ""].as_slice()), (Format::Markdown, &["markdown", "md"])] {
        let request = desk.request(format);
        let article = story::atlas(&request);
        let plain = page(&desk.read(&request, &article).unwrap().prose);
        for name in names {
            let told = desk.read(&request, &format!("\n```{name}\n{article}```\n")).unwrap();
            assert_eq!(page(&told.prose), plain, "{name}");
        }
    }
}

#[test]
fn hostile_html_loses_its_effects_and_its_contents() {
    let desk = Desk::new();
    let request = desk.request(Format::Html);
    let id = source(&request, "src/contours.rs", Side::New);
    let dropped = [
        "<script>X</script>", "<style>X{}</style>", "<iframe src=\"https://x.invalid\">X</iframe>", "<object data=\"file:///etc/passwd\">X</object>",
        "<embed src=\"X\">", "<form action=\"https://x.invalid\"><input value=\"X\"><button>X</button></form>", "<svg onload=\"X\"><text>X</text><script>X</script></svg>",
        "<math><mtext>X</mtext></math>", "<template><p>X</p></template>", "<textarea>X</textarea>", "<select><option>X</option></select>", "<noscript>X</noscript>",
        "<video src=\"file:///X\">X</video>", "<audio>X</audio>", "<picture><source srcset=\"X\"><img src=\"https://x.invalid/X\" alt=\"X\"></picture>",
        "<link rel=\"stylesheet\" href=\"X\">", "<meta http-equiv=\"refresh\" content=\"0;url=X\">", "<base href=\"X\">", "<!-- X -->", "<?X ?>", "<title>X</title>",
        "<map><area href=\"X\"></map>", "<canvas>X</canvas>", "<dialog open>X</dialog>", "<xmp>X</xmp>",
    ];
    for hostile in dropped {
        let text = format!("<p>Before</p>{}<p>After.<cite source=\"{id}#L12\"></cite></p>", hostile.replace('X', PAYLOAD));
        let told = desk.read(&request, &text).unwrap();
        assert!(!page(&told.prose).contains(PAYLOAD) && !told.prose.source.contains(PAYLOAD), "{hostile}");
        assert_eq!(texts(&told.prose), [(Role::Body, "Before"), (Role::Body, "After.\u{a0}[1]")], "{hostile}");
        inert(&told);
    }
    let links = [
        "https://x.invalid", "javascript:alert(1)", "file:///etc/passwd", "data:text/html,x", "fastkraken://run", "/bin/sh", "../../secret", "#top", "mailto:a@x.invalid", "//x.invalid",
    ];
    for to in links {
        let text = format!("<p onclick=\"{to}\" style=\"background:url({to})\">Press <a href=\"{to}\" target=\"_top\" onclick=\"{to}\">here</a>.<cite source=\"{id}#L12\"></cite></p>");
        let mut told = desk.read(&request, &text).unwrap();
        assert_eq!(page(&told.prose), "Press here.\u{a0}[1]", "{to}");
        told.toggle(0);
        inert(&told);
        let lost = desk.read(&request, &format!("<p>A<cite source=\"{to}\"></cite> B<cite source=\"{id}#L12\"></cite><a href=\"source:{to}\">C</a></p><pre data-source=\"{to}\"></pre>")).unwrap();
        inert(&lost);
        let cited = citations(&lost);
        assert_eq!(cited.iter().filter(|at| lost.mistake(**at).is_some()).count(), cited.len() - 1, "{to}");
        assert_eq!(cited.len(), 4);
    }
}

#[test]
fn hostile_markdown_is_words_and_nothing_else() {
    let desk = Desk::new();
    let request = desk.request(Format::Markdown);
    let id = source(&request, "src/contours.rs", Side::New);
    let text = format!(
        concat!(
            "[A claim](source:{}#L12). <script>alert(1)</script> <a href=\"https://x.invalid\">raw</a>\n\n",
            "<iframe src=\"file:///etc/passwd\"></iframe>\n\n",
            "[web](https://x.invalid) [run](javascript:alert(1)) [file](file:///etc/passwd) [up](../../secret) [top](#top) [kept][name] <https://x.invalid/auto> https://x.invalid/bare\n\n",
            "![a picture](https://x.invalid/track.png)\n\n![local](file:///etc/passwd)\n\n",
            "- [ ] [task](source:../../etc/passwd)\n\n| [cell](https://x.invalid) |\n| --- |\n| [cell](source:nope) |\n\n",
            "[name]: https://x.invalid/named\n"
        ),
        id
    );
    let mut told = desk.read(&request, &text).unwrap();
    inert(&told);
    let shown = page(&told.prose);
    for words in ["<script>alert(1)</script>", "<a href=\"https://x.invalid\">raw</a>", "<iframe src=\"file:///etc/passwd\"></iframe>", "web run file up top kept", "a picture"] {
        assert!(shown.contains(words), "{words} is shown as words in {shown}");
    }
    let cited = citations(&told);
    assert_eq!(cited.iter().map(|at| told.mistake(*at).is_none()).collect::<Vec<_>>(), [true, false, false]);
    told.toggle(cited[0]);
    inert(&told);
}

#[test]
fn untidy_html_still_gives_a_pleasant_page() {
    let desk = Desk::new();
    let request = desk.request(Format::Html);
    let id = source(&request, "src/contours.rs", Side::New);
    let text = format!(
        concat!(
            "<html><body><main class='page'><h1>A title</h1><p class='Stand-First'>Opening<p>Loose <b>bold <i>both</b> slanted</i> text",
            "<center>Middle</center><font color=red>Coloured</font>",
            "<h2 class=big>One</h2><div class='card shiny'>Boxed<p>inner</p></div>",
            "<aside class='thought'>Aside</aside><aside class='KEY_IDEA'><h4>Key idea</h4><p>Remember.</aside>",
            "<div class=columns><div>a</div><div>b</div><div>c</div><div>d</div></div>",
            "<ul><li>first<li>second</ul><blink>odd</blink>",
            "<h1>Again</h1><p>Claim<cite source='{}#l12'></cite>, then more<sup>2</sup></p></main>"
        ),
        id
    );
    let told = desk.read(&request, &text).unwrap();
    let wanted = [
        (Role::Title, "A title"), (Role::Standfirst, "Opening"), (Role::Body, "Loose bold both slanted text"), (Role::Body, "Middle"), (Role::Body, "Coloured"), (Role::Kicker, "1"),
        (Role::Heading(1), "One"), (Role::Body, "Boxed"), (Role::Body, "inner"), (Role::Body, "Aside"), (Role::Tag, "Key idea"), (Role::Body, "Remember."),
        (Role::Body, "a"), (Role::Body, "b"), (Role::Body, "c"), (Role::Body, "d"), (Role::Body, "first"), (Role::Body, "second"), (Role::Body, "odd"), (Role::Kicker, "2"),
        (Role::Heading(1), "Again"), (Role::Body, "Claim\u{a0}[1], then more2"),
    ];
    assert_eq!(texts(&told.prose), wanted);
}

#[test]
fn an_endless_or_bottomless_answer_is_bounded() {
    let desk = Desk::new();
    let request = desk.request(Format::Html);
    let id = source(&request, "src/contours.rs", Side::New);
    let claim = format!("<p>A claim.<cite source=\"{id}#L12\"></cite></p>");
    let started = Instant::now();
    for tag in ["div", "b", "ul><li", "blockquote", "aside class=gap", "table><tr><td", "section"] {
        let deep = format!("{claim}{}deep", format!("<{tag}>").repeat(4_000));
        match desk.read(&request, &deep) {
            Ok(told) => assert!(page(&told.prose).contains("deep"), "{tag} keeps its words"),
            Err(fault) => assert_eq!(fault, Fault::Large, "{tag}"),
        }
    }
    let wide = format!("{claim}<table>{}</table>", format!("<tr>{}</tr>", "<td>x</td>".repeat(20)).repeat(100));
    let told = desk.read(&request, &wide).unwrap();
    assert!(told.cut, "the page says that something is missing");
    assert_eq!(told.prose.grids[0].aligned.len(), 8);
    assert_eq!(told.prose.grids[0].pieces.len(), 61);
    let many = format!("<p>{}</p>", format!("<cite source=\"{id}#L12\"></cite>").repeat(1_500));
    assert_eq!(citations(&desk.read(&request, &many).unwrap()).len(), 1_500);
    assert!(html::read(&"<".repeat(60_000)).is_err());
    assert!(started.elapsed() < Duration::from_secs(20), "{:?}", started.elapsed());
}

#[test]
fn characters_that_cannot_be_seen_are_taken_out_of_the_article() {
    let desk = Desk::new();
    for format in Format::ALL {
        let request = desk.request(format);
        let id = source(&request, "src/contours.rs", Side::New);
        let claim = "A\u{202e}\u{200b} cla\u{ad}im \u{1f469}\u{200d}\u{1f52c} \u{2764}\u{fe0f}";
        let text = match format {
            Format::Html => format!("<p>{claim}<cite source=\"{id}#L12\"></cite></p>"),
            Format::Markdown => format!("{claim} [seen](source:{id}#L12)"),
        };
        let told = desk.read(&request, &text).unwrap();
        assert!(page(&told.prose).starts_with("A claim \u{1f469}\u{200d}\u{1f52c} \u{2764}\u{fe0f}"), "{:?}", page(&told.prose));
    }
}

#[test]
fn joiners_and_pictures_that_belong_to_a_word_are_not_hidden() {
    let hidden = |text: &str| unseen::hidden(text).into_iter().map(|range| text[range].chars().next().unwrap() as u32).collect::<Vec<_>>();
    for kept in ["\u{2764}\u{fe0f}", "1\u{fe0f}\u{20e3}", "\u{1f468}\u{200d}\u{1f469}\u{200d}\u{1f467}", "\u{1f3f3}\u{fe0f}\u{200d}\u{1f308}", "\u{1f44b}\u{1f3fd}\u{200d}\u{1f52c}", "\u{645}\u{6cc}\u{200c}\u{62e}\u{648}\u{627}\u{647}\u{645}", "\u{915}\u{94d}\u{200d}\u{937}"] {
        assert_eq!(hidden(kept), Vec::<u32>::new(), "{kept:?}");
    }
    for (text, found) in [
        ("a\u{fe0f}b", vec![0xfe0f]), ("1\u{fe0f}2", vec![0xfe0f]), ("let\u{200d}a", vec![0x200d]), ("ab\u{200c}cd", vec![0x200c]), ("\u{645}\u{200c}a", vec![0x200c]),
        ("\u{2764}\u{fe0f}\u{fe0f}", vec![0xfe0f]), ("\u{1f468}\u{200d}", vec![0x200d]), ("\u{202e}x\u{2069}", vec![0x202e, 0x2069]), ("a\u{e0041}", vec![0xe0041]),
    ] {
        assert_eq!(hidden(text), found, "{text:?}");
    }
}

#[test]
fn a_reference_is_an_id_and_perhaps_lines() {
    let read = |text: &str| Reference::read(text).map(|held| (held.id, held.lines, held.whole));
    assert_eq!(read("source:a1b2c#L10-L24"), Some(("a1b2c".into(), Some(10..=24), true)));
    assert_eq!(read(" source:a1b2c#L10 "), Some(("a1b2c".into(), Some(10..=10), true)));
    assert_eq!(read("source:a1b2c#10-24"), Some(("a1b2c".into(), Some(10..=24), true)));
    assert_eq!(read("source:a1b2c"), Some(("a1b2c".into(), None, true)));
    assert_eq!(read("source:a1b2c#top"), Some(("a1b2c".into(), None, false)));
    assert_eq!(read("source:a1b2c#L99999999999"), Some(("a1b2c".into(), None, false)));
    assert_eq!(read("https://x.invalid"), None);
}

fn scale(width: f32, body: f32) -> Scale {
    let (measure, beside) = (body * 35., body * 15.5);
    let sides = measure + beside + body * 2.4;
    let margin = if width >= sides { beside } else { 0. };
    Scale { body, code: 13., code_line: 20., cell: CELL, tab: 4, measure: measure.min(width), wide: if margin > 0. { sides } else { width.min(measure * 1.3) }, zoom: 1., numbers: true, margin, beyond: 0. }
}

fn laid(prose: &Prose, scale: Scale) -> Galley {
    let mut galley = Galley::default();
    galley.renew(prose, 1, scale);
    for _ in 0..3 {
        galley.show(prose, 0., 1_000_000., &Even);
    }
    galley
}

fn plates(prose: &Prose, galley: &Galley) -> Vec<(usize, [f32; 4])> {
    let held = (0..prose.pieces.len()).filter_map(|index| {
        let (laid, top) = (galley.laid(index)?, galley.top(index));
        Some((index, [laid.left, top, laid.left + laid.room.max(1.), top + laid.height]))
    });
    held.collect()
}

#[test]
fn nothing_overlaps_or_leaves_the_page_at_any_width_or_size() {
    let desk = Desk::new();
    let mut told = desk.told(&desk.request(Format::Html));
    for opened in [false, true] {
        if opened {
            citations(&told).into_iter().step_by(3).for_each(|at| assert_eq!(told.toggle(at), Some(true)));
        }
        for width in [320., 480., 640., 800., 1000., 1400.] {
            for body in [12., 15., 20., 26.] {
                let scale = scale(width, body);
                let galley = laid(&told.prose, scale);
                let plates = plates(&told.prose, &galley);
                assert_eq!(plates.len(), told.prose.pieces.len());
                for (nth, (a, one)) in plates.iter().enumerate() {
                    let role = told.prose.units.get(told.prose.pieces[*a].units.start).map(|unit| unit.role);
                    assert!(one[0] >= 0. && one[2] <= scale.wide.max(1.) + 160., "{role:?} reaches {one:?} in {}", scale.wide);
                    for (b, two) in &plates[nth + 1..] {
                        let apart = one[2] <= two[0] + 0.5 || two[2] <= one[0] + 0.5 || one[3] <= two[1] + 0.5 || two[3] <= one[1] + 0.5;
                        assert!(apart, "{a} {one:?} and {b} {two:?} overlap at {width} and {body}");
                    }
                }
            }
        }
    }
}

#[test]
fn columns_stand_beside_each_other_when_there_is_room_and_below_each_other_when_there_is_not() {
    let desk = Desk::new();
    let told = desk.told(&desk.request(Format::Html));
    let prose = &told.prose;
    let columns = prose.groups.iter().position(|group| group.spread == Spread::Columns).unwrap();
    let firsts: Vec<usize> = (0..2).map(|lane| prose.pieces.iter().position(|piece| piece.seat == Seat::Lane { group: columns, lane }).unwrap()).collect();
    let heads: Vec<&str> = firsts.iter().map(|piece| prose.text(prose.pieces[*piece].units.start).unwrap()).collect();
    assert_eq!(heads, ["Tested", "Not tested"]);
    let at = |width: f32, body: f32| {
        let galley = laid(prose, scale(width, body));
        firsts.iter().map(|piece| (galley.laid(*piece).unwrap().left, galley.top(*piece))).collect::<Vec<_>>()
    };
    for (width, body, beside) in [(1000., 15., true), (640., 15., true), (420., 15., false), (640., 24., false), (320., 12., false)] {
        let places = at(width, body);
        assert_eq!((places[0].1 == places[1].1, places[0].0 < places[1].0), (beside, beside), "{width} and {body}: {places:?}");
        assert!(beside || places[0].1 < places[1].1);
    }
    let narrow = laid(prose, scale(420., 15.));
    let tops: Vec<f32> = (0..prose.pieces.len()).map(|piece| narrow.top(piece)).collect();
    let stacked = tops.windows(2).enumerate().filter(|(index, _)| !matches!(prose.pieces[index + 1].form, Form::Fact)).all(|(_, pair)| pair[0] <= pair[1]);
    assert!(stacked, "with one column the page runs in document order: {tops:?}");
}

#[test]
fn a_cutout_stands_beside_its_paragraph_or_right_below_it() {
    let desk = Desk::new();
    let told = desk.told(&desk.request(Format::Html));
    let prose = &told.prose;
    let panel = prose.panels.iter().find(|panel| panel.holder == Holder::Cutout(Cutout::Key)).unwrap();
    let (first, before) = (panel.pieces.start, panel.pieces.start - 1);
    let wide = laid(prose, scale(1000., 15.));
    assert!(wide.laid(first).unwrap().left > wide.laid(before).unwrap().left + scale(1000., 15.).measure);
    let lead = scale(1000., 15.).lead(&prose.pieces[first]);
    assert_eq!(wide.top(first) - lead, wide.top(before));
    let narrow = laid(prose, scale(420., 15.));
    assert!(narrow.top(first) - lead > narrow.top(before) + narrow.tall(before) + 8., "with air between them");
    assert!(prose.panels.iter().filter(|panel| matches!(prose.pieces[panel.pieces.start].seat, Seat::Margin(_))).count() >= 3);
    let (_, told) = desk.html(&format!("<p>A claim.<cite source=\"@#L12\"></cite></p><aside class=\"inference\"><p>{}</p></aside><p>A short one.</p><aside class=\"gap\"><p>Nothing says.</p></aside>", "Some more words. ".repeat(12)));
    let prose = &told.prose;
    let gap = prose.panels.iter().find(|panel| panel.holder == Holder::Cutout(Cutout::Gap)).unwrap();
    assert_eq!(prose.pieces[gap.pieces.start].seat, Seat::Main, "a second cutout waits for the first to end");
}

#[test]
fn opening_a_citation_leaves_every_paragraph_where_it_can_be_found() {
    let desk = Desk::new();
    for format in Format::ALL {
        let mut told = desk.told(&desk.request(format));
        let before: Vec<_> = told.prose.pieces.iter().map(|piece| piece.anchor).collect();
        let unique: std::collections::HashSet<_> = told.prose.pieces.iter().filter(|piece| !matches!(piece.form, Form::Row { .. })).map(|piece| format!("{:?}", piece.anchor)).collect();
        assert!(unique.len() * 10 > before.len() * 7, "{} of {}", unique.len(), before.len());
        for occurrence in citations(&told) {
            let (unit, link) = told.spot_of(occurrence).unwrap();
            let piece = told.prose.units[unit].piece;
            let ((anchor, into), text) = (told.prose.anchor_at(told.prose.pieces[piece].lines.start).unwrap(), told.prose.units[unit].words.text.clone());
            assert_eq!(told.toggle(occurrence), Some(true));
            let found = told.prose.piece_at(told.prose.line_of(anchor, into).unwrap()).unwrap();
            let units = told.prose.pieces[found].units.clone();
            assert!(told.prose.units[units].iter().any(|unit| unit.words.text == text), "{text}");
            assert_eq!(told.prose.pieces.iter().filter(|piece| before.contains(&piece.anchor)).count(), before.len());
            let evidence = told.prose.panels.iter().find(|panel| panel.holder == Holder::Evidence).unwrap();
            assert!(evidence.pieces.start > piece, "what was cited follows the claim");
            assert_eq!(told.spot_of(occurrence), Some((unit, link)));
            assert_eq!(told.toggle(occurrence), Some(false));
            assert_eq!(told.prose.pieces.iter().map(|piece| piece.anchor).collect::<Vec<_>>(), before);
        }
    }
}

#[test]
fn the_text_behind_the_page_follows_its_reading_order() {
    let desk = Desk::new();
    let told = desk.told(&desk.request(Format::Html));
    let source = told.prose.source.to_string();
    let mut past = 0;
    for unit in told.prose.units.iter().filter(|unit| !matches!(unit.role, Role::Code | Role::Kicker | Role::Tag)) {
        let start: String = unit.words.text.split(['\u{a0}', '[']).next().unwrap().to_owned();
        let at = source[past..].find(start.trim()).unwrap_or_else(|| panic!("{start:?} is out of order"));
        past += at;
    }
    let lines: Vec<&str> = source.lines().collect();
    for piece in told.prose.pieces.iter().filter(|piece| piece.form == Form::Text && told.prose.units[piece.units.start].role == Role::Body) {
        let text = &told.prose.units[piece.units.start].words.text;
        let first: String = text.chars().take_while(|c| !matches!(c, '\u{a0}' | '[')).take(24).collect();
        assert!(lines[piece.lines.start as usize - 1].contains(first.trim()), "{first:?} is on line {}", piece.lines.start);
    }
    assert!(source.contains("[src/contours.rs, lines 16 to 20, after these changes]"), "a copied claim names its source in words");
    let section = told.prose.section_text(told.sections[2].piece);
    assert!(section.starts_with("## The map explains itself") && !section.contains("What is tested"));
}

#[test]
fn what_was_covered_is_said_by_the_app_and_not_by_the_article() {
    let desk = Desk::new();
    let request = desk.request(Format::Html);
    let messages = desk.atlas.git(&["rev-list", "--count", &format!("main..{}", atlas::FEATURE)]).unwrap();
    let files = desk.atlas.git(&["diff", "--name-only", &format!("main...{}", atlas::FEATURE)]).unwrap().lines().count();
    let told = desk.told(&request);
    assert_eq!(told.covered(), format!("Written by {} from {} messages and {files} files. Nothing was left out.", request.identity.account().service, messages.trim()));
}

#[test]
fn a_message_is_cited_line_by_line_as_its_author_wrote_it() {
    let desk = Desk::new();
    let edit = Edit::write("src/peak.rs", "pub const PEAK: u32 = 230;\n");
    let message = "Name the peak\n\nFirst line\n  an indented line\n\tand a tabbed one";
    let oid = desk.atlas.commit(90, &[&desk.atlas.guide], &[edit], message).unwrap();
    let request = desk.asked(&Scope::Commits([oid.clone()].into_iter().collect()), Format::Html);
    let id = request.manifest.sources().iter().find(|source| matches!(source.origin, Origin::Message { .. })).unwrap().id.clone();
    let mut told = desk.read(&request, &format!("<p>It has a name.<cite source=\"{id}#L3-L5\"></cite></p>")).unwrap();
    let git: Vec<String> = desk.atlas.git(&["log", "-1", "--format=%B", &oid]).unwrap().lines().skip(2).take(3).map(str::to_owned).collect();
    assert_eq!(shown(&mut told, 0).into_iter().map(|(_, line)| line).collect::<Vec<_>>(), git);
    assert_eq!(told.tip(&To::Cite(0)), Some(format!("The message of commit {}, lines 3 to 5", crate::notice::short(&oid))));
}

#[test]
fn a_long_excerpt_says_how_much_of_it_is_not_shown() {
    let desk = Desk::new();
    let rows: String = (1..=60).map(|row| format!("height {row}\n")).collect();
    let message = format!("List the heights\n\n{}", (1..=30).map(|leg| format!("Leg {leg}")).collect::<Vec<_>>().join("\n"));
    let oid = desk.atlas.commit(90, &[&desk.atlas.guide], &[Edit::write("survey.txt", rows)], &message).unwrap();
    let request = desk.asked(&Scope::Commits([oid].into_iter().collect()), Format::Html);
    let file = source(&request, "survey.txt", Side::New);
    let said = request.manifest.sources().iter().find(|source| matches!(source.origin, Origin::Message { .. })).unwrap().id.clone();
    let text = format!("<p>Sixty heights.<cite source=\"{file}#L1-L60\"></cite></p><p>All of it.<cite source=\"{said}\"></cite></p><pre data-source=\"{file}#L1-L60\"></pre><pre data-source=\"{file}#L1-L25\"></pre>");
    let mut told = desk.read(&request, &text).unwrap();
    let drawn = page(&told.prose);
    assert!(drawn.contains("36 more lines not shown here"), "{drawn}");
    assert!(drawn.contains("1 more line not shown here") && drawn.contains("height 24") && !drawn.contains("height 25"), "{drawn}");
    for (occurrence, more) in [(0, "36 more lines not shown here"), (1, "8 more lines not shown here")] {
        told.toggle(occurrence);
        let links = told.prose.units.iter().find(|unit| unit.role == Role::Aside).unwrap().words.text.clone();
        assert!(links.ends_with(more), "{links}");
        told.toggle(occurrence);
    }
}

fn rewritten(rows: u32, edits: &[(std::ops::RangeInclusive<u32>, &str)]) -> String {
    (1..=rows).map(|row| format!("{} {row}\n\n", edits.iter().find(|(range, _)| range.contains(&row)).map_or("Line", |(_, word)| word))).collect::<String>().replace("\n\n", "\n")
}

impl Desk {
    fn edited(&self, path: &str, before: &str, after: &str, format: Format) -> Request {
        let first = self.atlas.commit(90, &[&self.atlas.guide], &[Edit::write(path, before)], "Write it").unwrap();
        let second = self.atlas.commit(91, &[&first], &[Edit::write(path, after)], "Write it again").unwrap();
        self.asked(&Scope::Commits([second].into_iter().collect()), format)
    }

    fn html(&self, text: &str) -> (Request, Walkthrough) {
        let request = self.request(Format::Html);
        let id = source(&request, "src/contours.rs", Side::New);
        let told = self.read(&request, &text.replace("@", &id)).unwrap();
        (request, told)
    }
}

#[test]
fn a_long_rewritten_block_still_shows_the_lines_that_were_cited() {
    let desk = Desk::new();
    let request = desk.edited("survey.txt", &rewritten(90, &[]), &rewritten(90, &[(20..=59, "Height")]), Format::Html);
    let (old, new) = (source(&request, "survey.txt", Side::Old), source(&request, "survey.txt", Side::New));
    let mut told = desk.read(&request, &format!("<p>New.<cite source=\"{new}#L19-L25\"></cite></p><p>Old.<cite source=\"{old}#L55-L60\"></cite></p><p>Short.<cite source=\"{new}#L60-L61\"></cite></p>")).unwrap();
    let rows = shown(&mut told, 0);
    assert_eq!(rows.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>(), ["Line 19", "Height 20", "Height 21", "Height 22", "Height 23", "Height 24", "Height 25"]);
    told.toggle(0);
    assert!(page(&told.prose).contains("40 removed lines not shown here"), "{}", page(&told.prose));
    told.toggle(0);
    let rows = shown(&mut told, 1);
    assert_eq!(rows.iter().map(|(_, text)| text.as_str()).collect::<Vec<_>>(), ["Line 55", "Line 56", "Line 57", "Line 58", "Line 59", "Line 60"]);
}

#[test]
fn a_block_cited_without_lines_shows_its_own_lines() {
    let desk = Desk::new();
    let text = |five: &str, late: &str| (1..=40).map(|row| format!("{} {row}.\n\n", match row { 3 => five, 40 => late, _ => "Paragraph" })).collect::<String>();
    let request = desk.edited("docs/tides.md", &text("Paragraph", "Paragraph"), &text("Early", "Late"), Format::Html);
    let block = request.manifest.sources().iter().find(|source| source.passage() == Some(79..=79) && source.origin.side() == Some(Side::New)).unwrap().id.clone();
    let mut told = desk.read(&request, &format!("<p>The end moved.<cite source=\"{block}\"></cite></p><pre data-source=\"{block}\"></pre>")).unwrap();
    assert!(told.tip(&To::Cite(0)).unwrap().starts_with("docs/tides.md, line 79, "), "{:?}", told.tip(&To::Cite(0)));
    assert_eq!(shown(&mut told, 0).last().unwrap().1, "Late 40.");
    assert!(page(&told.prose).contains("Late 40.") && !page(&told.prose).contains("Early"));
    told.toggle(0);
    let errands: Vec<_> = (0..2).filter_map(|at| told.errand(at)).map(|Errand::Read { place, .. }| *place).collect();
    assert_eq!(errands, vec![Some(places::Place::at(79, false)); 2]);
}

#[test]
fn an_element_that_closes_itself_keeps_what_follows() {
    let desk = Desk::new();
    let (_, told) = desk.html("<section><h2>One</h2><p>Before.</p><pre data-source=\"@#L3-L4\"/><p>After one.</p><p>After two.</p><aside class=\"gap\">Open.</aside></section>");
    for kept in ["Before.", "After one.", "After two.", "Open.", "Gap in the evidence"] {
        assert!(page(&told.prose).contains(kept), "{kept} is in {}", page(&told.prose));
    }
    let (_, told) = desk.html("<h2>One</h2><figure><pre data-source=\"@#L3-L4\"/><figcaption>Two constants.</figcaption></figure>");
    assert!(page(&told.prose).contains("Two constants."));
    let (_, told) = desk.html("<p>First claim.<cite source=\"@#L3\"/> Second claim.<cite source=\"@#L4\"/> Third claim.<cite source=\"@#L12\"/></p>");
    assert_eq!(page(&told.prose), "First claim.\u{a0}[1] Second claim.\u{a0}[2] Third claim.\u{a0}[3]");
    let (_, told) = desk.html("<p>First claim.<cite source=\"@#L3\"> Second claim.<cite source=\"@#L4\"> Third claim.<cite source=\"@#L12\"></p>");
    assert_eq!(page(&told.prose), "First claim.\u{a0}[1] Second claim.\u{a0}[2] Third claim.\u{a0}[3]");
    let (_, told) = desk.html("<h2>One</h2><pre data-source=\"@#L3-L4\"><p>After one.</p><p>After two.</p></pre>");
    assert!(page(&told.prose).contains("After one.\nAfter two."), "{}", page(&told.prose));
}

#[test]
fn paragraphs_inside_a_cell_a_heading_or_a_caption_stay_apart() {
    let desk = Desk::new();
    let claim = "<p>A claim.<cite source=\"@#L12\"></cite></p>";
    for (text, wanted) in [
        ("<table><tr><th>a</th></tr><tr><td><p>First line.</p><p>Second line.</p></td></tr></table>", "First line. Second line."),
        ("<table><tr><th>a</th></tr><tr><td><ul><li>alpha</li><li>beta</li></ul></td></tr></table>", "alpha beta"),
        ("<figure><pre>x</pre><figcaption><p>one</p><p>two</p></figcaption></figure>", "one two"),
        ("<h2><div>one</div><div>two</div></h2>", "one two"),
    ] {
        let (_, told) = desk.html(&format!("{claim}{text}"));
        assert!(page(&told.prose).lines().any(|line| line == wanted), "{wanted} in {}", page(&told.prose));
    }
    let (_, told) = desk.html("<span><section><h2>A</h2><p>One.<cite source=\"@#L12\"></cite></p></section><section><h2>B</h2><p>Two.</p></section></span>");
    assert_eq!(told.sections.iter().map(|section| section.title.as_str()).collect::<Vec<_>>(), ["A", "B"]);
    assert_eq!(texts(&told.prose).iter().filter(|(role, _)| *role == Role::Body).map(|(_, text)| *text).collect::<Vec<_>>(), ["One.\u{a0}[1]", "Two."]);
}

#[test]
fn a_whole_markdown_article_is_not_taken_for_a_cut_one() {
    let desk = Desk::new();
    let request = desk.request(Format::Markdown);
    let id = source(&request, "src/contours.rs", Side::New);
    let claim = format!("[A claim](source:{id}#L12)\n\n");
    for whole in ["- ```rust\n  let a = 1;\n  ```\n- two", "    ```rust\n    let a = 1;", "~~~\n```\n~~~", "````\n```\n````", "```rust\nlet a = 1;\n```", "> ```\n> a\n> ```"] {
        assert!(desk.read(&request, &format!("{claim}{whole}")).is_ok(), "{whole}");
    }
    for cut in ["- ```rust\n  let a = 1;", "```rust\nlet a = 1;", "```rust", "````\na\n```"] {
        assert_eq!(desk.read(&request, &format!("{claim}{cut}")).err(), Some(Fault::Cut), "{cut}");
    }
}

#[test]
fn every_supplied_line_can_be_cited_however_many_there_are() {
    let desk = Desk::new();
    let request = desk.edited("survey.txt", "", &rewritten(230, &[]), Format::Html);
    let id = source(&request, "survey.txt", Side::New);
    let text: String = (1..=230).map(|line| format!("<h2>Height {line}</h2><p>Claim {line}.<cite source=\"{id}#L{line}\"></cite></p>")).collect();
    let told = desk.read(&request, &text).unwrap();
    assert_eq!(citations(&told).into_iter().filter(|at| told.mistake(*at).is_some()).count(), 0);
    assert!(page(&told.prose).contains("Claim 230.\u{a0}[230]"));
}

#[test]
fn an_answer_that_would_fill_the_memory_is_refused_early() {
    let text = |names: usize, paragraphs: usize| format!("<p>{}{}", (0..names).map(|name| format!("<b class=n{name}>")).collect::<String>(), "<p>a".repeat(paragraphs));
    let started = Instant::now();
    for (names, paragraphs) in [(100, 2_000), (300, 2_000), (1_500, 6_000), (150, 12_000)] {
        assert!(html::read(&text(names, paragraphs)).is_err(), "{names} and {paragraphs}");
    }
    assert!(started.elapsed() < Duration::from_secs(1), "{:?}", started.elapsed());
    assert!(html::read(&text(20, 40)).is_ok());
}

#[test]
fn a_citation_that_brings_its_own_number_is_drawn_once() {
    let desk = Desk::new();
    for inside in ["1", "[1]", "1.", "@#L3"] {
        let (_, told) = desk.html(&format!("<p>One.<cite source=\"@#L3\">{inside}</cite></p>"));
        assert_eq!(page(&told.prose), "One.\u{a0}[1]", "{inside}");
    }
    let (_, told) = desk.html("<p>So <cite source=\"@#L3\">the spacing is 20 m</cite>.</p>");
    assert_eq!(page(&told.prose), "So the spacing is 20 m\u{a0}[1].");
}

#[test]
fn a_remark_after_the_closing_fence_is_left_out() {
    let desk = Desk::new();
    for format in Format::ALL {
        let request = desk.request(format);
        let article = story::atlas(&request);
        let name = format.name().to_ascii_lowercase();
        let plain = page(&desk.read(&request, &article).unwrap().prose);
        let told = desk.read(&request, &format!("```{name}\n{article}```\n\nI hope this helps.")).unwrap();
        assert_eq!(page(&told.prose), plain);
        assert_eq!(desk.read(&request, &format!("```{name}\n{article}")).err(), Some(Fault::Cut));
    }
}

#[test]
fn a_cell_that_spans_leaves_the_others_under_their_headings() {
    let desk = Desk::new();
    let (_, told) = desk.html(concat!(
        "<p>A claim.<cite source=\"@#L12\"></cite></p>",
        "<table><tr><th>a</th><th>b</th><th>c</th></tr><tr><td rowspan=\"2\">1</td><td>2</td><td>3</td></tr><tr><td>4</td><td>5</td></tr><tr><td colspan=\"2\">6</td><td>7</td></tr></table>",
    ));
    let pieces = told.prose.grids[0].pieces.clone();
    let rows: Vec<Vec<&str>> = told.prose.pieces[pieces].iter().map(|piece| told.prose.units[piece.units.clone()].iter().map(|unit| &*unit.words.text).collect()).collect();
    assert_eq!(rows, [["a", "b", "c"], ["1", "2", "3"], ["", "4", "5"], ["6", "", "7"]]);
}

#[test]
fn a_title_alone_does_not_divide_a_long_article() {
    let desk = Desk::new();
    let [html, markdown] = Format::ALL.map(|format| desk.request(format));
    let id = source(&html, "src/contours.rs", Side::New);
    let words = |count: usize| "word ".repeat(count);
    let texts = |count: usize| [format!("<h1>A title</h1><p>{}<cite source=\"{id}#L12\"></cite></p>", words(count)), format!("# A title\n\n{}[a claim](source:{id}#L12)", words(count))];
    for (request, text) in [&html, &markdown].into_iter().zip(texts(450)) {
        assert_eq!(desk.read(request, &text).err(), Some(Fault::Shapeless));
    }
    for (request, text) in [&html, &markdown].into_iter().zip(texts(40)) {
        assert_eq!(desk.read(request, &text).unwrap().sections, []);
    }
    let divided = format!("# A title\n\n{}\n\n## A part\n\n[a claim](source:{id}#L12)", words(450));
    assert_eq!(desk.read(&markdown, &divided).unwrap().sections.len(), 1);
}

#[test]
fn a_divider_next_to_a_section_is_left_to_the_section() {
    let desk = Desk::new();
    let rules = |text: &str| desk.html(text).1.prose.pieces.iter().filter(|piece| piece.form == Form::Rule).count();
    let claim = "<p>A claim.<cite source=\"@#L12\"></cite></p>";
    assert_eq!(rules(&format!("{claim}<hr><h2>One</h2><p>a</p><hr><section><p class=\"kicker\">Named</p><h2>Two</h2><p>b</p></section>")), 0);
    assert_eq!(rules(&format!("<h2>One</h2>{claim}<hr><p>b</p>")), 1);
}

#[test]
fn before_and_after_take_the_free_room_or_stand_below_each_other() {
    let desk = Desk::new();
    let long = |word: &str| (1..=8).map(|row| format!("    let {word}_{row} = surveyed_heights.iter().copied().fold(0.0, f32::max) * {row}.0;\n")).collect::<String>();
    let request = desk.edited("src/survey.rs", &long("low"), &long("high"), Format::Html);
    let (old, new) = (source(&request, "src/survey.rs", Side::Old), source(&request, "src/survey.rs", Side::New));
    let told = desk.read(&request, &format!("<h1>A title</h1><p>Text.</p><figure class=\"compare\"><div><h4>Before</h4><pre data-source=\"{old}#L1-L8\"></pre></div><div><h4>After</h4><pre data-source=\"{new}#L1-L8\"></pre></div></figure>")).unwrap();
    let code: Vec<usize> = (0..told.prose.pieces.len()).filter(|piece| told.prose.pieces[*piece].form == Form::Excerpt).collect();
    let at = |beyond: f32| {
        let galley = laid(&told.prose, Scale { beyond, ..scale(1000., 15.) });
        let rows: Vec<usize> = code.iter().map(|piece| galley.laid(*piece).unwrap().columns[0].rows()).collect();
        (galley.top(code[0]) == galley.top(code[1]), galley.laid(code[0]).unwrap().left, rows)
    };
    let (beside, left, rows) = at(0.);
    assert!(!beside && left >= 0., "long lines stand below each other in a page without free room");
    assert_eq!(rows, [8, 8]);
    let (beside, left, rows) = at(400.);
    assert!(beside && (-400. ..=0.).contains(&left), "they stand beside each other when the window has the room: {left}");
    assert_eq!(rows, [8, 8]);
}

#[test]
fn three_columns_fit_in_an_ordinary_page() {
    let desk = Desk::new();
    let request = desk.request(Format::Html);
    let told = desk.read(&request, &story::other(&request)).unwrap();
    let group = told.prose.groups.iter().position(|group| group.lanes == 3).unwrap();
    let firsts: Vec<usize> = (0..3).map(|lane| told.prose.pieces.iter().position(|piece| piece.seat == Seat::Lane { group, lane }).unwrap()).collect();
    for (width, beside) in [(1000., true), (640., false)] {
        let galley = laid(&told.prose, scale(width, 15.));
        assert_eq!(firsts.iter().all(|piece| galley.top(*piece) == galley.top(firsts[0])), beside, "{width}");
    }
}

#[test]
fn a_narrow_piece_of_code_does_not_wait_for_the_cutout_beside_it() {
    let desk = Desk::new();
    let scale = scale(1000., 15.);
    for (code, waits) in [("let a = 1;".to_owned(), false), (format!("let a = {};", "1 + ".repeat(30)), true)] {
        let (_, told) = desk.html(&format!("<p>A claim.<cite source=\"@#L12\"></cite></p><aside class=\"inference\"><p>{}</p></aside><pre><code>{code}</code></pre>", "Some more words. ".repeat(12)));
        let galley = laid(&told.prose, scale);
        let at = told.prose.pieces.iter().position(|piece| piece.form == Form::Code).unwrap();
        let side = (0..at).filter(|piece| matches!(told.prose.pieces[*piece].seat, Seat::Margin(_))).map(|piece| galley.top(piece) + galley.tall(piece)).fold(0., f32::max);
        assert!(side > galley.top(0) + galley.tall(0) + 60.);
        assert_eq!(galley.top(at) >= side, waits, "{code}");
    }
}

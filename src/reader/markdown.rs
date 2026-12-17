use super::article::{Align, Article, Block, Item, Kind, Link, Note, Row, Style, Words};
use pulldown_cmark::{
    Alignment, BlockQuoteKind, CodeBlockKind, Event, HeadingLevel, LinkType, OffsetIter, Options, Parser, Tag, TagEnd,
};
use std::{iter::Peekable, ops::Range, path::Path};

pub(crate) const DEPTH: usize = 12;
pub(crate) const PIECES: usize = 30_000;
pub(crate) const WORDS: usize = 16 * 1024;
pub(crate) const COLUMNS: usize = 16;
pub(crate) const ROWS: usize = 2_000;
const STYLES: usize = 2_000;

const ENDINGS: &[&str] = &["md", "markdown", "mdown", "mdwn", "mkd", "mkdn"];

pub(crate) fn written_in(path: &Path) -> bool {
    let ending = path.extension().map(|ending| ending.to_string_lossy().to_ascii_lowercase());
    ending.is_some_and(|ending| ENDINGS.contains(&ending.as_str()))
}

fn options() -> Options {
    Options::ENABLE_TABLES
        | Options::ENABLE_STRIKETHROUGH
        | Options::ENABLE_TASKLISTS
        | Options::ENABLE_GFM
        | Options::ENABLE_YAML_STYLE_METADATA_BLOCKS
}

struct Scribe<'a> {
    events: Peekable<OffsetIter<'a>>,
    source: &'a str,
    starts: Vec<usize>,
    pieces: usize,
    cut: bool,
    done: Option<bool>,
}

struct Written {
    words: Words,
    span: Range<usize>,
    whole: bool,
}

#[derive(Default)]
struct Draft {
    text: String,
    words: Words,
}

impl Draft {
    fn add(&mut self, text: &str, style: Style) {
        let start = self.text.len();
        self.text.extend(text.chars().map(|c| if c != '\n' && c.is_control() { ' ' } else { c }));
        if style == Style::default() || self.text.len() == start {
            return;
        }
        match self.words.styles.last_mut() {
            Some((range, held)) if range.end == start && *held == style => range.end = self.text.len(),
            _ => self.words.styles.push((start..self.text.len(), style)),
        }
    }

    fn full(&self) -> bool {
        self.text.len() > WORDS || self.words.styles.len() > STYLES || self.words.links.len() > STYLES
    }

    fn finish(mut self) -> Words {
        let length = self.text.trim_end().len();
        self.text.truncate(length);
        self.words.styles.retain_mut(|(range, _)| {
            range.end = range.end.min(length);
            range.start < range.end
        });
        self.words.links.retain_mut(|link| {
            link.range.end = link.range.end.min(length);
            link.range.start < link.range.end
        });
        self.words.text = self.text.into();
        self.words
    }
}

fn inline(event: &Event) -> bool {
    match event {
        Event::Text(_)
        | Event::Code(_)
        | Event::InlineHtml(_)
        | Event::InlineMath(_)
        | Event::DisplayMath(_)
        | Event::FootnoteReference(_)
        | Event::SoftBreak
        | Event::HardBreak
        | Event::TaskListMarker(_) => true,
        Event::Start(tag) => matches!(
            tag,
            Tag::Emphasis | Tag::Strong | Tag::Strikethrough | Tag::Superscript | Tag::Subscript | Tag::Link { .. } | Tag::Image { .. }
        ),
        Event::End(tag) => matches!(
            tag,
            TagEnd::Emphasis
                | TagEnd::Strong
                | TagEnd::Strikethrough
                | TagEnd::Superscript
                | TagEnd::Subscript
                | TagEnd::Link
                | TagEnd::Image
        ),
        Event::Html(_) | Event::Rule => false,
    }
}

fn named(to: &str) -> &str {
    let path = to.split(['?', '#']).next().unwrap_or(to);
    let name = path.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
    if name.is_empty() { "Picture" } else { name }
}

impl<'a> Scribe<'a> {
    fn new(source: &'a str) -> Self {
        let starts = std::iter::once(0).chain(source.match_indices('\n').map(|(at, _)| at + 1)).collect();
        let events = Parser::new_ext(source, options()).into_offset_iter().peekable();
        Self { events, source, starts, pieces: 0, cut: false, done: None }
    }

    fn line(&self, at: usize) -> u32 {
        self.starts.partition_point(|&start| start <= at) as u32
    }

    fn trimmed(&self, span: &Range<usize>) -> Range<usize> {
        let text = self.source.get(span.clone()).unwrap_or_default();
        span.start..span.start + text.trim_end().len()
    }

    fn lines(&self, span: &Range<usize>) -> Range<u32> {
        let span = self.trimmed(span);
        self.line(span.start)..self.line(span.end.saturating_sub(1).max(span.start)) + 1
    }

    fn as_written(&self, span: &Range<usize>) -> Kind {
        let text = self.source.get(self.trimmed(span)).unwrap_or_default();
        Kind::Source(text.replace("\r\n", "\n").into())
    }

    fn skip(&mut self) {
        let mut open = 1;
        for (event, _) in self.events.by_ref() {
            match event {
                Event::Start(_) => open += 1,
                Event::End(_) => open -= 1,
                _ => {}
            }
            if open == 0 {
                break;
            }
        }
    }

    fn words(&mut self, start: usize) -> Written {
        let mut draft = Draft::default();
        let mut span = start..start;
        let mut whole = true;
        let (mut strong, mut slanted, mut struck, mut pictures) = (0_usize, 0_usize, 0_usize, 0_usize);
        let mut links: Vec<(usize, String)> = Vec::new();
        while let Some((event, at)) = self.events.next_if(|(event, _)| inline(event)) {
            span.end = span.end.max(at.end);
            let style = Style { strong: strong > 0, slanted: slanted > 0, struck: struck > 0, picture: pictures > 0, ..Style::default() };
            match event {
                Event::TaskListMarker(done) => self.done = Some(done),
                _ if !whole => {}
                Event::Text(text) => draft.add(&text.replace('\n', " "), style),
                Event::Code(text) => draft.add(&text.replace('\n', " "), Style { code: true, ..style }),
                Event::InlineMath(text) | Event::DisplayMath(text) | Event::FootnoteReference(text) => draft.add(&text, style),
                Event::InlineHtml(text) => draft.add(&text.replace('\n', " "), Style { raw: true, ..style }),
                Event::SoftBreak => draft.add(" ", style),
                Event::HardBreak => draft.add("\n", style),
                Event::Start(Tag::Strong) => strong += 1,
                Event::Start(Tag::Emphasis) => slanted += 1,
                Event::Start(Tag::Strikethrough) => struck += 1,
                Event::End(TagEnd::Strong) => strong = strong.saturating_sub(1),
                Event::End(TagEnd::Emphasis) => slanted = slanted.saturating_sub(1),
                Event::End(TagEnd::Strikethrough) => struck = struck.saturating_sub(1),
                Event::Start(Tag::Link { link_type, dest_url, .. }) => {
                    let to = if link_type == LinkType::Email { format!("mailto:{dest_url}") } else { dest_url.into_string() };
                    links.push((draft.text.len(), to));
                }
                Event::Start(Tag::Image { dest_url, .. }) => {
                    pictures += 1;
                    links.push((draft.text.len(), dest_url.into_string()));
                }
                Event::End(end @ (TagEnd::Link | TagEnd::Image)) => {
                    let picture = end == TagEnd::Image;
                    let Some((from, to)) = links.pop() else { continue };
                    if picture && draft.text.len() == from {
                        draft.add(named(&to), Style { picture: true, ..style });
                    }
                    if picture {
                        pictures = pictures.saturating_sub(1);
                    }
                    if links.is_empty() && draft.text.len() > from {
                        draft.words.links.push(Link { range: from..draft.text.len(), to, picture });
                    }
                }
                _ => {}
            }
            whole &= !draft.full();
        }
        Written { words: draft.finish(), span, whole }
    }

    fn paragraph(&mut self, start: usize) -> Option<Block> {
        let Written { words, span, whole } = self.words(start);
        self.pieces += 1;
        let kind = match whole {
            false => self.as_written(&span),
            true if words.text.is_empty() => return None,
            true if words.pictured() => Kind::Picture(words),
            true => Kind::Paragraph(words),
        };
        Some(Block::new(self.lines(&span), kind))
    }

    fn inside(&mut self, depth: usize) -> (Vec<Block>, Option<bool>, bool) {
        let (mut blocks, mut done, mut loose) = (Vec::new(), None, false);
        while !self.cut {
            let Some((event, span)) = self.events.peek() else { break };
            let start = span.start;
            if inline(event) {
                blocks.extend(self.paragraph(start));
                done = done.or(self.done.take());
                continue;
            }
            let Some((event, span)) = self.events.next() else { break };
            match event {
                Event::End(_) => break,
                Event::Start(tag) => {
                    loose |= blocks.is_empty() && tag == Tag::Paragraph;
                    blocks.extend(self.block(tag, span, depth));
                    done = done.or(self.done.take());
                }
                Event::Rule => {
                    self.pieces += 1;
                    blocks.push(Block::new(self.lines(&span), Kind::Rule));
                }
                _ => blocks.push(Block::new(self.lines(&span), self.as_written(&span))),
            }
            self.cut |= self.pieces > PIECES;
        }
        (blocks, done, loose)
    }

    fn block(&mut self, tag: Tag<'a>, span: Range<usize>, depth: usize) -> Option<Block> {
        let lines = self.lines(&span);
        let kind = match tag {
            Tag::Paragraph => {
                let block = self.paragraph(span.start);
                self.events.next();
                return block;
            }
            Tag::Heading { level, .. } => {
                let Written { words, whole, .. } = self.words(span.start);
                self.events.next();
                self.pieces += 1;
                if whole { Kind::Heading { level: depth_of(level), words } } else { self.as_written(&span) }
            }
            Tag::BlockQuote(_) | Tag::List(_) if depth >= DEPTH => {
                self.skip();
                self.pieces += 1;
                self.as_written(&span)
            }
            Tag::BlockQuote(note) => Kind::Quote { note: note.map(noted), blocks: self.inside(depth + 1).0 },
            Tag::List(first) => self.list(first, depth),
            Tag::CodeBlock(kind) => {
                self.pieces += 1;
                let fenced = matches!(kind, CodeBlockKind::Fenced(_));
                let language = match &kind {
                    CodeBlockKind::Fenced(info) => info.split([' ', ',', '{', '\t']).map(|word| word.trim_start_matches('.')).find(|word| !word.is_empty()),
                    CodeBlockKind::Indented => None,
                };
                self.verbatim(language.map(str::to_owned), lines.start + u32::from(fenced))
            }
            Tag::MetadataBlock(_) => {
                self.pieces += 1;
                self.verbatim(Some("yaml".to_owned()), lines.start + 1)
            }
            Tag::Table(aligned) => self.table(aligned, &span),
            _ => {
                self.skip();
                self.pieces += 1;
                self.as_written(&span)
            }
        };
        Some(Block::new(lines, kind))
    }

    fn verbatim(&mut self, language: Option<String>, from: u32) -> Kind {
        let mut text = String::new();
        for (event, _) in self.events.by_ref() {
            match event {
                Event::Text(part) => text.push_str(&part),
                Event::End(_) => break,
                _ => {}
            }
        }
        let text = text.replace("\r\n", "\n");
        Kind::Code { language, from, text: text.strip_suffix('\n').unwrap_or(&text).into() }
    }

    fn list(&mut self, first: Option<u64>, depth: usize) -> Kind {
        let (mut items, mut spaced) = (Vec::new(), false);
        while !self.cut {
            let Some((Event::Start(Tag::Item), span)) = self.events.next() else { break };
            self.pieces += 1;
            let (blocks, done, loose) = self.inside(depth + 1);
            spaced |= loose;
            items.push(Item { done, lines: self.lines(&span), blocks });
        }
        Kind::List { first, loose: spaced, items }
    }

    fn table(&mut self, aligned: Vec<Alignment>, span: &Range<usize>) -> Kind {
        let lines = self.lines(span);
        if aligned.len() > COLUMNS || lines.len() > ROWS {
            self.skip();
            self.pieces += 1;
            return self.as_written(span);
        }
        let (mut rows, mut whole) = (Vec::new(), true);
        while let Some((Event::Start(Tag::TableHead | Tag::TableRow), span)) = self.events.next() {
            let mut cells = Vec::with_capacity(aligned.len());
            while let Some((Event::Start(Tag::TableCell), at)) = self.events.next() {
                let cell = self.words(at.start);
                self.events.next();
                whole &= cell.whole;
                cells.push(cell.words);
            }
            self.pieces += cells.len();
            rows.push(Row { lines: self.lines(&span), cells });
        }
        if !whole {
            return self.as_written(span);
        }
        let aligned = aligned.into_iter().map(|align| match align {
            Alignment::None | Alignment::Left => Align::Left,
            Alignment::Center => Align::Centre,
            Alignment::Right => Align::Right,
        });
        Kind::Table { aligned: aligned.collect(), rows }
    }
}

fn depth_of(level: HeadingLevel) -> u8 {
    level as u8
}

fn noted(kind: BlockQuoteKind) -> Note {
    match kind {
        BlockQuoteKind::Note => Note::Note,
        BlockQuoteKind::Tip => Note::Tip,
        BlockQuoteKind::Important => Note::Important,
        BlockQuoteKind::Warning => Note::Warning,
        BlockQuoteKind::Caution => Note::Caution,
    }
}

pub(crate) fn read(source: &str) -> Article {
    let mut scribe = Scribe::new(source.strip_prefix('\u{feff}').unwrap_or(source));
    let mut blocks = Vec::new();
    while !scribe.cut && scribe.events.peek().is_some() {
        blocks.extend(scribe.inside(0).0);
    }
    Article::new(blocks, scribe.cut)
}

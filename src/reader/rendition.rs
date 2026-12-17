use super::article::{Align, Block, Kind, Setting, To, Words};
use crate::diff_doc;

struct Script<'a> {
    text: String,
    line: u32,
    margins: Vec<&'static str>,
    bullet: Option<String>,
    named: &'a dyn Fn(usize) -> String,
}

impl Script<'_> {
    fn write(&mut self, text: &str) {
        let last = self.margins.len().saturating_sub(usize::from(self.bullet.is_some()));
        let mut line: String = self.margins[..last].concat();
        line.push_str(&self.bullet.take().unwrap_or_default());
        line.push_str(text);
        self.text.push_str(line.trim_end());
        self.text.push('\n');
        self.line += 1;
    }

    fn space(&mut self) {
        if self.line > 1 && !self.text.ends_with("\n\n") && self.bullet.is_none() {
            self.write("");
        }
    }

    fn told(&self, words: &Words) -> String {
        let (mut told, mut from) = (String::new(), 0);
        for link in &words.links {
            if let To::Cite(occurrence) = link.to {
                told.push_str(words.text[from..link.range.start].trim_end_matches('\u{a0}'));
                told.push_str(&format!(" [{}]", (self.named)(occurrence)));
                from = link.range.end;
            }
        }
        told.push_str(&words.text[from..]);
        told
    }

    fn lines(&mut self, before: &str, words: &Words) {
        for (nth, line) in self.told(words).split('\n').enumerate() {
            self.write(&if nth == 0 { format!("{before}{line}") } else { line.to_owned() });
        }
    }

    fn fenced(&mut self, language: &str, rows: impl Iterator<Item = String>) -> u32 {
        self.write(&format!("```{language}"));
        let first = self.line;
        rows.for_each(|row| self.write(&row));
        self.write("```");
        first
    }

    fn items<'b>(&mut self, items: impl Iterator<Item = (String, &'b mut std::ops::Range<u32>, &'b mut Vec<Block>)>) {
        for (bullet, lines, blocks) in items {
            let start = self.line;
            self.margins.push(if bullet.len() > 2 { "   " } else { "  " });
            self.bullet = Some(bullet);
            self.blocks(blocks);
            if self.bullet.is_some() {
                self.write("");
            }
            self.margins.pop();
            *lines = start..self.line.max(start + 1);
        }
    }

    fn blocks(&mut self, blocks: &mut [Block]) {
        for block in blocks {
            self.block(block);
        }
    }

    fn block(&mut self, block: &mut Block) {
        if !matches!(block.kind, Kind::Opener) {
            self.space();
        }
        let start = self.line;
        let mut lines = None;
        match &mut block.kind {
            Kind::Heading { level, words } => self.lines(&format!("{} ", "#".repeat(*level as usize + 1)), words),
            Kind::Set(Setting::Title, words) => self.lines("# ", words),
            Kind::Set(Setting::Kicker, _) | Kind::Opener | Kind::Quoted(_) => {}
            Kind::Paragraph(words) | Kind::Plain { words, .. } | Kind::Aside(words) | Kind::Label(words) | Kind::Picture(words) | Kind::Set(_, words) => self.lines("", words),
            Kind::Entry { words, blocks, .. } => {
                self.lines("", words);
                self.blocks(blocks);
            }
            Kind::Source(text) => text.split('\n').for_each(|line| self.write(line)),
            Kind::Rule => self.write("---"),
            Kind::Code { language, from, text } => {
                *from = self.fenced(language.as_deref().unwrap_or_default(), text.split('\n').map(str::to_owned));
            }
            Kind::Excerpt(passage) => {
                let sign = |kind: &diff_doc::Kind| match kind {
                    diff_doc::Kind::Added => "+",
                    diff_doc::Kind::Deleted => "-",
                    _ => " ",
                };
                let rows = passage.rows.iter().zip(passage.text.split('\n')).map(|((kind, _), line)| format!("{}{line}", sign(kind)));
                let first = self.fenced("diff", rows);
                lines = Some(first..self.line - 1);
            }
            Kind::List { first, items, .. } => {
                let first = *first;
                let numbered = |index: usize| first.map_or_else(|| "- ".to_owned(), |first| format!("{}. ", first.saturating_add(index as u64)));
                self.items(items.iter_mut().enumerate().map(|(index, item)| (numbered(index), &mut item.lines, &mut item.blocks)));
            }
            Kind::Steps(items) => {
                self.items(items.iter_mut().enumerate().map(|(index, item)| (format!("{}. ", index + 1), &mut item.lines, &mut item.blocks)));
            }
            Kind::Terms(terms) => {
                for term in terms {
                    let start = self.line;
                    let name = self.told(&term.name).replace('\n', " ");
                    self.write(&format!("**{name}**"));
                    term.lines = start..start + 1;
                    self.blocks(&mut term.blocks);
                    self.space();
                }
            }
            Kind::Facts(facts) => {
                for fact in facts {
                    let told = format!("{}: {}", self.told(&fact.name), self.told(&fact.value));
                    self.write(&told.replace('\n', " "));
                }
            }
            Kind::Table { aligned, rows } => {
                let ruled = aligned.iter().map(|align| match align {
                    Align::Left => "---",
                    Align::Centre => ":-:",
                    Align::Right => "--:",
                });
                let ruled = format!("| {} |", ruled.collect::<Vec<_>>().join(" | "));
                for (nth, row) in rows.iter_mut().enumerate() {
                    let start = self.line;
                    let cells = row.cells.iter().map(|cell| self.told(cell).replace('\n', " ").replace('|', "\\|")).collect::<Vec<_>>();
                    self.write(&format!("| {} |", cells.join(" | ")));
                    if nth == 0 {
                        self.write(&ruled);
                    }
                    row.lines = start..self.line;
                }
            }
            Kind::Quote { note, blocks } => {
                self.margins.push("> ");
                if let Some(note) = note {
                    self.write(note.title());
                }
                self.blocks(blocks);
                self.margins.pop();
            }
            Kind::Cutout(cutout, blocks) => {
                if let Some(title) = cutout.title() {
                    self.write(&format!("**{title}**"));
                }
                self.blocks(blocks);
            }
            Kind::Columns(lanes) => lanes.iter_mut().for_each(|lane| self.blocks(lane)),
            Kind::Evidence(blocks) => self.blocks(blocks),
        }
        block.lines = lines.unwrap_or(start..self.line.max(start + 1));
    }
}

pub(super) fn write(blocks: &mut [Block], named: &dyn Fn(usize) -> String) -> String {
    let mut script = Script { text: String::new(), line: 1, margins: Vec::new(), bullet: None, named };
    script.blocks(blocks);
    script.text
}

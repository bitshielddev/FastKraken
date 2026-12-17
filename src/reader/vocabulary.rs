use super::{
    article::{Align, Block, Cutout, Fact, Item, Kind, Link, Row, Setting, Style, Term, To, Words},
    html::{DEPTH, Node, Tree},
};
use std::sync::Arc;

pub(super) const SOURCE: &str = "source:";
const LANES: usize = 3;
const FACTS: usize = 6;
const CELLS: usize = 8;
const ROWS: usize = 60;
const NAMED: usize = 48;

const INLINE: &[&str] = &[
    "a", "abbr", "acronym", "b", "bdi", "bdo", "big", "br", "cite", "code", "data", "del", "dfn", "em", "font", "i", "ins", "kbd", "label", "mark", "q", "rp",
    "rt", "ruby", "s", "samp", "small", "span", "strike", "strong", "sub", "sup", "time", "tt", "u", "var", "wbr",
];

const BLOCKS: &[&str] = &[
    "address", "article", "aside", "blockquote", "caption", "center", "dd", "details", "dir", "div", "dl", "dt", "figcaption", "figure", "footer", "h1", "h2", "h3", "h4",
    "h5", "h6", "header", "hr", "li", "listing", "main", "menu", "nav", "ol", "p", "pre", "section", "summary", "table", "tbody", "td", "tfoot", "th", "thead", "tr", "ul",
];

const CUTOUTS: &[(&[&str], Cutout)] = &[
    (&["keyidea", "key", "keypoint", "takeaway", "keytakeaway", "idea"], Cutout::Key),
    (&["example", "workedexample", "worked", "walkthrough"], Cutout::Example),
    (&["inference", "inferred", "assumption"], Cutout::Inference),
    (&["gap", "evidencegap", "gapinevidence", "gapintheevidence", "unknown", "missing"], Cutout::Gap),
    (&["pullquote", "pull"], Cutout::Pull),
];

fn any(held: &[String], wanted: &[&str]) -> bool {
    held.iter().any(|class| wanted.contains(&class.as_str()))
}

fn cutout(classes: &[String]) -> Option<Cutout> {
    CUTOUTS.iter().find(|(names, _)| any(classes, names)).map(|(_, cutout)| *cutout)
}

#[derive(Default)]
struct Draft {
    text: String,
    words: Words,
    waiting: bool,
}

impl Draft {
    fn push(&mut self, text: &str, style: Style) {
        let start = self.text.len();
        self.text.push_str(text);
        if style == Style::default() || text.is_empty() {
            return;
        }
        match self.words.styles.last_mut() {
            Some((range, held)) if range.end == start && *held == style => range.end = self.text.len(),
            _ => self.words.styles.push((start..self.text.len(), style)),
        }
    }

    fn space(&mut self, style: Style) {
        if std::mem::take(&mut self.waiting) && !self.text.is_empty() && !self.text.ends_with('\n') {
            self.push(" ", style);
        }
    }

    fn add(&mut self, text: &str, style: Style) {
        let blank = |c: char| c.is_ascii_whitespace() || c.is_control();
        let mut begun = false;
        for (nth, word) in text.split(blank).enumerate() {
            self.waiting |= nth > 0;
            if !word.is_empty() {
                let cited = self.words.links.last().is_some_and(|link| link.range.end == self.text.len());
                self.waiting &= !(cited && word.starts_with(['.', ',', ';', ':', '!', '?', ')']));
                self.space(if begun { style } else { Style::default() });
                self.push(word, style);
                begun = true;
            }
        }
    }

    fn cite(&mut self, from: usize, to: String) {
        self.words.links.push(Link { range: from..self.text.len(), to: To::Written(to), picture: false });
    }

    fn finish(mut self) -> Option<Words> {
        self.text.truncate(self.text.trim_end().len());
        let whole = self.text.len();
        if whole == 0 && self.words.links.is_empty() {
            return None;
        }
        self.words.styles.retain(|(range, _)| range.end <= whole);
        self.words.links.iter_mut().for_each(|link| link.range = link.range.start.min(whole)..link.range.end.min(whole));
        self.words.text = self.text.into();
        Some(self.words)
    }
}

struct Reader<'a> {
    tree: &'a Tree,
    cut: bool,
    sections: usize,
    titled: bool,
}

fn cited(tree: &Tree, at: usize) -> Option<String> {
    let held = ["source", "data-source", "ref", "href"].iter().find_map(|name| tree.attribute(at, name))?.trim();
    let bare = held.strip_prefix(SOURCE);
    (bare.is_some() || tree.name(at) != "a").then(|| format!("{SOURCE}{}", bare.unwrap_or(held)))
}

fn claimed(tree: &Tree, at: usize) -> Option<String> {
    if matches!(tree.name(at), "cite" | "a" | "span" | "q") { cited(tree, at) } else { None }
}

fn holds(tree: &Tree, at: usize, wanted: impl Fn(usize) -> bool) -> bool {
    let mut held = tree.children(at).to_vec();
    while let Some(at) = held.pop() {
        if wanted(at) {
            return true;
        }
        held.extend(tree.children(at));
    }
    false
}

fn leads(tree: &Tree, at: usize) -> bool {
    let spaced = tree.children(at).first().is_some_and(|first| matches!(tree.node(*first), Node::Text(text) if text.starts_with(char::is_whitespace)));
    (spaced && !tree.text(at).trim().is_empty()) || holds(tree, at, |inner| claimed(tree, inner).is_some())
}

fn paragraph(words: Words) -> Block {
    Block::new(0..1, Kind::Paragraph(words))
}

impl Reader<'_> {
    fn inline(&self, at: usize, style: Style, depth: usize, draft: &mut Draft) {
        let tree = self.tree;
        let name = match tree.node(at) {
            Node::Nothing => return,
            Node::Text(text) => return draft.add(text, style),
            Node::Element { name, .. } => name.as_str(),
        };
        if depth > DEPTH {
            return draft.add(&tree.text(at), style);
        }
        let style = match name {
            "br" => {
                draft.waiting = false;
                return draft.push("\n", Style::default());
            }
            "strong" | "b" => Style { strong: true, ..style },
            "em" | "i" | "dfn" | "var" => Style { slanted: true, ..style },
            "del" | "s" | "strike" => Style { struck: true, ..style },
            "code" | "kbd" | "samp" | "tt" => Style { code: true, ..style },
            _ => style,
        };
        let (from, apart, mut to) = (draft.text.len(), BLOCKS.contains(&name), claimed(tree, at));
        if let Some(to) = to.take_if(|_| leads(tree, at)) {
            draft.cite(from, to);
        }
        draft.waiting |= apart;
        for &child in tree.children(at) {
            self.inline(child, style, depth + 1, draft);
        }
        draft.waiting |= apart;
        if let Some(to) = to {
            draft.cite(if name == "cite" { from } else { draft.text.len() }, to);
        }
    }

    fn words(&self, at: usize) -> Option<Words> {
        let mut draft = Draft::default();
        for &child in self.tree.children(at) {
            self.inline(child, Style::default(), 0, &mut draft);
        }
        draft.finish()
    }

    fn flows(&self, at: usize) -> bool {
        match self.tree.node(at) {
            Node::Text(_) => true,
            Node::Nothing => false,
            Node::Element { name, .. } => INLINE.contains(&name.as_str()) && !holds(self.tree, at, |inner| BLOCKS.contains(&self.tree.name(inner))),
        }
    }

    fn within(&mut self, at: usize, depth: usize) -> Vec<Block> {
        let tree = self.tree;
        if depth > DEPTH {
            let mut draft = Draft::default();
            draft.add(&tree.text(at), Style::default());
            return draft.finish().map(paragraph).into_iter().collect();
        }
        self.flow(tree.children(at), depth)
    }

    fn flow(&mut self, children: &[usize], depth: usize) -> Vec<Block> {
        let tree = self.tree;
        let (mut blocks, mut draft) = (Vec::new(), Draft::default());
        for &child in children.iter().filter(|child| !matches!(tree.node(**child), Node::Nothing)) {
            if self.flows(child) {
                self.inline(child, Style::default(), 0, &mut draft);
                continue;
            }
            if let Some(to) = claimed(tree, child) {
                draft.cite(draft.text.len(), to);
            }
            blocks.extend(std::mem::take(&mut draft).finish().map(paragraph));
            self.block(child, depth + 1, &mut blocks);
        }
        blocks.extend(draft.finish().map(paragraph));
        blocks
    }

    fn set(&self, at: usize, setting: Setting, blocks: &mut Vec<Block>) {
        blocks.extend(self.words(at).map(|words| Block::new(0..1, Kind::Set(setting, words))));
    }

    fn block(&mut self, at: usize, depth: usize, blocks: &mut Vec<Block>) {
        let tree = self.tree;
        let classes = tree.classes(at);
        let name = tree.name(at);
        let cutout = cutout(&classes).filter(|_| matches!(name, "aside" | "div" | "blockquote" | "figure" | "section" | "p"));
        match name {
            "" => {}
            "h1" | "h2" | "h3" | "h4" | "h5" | "h6" => self.heading(at, name, blocks),
            "p" if cutout.is_none() => {
                let setting = match () {
                    _ if any(&classes, &["standfirst", "lede", "lead", "deck", "dek", "subtitle", "strapline"]) => Some(Setting::Standfirst),
                    _ if any(&classes, &["intro", "introduction", "opener"]) => Some(Setting::Intro),
                    _ if any(&classes, &["kicker", "eyebrow", "overline"]) => Some(Setting::Kicker),
                    _ if any(&classes, &["caption"]) => Some(Setting::Caption),
                    _ => None,
                };
                match setting {
                    Some(setting) => self.set(at, setting, blocks),
                    None => blocks.extend(self.within(at, depth)),
                }
            }
            "hr" => blocks.push(Block::new(0..1, Kind::Rule)),
            "ul" | "ol" | "menu" | "dir" => self.list(at, name == "ol", &classes, depth, blocks),
            "dl" => self.terms(at, &classes, depth, blocks),
            "pre" | "listing" => self.code(at, depth, blocks),
            "table" => self.table(at, blocks),
            "figcaption" | "caption" => self.set(at, Setting::Caption, blocks),
            "blockquote" if cutout.is_none() => {
                let inner = self.within(at, depth);
                if !inner.is_empty() {
                    blocks.push(Block::new(0..1, Kind::Quote { note: None, blocks: inner }));
                }
            }
            "aside" => self.cut_out(at, cutout.unwrap_or(Cutout::Aside), depth, blocks),
            _ if cutout.is_some() => self.cut_out(at, cutout.unwrap_or(Cutout::Aside), depth, blocks),
            _ if any(&classes, &["columns", "cols", "twocolumns", "threecolumns", "columns2", "columns3", "compare", "comparison", "beforeafter", "sidebyside", "grid"]) => {
                self.columns(at, depth, blocks);
            }
            _ => blocks.extend(self.within(at, depth)),
        }
    }

    fn heading(&mut self, at: usize, name: &str, blocks: &mut Vec<Block>) {
        let Some(mut words) = self.words(at) else { return };
        words.links.clear();
        if words.text.is_empty() {
            return;
        }
        if name == "h1" && !std::mem::replace(&mut self.titled, true) {
            return blocks.push(Block::new(0..1, Kind::Set(Setting::Title, words)));
        }
        let level = name[1..].parse::<u8>().unwrap_or(2).clamp(2, 6) - 1;
        blocks.push(Block::new(0..1, Kind::Heading { level, words }));
    }

    fn cut_out(&mut self, at: usize, cutout: Cutout, depth: usize, blocks: &mut Vec<Block>) {
        let mut inner = self.within(at, depth);
        if let (Some(title), Some(Kind::Heading { words, .. } | Kind::Paragraph(words))) = (cutout.title(), inner.first().map(|block| &block.kind))
            && words.text.trim_end_matches([':', '.']).eq_ignore_ascii_case(title)
        {
            inner.remove(0);
        }
        if !inner.is_empty() {
            blocks.push(Block::new(0..1, Kind::Cutout(cutout, inner)));
        }
    }

    fn columns(&mut self, at: usize, depth: usize, blocks: &mut Vec<Block>) {
        let tree = self.tree;
        let shown = |child: &&usize| !matches!(tree.node(**child), Node::Nothing) && !(matches!(tree.node(**child), Node::Text(text) if text.trim().is_empty()));
        let (captions, lanes): (Vec<usize>, Vec<usize>) = tree.children(at).iter().filter(shown).copied().partition(|child| matches!(tree.name(*child), "figcaption" | "caption"));
        if !(2..=LANES).contains(&lanes.len()) || lanes.iter().any(|lane| self.flows(*lane) || tree.name(*lane).starts_with('h')) {
            return blocks.extend(self.within(at, depth));
        }
        let mut held = Vec::new();
        for lane in lanes {
            let mut inner = Vec::new();
            self.block(lane, depth + 1, &mut inner);
            held.push(inner);
        }
        held.retain(|lane| !lane.is_empty());
        if held.len() > 1 {
            blocks.push(Block::new(0..1, Kind::Columns(held)));
        } else {
            blocks.extend(held.into_iter().flatten());
        }
        captions.into_iter().for_each(|caption| self.set(caption, Setting::Caption, blocks));
    }

    fn list(&mut self, at: usize, ordered: bool, classes: &[String], depth: usize, blocks: &mut Vec<Block>) {
        let mut items: Vec<Item> = Vec::new();
        for &child in self.tree.children(at) {
            let inner = match self.tree.node(child) {
                Node::Nothing => continue,
                Node::Text(text) if text.trim().is_empty() => continue,
                Node::Element { name, .. } if name == "li" => self.within(child, depth + 1),
                _ if self.flows(child) => {
                    let mut draft = Draft::default();
                    self.inline(child, Style::default(), 0, &mut draft);
                    draft.finish().map(paragraph).into_iter().collect()
                }
                _ => {
                    let mut inner = Vec::new();
                    self.block(child, depth + 1, &mut inner);
                    inner
                }
            };
            if !inner.is_empty() {
                items.push(Item { done: None, lines: 0..1, blocks: inner });
            }
        }
        if items.is_empty() {
            return;
        }
        if any(classes, &["steps", "step", "process", "stages"]) {
            return blocks.push(Block::new(0..1, Kind::Steps(items)));
        }
        let first = ordered.then(|| self.tree.attribute(at, "start").and_then(|start| start.parse().ok()).unwrap_or(1));
        let loose = items.iter().any(|item| item.blocks.iter().filter(|block| matches!(block.kind, Kind::Paragraph(_))).count() > 1);
        blocks.push(Block::new(0..1, Kind::List { first, loose, items }));
    }

    fn terms(&mut self, at: usize, classes: &[String], depth: usize, blocks: &mut Vec<Block>) {
        let tree = self.tree;
        let mut parts = Vec::new();
        for &child in tree.children(at) {
            if matches!(tree.name(child), "dt" | "dd") { parts.push(child) } else { parts.extend(tree.children(child).iter().copied().filter(|inner| matches!(tree.name(*inner), "dt" | "dd"))) }
        }
        let mut terms: Vec<Term> = Vec::new();
        for part in parts {
            if tree.name(part) == "dt" {
                terms.extend(self.words(part).map(|name| Term { name, lines: 0..1, blocks: Vec::new() }));
            } else if let Some(term) = terms.last_mut() {
                let inner = self.within(part, depth + 1);
                term.blocks.extend(inner);
            } else {
                blocks.extend(self.within(part, depth + 1));
            }
        }
        if terms.is_empty() {
            return;
        }
        let short = |term: &Term| match term.blocks.as_slice() {
            [Block { kind: Kind::Paragraph(words), .. }] if words.text.chars().count() <= NAMED && term.name.text.chars().count() <= NAMED => Some(Fact { name: term.name.clone(), value: words.clone() }),
            _ => None,
        };
        let facts: Option<Vec<Fact>> = terms.iter().map(short).collect();
        match facts.filter(|facts| facts.len() <= FACTS && any(classes, &["facts", "keyfacts", "glance", "ataglance", "stats"])) {
            Some(facts) => blocks.push(Block::new(0..1, Kind::Facts(facts))),
            None => blocks.push(Block::new(0..1, Kind::Terms(terms))),
        }
    }

    fn code(&mut self, at: usize, depth: usize, blocks: &mut Vec<Block>) {
        let tree = self.tree;
        let inner = tree.find(at, "code");
        if let Some(to) = cited(tree, at).or_else(|| cited(tree, inner?)) {
            blocks.push(Block::new(0..1, Kind::Quoted(to)));
            let children = tree.children(at);
            if let Some(first) = children.iter().position(|child| !self.flows(*child) && !matches!(tree.node(*child), Node::Nothing)) {
                blocks.extend(self.flow(&children[first..], depth));
            }
            return;
        }
        let text = tree.text(at);
        let text = text.trim_matches('\n').trim_end();
        if text.is_empty() {
            return;
        }
        let written = [inner, Some(at)].into_iter().flatten().filter_map(|node| tree.attribute(node, "class"));
        let language = written.flat_map(str::split_whitespace).find_map(|class| class.strip_prefix("language-").or_else(|| class.strip_prefix("lang-"))).map(str::to_owned);
        let text: Arc<str> = text.chars().map(|c| if c.is_control() && !matches!(c, '\n' | '\t') { ' ' } else { c }).collect::<String>().into();
        blocks.push(Block::new(0..1, Kind::Code { language, from: 1, text }));
    }

    fn table(&mut self, at: usize, blocks: &mut Vec<Block>) {
        let tree = self.tree;
        let (mut rows, mut captions, mut held) = (Vec::new(), Vec::new(), vec![(at, 0)]);
        while let Some((node, depth)) = held.pop() {
            match tree.name(node) {
                "tr" => rows.push(node),
                "caption" => captions.push(node),
                _ if depth > 3 => {}
                _ => held.extend(tree.children(node).iter().rev().map(|child| (*child, depth + 1))),
            }
        }
        let cells = |row: usize| tree.children(row).iter().copied().filter(|cell| matches!(tree.name(*cell), "td" | "th")).collect::<Vec<_>>();
        let span = |cell: usize, name: &str| tree.attribute(cell, name).and_then(|held| held.trim().parse::<usize>().ok()).unwrap_or(1).max(1);
        let (mut placed, mut taken): (Vec<Vec<Option<usize>>>, Vec<usize>) = (Vec::new(), Vec::new());
        for &row in rows.iter().take(ROWS) {
            let mut held = Vec::new();
            for cell in cells(row) {
                while taken.get(held.len()).is_some_and(|left| *left > 0) {
                    held.push(None);
                }
                for nth in 0..span(cell, "colspan").min(CELLS) {
                    taken.resize(taken.len().max(held.len() + 1), 0);
                    taken[held.len()] = span(cell, "rowspan");
                    held.push((nth == 0).then_some(cell));
                }
            }
            taken.iter_mut().for_each(|left| *left = left.saturating_sub(1));
            placed.push(held);
        }
        let across = placed.iter().filter_map(|row| row.iter().rposition(Option::is_some)).max().map_or(0, |last| last + 1);
        self.cut |= across > CELLS || rows.len() > ROWS;
        let across = across.min(CELLS);
        if across == 0 {
            return captions.into_iter().for_each(|caption| self.set(caption, Setting::Caption, blocks));
        }
        let headed = rows.first().is_some_and(|row| cells(*row).iter().all(|cell| tree.name(*cell) == "th"));
        let mut written: Vec<Row> = Vec::new();
        if !headed {
            written.push(Row { lines: 0..1, cells: vec![Words::default(); across] });
        }
        for row in placed {
            let mut held: Vec<Words> = row.into_iter().take(across).map(|cell| cell.and_then(|cell| self.words(cell)).unwrap_or_default()).collect();
            held.resize(across, Words::default());
            written.push(Row { lines: 0..1, cells: held });
        }
        let number = |words: &Words| !words.text.is_empty() && words.text.chars().next().is_some_and(|c| c.is_ascii_digit() || matches!(c, '-' | '−')) && words.text.chars().count() <= 12;
        let aligned = (0..across).map(|column| if written.len() > 1 && written[1..].iter().all(|row| number(&row.cells[column])) { Align::Right } else { Align::Left });
        blocks.push(Block::new(0..1, Kind::Table { aligned: aligned.collect(), rows: written }));
        captions.into_iter().for_each(|caption| self.set(caption, Setting::Caption, blocks));
    }

    fn opened(&mut self, blocks: Vec<Block>) -> Vec<Block> {
        let mut held: Vec<Block> = Vec::with_capacity(blocks.len());
        for block in blocks {
            if matches!(block.kind, Kind::Heading { level: 1, .. }) {
                self.sections += 1;
                let kicked = held.pop_if(|last| matches!(last.kind, Kind::Set(Setting::Kicker, _)));
                while held.pop_if(|last| matches!(last.kind, Kind::Rule)).is_some() {}
                held.push(Block::new(0..1, Kind::Opener));
                let number = Words::plain(&self.sections.to_string());
                held.push(kicked.unwrap_or_else(|| Block::new(0..1, Kind::Set(Setting::Kicker, number))));
            }
            held.push(block);
        }
        held
    }
}

pub(super) fn read(tree: &Tree) -> (Vec<Block>, bool) {
    let mut reader = Reader { tree, cut: false, sections: 0, titled: false };
    let blocks = reader.within(0, 0);
    let blocks = reader.opened(blocks);
    (blocks, reader.cut)
}

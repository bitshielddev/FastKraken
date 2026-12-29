use crate::{diff_doc, repository::StatusName};
use serde::{Deserialize, Serialize};
use std::{collections::HashMap, ops::Range, sync::Arc};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) struct Anchor {
    pub(super) print: u64,
    under: u64,
    nth: u32,
}

type Seen = HashMap<(u64, u64), u32>;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Style {
    pub(crate) strong: bool,
    pub(crate) slanted: bool,
    pub(crate) struck: bool,
    pub(crate) code: bool,
    pub(crate) raw: bool,
    pub(crate) picture: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum To {
    Written(String),
    Fold(usize),
    Source(usize),
    Cite(usize),
}

impl From<&str> for To {
    fn from(written: &str) -> Self {
        Self::Written(written.to_owned())
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Link {
    pub(crate) range: Range<usize>,
    pub(crate) to: To,
    pub(crate) picture: bool,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Words {
    pub(crate) text: Arc<str>,
    pub(crate) styles: Vec<(Range<usize>, Style)>,
    pub(crate) links: Vec<Link>,
}

impl Words {
    pub(crate) fn plain(text: &str) -> Self {
        Self { text: text.into(), ..Self::default() }
    }

    pub(super) fn pictured(&self) -> bool {
        matches!(self.links.as_slice(), [link] if link.picture && link.range == (0..self.text.len()))
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Note {
    Note,
    Tip,
    Important,
    Warning,
    Caution,
}

impl Note {
    pub(crate) fn title(self) -> &'static str {
        match self {
            Self::Note => "Note",
            Self::Tip => "Tip",
            Self::Important => "Important",
            Self::Warning => "Warning",
            Self::Caution => "Caution",
        }
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Align {
    #[default]
    Left,
    Centre,
    Right,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Item {
    pub(crate) done: Option<bool>,
    pub(crate) lines: Range<u32>,
    pub(crate) blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Row {
    pub(crate) lines: Range<u32>,
    pub(crate) cells: Vec<Words>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Passage {
    pub(crate) file: usize,
    pub(crate) text: Arc<str>,
    pub(crate) rows: Vec<(diff_doc::Kind, Option<u32>)>,
}

impl Passage {
    pub(super) fn digits(&self) -> usize {
        self.rows.iter().filter_map(|(_, number)| *number).max().map_or(1, |most| most.max(1).ilog10() as usize + 1)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum Setting {
    Title,
    Standfirst,
    Intro,
    Kicker,
    Caption,
    Source,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub(crate) enum Cutout {
    Key,
    Example,
    Inference,
    Gap,
    Pull,
    Aside,
}

impl Cutout {
    pub(crate) fn title(self) -> Option<&'static str> {
        match self {
            Self::Key => Some("Key idea"),
            Self::Example => Some("Worked example"),
            Self::Inference => Some("Inference"),
            Self::Gap => Some("Gap in the evidence"),
            Self::Pull | Self::Aside => None,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Fact {
    pub(crate) name: Words,
    pub(crate) value: Words,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Term {
    pub(crate) name: Words,
    pub(crate) lines: Range<u32>,
    pub(crate) blocks: Vec<Block>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Kind {
    Heading { level: u8, words: Words },
    Paragraph(Words),
    Plain { words: Words, fixed: bool, blanks: u32 },
    Aside(Words),
    Label(Words),
    #[serde(skip)]
    Entry { file: usize, status: StatusName, open: bool, words: Words, blocks: Vec<Block> },
    Excerpt(Arc<Passage>),
    List { first: Option<u64>, loose: bool, items: Vec<Item> },
    Quote { note: Option<Note>, blocks: Vec<Block> },
    Code { language: Option<String>, from: u32, text: Arc<str> },
    Table { aligned: Vec<Align>, rows: Vec<Row> },
    Picture(Words),
    Source(Arc<str>),
    Rule,
    Set(Setting, Words),
    Opener,
    Facts(Vec<Fact>),
    Columns(Vec<Vec<Block>>),
    Cutout(Cutout, Vec<Block>),
    Steps(Vec<Item>),
    Terms(Vec<Term>),
    Quoted(String),
    Evidence(Vec<Block>),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Block {
    pub(crate) anchor: Anchor,
    pub(crate) lines: Range<u32>,
    pub(crate) kind: Kind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Article {
    pub(crate) blocks: Vec<Block>,
    pub(crate) cut: bool,
}

const EVIDENCE: u64 = 23;
const SEED: u64 = 0xcbf2_9ce4_8422_2325;

pub(crate) fn print(text: &str) -> u64 {
    mixed(SEED, text.as_bytes())
}

fn mixed(print: u64, bytes: &[u8]) -> u64 {
    bytes.iter().fold(print, |print, byte| (print ^ u64::from(*byte)).wrapping_mul(0x0000_0100_0000_01b3))
}

impl Block {
    pub(crate) fn new(lines: Range<u32>, kind: Kind) -> Self {
        Self { anchor: Anchor::default(), lines, kind }
    }

    fn settle(&mut self, under: u64, seen: &mut Seen) -> u64 {
        let within = |print: u64, blocks: &mut [Block], seen: &mut Seen| {
            blocks.iter_mut().fold(print, |print, block| {
                let added = matches!(block.kind, Kind::Evidence(_));
                let held = block.settle(under, seen);
                if added { print } else { mixed(print, &held.to_le_bytes()) }
            })
        };
        let print = match &mut self.kind {
            Kind::Heading { level, words } => mixed(mixed(SEED, &[1, *level]), words.text.as_bytes()),
            Kind::Paragraph(words) => mixed(mixed(SEED, &[2]), words.text.as_bytes()),
            Kind::List { items, .. } => items.iter_mut().fold(mixed(SEED, &[3]), |print, item| within(print, &mut item.blocks, seen)),
            Kind::Quote { blocks, .. } => within(mixed(SEED, &[4]), blocks, seen),
            Kind::Code { text, .. } => mixed(mixed(SEED, &[5]), text.as_bytes()),
            Kind::Table { rows, .. } => {
                let cells = rows.iter().flat_map(|row| &row.cells);
                cells.fold(mixed(SEED, &[6]), |print, cell| mixed(mixed(print, cell.text.as_bytes()), &[0]))
            }
            Kind::Picture(words) => mixed(mixed(SEED, &[7]), words.text.as_bytes()),
            Kind::Source(text) => mixed(mixed(SEED, &[8]), text.as_bytes()),
            Kind::Rule => mixed(SEED, &[9]),
            Kind::Plain { words, .. } => mixed(mixed(SEED, &[10]), words.text.as_bytes()),
            Kind::Aside(words) => mixed(mixed(SEED, &[11]), words.text.as_bytes()),
            Kind::Label(words) => mixed(mixed(SEED, &[12]), words.text.as_bytes()),
            Kind::Entry { words, blocks, .. } => {
                within(0, blocks, seen);
                mixed(mixed(SEED, &[13]), words.text.as_bytes())
            }
            Kind::Excerpt(passage) => mixed(mixed(SEED, &[14]), passage.text.as_bytes()),
            Kind::Set(setting, words) => mixed(mixed(SEED, &[15, *setting as u8]), words.text.as_bytes()),
            Kind::Opener => mixed(SEED, &[16]),
            Kind::Facts(facts) => {
                let words = facts.iter().flat_map(|fact| [&fact.name, &fact.value]);
                words.fold(mixed(SEED, &[17]), |print, words| mixed(mixed(print, words.text.as_bytes()), &[0]))
            }
            Kind::Columns(lanes) => lanes.iter_mut().fold(mixed(SEED, &[18]), |print, lane| within(print, lane, seen)),
            Kind::Cutout(cutout, blocks) => within(mixed(SEED, &[19, *cutout as u8]), blocks, seen),
            Kind::Steps(items) => items.iter_mut().fold(mixed(SEED, &[20]), |print, item| within(print, &mut item.blocks, seen)),
            Kind::Terms(terms) => terms.iter_mut().fold(mixed(SEED, &[21]), |print, term| within(mixed(print, term.name.text.as_bytes()), &mut term.blocks, seen)),
            Kind::Quoted(to) => mixed(mixed(SEED, &[22]), to.as_bytes()),
            Kind::Evidence(blocks) => blocks.iter_mut().fold(mixed(SEED, &[23]), |print, block| mixed(print, &block.settle(EVIDENCE, seen).to_le_bytes())),
        };
        let nth = seen.entry((print, under)).or_default();
        self.anchor = Anchor { print, under, nth: *nth };
        *nth += 1;
        print
    }
}

impl Article {
    pub(crate) fn new(mut blocks: Vec<Block>, cut: bool) -> Self {
        let mut seen = Seen::new();
        let mut over: Vec<(u8, u64)> = Vec::new();
        for block in &mut blocks {
            let heading = match block.kind {
                Kind::Heading { level, .. } => Some(level),
                Kind::Set(Setting::Title, _) => Some(1),
                _ => None,
            };
            over.truncate(heading.map_or(over.len(), |level| over.partition_point(|(above, _)| *above < level)));
            let under = over.last().map_or(0, |(_, print)| *print);
            let print = block.settle(under, &mut seen);
            over.extend(heading.map(|level| (level, mixed(under, &print.to_le_bytes()))));
        }
        Self { blocks, cut }
    }
}

pub(crate) fn slug(heading: &str) -> String {
    let kept = heading.trim().chars().filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'));
    kept.flat_map(char::to_lowercase).map(|c| if c == ' ' { '-' } else { c }).collect()
}

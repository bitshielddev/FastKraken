use super::{
    article::{Link, Style, To, Words},
    unseen,
    vocabulary::SOURCE,
};
use std::ops::{Range, RangeInclusive};

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Reference {
    pub(super) id: String,
    pub(super) lines: Option<RangeInclusive<u32>>,
    pub(super) whole: bool,
}

impl Reference {
    pub(super) fn read(written: &str) -> Option<Self> {
        let held = written.trim().strip_prefix(SOURCE)?;
        let (id, lines) = held.split_once('#').map_or((held, None), |(id, lines)| (id, Some(lines)));
        let number = |text: &str| text.trim().trim_start_matches(['L', 'l']).parse::<u32>().ok();
        let read = |text: &str| match text.split_once(['-', '–']) {
            Some((from, to)) => Some(number(from)?..=number(to)?),
            None => number(text).map(|line| line..=line),
        };
        let range = lines.and_then(read);
        Some(Self { id: id.trim().to_owned(), whole: lines.is_some() == range.is_some(), lines: range })
    }
}

pub(super) const GONE: &str = "[unavailable]";

struct Shift {
    was: Range<usize>,
    now: Range<usize>,
}

#[derive(Default)]
struct Rewrite {
    text: String,
    past: usize,
    shifts: Vec<Shift>,
}

impl Rewrite {
    fn replace(&mut self, words: &Words, was: Range<usize>, text: &str) -> usize {
        self.text.push_str(&words.text[self.past..was.start]);
        let start = self.text.len();
        self.text.push_str(text);
        self.past = was.end;
        self.shifts.push(Shift { was, now: start..self.text.len() });
        start
    }

    fn start(&self, at: usize) -> usize {
        let last = self.shifts.iter().rev().find(|shift| shift.was.start <= at);
        last.map_or(at, |shift| shift.now.end + at.saturating_sub(shift.was.end))
    }

    fn end(&self, at: usize) -> usize {
        let last = self.shifts.iter().rev().find(|shift| shift.was.start < at);
        last.map_or(at, |shift| if at > shift.was.end { shift.now.end + at - shift.was.end } else { shift.now.start })
    }

    fn finish(mut self, words: &Words) -> Words {
        self.text.push_str(&words.text[self.past..]);
        let moved = |range: &Range<usize>| self.start(range.start)..self.end(range.end);
        let styles = words.styles.iter().map(|(range, style)| (moved(range), *style)).filter(|(range, _)| range.start < range.end).collect();
        let links = words.links.iter().map(|link| Link { range: moved(&link.range), ..link.clone() });
        let links = links.map(|link| Link { range: link.range.start.min(link.range.end)..link.range.end, ..link }).collect();
        Words { styles, links, text: self.text.into() }
    }
}

fn plain(words: &Words) -> Words {
    let mut rewrite = Rewrite::default();
    for range in unseen::hidden(&words.text) {
        rewrite.replace(words, range, "");
    }
    let mut words = rewrite.finish(words);
    words.styles.iter_mut().for_each(|(_, style)| style.picture = false);
    words.styles.retain(|(_, style)| *style != Style::default());
    words
}

fn bare(text: &str) -> bool {
    let text = text.trim();
    text.starts_with(SOURCE) || text.chars().all(|c| c.is_ascii_digit() || c.is_ascii_punctuation() || c.is_whitespace())
}

pub(super) fn marked(words: &Words, mut cite: impl FnMut(&str) -> (usize, Option<usize>)) -> Words {
    let words = plain(words);
    let mut places: Vec<(Range<usize>, Vec<(usize, Option<usize>)>)> = Vec::new();
    for link in &words.links {
        let To::Written(to) = &link.to else { continue };
        if !to.trim_start().starts_with(SOURCE) {
            continue;
        }
        let label = words.text.get(link.range.clone()).unwrap_or_default();
        let named = label.trim().trim_matches(['[', ']', '(', ')']);
        let taken = !label.is_empty() && (bare(label) || Some(named) == to.trim().strip_prefix(SOURCE));
        let at = if taken { link.range.clone() } else { link.range.end..link.range.end };
        match places.last_mut() {
            Some((last, held)) if last.end == at.start && !taken => held.push(cite(to)),
            _ => places.push((at, vec![cite(to)])),
        }
    }
    let (mut rewrite, mut links, mut gone) = (Rewrite::default(), Vec::new(), Vec::new());
    for (at, held) in places {
        let before = words.text[..at.start].chars().next_back();
        let mut text = if before.is_some_and(|c| !c.is_whitespace() && !matches!(c, '(' | '[')) { "\u{a0}".to_owned() } else { String::new() };
        let mut spans = Vec::new();
        for (occurrence, number) in held {
            let from = text.len();
            text.push_str(&number.map_or_else(|| GONE.to_owned(), |number| format!("[{number}]")));
            spans.push((from..text.len(), occurrence, number.is_none()));
        }
        let start = rewrite.replace(&words, at, &text);
        for (span, occurrence, lost) in spans {
            let range = start + span.start..start + span.end;
            gone.extend(lost.then(|| (range.clone(), Style { slanted: true, ..Style::default() })));
            links.push(Link { range, to: To::Cite(occurrence), picture: false });
        }
    }
    let mut written = rewrite.finish(&Words { links: Vec::new(), ..words.clone() });
    written.links = links;
    written.styles.extend(gone);
    written.styles.sort_by_key(|(range, _)| range.start);
    written
}

pub(super) fn unlinked(words: &Words) -> Words {
    Words { links: Vec::new(), ..plain(words) }
}

use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

const SLACK: f32 = 0.1;

fn openings(text: &str) -> impl Iterator<Item = usize> {
    let joins = |c: char| matches!(c, '-' | '/' | '\u{2010}');
    unicode_linebreak::linebreaks(text).map(|(at, _)| at).filter(move |&at| {
        let before = text[..at].trim_end_matches(joins);
        let ends = |c: char| c.is_alphanumeric() || matches!(c, ')' | ']' | '}' | '>' | '.' | '_' | '%' | '*');
        before.len() == at || before.ends_with(ends)
    })
}

pub(super) fn reach(text: &str, glyphs: impl IntoIterator<Item = (usize, f32)>) -> Vec<f32> {
    let mut sums = vec![0.; text.len() + 1];
    for (at, width) in glyphs {
        if let Some(sum) = sums.get_mut(at + 1) {
            *sum += width;
        }
    }
    let mut whole = 0.;
    for sum in &mut sums {
        whole += *sum;
        *sum = whole;
    }
    sums
}

pub(super) fn cuts(text: &str, reach: &[f32], width: f32) -> Vec<usize> {
    let across = |range: Range<usize>| reach[range.end] - reach[range.start];
    let fits = |range: Range<usize>| across(range) <= width + SLACK;
    let (mut cuts, mut start, mut last) = (Vec::new(), 0, 0);
    for at in openings(text) {
        loop {
            let end = start + text[start..at].trim_end().len();
            if fits(start..end) {
                last = at;
                break;
            }
            if last > start {
                cuts.push(last);
                start = last;
                continue;
            }
            let mut letters = text[start..end].grapheme_indices(true).map(|(from, letter)| start + from + letter.len());
            let first = letters.next().unwrap_or(end);
            let cut = letters.take_while(|&letter| fits(start..letter)).last().unwrap_or(first);
            if cut >= end {
                last = at;
                break;
            }
            cuts.push(cut);
            start = cut;
        }
    }
    cuts
}

pub(super) fn longest(text: &str, reach: &[f32]) -> f32 {
    let mut start = 0;
    let pieces = openings(text).map(|at| {
        let end = start + text[start..at].trim_end().len();
        let width = reach[end] - reach[start];
        start = at;
        width
    });
    pieces.fold(0., f32::max)
}

#[derive(Clone, Debug, PartialEq)]
pub(super) struct Cluster {
    text: Range<usize>,
    x: Range<f32>,
    back: bool,
}

impl Cluster {
    fn side(&self, after: bool) -> f32 {
        if self.back == after { self.x.start } else { self.x.end }
    }
}

pub(super) fn clusters(text: &str, width: f32, glyphs: &[(usize, f32)]) -> Option<Vec<Cluster>> {
    if glyphs.is_sorted_by_key(|(at, _)| *at) {
        return None;
    }
    let letters: Vec<usize> = text.grapheme_indices(true).map(|(at, _)| at).collect();
    let mut found: Vec<Cluster> = Vec::new();
    for &(at, x) in glyphs {
        let start = letters[letters.partition_point(|&letter| letter <= at).saturating_sub(1)];
        match found.last_mut() {
            Some(last) if last.text.start == start => last.x.start = last.x.start.min(x),
            _ => found.push(Cluster { text: start..start, x: x..width, back: false }),
        }
    }
    let mut starts: Vec<usize> = found.iter().map(|cluster| cluster.text.start).collect();
    starts.sort_unstable();
    starts.dedup();
    for at in 0..found.len() {
        let next = starts.partition_point(|&start| start <= found[at].text.start);
        found[at].text.end = starts.get(next).copied().unwrap_or(text.len());
        if let Some(after) = found.get(at + 1).map(|after| after.x.start) {
            found[at].x.end = after.max(found[at].x.start);
        }
    }
    for at in 0..found.len() {
        let held = found[at].text.clone();
        let before = at.checked_sub(1).is_some_and(|before| found[before].text.start == held.end);
        let after = found.get(at + 1).is_some_and(|after| after.text.end == held.start);
        found[at].back = before || after;
    }
    Some(found)
}

pub(super) fn spans(clusters: &[Cluster], range: &Range<usize>) -> Vec<Range<f32>> {
    let mut spans: Vec<Range<f32>> = Vec::new();
    let mut joined = false;
    for cluster in clusters {
        let held = cluster.text.start < range.end && cluster.text.end > range.start;
        match spans.last_mut() {
            Some(span) if held && joined => span.end = cluster.x.end,
            _ if held => spans.push(cluster.x.clone()),
            _ => {}
        }
        joined = held;
    }
    spans
}

pub(super) fn place(clusters: &[Cluster], at: usize) -> f32 {
    let held = clusters.iter().find(|cluster| cluster.text.contains(&at)).map(|cluster| cluster.side(false));
    held.or_else(|| clusters.iter().max_by_key(|cluster| cluster.text.end).map(|last| last.side(true))).unwrap_or(0.)
}

fn under(clusters: &[Cluster], x: f32) -> Option<&Cluster> {
    clusters.iter().find(|cluster| x < cluster.x.end).or(clusters.last())
}

pub(super) fn letter(clusters: &[Cluster], x: f32) -> usize {
    under(clusters, x).map_or(0, |cluster| cluster.text.start)
}

pub(super) fn nearest(clusters: &[Cluster], x: f32) -> usize {
    under(clusters, x).map_or(0, |cluster| {
        let after = (cluster.side(true) - x).abs() < (cluster.side(false) - x).abs();
        if after { cluster.text.end } else { cluster.text.start }
    })
}

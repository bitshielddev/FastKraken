use super::material::{Key, Part};
use std::{borrow::Cow, ops::Range, path::Path};

pub(super) const PAGE: usize = 16_000;
const WIDEST: usize = 6_000;
const HEAD: usize = 400;
pub(super) const RECORDED: [&str; 10] = [".json", ".jsonl", ".csv", ".tsv", ".lock", "-lock.yaml", ".sum", ".svg", ".map", ".snap"];

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Leaf {
    pub(super) key: Key,
    pub(super) of: Option<(usize, usize)>,
    pub(super) title: String,
    pub(super) status: Option<&'static str>,
    pub(super) ids: Vec<String>,
    pub(super) pages: Vec<String>,
    pub(super) added: usize,
    pub(super) removed: usize,
    pub(super) clipped: bool,
    pub(super) recorded: bool,
}

fn sourced(line: &str) -> Option<&str> {
    let (id, rest) = line.strip_prefix('[')?.split_once("] ")?;
    (id.len() == 5 && id.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(rest)
}

fn head(lines: &[&str], message: bool) -> usize {
    if message { 1 } else { 1 + lines.iter().skip(1).take_while(|line| sourced(line).is_some()).count() }
}

fn repeated(line: &str) -> bool {
    sourced(line).is_none_or(|rest| ["after:", "before:", "message"].iter().any(|start| rest.starts_with(start)))
}

fn brief(line: &str) -> Cow<'_, str> {
    if line.len() <= HEAD || sourced(line).is_none() {
        return line.into();
    }
    let near = &line[..line.floor_char_boundary(HEAD)];
    format!("{}, and the others numbered in the text", near.rsplit_once(", ").map_or(near, |(near, _)| near)).into()
}

fn clip(line: &str) -> Option<String> {
    (line.len() > WIDEST).then(|| format!("{} (the rest of this line, {} more bytes, is not shown)", &line[..line.floor_char_boundary(WIDEST)], line.len() - line.floor_char_boundary(WIDEST)))
}

fn paged(text: &str, message: bool) -> (Vec<String>, bool) {
    let lines: Vec<&str> = text.trim_end_matches('\n').split('\n').collect();
    let (heads, body) = lines.split_at(head(&lines, message).min(lines.len()));
    let (again, once): (Vec<Cow<str>>, Vec<Cow<str>>) = heads.iter().map(|line| brief(line)).partition(|line| repeated(line));
    let again = again.join("\n") + "\n";
    let (mut pages, mut page, mut clipped) = (Vec::new(), again.clone(), false);
    for line in once.iter().map(|line| &**line).chain(body.iter().copied()) {
        let cut = clip(line);
        clipped |= cut.is_some();
        let line = cut.as_deref().unwrap_or(line);
        if page.len() > again.len() && page.len() + line.len() + 1 > PAGE {
            pages.push(std::mem::replace(&mut page, again.clone()));
        }
        page.push_str(line);
        page.push('\n');
    }
    pages.push(page);
    (pages, clipped)
}

impl Leaf {
    pub(super) fn new(part: &Part, commits: Option<usize>) -> Self {
        let (pages, clipped) = paged(&part.text, part.file.is_none());
        let changed = |sign: char| if part.file.is_some() { part.text.lines().filter(|line| line.starts_with(sign)).count() } else { 0 };
        let status = part.file.as_ref().map(|file| file.status);
        let (added, removed) = (changed('+'), changed('-'));
        let recorded = matches!(&part.key, Key::File { path, .. } if RECORDED.iter().any(|ending| path.to_string_lossy().ends_with(ending)));
        Self { key: part.key.clone(), of: commits.filter(|_| part.file.is_some()).map(|commits| (part.nth, commits)), title: part.title.clone(), status, ids: part.ids.clone(), pages, added, removed, clipped, recorded }
    }

    pub(super) fn message(&self) -> bool {
        self.status.is_none()
    }

    pub(super) fn path(&self) -> Option<&Path> {
        if let Key::File { path, .. } = &self.key { Some(path) } else { None }
    }

    pub(super) fn listed(&self, number: usize) -> String {
        let Some(status) = self.status else { return format!("{number}. {}", self.title) };
        let pages = if self.pages.len() > 1 { format!(", {} pages", self.pages.len()) } else { String::new() };
        let of = self.of.map(|(nth, of)| format!(", in commit {nth} of {of}")).unwrap_or_default();
        format!("{number}. {} {} +{} -{}{pages}{of}", self.title, status.to_lowercase(), self.added, self.removed)
    }

    pub(super) fn shown(&self, number: usize, pages: Range<usize>) -> String {
        let one = |at: usize| {
            let of = if self.pages.len() > 1 { format!(", page {} of {}", at + 1, self.pages.len()) } else { String::new() };
            let commit = self.of.map(|(nth, of)| format!("in commit {nth} of {of}\n")).unwrap_or_default();
            format!("PART {number}{of}\n{commit}{}", self.pages[at])
        };
        pages.map(one).collect::<Vec<_>>().join("\n")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn text(rows: usize) -> String {
        let rows: String = (1..=rows).map(|at| format!("+{at}|let row_{at} = {};\n", "x".repeat(60))).collect();
        format!("file src/tide.rs, modified\n[b4k7m] after: lines 1-900\n[c5h8n] before: lines 1-2\n[d6j9p] heading, after: line 3\n{rows}")
    }

    #[test]
    fn a_long_part_comes_in_pages_that_each_name_their_sources() {
        let (pages, clipped) = paged(&text(900), false);
        assert!(pages.len() > 3 && !clipped);
        for (at, page) in pages.iter().enumerate() {
            assert!(page.len() <= PAGE, "{}", page.len());
            assert!(page.starts_with("file src/tide.rs, modified\n[b4k7m] after"), "{page}");
            assert_eq!(page.contains("[d6j9p] heading"), at == 0);
        }
        let rows = |text: &str| text.lines().filter(|line| line.starts_with('+')).map(str::to_owned).collect::<Vec<_>>();
        assert_eq!(pages.iter().flat_map(|page| rows(page)).collect::<Vec<_>>(), rows(&text(900)), "nothing is lost between pages");
    }

    #[test]
    fn a_file_with_many_small_changes_keeps_whole_pages() {
        let spans = |from: u32| (0..2_000).map(|at| (from + at * 10).to_string()).collect::<Vec<_>>().join(", ");
        let rows: String = (0..2_000).map(|at| format!("-{}|version = {at}\n+{}|version = {}\n...\n", 1 + at * 10, 2 + at * 10, at + 1)).collect();
        let text = format!("file big.lock, modified\n[b4k7m] after: lines {}\n[c5h8n] before: lines {}\n{rows}", spans(2), spans(1));
        let (pages, clipped) = paged(&text, false);
        assert!(!clipped && pages.len() <= rows.len() / 14_000 + 1, "{} pages", pages.len());
        assert!(pages.iter().all(|page| page.len() <= PAGE && page.starts_with("file big.lock, modified\n[b4k7m] after: lines 2, 12, ") && page.contains(", and the others numbered in the text\n[c5h8n] before: lines 1, 11, ")));
        assert_eq!(pages.iter().map(|page| page.matches("version = ").count()).sum::<usize>(), 4_000);
    }

    #[test]
    fn a_line_too_wide_for_a_page_is_cut_and_says_so() {
        let wide = format!("file data.json, added\n[b4k7m] after: line 1\n+1|{}\n", "é".repeat(40_000));
        let (pages, clipped) = paged(&wide, false);
        assert!(clipped && pages.len() == 1);
        assert!(pages[0].len() < WIDEST + 200 && pages[0].contains("more bytes, is not shown"));
    }

    #[test]
    fn a_message_keeps_its_one_source_line_as_head() {
        let message = format!("[b4k7m] message of commit 1 of 2: lines 1-400\n{}", (1..=400).map(|at| format!("{at}|{}\n", "word ".repeat(12))).collect::<String>());
        let (pages, _) = paged(&message, true);
        assert!(pages.len() > 1 && pages.iter().all(|page| page.starts_with("[b4k7m] message of commit 1 of 2")));
        assert_eq!(paged("message of commit 1 of 1: empty\n", true).0, ["message of commit 1 of 1: empty\n"]);
    }
}

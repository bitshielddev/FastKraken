use super::{Result, blobs, reading};
use crate::repository::{Repository, checked, raw_path, validate_oid};
use std::{
    collections::{BTreeMap, HashMap},
    fmt,
    ops::{Bound, Range},
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
};
use unicode_normalization::UnicodeNormalization;

const LONG: usize = 25;
const SNIFFED: usize = 8000;
const ABSENT: &str = "000000";
const UNREADABLE: &str = "Git described the changes in this commit in a way FastKraken cannot read.";
const SETTINGS: &[&str] = &[
    "diff-tree",
    "-r",
    "-z",
    "--raw",
    "--patch",
    "--unified=0",
    "--inter-hunk-context=0",
    "--irreversible-delete",
    "--full-index",
    "--no-abbrev",
    "--no-color",
    "--no-ext-diff",
    "--no-textconv",
    "--no-relative",
    "--find-renames",
    "-l1000",
    "--diff-algorithm=histogram",
    "--indent-heuristic",
    "--ignore-submodules=none",
    "--submodule=short",
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(crate) enum Id {
    File(usize),
    Piece(usize),
}

impl Id {
    pub(crate) fn parse(text: &str) -> Option<Self> {
        let (kind, number) = text.trim().split_at_checked(1)?;
        if number.starts_with('0') || !number.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let number = number.parse().ok()?;
        match kind {
            "f" => Some(Self::File(number)),
            "u" => Some(Self::Piece(number)),
            _ => None,
        }
    }
}

impl fmt::Display for Id {
    fn fmt(&self, out: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(number) => write!(out, "f{number}"),
            Self::Piece(number) => write!(out, "u{number}"),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Form {
    Pieces,
    Whole,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Change {
    Added,
    Deleted,
    Modified,
    Renamed,
    Retyped,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Whole,
    Rename,
    Mode,
    Lines { gone: Range<usize>, came: Range<usize> },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Unit {
    pub(crate) id: Id,
    pub(crate) file: usize,
    pub(crate) kind: Kind,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Lines {
    bytes: Vec<u8>,
    ends: Vec<usize>,
}

impl Lines {
    pub(super) fn new(bytes: Vec<u8>) -> Self {
        let mut ends: Vec<usize> = bytes.iter().enumerate().filter(|&(_, &b)| b == b'\n').map(|(at, _)| at + 1).collect();
        if ends.last().copied().unwrap_or(0) < bytes.len() {
            ends.push(bytes.len());
        }
        Self { bytes, ends }
    }

    pub(crate) fn len(&self) -> usize {
        self.ends.len()
    }

    fn start(&self, line: usize) -> usize {
        if line == 0 { 0 } else { self.ends[line - 1] }
    }

    pub(crate) fn part(&self, lines: Range<usize>) -> &[u8] {
        &self.bytes[self.start(lines.start)..self.start(lines.end)]
    }

    pub(crate) fn line(&self, line: usize) -> &[u8] {
        self.part(line..line + 1)
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Text {
    pub(crate) old: Lines,
    pub(crate) new: Lines,
    pieces: Vec<Unit>,
}

impl Text {
    pub(super) fn pieces(&self) -> &[Unit] {
        &self.pieces
    }
}

#[derive(Clone, Debug)]
pub(crate) struct File {
    pub(crate) change: Change,
    pub(crate) old: PathBuf,
    pub(crate) path: PathBuf,
    pub(crate) old_mode: String,
    pub(crate) mode: String,
    pub(super) old_oid: String,
    pub(super) oid: String,
    pub(crate) text: Option<Text>,
    form: Form,
    whole: Unit,
}

impl File {
    pub(crate) fn units(&self) -> &[Unit] {
        match (&self.text, self.form) {
            (Some(text), Form::Pieces) => &text.pieces,
            _ => std::slice::from_ref(&self.whole),
        }
    }

    #[cfg_attr(not(test), allow(dead_code))]
    pub(crate) fn form(&self) -> Form {
        if self.text.is_some() { self.form } else { Form::Whole }
    }

    pub(crate) fn whole(&self) -> Id {
        self.whole.id
    }

    fn turning(&self) -> Vec<Id> {
        let units = self.units();
        match self.change {
            Change::Renamed => units.iter().filter(|unit| matches!(unit.kind, Kind::Rename | Kind::Whole)).map(|unit| unit.id).collect(),
            _ => units.iter().map(|unit| unit.id).collect(),
        }
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Cut {
    pub(super) commit: String,
    pub(super) base: Option<String>,
    pub(crate) files: Vec<File>,
    tied: Vec<Vec<usize>>,
}

impl Cut {
    pub(crate) fn regroup(&mut self, file: usize, form: Form) {
        if let Some(file) = self.files.get_mut(file) {
            file.form = form;
        }
    }

    pub(crate) fn units(&self) -> impl Iterator<Item = &Unit> {
        self.files.iter().flat_map(File::units)
    }

    pub(crate) fn ties(&self) -> Vec<Vec<Id>> {
        self.tied.iter().map(|group| group.iter().flat_map(|&file| self.files[file].turning()).collect()).collect()
    }

    pub(crate) fn tied(&self) -> &[Vec<usize>] {
        &self.tied
    }

    pub(crate) fn choices(&self) -> usize {
        let tied: usize = self.ties().iter().map(|group| group.len() - 1).sum();
        self.units().count() - tied
    }
}

struct Entry {
    code: u8,
    modes: [String; 2],
    oids: [String; 2],
    paths: [PathBuf; 2],
}

fn entries(mut raw: &[u8]) -> Option<(Vec<Entry>, &[u8])> {
    fn field<'a>(raw: &mut &'a [u8]) -> Option<&'a [u8]> {
        let end = raw.iter().position(|&b| b == 0)?;
        let found = &raw[..end];
        *raw = &raw[end + 1..];
        Some(found)
    }
    let mut found = Vec::new();
    while raw.first() == Some(&b':') {
        let head = std::str::from_utf8(&field(&mut raw)?[1..]).ok()?;
        let fields: Vec<&str> = head.split(' ').collect();
        let &[old_mode, mode, old_oid, oid, status] = fields.as_slice() else { return None };
        validate_oid(old_oid).ok()?;
        validate_oid(oid).ok()?;
        let code = *status.as_bytes().first()?;
        let old = raw_path(field(&mut raw)?);
        let path = if code == b'R' { raw_path(field(&mut raw)?) } else { old.clone() };
        found.push(Entry {
            code,
            modes: [old_mode.to_owned(), mode.to_owned()],
            oids: [old_oid.to_owned(), oid.to_owned()],
            paths: [old, path],
        });
    }
    Some((found, raw.strip_prefix(b"\0").unwrap_or(raw)))
}

fn sections(patch: &[u8]) -> Vec<&[u8]> {
    const HEAD: &[u8] = b"diff --git ";
    let mut starts = Vec::new();
    let mut at = 0;
    for line in patch.split_inclusive(|&b| b == b'\n') {
        if line.starts_with(HEAD) {
            starts.push(at);
        }
        at += line.len();
    }
    starts.push(patch.len());
    starts.windows(2).map(|pair| &patch[pair[0]..pair[1]]).collect()
}

fn hunk(line: &[u8]) -> Option<(Range<usize>, Range<usize>)> {
    let found = crate::line_patch::range(line)?;
    let side = |start: i64, count: i64| -> Option<Range<usize>> {
        let (start, count) = (usize::try_from(start).ok()?, usize::try_from(count).ok()?);
        let start = if count == 0 { start } else { start.checked_sub(1)? };
        Some(start..start.checked_add(count)?)
    };
    Some((side(found.old, found.old_count)?, side(found.new, found.new_count)?))
}

fn segments(new: &Lines, came: Range<usize>) -> Vec<Range<usize>> {
    if came.len() < 2 * LONG {
        return vec![came];
    }
    let mut found = Vec::new();
    let mut from = came.start;
    for at in came.start + 1..came.end {
        let opens = new.line(at).first().is_some_and(|b| !b" \t\n\r})]".contains(b));
        if at - from >= LONG && came.end - at >= LONG / 2 && opens && new.line(at - 1).trim_ascii().is_empty() {
            found.push(from..at);
            from = at;
        }
    }
    found.push(from..came.end);
    found
}

pub(super) fn woven<'a>(text: &Text, taken: impl Iterator<Item = (&'a Unit, bool)>) -> Vec<u8> {
    let mut out = Vec::with_capacity(text.new.bytes.len().max(text.old.bytes.len()));
    let mut at = 0;
    for (unit, taken) in taken {
        let Kind::Lines { gone, came } = &unit.kind else { continue };
        if gone.start > at {
            out.extend_from_slice(text.old.part(at..gone.start));
            at = gone.start;
        }
        if taken {
            out.extend_from_slice(text.new.part(came.clone()));
            at = gone.end;
        }
    }
    out.extend_from_slice(text.old.part(at..text.old.len()));
    out
}

fn sound(hunks: &[(Range<usize>, Range<usize>)], old: &Lines, new: &Lines) -> bool {
    let ordered = hunks.windows(2).all(|pair| pair[0].0.end <= pair[1].0.start && pair[0].1.end <= pair[1].1.start);
    ordered && hunks.last().is_some_and(|(gone, came)| gone.end <= old.len() && came.end <= new.len())
}

fn regular(mode: &str) -> bool {
    matches!(mode, "100644" | "100755")
}

fn plain(bytes: &[u8]) -> bool {
    !bytes[..bytes.len().min(SNIFFED)].contains(&0)
}

pub(crate) fn cut(repo: &Repository, commit: &str, base: Option<&str>) -> Result<Cut> {
    validate_oid(commit)?;
    let from = match base {
        Some(base) => {
            validate_oid(base)?;
            base.to_owned()
        }
        None => crate::compare::empty_tree_like(commit),
    };
    let shown = checked(reading(repo).env_remove("GIT_DIFF_OPTS").args(SETTINGS).args([&from, commit, "--"]))?;
    let (entries, patch) = entries(&shown).ok_or(UNREADABLE)?;
    let mut sections = sections(patch).into_iter();
    let mut found = Vec::with_capacity(entries.len());
    let mut wanted = Vec::new();
    for entry in entries {
        let section = sections.next().ok_or(UNREADABLE)?;
        if entry.code == b'T' {
            sections.next().ok_or(UNREADABLE)?;
        }
        let text = matches!(entry.code, b'A' | b'M' | b'R') && entry.modes.iter().all(|mode| regular(mode) || mode == ABSENT);
        let mut hunks = Vec::new();
        if text {
            for line in section.split(|&b| b == b'\n').filter(|line| line.starts_with(b"@@ -")) {
                hunks.push(hunk(line).ok_or(UNREADABLE)?);
            }
        }
        if !hunks.is_empty() {
            wanted.extend(entry.oids.iter().zip(&entry.modes).filter(|(_, mode)| *mode != ABSENT).map(|(oid, _)| oid.clone()));
        }
        found.push((entry, hunks));
    }
    if sections.next().is_some() {
        return Err(UNREADABLE.to_owned());
    }
    let contents = blobs(repo, &wanted)?;
    let mut numbered = 0;
    let mut files = Vec::with_capacity(found.len());
    for (at, (entry, hunks)) in found.into_iter().enumerate() {
        let change = match entry.code {
            b'A' => Change::Added,
            b'D' => Change::Deleted,
            b'M' => Change::Modified,
            b'R' => Change::Renamed,
            b'T' => Change::Retyped,
            _ => return Err(UNREADABLE.to_owned()),
        };
        let text = if hunks.is_empty() { None } else { text(at, change, &entry, hunks, &contents, &mut numbered)? };
        let ([old_mode, mode], [old_oid, oid], [old, path]) = (entry.modes, entry.oids, entry.paths);
        let whole = Unit { id: Id::File(at + 1), file: at, kind: Kind::Whole };
        files.push(File { change, old, path, old_mode, mode, old_oid, oid, text, form: Form::Pieces, whole });
    }
    let tied = tied(&files);
    Ok(Cut { commit: commit.to_owned(), base: base.map(str::to_owned), files, tied })
}

fn text(
    file: usize,
    change: Change,
    entry: &Entry,
    hunks: Vec<(Range<usize>, Range<usize>)>,
    contents: &HashMap<String, Vec<u8>>,
    numbered: &mut usize,
) -> Result<Option<Text>> {
    let content = |side: usize| match entry.modes[side].as_str() {
        ABSENT => Ok(Vec::new()),
        _ => contents.get(&entry.oids[side]).cloned().ok_or("A file this commit changed is missing from the repository."),
    };
    let (old, new) = (content(0)?, content(1)?);
    if !plain(&old) || !plain(&new) {
        return Ok(None);
    }
    let (old, new) = (Lines::new(old), Lines::new(new));
    if !sound(&hunks, &old, &new) {
        return Ok(None);
    }
    let mut kinds = Vec::new();
    if change == Change::Renamed {
        kinds.push(Kind::Rename);
    }
    if change != Change::Added && entry.modes[0] != entry.modes[1] {
        kinds.push(Kind::Mode);
    }
    for (gone, came) in hunks {
        let cuts = if gone.is_empty() { segments(&new, came) } else { vec![came] };
        kinds.extend(cuts.into_iter().map(|came| Kind::Lines { gone: gone.clone(), came }));
    }
    let first = *numbered;
    let pieces = kinds.into_iter().zip(first + 1..).map(|(kind, number)| Unit { id: Id::Piece(number), file, kind }).collect();
    let text = Text { old, new, pieces };
    if woven(&text, text.pieces.iter().map(|unit| (unit, true))) != text.new.bytes {
        return Ok(None);
    }
    *numbered += text.pieces.len();
    Ok(Some(text))
}

pub(super) fn folded(path: &Path) -> String {
    let text = String::from_utf8_lossy(path.as_os_str().as_bytes());
    text.nfd().flat_map(char::to_uppercase).flat_map(char::to_lowercase).nfd().collect()
}

fn tied(files: &[File]) -> Vec<Vec<usize>> {
    fn head(heads: &mut [usize], mut at: usize) -> usize {
        while heads[at] != at {
            heads[at] = heads[heads[at]];
            at = heads[at];
        }
        at
    }
    let mut heads: Vec<usize> = (0..files.len()).collect();
    for (one, other) in clashes(files) {
        let (one, other) = (head(&mut heads, one), head(&mut heads, other));
        heads[one.max(other)] = one.min(other);
    }
    let mut groups: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for at in 0..files.len() {
        groups.entry(head(&mut heads, at)).or_default().push(at);
    }
    groups.into_values().filter(|group| group.len() > 1).collect()
}

fn clashes(files: &[File]) -> Vec<(usize, usize)> {
    let mut left: BTreeMap<String, Vec<usize>> = BTreeMap::new();
    for (at, file) in files.iter().enumerate() {
        if matches!(file.change, Change::Deleted | Change::Renamed) {
            left.entry(folded(&file.old)).or_default().push(at);
        }
    }
    let mut found = Vec::new();
    for (at, file) in files.iter().enumerate() {
        if !matches!(file.change, Change::Added | Change::Renamed) {
            continue;
        }
        let path = folded(&file.path);
        let above = path.match_indices('/').map(|(end, _)| &path[..end]).chain([path.as_str()]);
        let mut met: Vec<usize> = above.filter_map(|name| left.get(name)).flatten().copied().collect();
        let within = format!("{path}/");
        let below = left.range::<String, _>((Bound::Included(&within), Bound::Unbounded));
        met.extend(below.take_while(|(name, _)| name.starts_with(&within)).flat_map(|(_, files)| files));
        found.extend(met.into_iter().filter(|&other| other != at).map(|other| (at, other)));
    }
    found
}


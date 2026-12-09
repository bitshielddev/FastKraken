use crate::{
    Tab, kit,
    repository::{Repository, checked},
    theme::{palette, px},
};
use gpui::{Context, Div, FontWeight, Window, div, prelude::*};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs::{self, Metadata},
    io::Read,
    path::{Path, PathBuf},
    time::SystemTime,
};

pub(crate) const BATCH: usize = 64;
const UNTRACKED_LARGEST: u64 = 64 << 20;
const BINARY_PROBE: usize = 8000;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Size {
    pub(crate) files: u32,
    pub(crate) added: u32,
    pub(crate) deleted: u32,
}

impl Size {
    pub(crate) fn lines(&self) -> u32 {
        self.added.saturating_add(self.deleted)
    }

    fn plus(self, other: Size) -> Size {
        Size {
            files: self.files.saturating_add(other.files),
            added: self.added.saturating_add(other.added),
            deleted: self.deleted.saturating_add(other.deleted),
        }
    }

    pub(crate) fn tip(&self) -> String {
        let count = |count: u32, one: &str, many: &str| if count == 1 { format!("1 {one}") } else { format!("{count} {many}") };
        if self.files == 0 {
            return "No files changed".to_owned();
        }
        format!(
            "{} changed, {}, {}",
            count(self.files, "file", "files"),
            count(self.added, "addition", "additions"),
            count(self.deleted, "deletion", "deletions"),
        )
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Working {
    pub(crate) unstaged: Size,
    pub(crate) staged: Size,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

type Counted = HashMap<PathBuf, (Stamp, u32)>;

#[derive(Debug, Default)]
pub(crate) struct State {
    sizes: HashMap<String, Size>,
    asked: HashSet<String>,
    queue: VecDeque<String>,
    running: bool,
    working: Option<Working>,
    measuring: bool,
    remeasure: bool,
    counted: Counted,
}

impl State {
    pub(crate) fn of(&self, oid: &str) -> Option<Size> {
        self.sizes.get(oid).copied()
    }

    pub(crate) fn working(&self) -> Option<Working> {
        self.working
    }

    pub(crate) fn unknown<'a>(&self, oids: impl IntoIterator<Item = &'a str>) -> Vec<String> {
        oids.into_iter().filter(|oid| !self.asked.contains(*oid)).map(str::to_owned).collect()
    }

    fn ask(&mut self, oids: Vec<String>) {
        let fresh: Vec<String> = oids.into_iter().filter(|oid| self.asked.insert(oid.clone())).collect();
        for oid in fresh.into_iter().rev() {
            self.queue.push_front(oid);
        }
    }

    fn next_batch(&mut self) -> Vec<String> {
        let count = self.queue.len().min(BATCH);
        self.queue.drain(..count).collect()
    }
}

#[derive(Clone, Debug)]
pub enum Action {
    Load(Vec<String>),
}

pub(crate) fn parse(output: &str) -> HashMap<String, Size> {
    let mut sizes = HashMap::new();
    let mut current: Option<String> = None;
    for line in output.lines() {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if !line.starts_with(' ') && trimmed.bytes().all(|b| b.is_ascii_hexdigit()) {
            sizes.insert(trimmed.to_owned(), Size::default());
            current = Some(trimmed.to_owned());
            continue;
        }
        let Some(size) = current.as_ref().and_then(|oid| sizes.get_mut(oid)) else { continue };
        tally_into(size, trimmed);
    }
    sizes
}

fn tally(line: &str) -> Size {
    let mut size = Size::default();
    tally_into(&mut size, line);
    size
}

fn tally_into(size: &mut Size, line: &str) {
    for part in line.trim().split(", ") {
        let Some((number, what)) = part.split_once(' ') else { continue };
        let Ok(number) = number.parse::<u32>() else { continue };
        if what.starts_with("file") {
            size.files = number;
        } else if what.starts_with("insertion") {
            size.added = number;
        } else if what.starts_with("deletion") {
            size.deleted = number;
        }
    }
}

pub(crate) fn measure(repo: &Repository, oids: &[String]) -> Result<HashMap<String, Size>, String> {
    Ok(parse(&repo.commit_sizes(oids)?))
}

fn diff_size(repo: &Repository, staged: bool) -> Result<Size, String> {
    let mut command = repo.read_command();
    command.args(["diff", "--shortstat", "--no-ext-diff", "--no-textconv", "--no-color"]);
    if staged {
        command.args(["--cached", "--find-renames"]);
    }
    Ok(tally(&String::from_utf8_lossy(&checked(&mut command)?)))
}

fn lines_in(path: &Path, meta: &Metadata) -> u32 {
    if meta.file_type().is_symlink() {
        return 1;
    }
    if !meta.is_file() || meta.len() > UNTRACKED_LARGEST {
        return 0;
    }
    let Ok(mut file) = fs::File::open(path) else { return 0 };
    let mut buffer = vec![0u8; 64 * 1024];
    let (mut read, mut breaks, mut last) = (0usize, 0usize, None);
    loop {
        let count = match file.read(&mut buffer) {
            Ok(0) => break,
            Ok(count) => count,
            Err(err) if err.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => return 0,
        };
        let chunk = &buffer[..count];
        if read < BINARY_PROBE && chunk[..count.min(BINARY_PROBE - read)].contains(&0) {
            return 0;
        }
        read += count;
        breaks += chunk.iter().filter(|byte| **byte == b'\n').count();
        last = chunk.last().copied();
    }
    let partial = usize::from(last.is_some_and(|byte| byte != b'\n'));
    u32::try_from(breaks + partial).unwrap_or(u32::MAX)
}

fn untracked_size(root: &Path, paths: &[PathBuf], before: &Counted) -> (Size, Counted) {
    let mut size = Size::default();
    let mut counted = Counted::new();
    for path in paths {
        let full = root.join(path);
        let Ok(meta) = fs::symlink_metadata(&full) else { continue };
        let stamp = Stamp { len: meta.len(), modified: meta.modified().ok() };
        let lines = match before.get(path) {
            Some((seen, lines)) if *seen == stamp => *lines,
            _ => lines_in(&full, &meta),
        };
        counted.insert(path.clone(), (stamp, lines));
        size = size.plus(Size { files: 1, added: lines, deleted: 0 });
    }
    (size, counted)
}

fn measure_working(
    repo: &Repository,
    sides: (bool, bool),
    untracked: &[PathBuf],
    before: Counted,
) -> (Result<Working, String>, Counted) {
    let (unstaged, staged) = sides;
    let (fresh, counted) = if unstaged { untracked_size(&repo.root, untracked, &before) } else { (Size::default(), before) };
    let measured = (|| {
        Ok(Working {
            unstaged: if unstaged { diff_size(repo, false)?.plus(fresh) } else { Size::default() },
            staged: if staged { diff_size(repo, true)? } else { Size::default() },
        })
    })();
    (measured, counted)
}

pub(crate) fn status_changed(tab: &mut Tab, cx: &mut Context<Tab>) {
    let state = &mut tab.ui.changes;
    if state.measuring {
        state.remeasure = true;
        return;
    }
    let Some(repo) = tab.repo.clone() else { return };
    let staged = tab.ui.files.iter().any(|file| file.staged);
    let unstaged = tab.ui.files.iter().any(|file| !file.staged);
    if !staged && !unstaged {
        state.working = Some(Working::default());
        state.counted.clear();
        return;
    }
    let untracked: Vec<PathBuf> = tab
        .ui
        .files
        .iter()
        .filter(|file| !file.staged && file.status == "Untracked")
        .map(|file| file.path.clone())
        .collect();
    let before = std::mem::take(&mut state.counted);
    state.measuring = true;
    let epoch = tab.epoch;
    Tab::work(
        cx,
        move || measure_working(&repo, (unstaged, staged), &untracked, before),
        move |tab, (measured, counted), cx| {
            if tab.epoch != epoch {
                return;
            }
            let state = &mut tab.ui.changes;
            state.measuring = false;
            state.counted = counted;
            state.working = measured.ok();
            cx.notify();
            if std::mem::take(&mut state.remeasure) {
                status_changed(tab, cx);
            }
        },
    );
}

pub(crate) fn counts(size: Size, text: f32, weight: FontWeight) -> Div {
    div()
        .flex()
        .items_center()
        .min_w_0()
        .gap(px(5.))
        .when(size.added > 0, |d| {
            d.child(kit::fit(format!("+{}", size.added)).size(text).weight(weight).color(palette().added))
        })
        .when(size.deleted > 0, |d| {
            d.child(kit::fit(format!("−{}", size.deleted)).size(text).weight(weight).color(palette().deleted))
        })
}

fn run(tab: &mut Tab, cx: &mut Context<Tab>) {
    if tab.ui.changes.running {
        return;
    }
    let Some(repo) = tab.repo.clone() else { return };
    let batch = tab.ui.changes.next_batch();
    if batch.is_empty() {
        return;
    }
    tab.ui.changes.running = true;
    let epoch = tab.epoch;
    Tab::work(
        cx,
        move || measure(&repo, &batch),
        move |tab, result, cx| {
            if tab.epoch != epoch {
                return;
            }
            let state = &mut tab.ui.changes;
            state.running = false;
            if let Ok(sizes) = result {
                state.sizes.extend(sizes);
                cx.notify();
            }
            run(tab, cx);
        },
    );
}

pub fn dispatch(tab: &mut Tab, action: Action, _: &mut Window, cx: &mut Context<Tab>) {
    match action {
        Action::Load(oids) => {
            if !tab.ui.graph_columns.layout.shows(crate::columns::Column::Changes) {
                return;
            }
            tab.ui.changes.ask(oids);
            run(tab, cx);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::repository::tests::Fixture;

    fn head(f: &Fixture, revision: &str) -> String {
        String::from_utf8(f.git(&["rev-parse", revision])).unwrap().trim().to_owned()
    }

    #[test]
    fn each_commit_is_measured_against_its_first_parent_and_an_empty_one_counts_nothing() {
        let f = Fixture::new();
        f.git(&["commit", "--allow-empty", "-qm", "Empty root"]);
        let empty = head(&f, "HEAD");
        std::fs::write(f.dir.join("a.txt"), "one\ntwo\n").unwrap();
        f.git(&["add", "a.txt"]);
        f.git(&["commit", "-qm", "Two lines"]);
        let two = head(&f, "HEAD");
        f.git(&["switch", "-qc", "side"]);
        std::fs::write(f.dir.join("a.txt"), "one\nthree\n").unwrap();
        std::fs::write(f.dir.join("b.txt"), "new\n").unwrap();
        f.git(&["add", "."]);
        f.git(&["commit", "-qm", "Side"]);
        let side = head(&f, "HEAD");
        f.git(&["switch", "-q", "main"]);
        std::fs::write(f.dir.join("c.txt"), "c\n").unwrap();
        f.git(&["add", "c.txt"]);
        f.git(&["commit", "-qm", "Main"]);
        f.git(&["merge", "-q", "--no-ff", "--no-edit", "side"]);
        let merge = head(&f, "HEAD");
        let before = (head(&f, "HEAD"), f.git(&["status", "--porcelain"]));
        let oids = vec![merge.clone(), side.clone(), two.clone(), empty.clone()];
        let sizes = measure(&f.repo, &oids).unwrap();
        assert_eq!(sizes[&two], Size { files: 1, added: 2, deleted: 0 });
        assert_eq!(sizes[&side], Size { files: 2, added: 2, deleted: 1 });
        assert_eq!(sizes[&merge], Size { files: 2, added: 2, deleted: 1 });
        assert_eq!(sizes[&empty], Size::default());
        assert_eq!(before, (head(&f, "HEAD"), f.git(&["status", "--porcelain"])));
        assert!(measure(&f.repo, &["HEAD".to_owned()]).is_err());
        assert!(measure(&f.repo, &["0".repeat(40)]).unwrap().is_empty());
    }

    #[test]
    fn a_renamed_file_counts_only_its_edited_lines() {
        let f = Fixture::new();
        std::fs::write(f.dir.join("trail.txt"), "one\ntwo\nthree\nfour\nfive\nsix\n").unwrap();
        f.git(&["add", "trail.txt"]);
        f.git(&["commit", "-qm", "Trail"]);
        f.git(&["mv", "trail.txt", "route.txt"]);
        std::fs::write(f.dir.join("route.txt"), "one\ntwo\nthree\nfour\nfive\nseven\n").unwrap();
        f.git(&["commit", "-qam", "Rename"]);
        let renamed = head(&f, "HEAD");
        let sizes = measure(&f.repo, std::slice::from_ref(&renamed)).unwrap();
        assert_eq!(sizes[&renamed], Size { files: 1, added: 1, deleted: 1 });
    }

    #[test]
    fn staged_and_unstaged_work_are_measured_apart_with_new_files_counted_as_added_lines() {
        let f = Fixture::new();
        std::fs::write(f.dir.join("camp.txt"), "tent\nstove\nlamp\n").unwrap();
        std::fs::write(f.dir.join("old.txt"), "a\nb\nc\nd\ne\nf\n").unwrap();
        f.git(&["add", "."]);
        f.git(&["commit", "-qm", "Camp"]);
        std::fs::write(f.dir.join("camp.txt"), "tent\nstove\nlamp\nrope\n").unwrap();
        f.git(&["add", "camp.txt"]);
        std::fs::write(f.dir.join("camp.txt"), "tent\nlamp\nrope\nmap\n").unwrap();
        f.git(&["mv", "old.txt", "new.txt"]);
        std::fs::write(f.dir.join("notes.txt"), "first\nsecond\nno break").unwrap();
        std::fs::write(f.dir.join("photo.bin"), [1u8, 0, 2, 0, 3]).unwrap();
        let before = (head(&f, "HEAD"), f.git(&["status", "--porcelain"]));
        let untracked = vec![PathBuf::from("notes.txt"), PathBuf::from("photo.bin"), PathBuf::from("gone.txt")];
        let (measured, counted) = measure_working(&f.repo, (true, true), &untracked, Counted::new());
        let working = measured.unwrap();
        assert_eq!(working.staged, Size { files: 2, added: 1, deleted: 0 });
        assert_eq!(working.unstaged, Size { files: 3, added: 4, deleted: 1 });
        assert_eq!(counted.len(), 2);
        let (only_staged, _) = measure_working(&f.repo, (false, true), &untracked, counted);
        assert_eq!(only_staged.unwrap(), Working { unstaged: Size::default(), staged: working.staged });
        assert_eq!(before, (head(&f, "HEAD"), f.git(&["status", "--porcelain"])));
    }

    #[test]
    fn staged_work_is_measured_before_the_first_commit() {
        let f = Fixture::new();
        std::fs::write(f.dir.join("a.txt"), "one\ntwo\n").unwrap();
        f.git(&["add", "a.txt"]);
        let (measured, _) = measure_working(&f.repo, (false, true), &[], Counted::new());
        assert_eq!(measured.unwrap().staged, Size { files: 1, added: 2, deleted: 0 });
    }

    #[test]
    fn untracked_lines_are_counted_as_git_would_add_them() {
        let f = Fixture::new();
        let cases: [(&str, &[u8], u32); 5] = [
            ("empty.txt", b"", 0),
            ("ends.txt", b"a\nb\n", 2),
            ("open.txt", b"a\nb", 2),
            ("crlf.txt", b"a\r\nb\r\n", 2),
            ("binary.dat", b"text\0more\n", 0),
        ];
        for (name, bytes, lines) in cases {
            let path = f.dir.join(name);
            std::fs::write(&path, bytes).unwrap();
            assert_eq!(lines_in(&path, &fs::symlink_metadata(&path).unwrap()), lines, "{name}");
        }
        let late = f.dir.join("late.dat");
        let mut bytes = vec![b'x'; BINARY_PROBE + 10];
        bytes.push(0);
        bytes.push(b'\n');
        std::fs::write(&late, &bytes).unwrap();
        assert_eq!(lines_in(&late, &fs::symlink_metadata(&late).unwrap()), 1);
        std::os::unix::fs::symlink("ends.txt", f.dir.join("link")).unwrap();
        let link = f.dir.join("link");
        assert_eq!(lines_in(&link, &fs::symlink_metadata(&link).unwrap()), 1);
        std::fs::create_dir(f.dir.join("folder")).unwrap();
        let folder = f.dir.join("folder");
        assert_eq!(lines_in(&folder, &fs::symlink_metadata(&folder).unwrap()), 0);
    }

    #[test]
    fn an_unchanged_untracked_file_is_not_read_again() {
        let f = Fixture::new();
        let path = f.dir.join("log.txt");
        std::fs::write(&path, "a\nb\nc\n").unwrap();
        let paths = vec![PathBuf::from("log.txt")];
        let (first, counted) = untracked_size(&f.dir, &paths, &Counted::new());
        assert_eq!(first, Size { files: 1, added: 3, deleted: 0 });
        let (stamp, _) = counted[&paths[0]];
        let planted: Counted = [(paths[0].clone(), (stamp, 99))].into();
        assert_eq!(untracked_size(&f.dir, &paths, &planted).0.added, 99);
        std::fs::write(&path, "a\nb\nc\nd\ne\n").unwrap();
        assert_eq!(untracked_size(&f.dir, &paths, &planted).0.added, 5);
    }

    #[test]
    fn shortstat_lines_are_read_whatever_they_leave_out() {
        let a = "a".repeat(40);
        let b = "b".repeat(40);
        let c = "c".repeat(40);
        let output = format!("{a}\n 3 files changed, 10 insertions(+), 1 deletion(-)\n{b}\n 1 file changed, 4 deletions(-)\n{c}\n");
        let sizes = parse(&output);
        assert_eq!(sizes[&a], Size { files: 3, added: 10, deleted: 1 });
        assert_eq!(sizes[&b], Size { files: 1, added: 0, deleted: 4 });
        assert_eq!(sizes[&c], Size::default());
        assert_eq!(sizes[&a].lines(), 11);
        assert_eq!(sizes[&b].tip(), "1 file changed, 0 additions, 4 deletions");
        assert_eq!(sizes[&c].tip(), "No files changed");
    }

    #[test]
    fn rows_are_asked_for_once_and_measured_in_batches() {
        let mut state = State::default();
        let oids: Vec<String> = (0..BATCH + 5).map(|n| format!("{n:040x}")).collect();
        state.ask(oids.clone());
        state.ask(oids[..3].to_vec());
        assert!(state.unknown(oids.iter().map(String::as_str)).is_empty());
        assert_eq!(state.next_batch().len(), BATCH);
        assert_eq!(state.next_batch(), oids[BATCH..].to_vec());
        assert!(state.next_batch().is_empty());
        assert_eq!(state.unknown(["f".repeat(40).as_str()]), ["f".repeat(40)]);
    }

    #[test]
    fn rows_on_screen_now_are_measured_before_rows_scrolled_past() {
        let mut state = State::default();
        let passed: Vec<String> = (0..BATCH).map(|n| format!("{n:040x}")).collect();
        state.ask(passed.clone());
        let now: Vec<String> = ["d", "e"].iter().map(|c| c.repeat(40)).collect();
        state.ask(now.clone());
        let first = state.next_batch();
        assert_eq!(first[..2], now[..]);
        assert_eq!(first[2..], passed[..BATCH - 2]);
        assert_eq!(state.next_batch(), passed[BATCH - 2..]);
    }
}

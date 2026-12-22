use std::{
    cmp::Ordering,
    ffi::{OsStr, OsString},
    fs, io,
    os::unix::fs::MetadataExt,
    path::{Component, Path, PathBuf},
};

const PRIVATE: [&str; 8] = ["Desktop", "Documents", "Downloads", "Library", "Movies", "Music", "Pictures", "Public"];
const PACKAGES: [&str; 7] = ["app", "photoslibrary", "musiclibrary", "tvlibrary", "imovielibrary", "xcodeproj", "xcworkspace"];
const LINKS: usize = 16;
const HELD: usize = 5;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Kind {
    Folder,
    Repository,
    File,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Entry {
    pub name: OsString,
    pub shown: String,
    pub kind: Kind,
    folded: String,
    hidden: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listing {
    pub folder: PathBuf,
    pub repository: bool,
    pub entries: Vec<Entry>,
}

impl Listing {
    pub(crate) fn at(&self, name: &OsStr) -> Option<usize> {
        self.entries.iter().position(|entry| entry.name == name)
    }
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Grounds {
    pub home: Option<PathBuf>,
    pub volumes: PathBuf,
}

impl Grounds {
    pub(crate) fn real() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from).filter(|home| home.is_absolute());
        Self { home, volumes: PathBuf::from("/Volumes") }
    }

    pub(crate) fn shown(&self, path: &Path) -> String {
        crate::start::homely(path, self.home.as_deref())
    }

    fn guarded(&self, path: &Path) -> Option<PathBuf> {
        let below = |folder: &Path| {
            [Some(folder.to_owned()), fs::canonicalize(folder).ok()].into_iter().flatten().find_map(|folder| {
                let first = path.strip_prefix(&folder).ok()?.components().next()?;
                Some((folder.join(first), first.as_os_str().to_owned()))
            })
        };
        let private = self.home.as_deref().and_then(below).filter(|(_, name)| PRIVATE.iter().any(|private| name.eq_ignore_ascii_case(private)));
        private.or_else(|| below(&self.volumes)).map(|(place, _)| place)
    }

    fn may_look(&self, from: &Path, into: &Path) -> bool {
        self.guarded(into).is_none_or(|place| from.starts_with(&place) && !place.ends_with("Library"))
    }
}

pub(crate) struct Found {
    pub listing: Listing,
    pub pick: Option<OsString>,
}

pub(crate) fn visit(path: &Path, files: bool, grounds: &Grounds) -> Result<Found, String> {
    let refused = |error: io::Error| refusal(path, &error, grounds);
    let is_file = fs::metadata(path).map_err(refused)?.is_file();
    let (folder, pick) = match (is_file, path.parent(), path.file_name()) {
        (true, Some(folder), Some(name)) => (folder, files.then(|| name.to_owned())),
        _ => (path, None),
    };
    let listing = read(folder, files, grounds).map_err(|error| refusal(folder, &error, grounds))?;
    Ok(Found { listing, pick })
}

fn read(folder: &Path, files: bool, grounds: &Grounds) -> io::Result<Listing> {
    let real = fs::canonicalize(folder)?;
    let device = fs::metadata(&real)?.dev();
    let mut entries = Vec::new();
    let mut repository = false;
    for entry in fs::read_dir(&real)? {
        let entry = entry?;
        let name = entry.file_name();
        repository |= name == ".git";
        let path = real.join(&name);
        let Ok(kind) = entry.file_type() else { continue };
        let (is_folder, target) = if kind.is_symlink() {
            let Some(found) = behind(&path, &real, grounds) else { continue };
            found
        } else {
            (kind.is_dir(), path.clone())
        };
        if !is_folder {
            if files {
                entries.push(entry_of(name, Kind::File, false));
            }
            continue;
        }
        let here = entry.metadata().ok();
        let same = here.as_ref().is_some_and(|here| here.dev() == device);
        let holds_git = same && grounds.may_look(&real, &target) && fs::symlink_metadata(path.join(".git")).is_ok();
        let kind = if holds_git { Kind::Repository } else { Kind::Folder };
        if kind == Kind::Repository || files || !package(&name) {
            entries.push(entry_of(name, kind, here.is_some_and(|here| marked_hidden(&here))));
        }
    }
    entries.sort_by(|a, b| {
        (a.kind == Kind::File).cmp(&(b.kind == Kind::File)).then_with(|| order(&a.folded, &b.folded)).then_with(|| a.name.cmp(&b.name))
    });
    let winding = folder.components().any(|part| part == Component::ParentDir);
    let folder = if winding || folder.as_os_str().eq_ignore_ascii_case(&real) { real } else { folder.to_owned() };
    Ok(Listing { folder, repository, entries })
}

fn behind(link: &Path, from: &Path, grounds: &Grounds) -> Option<(bool, PathBuf)> {
    let mut path = from.to_owned();
    let mut ahead = vec![link.file_name()?.to_owned()];
    let mut links = 0;
    while let Some(part) = ahead.pop() {
        if part == ".." {
            path.pop();
            continue;
        }
        let next = path.join(&part);
        if !grounds.may_look(from, &next) {
            return Some((true, next));
        }
        match fs::read_link(&next) {
            Ok(target) if links < LINKS => {
                links += 1;
                ahead.extend(target.components().rev().filter(|part| *part != Component::CurDir).map(|part| part.as_os_str().to_owned()));
            }
            Ok(_) => return None,
            Err(_) => path = next,
        }
    }
    match fs::metadata(link) {
        Ok(target) => Some((target.is_dir(), path)),
        Err(error) if error.kind() == io::ErrorKind::PermissionDenied => Some((true, path)),
        Err(_) => None,
    }
}

fn package(name: &OsStr) -> bool {
    Path::new(name).extension().is_some_and(|extension| PACKAGES.iter().any(|package| extension.eq_ignore_ascii_case(package)))
}

#[cfg(target_os = "macos")]
fn marked_hidden(file: &fs::Metadata) -> bool {
    std::os::macos::fs::MetadataExt::st_flags(file) & libc::UF_HIDDEN != 0
}

#[cfg(not(target_os = "macos"))]
fn marked_hidden(_: &fs::Metadata) -> bool {
    false
}

fn entry_of(name: OsString, kind: Kind, hidden: bool) -> Entry {
    let shown = name.to_string_lossy().into_owned();
    Entry { folded: folded(&shown), hidden: hidden || shown.starts_with('.'), name, shown, kind }
}

fn folded(text: &str) -> String {
    #[cfg(target_os = "macos")]
    if let Some(plain) = (!text.is_ascii()).then(|| without_accents(text)).flatten() {
        return plain;
    }
    text.to_lowercase()
}

#[cfg(target_os = "macos")]
fn without_accents(text: &str) -> Option<String> {
    use std::ffi::{CStr, c_char, c_void};

    const UTF8: u32 = 0x0800_0100;
    const CASE_AND_ACCENTS: usize = 1 | 128;

    #[link(name = "CoreFoundation", kind = "framework")]
    unsafe extern "C" {
        fn CFStringCreateMutable(allocator: *const c_void, most: isize) -> *mut c_void;
        fn CFStringAppendCString(string: *mut c_void, text: *const c_char, encoding: u32);
        fn CFStringFold(string: *mut c_void, options: usize, locale: *const c_void);
        fn CFStringGetLength(string: *const c_void) -> isize;
        fn CFStringGetMaximumSizeForEncoding(length: isize, encoding: u32) -> isize;
        fn CFStringGetCString(string: *const c_void, buffer: *mut c_char, size: isize, encoding: u32) -> u8;
        fn CFRelease(string: *const c_void);
    }

    let text = std::ffi::CString::new(text).ok()?;
    unsafe {
        let string = CFStringCreateMutable(std::ptr::null(), 0);
        if string.is_null() {
            return None;
        }
        CFStringAppendCString(string, text.as_ptr(), UTF8);
        CFStringFold(string, CASE_AND_ACCENTS, std::ptr::null());
        let size = CFStringGetMaximumSizeForEncoding(CFStringGetLength(string), UTF8) + 1;
        let mut bytes = vec![0u8; size.max(1) as usize];
        let written = CFStringGetCString(string, bytes.as_mut_ptr().cast(), size, UTF8) != 0;
        CFRelease(string);
        CStr::from_bytes_until_nul(&bytes).ok().filter(|_| written)?.to_str().ok().map(str::to_owned)
    }
}

pub(crate) fn order(mut a: &str, mut b: &str) -> Ordering {
    fn number(text: &str) -> (&str, &str) {
        let end = text.find(|c: char| !c.is_ascii_digit()).unwrap_or(text.len());
        (text[..end].trim_start_matches('0'), &text[end..])
    }
    loop {
        let (Some(x), Some(y)) = (a.chars().next(), b.chars().next()) else { return a.len().cmp(&b.len()) };
        let step = if x.is_ascii_digit() && y.is_ascii_digit() {
            let ((m, after_m), (n, after_n)) = (number(a), number(b));
            (a, b) = (after_m, after_n);
            m.len().cmp(&n.len()).then_with(|| m.cmp(n))
        } else {
            (a, b) = (&a[x.len_utf8()..], &b[y.len_utf8()..]);
            x.cmp(&y)
        };
        if step != Ordering::Equal {
            return step;
        }
    }
}

pub(crate) fn matching(entries: &[Entry], filter: &str, hidden: bool) -> Vec<usize> {
    let filter = folded(filter.trim());
    let hidden = hidden || filter.starts_with('.');
    let fits = |entry: &Entry| (hidden || !entry.hidden) && entry.folded.contains(&filter);
    entries.iter().enumerate().filter(|(_, entry)| fits(entry)).map(|(index, _)| index).collect()
}

pub(crate) fn best(entries: &[Entry], shown: &[usize], filter: &str) -> Option<usize> {
    let filter = folded(filter.trim());
    if filter.is_empty() {
        return None;
    }
    shown.iter().copied().find(|index| entries[*index].folded.starts_with(&filter)).or_else(|| shown.first().copied())
}

fn refusal(path: &Path, error: &io::Error, grounds: &Grounds) -> String {
    let shown = grounds.shown(path);
    match error.raw_os_error() {
        Some(libc::ENOENT) => format!("There is nothing at {shown}."),
        Some(libc::ENOTDIR) => format!("{shown} is not a folder."),
        Some(libc::EPERM) => format!(
            "macOS does not let FastKraken read {shown}: Operation not permitted. Allow it on the Mac in System Settings, under Privacy & Security, Files and Folders."
        ),
        Some(libc::EACCES) => format!("{shown} cannot be read: Permission denied. Give yourself the right to read it in Finder, under Get Info."),
        _ => format!("{shown} cannot be read: {error}."),
    }
}

pub(crate) fn typed(text: &str, at: &Path, grounds: &Grounds) -> PathBuf {
    let shown = grounds.shown(at);
    if text == shown {
        return at.to_owned();
    }
    let text = text.trim();
    let below = |text: &str, folder: &str| {
        let rest = text.strip_prefix(folder)?;
        (rest.is_empty() || rest.starts_with('/')).then(|| rest.trim_start_matches('/').to_owned())
    };
    let joined = |folder: &Path, rest: String| if rest.is_empty() { folder.to_owned() } else { folder.join(rest) };
    if shown != "/"
        && let Some(rest) = below(text, &shown)
    {
        return joined(at, rest);
    }
    match (below(text, "~"), &grounds.home) {
        (Some(rest), Some(home)) => joined(home, rest),
        _ => joined(at, text.to_owned()),
    }
}

pub(crate) fn starts(wanted: [Option<PathBuf>; 4], grounds: &Grounds) -> Vec<PathBuf> {
    wanted.into_iter().flatten().filter(|folder| folder.is_absolute()).chain(grounds.home.clone()).chain([PathBuf::from("/")]).collect()
}

pub(crate) fn first_there(starts: &[PathBuf]) -> PathBuf {
    starts.iter().find(|folder| folder.is_dir()).cloned().unwrap_or_else(|| PathBuf::from("/"))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Place {
    pub name: String,
    pub path: PathBuf,
    pub icon: &'static str,
}

pub(crate) fn places(projects: Option<PathBuf>, repositories: &[PathBuf], volumes: &[PathBuf], grounds: &Grounds) -> Vec<Place> {
    let mut paths: Vec<(PathBuf, &'static str)> = grounds.home.iter().map(|home| (home.clone(), "home")).collect();
    let mut add = |path: PathBuf, icon| {
        let new = !paths.iter().any(|(known, _)| *known == path);
        if new {
            paths.push((path, icon));
        }
        new
    };
    if let Some(projects) = projects {
        add(projects, "folder");
    }
    let mut held = 0;
    for folder in repositories.iter().filter_map(|repository| repository.parent()) {
        if held < HELD && add(folder.to_owned(), "folder") {
            held += 1;
        }
    }
    for volume in volumes {
        add(volume.clone(), "drive");
    }
    let name = |path: &Path| path.file_name().map_or_else(|| path.display().to_string(), |name| name.to_string_lossy().into_owned());
    let names: Vec<String> = paths.iter().map(|(path, icon)| if *icon == "home" { "Home".to_owned() } else { name(path) }).collect();
    let twins = |shown: &String| names.iter().filter(|other| *other == shown).count() > 1;
    paths
        .iter()
        .zip(&names)
        .map(|((path, icon), shown)| {
            let name = match path.parent() {
                Some(parent) if twins(shown) && *icon != "home" => format!("{shown} — {}", grounds.shown(parent)),
                _ => shown.clone(),
            };
            Place { name, path: path.clone(), icon }
        })
        .collect()
}

pub(crate) fn volumes(grounds: &Grounds) -> Vec<PathBuf> {
    let Ok(entries) = fs::read_dir(&grounds.volumes) else { return Vec::new() };
    let mut found: Vec<PathBuf> = entries
        .flatten()
        .filter(|entry| !entry.file_name().as_encoded_bytes().starts_with(b".") && entry.file_type().is_ok_and(|kind| kind.is_dir()))
        .map(|entry| entry.path())
        .collect();
    found.sort_by(|a, b| order(&folded(&a.to_string_lossy()), &folded(&b.to_string_lossy())));
    found
}

pub(crate) fn steps(folder: &Path, most: usize, grounds: &Grounds) -> (bool, Vec<(String, PathBuf)>) {
    let mut steps: Vec<(String, PathBuf)> = Vec::new();
    for part in folder.ancestors() {
        let home = grounds.home.as_deref() == Some(part);
        let name = if home { "Home".to_owned() } else { part.file_name().map_or_else(|| "/".to_owned(), |name| name.to_string_lossy().into_owned()) };
        steps.push((name, part.to_owned()));
        if home {
            break;
        }
    }
    let cut = steps.len() > most;
    steps.truncate(most);
    steps.reverse();
    (cut, steps)
}

pub(crate) fn name_problem(name: &str) -> Option<&'static str> {
    if name.is_empty() {
        Some("Enter a file name.")
    } else if name.contains(['/', '\0']) || matches!(name, "." | "..") {
        Some("Enter a file name without slashes.")
    } else {
        None
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Wanted {
    Folder,
    File,
    New,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Checked {
    Fine,
    Taken,
}

pub(crate) fn check(path: &Path, wanted: Wanted, grounds: &Grounds) -> Result<Checked, String> {
    let shown = grounds.shown(path);
    let gone = |path: &Path, error: io::Error| match error.kind() {
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory => format!("{} is no longer there.", grounds.shown(path)),
        _ => refusal(path, &error, grounds),
    };
    let there = |path: &Path| fs::metadata(path).map_err(|error| gone(path, error));
    match wanted {
        Wanted::Folder if there(path)?.is_dir() => Ok(Checked::Fine),
        Wanted::Folder => Err(format!("{shown} is no longer a folder.")),
        Wanted::File if there(path)?.is_file() => Ok(Checked::Fine),
        Wanted::File => Err(format!("{shown} is no longer a file.")),
        Wanted::New => {
            let folder = path.parent().unwrap_or(path);
            if !there(folder)?.is_dir() {
                return Err(format!("{} is no longer a folder.", grounds.shown(folder)));
            }
            match fs::symlink_metadata(path) {
                Ok(_) if path.is_dir() => Err(format!("{shown} is a folder. Choose another name.")),
                Ok(_) => Ok(Checked::Taken),
                Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Checked::Fine),
                Err(error) => Err(refusal(path, &error, grounds)),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::{ffi::OsStringExt, fs::PermissionsExt, fs::symlink};
    use tempfile::TempDir;

    fn grounds(dir: &TempDir) -> Grounds {
        let home = dir.path().join("home");
        fs::create_dir_all(&home).unwrap();
        let volumes = dir.path().join("Volumes");
        fs::create_dir_all(&volumes).unwrap();
        Grounds { home: Some(home), volumes }
    }

    fn make(folder: &Path, folders: &[&str]) {
        for name in folders {
            fs::create_dir_all(folder.join(name)).unwrap();
        }
    }

    fn listed(folder: &Path, files: bool, grounds: &Grounds) -> Vec<(String, Kind)> {
        visit(folder, files, grounds).unwrap().listing.entries.into_iter().map(|entry| (entry.shown, entry.kind)).collect()
    }

    fn names(listing: &Listing, filter: &str, hidden: bool) -> Vec<String> {
        matching(&listing.entries, filter, hidden).into_iter().map(|index| listing.entries[index].shown.clone()).collect()
    }

    #[test]
    fn names_sort_without_case_and_numbers_by_value() {
        let mut names = ["app10", "App2", "app1", "zoo", "Beta", "app02", "app2b", "alpha", "9", "10", "app"];
        names.sort_by(|a, b| order(&a.to_lowercase(), &b.to_lowercase()).then_with(|| a.cmp(b)));
        assert_eq!(names, ["9", "10", "alpha", "app", "app1", "App2", "app02", "app2b", "app10", "Beta", "zoo"]);
        assert_eq!(order("a99999999999999999999999", "a100000000000000000000000"), Ordering::Less);
        assert_eq!(order("é1", "é1"), Ordering::Equal);
    }

    #[cfg(target_os = "macos")]
    #[test]
    fn accents_count_neither_for_the_filter_nor_for_the_order() {
        let entries: Vec<Entry> =
            ["Zebra", "e\u{301}clair", "Caf\u{e9} menu", "Cafe\u{301} list", "\u{e9}tude", "cafe", "日本"].map(|name| entry_of(name.into(), Kind::Folder, false)).into();
        for filter in ["café", "cafe\u{301}", "CAFÉ", "cafe"] {
            assert_eq!(matching(&entries, filter, false), [2, 3, 5], "{filter}");
        }
        assert_eq!(matching(&entries, "日", false), [6]);
        let mut sorted = entries;
        sorted.sort_by(|a, b| order(&a.folded, &b.folded));
        let names: Vec<&str> = sorted.iter().map(|entry| entry.shown.as_str()).collect();
        assert_eq!(names, ["cafe", "Cafe\u{301} list", "Caf\u{e9} menu", "e\u{301}clair", "\u{e9}tude", "Zebra", "日本"]);
    }

    #[test]
    fn folders_come_first_and_files_only_when_a_file_is_wanted() {
        let dir = tempfile::tempdir().unwrap();
        let grounds = grounds(&dir);
        let at = dir.path().join("work");
        make(&at, &["zeta", "app/.git", "Tool.app", "Mine.app/.git"]);
        fs::write(at.join("a.patch"), "").unwrap();
        fs::write(at.join("linked-worktree"), "").unwrap();
        make(&at, &["worktree"]);
        fs::write(at.join("worktree/.git"), "gitdir: elsewhere\n").unwrap();
        let repository = |name: &str| (name.to_owned(), Kind::Repository);
        let folder = |name: &str| (name.to_owned(), Kind::Folder);
        let file = |name: &str| (name.to_owned(), Kind::File);
        assert_eq!(listed(&at, false, &grounds), [repository("app"), repository("Mine.app"), repository("worktree"), folder("zeta")]);
        assert_eq!(
            listed(&at, true, &grounds),
            [repository("app"), repository("Mine.app"), folder("Tool.app"), repository("worktree"), folder("zeta"), file("a.patch"), file("linked-worktree")]
        );
        assert!(visit(&at.join("app"), false, &grounds).unwrap().listing.repository);
        assert!(!visit(&at, false, &grounds).unwrap().listing.repository);
    }

    #[test]
    fn the_filter_ignores_case_and_a_leading_dot_shows_hidden_folders() {
        let dir = tempfile::tempdir().unwrap();
        let grounds = grounds(&dir);
        let at = dir.path().join("work");
        make(&at, &["Harbour", "old-harbour", "bay", ".config", ".cache"]);
        let listing = visit(&at, false, &grounds).unwrap().listing;
        assert_eq!(names(&listing, "", false), ["bay", "Harbour", "old-harbour"]);
        assert_eq!(names(&listing, "", true), [".cache", ".config", "bay", "Harbour", "old-harbour"]);
        assert_eq!(names(&listing, " HARB ", false), ["Harbour", "old-harbour"]);
        assert_eq!(names(&listing, ".c", false), [".cache", ".config"]);
        assert_eq!(names(&listing, "config", false), Vec::<String>::new());
        let shown = matching(&listing.entries, "o", false);
        assert_eq!(best(&listing.entries, &shown, "o").map(|index| listing.entries[index].shown.as_str()), Some("old-harbour"));
        assert_eq!(best(&listing.entries, &shown, " "), None);
    }

    #[test]
    fn links_to_folders_count_and_dead_or_circular_ones_are_left_out() {
        let dir = tempfile::tempdir().unwrap();
        let grounds = grounds(&dir);
        let at = dir.path().join("work");
        make(&at, &["app/.git"]);
        fs::write(at.join("note"), "").unwrap();
        symlink("app", at.join("link")).unwrap();
        symlink("link", at.join("second")).unwrap();
        symlink("note", at.join("file")).unwrap();
        symlink("nowhere", at.join("dead")).unwrap();
        symlink("circle", at.join("circle")).unwrap();
        symlink("..", at.join("up")).unwrap();
        let kind = |name: &str, kind| (name.to_owned(), kind);
        assert_eq!(
            listed(&at, true, &grounds),
            [
                kind("app", Kind::Repository),
                kind("link", Kind::Repository),
                kind("second", Kind::Repository),
                kind("up", Kind::Folder),
                kind("file", Kind::File),
                kind("note", Kind::File)
            ]
        );
        let through = visit(&at.join("link"), false, &grounds).unwrap().listing;
        assert_eq!((through.folder, through.repository), (at.join("link"), true));
    }

    #[test]
    fn a_name_that_is_not_utf8_keeps_its_bytes() {
        let entry = entry_of(OsString::from_vec(b"caf\xe9".to_vec()), Kind::Folder, false);
        assert_eq!(entry.shown, "caf\u{fffd}");
        assert_eq!(entry.name.as_encoded_bytes(), b"caf\xe9");
        let at = Path::new("/work").join(&entry.name);
        let grounds = Grounds { home: None, volumes: "/Volumes".into() };
        assert_eq!(typed(&grounds.shown(&at), &at, &grounds), at);
        assert_eq!(typed(&format!("{}/bay", grounds.shown(&at)), &at, &grounds), at.join("bay"));
    }

    #[test]
    fn folders_that_cannot_be_read_or_are_gone_say_what_the_system_said() {
        let dir = tempfile::tempdir().unwrap();
        let grounds = grounds(&dir);
        let home = grounds.home.clone().unwrap();
        make(&home, &["closed"]);
        fs::set_permissions(home.join("closed"), fs::Permissions::from_mode(0o000)).unwrap();
        let closed = visit(&home.join("closed"), false, &grounds).err().unwrap();
        fs::set_permissions(home.join("closed"), fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(closed, "~/closed cannot be read: Permission denied. Give yourself the right to read it in Finder, under Get Info.");
        assert_eq!(visit(&home.join("gone"), false, &grounds).err().unwrap(), "There is nothing at ~/gone.");
        fs::write(home.join("note"), "").unwrap();
        assert_eq!(visit(&home.join("note/below"), false, &grounds).err().unwrap(), "~/note is not a folder.".replace("note", "note/below"));
        let denied = refusal(&home.join("Desktop"), &io::Error::from_raw_os_error(libc::EPERM), &grounds);
        assert!(denied.starts_with("macOS does not let FastKraken read ~/Desktop: Operation not permitted."), "{denied}");
    }

    #[test]
    fn a_folder_or_file_that_vanished_before_it_was_chosen_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let grounds = grounds(&dir);
        let home = grounds.home.clone().unwrap();
        make(&home, &["app"]);
        assert_eq!(check(&home.join("app"), Wanted::Folder, &grounds), Ok(Checked::Fine));
        fs::remove_dir(home.join("app")).unwrap();
        assert_eq!(check(&home.join("app"), Wanted::Folder, &grounds), Err("~/app is no longer there.".to_owned()));
        assert_eq!(check(&home.join("app"), Wanted::File, &grounds), Err("~/app is no longer there.".to_owned()));
        assert_eq!(check(&home.join("app/x.patch"), Wanted::New, &grounds), Err("~/app is no longer there.".to_owned()));
        fs::write(home.join("app"), "").unwrap();
        assert_eq!(check(&home.join("app"), Wanted::Folder, &grounds), Err("~/app is no longer a folder.".to_owned()));
    }

    #[test]
    fn a_typed_path_knows_home_the_shown_folder_and_the_way_from_here() {
        let grounds = Grounds { home: Some("/people/cedar".into()), volumes: "/Volumes".into() };
        let at = Path::new("/people/cedar/work");
        let go = |text: &str| typed(text, at, &grounds);
        assert_eq!(go("~"), Path::new("/people/cedar"));
        assert_eq!(go(" ~/bay "), Path::new("/people/cedar/bay"));
        assert_eq!(go("~/work"), at);
        assert_eq!(go("~/work/app"), Path::new("/people/cedar/work/app"));
        assert_eq!(go("~/workshop"), Path::new("/people/cedar/workshop"));
        assert_eq!(go("app"), Path::new("/people/cedar/work/app"));
        assert_eq!(go("/srv/bay/"), Path::new("/srv/bay/"));
        assert_eq!(go("~other"), Path::new("/people/cedar/work/~other"));
        assert_eq!(go(""), at);
        assert_eq!(typed("/srv", Path::new("/"), &grounds), Path::new("/srv"));
        assert_eq!(typed("~", at, &Grounds { home: None, ..grounds.clone() }), at.join("~"));
    }

    #[test]
    fn a_pasted_file_goes_to_its_folder_and_is_picked_when_a_file_is_wanted() {
        let dir = tempfile::tempdir().unwrap();
        let grounds = grounds(&dir);
        let at = dir.path().join("work");
        make(&at, &["app"]);
        fs::write(at.join("fix.patch"), "").unwrap();
        let found = visit(&at.join("fix.patch"), true, &grounds).unwrap();
        assert_eq!((found.listing.folder.as_path(), found.pick), (at.as_path(), Some("fix.patch".into())));
        let found = visit(&at.join("fix.patch"), false, &grounds).unwrap();
        assert_eq!((found.listing.folder.as_path(), found.pick), (at.as_path(), None));
        let found = visit(&at.join("app/.."), false, &grounds).unwrap();
        assert_eq!(found.listing.folder, fs::canonicalize(&at).unwrap());
    }

    #[test]
    fn listing_home_does_not_look_into_private_folders_or_other_volumes() {
        let dir = tempfile::tempdir().unwrap();
        let grounds = grounds(&dir);
        let home = grounds.home.clone().unwrap();
        for private in PRIVATE {
            make(&home, &[&format!("{private}/.git"), &format!("{private}/inside/.git")]);
        }
        make(&home, &["app/.git"]);
        make(&grounds.volumes, &["Disk/.git", "Disk/inside/.git"]);
        symlink(home.join("Desktop/inside"), home.join("to-desktop")).unwrap();
        symlink("Documents/none", home.join("to-nothing")).unwrap();
        symlink(grounds.volumes.join("Disk"), home.join("to-disk")).unwrap();
        for private in PRIVATE {
            fs::set_permissions(home.join(private), fs::Permissions::from_mode(0o000)).unwrap();
        }
        let shown = listed(&home, false, &grounds);
        for private in PRIVATE {
            fs::set_permissions(home.join(private), fs::Permissions::from_mode(0o700)).unwrap();
        }
        let repositories: Vec<&str> = shown.iter().filter(|(_, kind)| *kind == Kind::Repository).map(|(name, _)| name.as_str()).collect();
        assert_eq!(repositories, ["app"]);
        assert!(["Desktop", "to-desktop", "to-nothing", "to-disk"].iter().all(|name| shown.contains(&((*name).to_owned(), Kind::Folder))));
        assert_eq!(listed(&home, false, &grounds), shown);
        assert_eq!(listed(&grounds.volumes, false, &grounds), [("Disk".to_owned(), Kind::Folder)]);
        assert_eq!(listed(&grounds.volumes.join("Disk"), false, &grounds)[1], ("inside".to_owned(), Kind::Repository));
        assert_eq!(listed(&home.join("Desktop"), false, &grounds)[1], ("inside".to_owned(), Kind::Repository));
        assert_eq!(listed(&home.join("Library"), false, &grounds)[1], ("inside".to_owned(), Kind::Folder));
    }

    #[test]
    fn a_link_through_another_link_does_not_lead_into_a_private_folder() {
        let dir = tempfile::tempdir().unwrap();
        let grounds = grounds(&dir);
        let home = grounds.home.clone().unwrap();
        make(&home, &["Library/Cloud/Box/notes/.git", "app/src/.git", "work"]);
        symlink("Library/Cloud/Box", home.join("Box")).unwrap();
        symlink(home.join("Box/notes"), home.join("notes")).unwrap();
        symlink("Box/notes", home.join("near")).unwrap();
        symlink(home.join("app"), home.join("work/app")).unwrap();
        symlink("work/app/src/../src", home.join("source")).unwrap();
        fs::set_permissions(home.join("Library"), fs::Permissions::from_mode(0o000)).unwrap();
        let closed = listed(&home, false, &grounds);
        fs::set_permissions(home.join("Library"), fs::Permissions::from_mode(0o700)).unwrap();
        assert_eq!(listed(&home, false, &grounds), closed);
        for (name, kind) in [("Box", Kind::Folder), ("near", Kind::Folder), ("notes", Kind::Folder), ("source", Kind::Repository)] {
            assert!(closed.contains(&(name.to_owned(), kind)), "{name} in {closed:?}");
        }
    }

    #[test]
    fn a_home_on_another_volume_keeps_its_private_folders() {
        let dir = tempfile::tempdir().unwrap();
        let volumes = dir.path().join("Volumes");
        let home = volumes.join("Disk/home");
        make(&home, &["Documents/.git", "app/.git"]);
        let grounds = Grounds { home: Some(home.clone()), volumes };
        assert_eq!(listed(&home, false, &grounds), [("app".to_owned(), Kind::Repository), ("Documents".to_owned(), Kind::Folder)]);
        assert_eq!(listed(&home.join("Documents/.."), false, &grounds).len(), 2);
    }

    #[test]
    fn the_start_folder_is_the_first_wanted_one_that_exists() {
        let dir = tempfile::tempdir().unwrap();
        let grounds = grounds(&dir);
        let home = grounds.home.clone().unwrap();
        make(&home, &["asked", "visited", "projects", "holding"]);
        let place = |name: &str| Some(home.join(name));
        let wanted = || [place("asked"), place("visited"), place("projects"), place("holding")];
        for gone in ["asked", "visited", "projects", "holding"] {
            assert_eq!(first_there(&starts(wanted(), &grounds)), home.join(gone));
            fs::remove_dir(home.join(gone)).unwrap();
        }
        assert_eq!(first_there(&starts(wanted(), &grounds)), home);
        assert_eq!(first_there(&starts([Some("relative".into()), None, None, None], &Grounds::default())), Path::new("/"));
    }

    #[test]
    fn places_hold_no_doubles_and_at_most_five_folders_of_repositories() {
        let grounds = Grounds { home: Some("/people/cedar".into()), volumes: "/Volumes".into() };
        let repositories: Vec<PathBuf> = ["work/a", "work/b", "bay/c", "c1/x", "c2/x", "old/work/y", "c3/x", "c4/x"]
            .iter()
            .map(|path| Path::new("/people/cedar").join(path))
            .collect();
        let shown = places(Some("/people/cedar/work".into()), &repositories, &["/Volumes/Disk".into()], &grounds);
        let names: Vec<&str> = shown.iter().map(|place| place.name.as_str()).collect();
        assert_eq!(names, ["Home", "work — ~", "bay", "c1", "c2", "work — ~/old", "c3", "Disk"]);
        assert_eq!(shown[7].icon, "drive");
        assert_eq!(places(None, &["/people/cedar/app".into()], &[], &grounds).len(), 1);
    }

    #[test]
    fn volumes_leave_out_the_link_to_the_start_volume() {
        let dir = tempfile::tempdir().unwrap();
        let grounds = grounds(&dir);
        make(&grounds.volumes, &["Disk 10", "Disk 2", ".hidden"]);
        symlink("/", grounds.volumes.join("Start")).unwrap();
        assert_eq!(volumes(&grounds), [grounds.volumes.join("Disk 2"), grounds.volumes.join("Disk 10")]);
    }

    #[test]
    fn the_steps_of_a_path_begin_at_home_or_are_cut() {
        let grounds = Grounds { home: Some("/people/cedar".into()), volumes: "/Volumes".into() };
        let names = |path: &str, most| {
            let (cut, steps) = steps(Path::new(path), most, &grounds);
            (cut, steps.into_iter().map(|(name, _)| name).collect::<Vec<_>>())
        };
        let owned = |names: &[&str]| names.iter().map(|name| (*name).to_owned()).collect::<Vec<_>>();
        assert_eq!(names("/people/cedar/work/app", 4), (false, owned(&["Home", "work", "app"])));
        assert_eq!(names("/people/cedar/work/app/src", 3), (true, owned(&["work", "app", "src"])));
        assert_eq!(names("/srv", 4), (false, owned(&["/", "srv"])));
    }

    #[test]
    fn a_name_to_save_is_plain_and_an_existing_file_is_told() {
        let dir = tempfile::tempdir().unwrap();
        let grounds = grounds(&dir);
        let home = grounds.home.clone().unwrap();
        for name in ["", "a/b", ".", "..", "/x"] {
            assert!(name_problem(name).is_some(), "{name}");
        }
        assert_eq!(name_problem("fix the bay.patch"), None);
        fs::write(home.join("fix.patch"), "").unwrap();
        make(&home, &["app"]);
        symlink("nowhere", home.join("dead.patch")).unwrap();
        assert_eq!(check(&home.join("new.patch"), Wanted::New, &grounds), Ok(Checked::Fine));
        assert_eq!(check(&home.join("fix.patch"), Wanted::New, &grounds), Ok(Checked::Taken));
        assert_eq!(check(&home.join("dead.patch"), Wanted::New, &grounds), Ok(Checked::Taken));
        assert_eq!(check(&home.join("app"), Wanted::New, &grounds), Err("~/app is a folder. Choose another name.".to_owned()));
    }
}

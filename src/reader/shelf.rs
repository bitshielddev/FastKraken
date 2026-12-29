use super::{Resolved, Scope, material::plural, walkthrough::Walkthrough};
use crate::{notice, settings, storage, syntax::Token};
use gpui::App;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, DirBuilder, File},
    io::{self, BufRead, BufReader, Read, Write},
    os::unix::{ffi::OsStrExt, fs::DirBuilderExt},
    path::{Path, PathBuf},
};
use tempfile::NamedTempFile;

const VERSION: u32 = 1;
const FOLDER: &str = "walkthroughs";
const ENDING: &str = "jsonl";
const HEAD: u64 = 4 * 1024 * 1024;
const NAMED: usize = 12;
const DAMAGED: &str = "Its file is damaged.";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) enum Keeping {
    #[default]
    Nowhere,
    Here(String),
    Failed(String),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Saved {
    version: u32,
    #[serde(skip)]
    pub(crate) id: String,
    #[serde(with = "storage::path")]
    repository: PathBuf,
    pub(crate) scope: Scope,
    pub(crate) covers: String,
    pub(crate) title: String,
    pub(crate) writer: String,
    pub(crate) written: i64,
    commits: usize,
    files: usize,
    about: String,
    print: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) saved: Vec<Saved>,
    pub(crate) unread: Vec<String>,
}

#[derive(Clone, Debug)]
pub(crate) struct Shelf(PathBuf);

fn printed(bytes: &[u8]) -> String {
    hex::encode(Sha256::digest(bytes))
}

fn about(resolved: &Resolved) -> Option<String> {
    serde_json::to_vec(resolved).ok().map(|bytes| printed(&bytes))
}

fn unread(error: impl std::fmt::Display) -> String {
    format!("It could not be read: {error}.")
}

impl Saved {
    pub(crate) fn counted(&self) -> String {
        let files = (self.files > 0).then(|| plural(self.files, "file"));
        [Some(notice::commits(self.commits)), files].into_iter().flatten().collect::<Vec<_>>().join(", ")
    }
}

impl Shelf {
    pub(crate) fn of(cx: &App) -> Option<Self> {
        settings::folder(cx).map(|folder| Self::under(&folder))
    }

    pub(crate) fn under(folder: &Path) -> Self {
        Self(folder.join(FOLDER))
    }

    fn file(&self, id: &str) -> PathBuf {
        self.0.join(format!("{id}.{ENDING}"))
    }

    pub(super) fn save(&self, repository: &Path, scope: &Scope, told: &Walkthrough, millis: i64) -> Result<Saved, String> {
        let body = serde_json::to_vec(told).map_err(|error| error.to_string())?;
        let print = printed(&body);
        let net = told.resolved.net.as_ref();
        let saved = Saved {
            version: VERSION,
            id: format!("{millis:013}-{}", &print[..NAMED]),
            repository: repository.to_owned(),
            scope: scope.clone(),
            covers: told.resolved.title.clone(),
            title: told.title().unwrap_or_else(|| told.resolved.title.clone()),
            writer: told.writer.clone(),
            written: millis / 1_000,
            commits: told.resolved.commits.len(),
            files: net.map_or(told.coverage.files, |net| net.files.len()),
            about: about(&told.resolved).unwrap_or_default(),
            print,
        };
        let head = serde_json::to_vec(&saved).map_err(|error| error.to_string())?;
        self.write(&saved.id, &[&head, b"\n", &body, b"\n"]).map_err(|error| error.to_string())?;
        Ok(saved)
    }

    fn write(&self, id: &str, parts: &[&[u8]]) -> io::Result<()> {
        if let Some(parent) = self.0.parent() {
            fs::create_dir_all(parent)?;
        }
        match DirBuilder::new().mode(0o700).create(&self.0) {
            Err(error) if error.kind() != io::ErrorKind::AlreadyExists => return Err(error),
            _ => {}
        }
        let mut file = NamedTempFile::new_in(&self.0)?;
        parts.iter().try_for_each(|part| file.write_all(part))?;
        file.as_file().sync_all()?;
        file.persist(self.file(id)).map_err(|error| error.error)?;
        Ok(())
    }

    fn head(&self, id: &str) -> Option<Result<Saved, PathBuf>> {
        let mut line = Vec::new();
        BufReader::new(File::open(self.file(id)).ok()?.take(HEAD)).read_until(b'\n', &mut line).ok()?;
        let held: Value = serde_json::from_slice(&line).ok()?;
        let repository = PathName::deserialize(&held["repository"]).ok()?.0;
        let read = Saved::deserialize(held).ok().filter(|saved| saved.version == VERSION);
        Some(read.map(|saved| Saved { id: id.to_owned(), ..saved }).ok_or(repository))
    }

    pub(crate) fn list(&self, repository: &Path) -> Listed {
        let Ok(files) = fs::read_dir(&self.0) else { return Listed::default() };
        let mut listed = Listed::default();
        for file in files.flatten().map(|file| file.path()).filter(|file| file.extension().is_some_and(|ending| ending.as_bytes() == ENDING.as_bytes())) {
            let Some(id) = file.file_stem().and_then(|name| name.to_str()) else { continue };
            match self.head(id) {
                Some(Ok(saved)) if saved.repository == repository => listed.saved.push(saved),
                Some(Err(held)) if held == repository => listed.unread.push(id.to_owned()),
                _ => {}
            }
        }
        listed.saved.sort_by(|one, other| (other.written, &other.id).cmp(&(one.written, &one.id)));
        listed
    }

    pub(super) fn read(&self, id: &str) -> Result<(Saved, Walkthrough), String> {
        let whole = fs::read(self.file(id)).map_err(|error| if error.kind() == io::ErrorKind::NotFound { "It has been deleted.".to_owned() } else { unread(error) })?;
        let Some(end) = whole.iter().position(|byte| *byte == b'\n') else { return Err(DAMAGED.to_owned()) };
        let (head, body) = (&whole[..end], whole[end + 1..].trim_ascii_end());
        let saved: Saved = serde_json::from_slice(head).map_err(|_| "Another version of FastKraken saved it.".to_owned())?;
        if saved.version != VERSION {
            return Err("Another version of FastKraken saved it.".to_owned());
        }
        if printed(body) != saved.print {
            return Err(DAMAGED.to_owned());
        }
        let told: Walkthrough = serde_json::from_slice(body).map_err(unread)?;
        Ok((Saved { id: id.to_owned(), ..saved }, told.revived(Keeping::Here(id.to_owned()))))
    }

    pub(super) fn find(&self, repository: &Path, scope: &Scope, resolved: Option<&Resolved>) -> Option<Walkthrough> {
        let saved = self.list(repository).saved;
        let wanted = resolved.and_then(about);
        let same = saved.iter().filter(|saved| wanted.as_ref() == Some(&saved.about));
        let earlier = saved.iter().filter(|saved| saved.scope == *scope);
        same.chain(earlier).find_map(|saved| self.read(&saved.id).ok()).map(|(_, told)| told)
    }

    pub(crate) fn remove(&self, id: &str) -> Result<(), String> {
        match fs::remove_file(self.file(id)) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(error.to_string()),
            _ => Ok(()),
        }
    }
}

#[derive(Deserialize)]
struct PathName(#[serde(with = "storage::path")] PathBuf);

pub(super) mod colours {
    use super::Token;
    use crate::syntax::Spans;
    use serde::{Deserialize, Deserializer, Serialize, Serializer};

    type Flat = Vec<Vec<(usize, usize, Token)>>;

    pub(crate) fn serialize<S: Serializer>(lines: &[Spans], serializer: S) -> Result<S::Ok, S::Error> {
        let flat: Flat = lines.iter().map(|spans| spans.iter().map(|(range, token)| (range.start, range.end, *token)).collect()).collect();
        flat.serialize(serializer)
    }

    pub(crate) fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Vec<Spans>, D::Error> {
        let flat = Flat::deserialize(deserializer)?;
        Ok(flat.into_iter().map(|spans| spans.into_iter().map(|(start, end, token)| (start..end, token)).collect()).collect())
    }
}

use crate::repository::validate_path;
use std::{
    ffi::OsString,
    os::unix::ffi::OsStringExt,
    path::{Component, Path, PathBuf},
};
use url::Url;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Spot {
    Start,
    Heading(String),
    Line(u32),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Target {
    Here(Spot),
    File { path: PathBuf, spot: Spot },
    Web(String),
    Refused(&'static str),
}

const OUTSIDE: &str = "It leads outside this repository.";
const UNNAMED: &str = "It does not name a file.";
const OTHER: &str = "Reader follows links to headings, files and web pages only.";

fn decoded(text: &str) -> Vec<u8> {
    let bytes = text.as_bytes();
    let digit = |at: usize| bytes.get(at).and_then(|byte| (*byte as char).to_digit(16)).map(|digit| digit as u8);
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        match (bytes[at], digit(at + 1), digit(at + 2)) {
            (b'%', Some(high), Some(low)) => {
                out.push(high * 16 + low);
                at += 3;
            }
            (byte, ..) => {
                out.push(byte);
                at += 1;
            }
        }
    }
    out
}

fn spot(fragment: Option<&str>) -> Spot {
    let Some(fragment) = fragment.filter(|fragment| !fragment.is_empty()) else { return Spot::Start };
    let name = String::from_utf8_lossy(&decoded(fragment)).into_owned();
    let number = name.strip_prefix('L').and_then(|rest| rest.split(['-', 'C']).next()).and_then(|line| line.parse().ok());
    number.filter(|line| *line > 0).map_or(Spot::Heading(name), Spot::Line)
}

fn schemed(to: &str) -> bool {
    let Some((scheme, _)) = to.split_once(':') else { return false };
    scheme.starts_with(|c: char| c.is_ascii_alphabetic()) && scheme.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

pub(crate) fn of(to: &str, from: &Path) -> Target {
    let to = to.trim();
    if to.starts_with("//") || schemed(to) {
        let whole = if to.starts_with("//") { format!("https:{to}") } else { to.to_owned() };
        return match Url::parse(&whole) {
            Ok(url) if matches!(url.scheme(), "http" | "https") && url.has_host() => Target::Web(url.into()),
            _ => Target::Refused(OTHER),
        };
    }
    let (path, fragment) = to.split_once('#').map_or((to, None), |(path, fragment)| (path, Some(fragment)));
    let path = path.split('?').next().unwrap_or(path);
    let spot = spot(fragment);
    if path.is_empty() {
        return if fragment.is_some() { Target::Here(spot) } else { Target::Refused(UNNAMED) };
    }
    let path = decoded(path);
    if path.contains(&0) {
        return Target::Refused(UNNAMED);
    }
    let rooted = path.starts_with(b"/");
    let named = PathBuf::from(OsString::from_vec(path));
    let mut found = if rooted { PathBuf::new() } else { from.parent().map(Path::to_path_buf).unwrap_or_default() };
    for part in named.components() {
        match part {
            Component::Normal(name) => found.push(name),
            Component::ParentDir if !found.pop() => return Target::Refused(OUTSIDE),
            Component::ParentDir | Component::CurDir | Component::RootDir => {}
            Component::Prefix(_) => return Target::Refused(UNNAMED),
        }
    }
    match validate_path(&found) {
        Ok(()) => Target::File { path: found, spot },
        Err(_) => Target::Refused(UNNAMED),
    }
}

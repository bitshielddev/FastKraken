use gpui::{AssetSource, SharedString};
use std::{
    borrow::Cow,
    collections::HashMap,
    sync::{
        Mutex, OnceLock,
        atomic::{AtomicU64, Ordering},
    },
};

const LENT: &str = "lent/";

macro_rules! icons {
    ($($name:literal),* $(,)?) => {
        const ICONS: &[(&str, &[u8])] = &[
            $((concat!("icons/", $name, ".svg"), include_bytes!(concat!("../assets/icons/", $name, ".svg")))),*
        ];
    };
}

icons!(
    "alert",
    "arrow-down",
    "arrow-up",
    "book",
    "branch",
    "check",
    "chevron-down",
    "chevron-left",
    "chevron-right",
    "chevron-up",
    "cloud",
    "commit",
    "copy",
    "crosshair",
    "drive",
    "external",
    "eye",
    "eye-off",
    "fetch",
    "file",
    "folder",
    "funnel",
    "globe",
    "grid",
    "history",
    "home",
    "list",
    "list-tree",
    "lock",
    "merge",
    "minus",
    "more",
    "pencil",
    "ok",
    "pin",
    "plus",
    "search",
    "sort",
    "spinner",
    "star",
    "star-filled",
    "stash",
    "tag",
    "trash",
    "undo",
    "x",
);

const MARKS: &[(&str, &[u8])] = &[
    ("openai/chatgpt-logo-black.svg", include_bytes!("../assets/openai/chatgpt-logo-black.svg")),
    ("openai/chatgpt-logo-white.svg", include_bytes!("../assets/openai/chatgpt-logo-white.svg")),
];

pub struct Assets;

fn lent() -> std::sync::MutexGuard<'static, HashMap<String, Vec<u8>>> {
    static LENT_BYTES: OnceLock<Mutex<HashMap<String, Vec<u8>>>> = OnceLock::new();
    LENT_BYTES.get_or_init(Default::default).lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn lend(extension: &str, bytes: Vec<u8>) -> String {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let name = format!("{LENT}{}.{extension}", NEXT.fetch_add(1, Ordering::Relaxed));
    lent().insert(name.clone(), bytes);
    name
}

impl AssetSource for Assets {
    fn load(&self, path: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        if path.starts_with(LENT) {
            return Ok(lent().remove(path).map(Cow::Owned));
        }
        Ok(ICONS
            .iter()
            .chain(MARKS)
            .find(|(name, _)| *name == path)
            .map(|(_, bytes)| Cow::Borrowed(*bytes)))
    }

    fn list(&self, path: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(ICONS
            .iter()
            .chain(MARKS)
            .filter(|(name, _)| name.starts_with(path))
            .map(|(name, _)| SharedString::from(*name))
            .collect())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn openai_s_logo_is_at_hand_in_black_and_in_white() {
        for color in ["black", "white"] {
            let logo = Assets.load(&format!("openai/chatgpt-logo-{color}.svg")).unwrap().expect("the logo");
            assert!(String::from_utf8_lossy(&logo).contains(&format!("fill=\"{color}\"")));
        }
    }
}

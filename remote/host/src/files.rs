use std::collections::HashMap;
use std::io::Write;
use std::path::Path;
use std::sync::{Arc, OnceLock};

use anyhow::{Context, Result, ensure};
use axum::body::Bytes;
use axum::http::{HeaderMap, header};
use flate2::Compression;
use flate2::write::GzEncoder;

const LEAST_PACKED: usize = 1024;

#[derive(Clone)]
pub struct StaticFile {
    pub kind: &'static str,
    pub bytes: Bytes,
    packed: Arc<OnceLock<Bytes>>,
}

impl StaticFile {
    fn new(kind: &'static str, bytes: Bytes) -> Self {
        Self { kind, bytes, packed: Arc::default() }
    }

    fn pack(&self) {
        if self.bytes.len() < LEAST_PACKED {
            return;
        }
        let mut packing = GzEncoder::new(Vec::new(), Compression::default());
        if let Ok(packed) = packing.write_all(&self.bytes).and_then(|()| packing.finish())
            && packed.len() < self.bytes.len()
        {
            self.packed.set(packed.into()).ok();
        }
    }

    pub fn packed_for(&self, headers: &HeaderMap) -> Option<&Bytes> {
        let accepted = headers.get_all(header::ACCEPT_ENCODING).iter().filter_map(|value| value.to_str().ok());
        let accepts = accepted.flat_map(|value| value.split(',')).any(|name| name.trim() == "gzip");
        self.packed.get().filter(|_| accepts)
    }
}

pub struct StaticFiles(HashMap<String, StaticFile>);

fn content_type(name: &str) -> &'static str {
    match name.rsplit_once('.').map(|(_, extension)| extension) {
        Some("html") => "text/html; charset=utf-8",
        Some("js" | "mjs") => "text/javascript; charset=utf-8",
        Some("css") => "text/css; charset=utf-8",
        Some("json" | "map") => "application/json",
        Some("wasm") => "application/wasm",
        Some("png") => "image/png",
        Some("svg") => "image/svg+xml",
        Some("ico") => "image/x-icon",
        _ => "application/octet-stream",
    }
}

impl StaticFiles {
    pub fn read(folder: &Path) -> Result<Self> {
        let mut files = HashMap::new();
        read_folder(folder, "/", &mut files).with_context(|| format!("cannot read the client in {}", folder.display()))?;
        ensure!(files.contains_key("/index.html"), "there is no index.html in {}", folder.display());
        Ok(Self(files))
    }

    pub fn pack(&self) -> impl FnOnce() + Send + 'static {
        let files: Vec<_> = self.0.values().cloned().collect();
        move || files.iter().for_each(StaticFile::pack)
    }

    pub fn get(&self, path: &str) -> Option<&StaticFile> {
        self.0.get(if path == "/" { "/index.html" } else { path })
    }
}

fn read_folder(folder: &Path, prefix: &str, files: &mut HashMap<String, StaticFile>) -> Result<()> {
    for entry in std::fs::read_dir(folder)? {
        let entry = entry?;
        let Ok(name) = entry.file_name().into_string() else { continue };
        let kind = entry.file_type()?;
        if kind.is_dir() {
            read_folder(&entry.path(), &format!("{prefix}{name}/"), files)?;
        } else if kind.is_file() {
            let bytes = std::fs::read(entry.path())?.into();
            files.insert(format!("{prefix}{name}"), StaticFile::new(content_type(&name), bytes));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_regular_files_found_at_the_start_are_served() {
        let root = std::env::temp_dir().join(format!("fk-remote-files-{}", std::process::id()));
        let folder = root.join("dist");
        std::fs::create_dir_all(folder.join("pkg")).unwrap();
        std::fs::write(root.join("secret"), "secret").unwrap();
        assert!(StaticFiles::read(&folder).is_err());
        std::fs::write(folder.join("index.html"), "page").unwrap();
        std::fs::write(folder.join("pkg/client.wasm"), "wasm").unwrap();
        std::os::unix::fs::symlink(root.join("secret"), folder.join("link")).unwrap();
        std::os::unix::fs::symlink(&root, folder.join("up")).unwrap();
        let files = StaticFiles::read(&folder).unwrap();
        std::fs::write(folder.join("late.html"), "late").unwrap();
        std::fs::remove_file(folder.join("pkg/client.wasm")).unwrap();
        let found = |path: &str| files.get(path).map(|file| (file.kind, file.bytes.as_ref()));
        assert_eq!(found("/"), Some(("text/html; charset=utf-8", b"page".as_ref())));
        assert_eq!(found("/index.html"), found("/"));
        assert_eq!(found("/pkg/client.wasm"), Some(("application/wasm", b"wasm".as_ref())));
        for path in ["", "index.html", "/../secret", "/link", "/up/secret", "/late.html", "/pkg", "/pkg/", "/pkg/../index.html"] {
            assert!(files.get(path).is_none(), "{path}");
        }
        assert_eq!(files.0.len(), 2);
        std::fs::remove_dir_all(&root).unwrap();
    }

    #[test]
    fn a_large_file_is_also_kept_packed_for_browsers_that_can_unpack_it() {
        let large = StaticFile::new("text/css", vec![b'a'; 100_000].into());
        let small = StaticFile::new("text/css", vec![b'a'; 100].into());
        let accepting = |text: &str| HeaderMap::from_iter([(header::ACCEPT_ENCODING, text.parse().unwrap())]);
        assert!(large.packed_for(&accepting("gzip")).is_none());
        large.pack();
        small.pack();
        for (text, packs) in [("gzip, deflate, br, zstd", true), ("br,gzip", true), ("identity", false), ("gzip;q=0", false)] {
            assert_eq!(large.packed_for(&accepting(text)).is_some(), packs, "{text}");
        }
        assert!(large.packed_for(&HeaderMap::new()).is_none());
        assert!(small.packed_for(&accepting("gzip")).is_none());
        let packed = large.packed_for(&accepting("gzip")).unwrap();
        assert!(packed.len() < 1000);
        let mut unpacked = Vec::new();
        std::io::Read::read_to_end(&mut flate2::read::GzDecoder::new(packed.as_ref()), &mut unpacked).unwrap();
        assert_eq!(unpacked, large.bytes);
    }
}

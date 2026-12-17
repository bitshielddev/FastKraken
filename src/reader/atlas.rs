use std::{
    ffi::OsStr,
    fs,
    io::Write,
    os::unix::ffi::OsStrExt,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};

type Result<T> = std::result::Result<T, String>;
pub(crate) type Runner = fn(&Path) -> Result<Command>;

pub(crate) const PAGE: &str = "https://github.com/cedar/atlas";
pub(crate) const FEATURE: &str = "feature/contours";
pub(crate) const STAGED: &str = "pub const DRAFT: &str = \"staged, not committed\";\n";
pub(crate) const UNSTAGED: &str = "pub const DRAFT: &str = \"unstaged, not committed\";\n";
const FIRST_MINUTE: u64 = 1_772_442_000;

const TILES: &str = "pub struct Tile {
    pub column: u32,
    pub row: u32,
    pub heights: Vec<f32>,
}

impl Tile {
    pub fn highest(&self) -> f32 {
        self.heights.iter().copied().fold(f32::MIN, f32::max)
    }
}
";
const TILES_IN_METRES: &str = "const METRES_PER_FOOT: f32 = 0.3048;

pub struct Tile {
    pub column: u32,
    pub row: u32,
    pub heights: Vec<f32>,
}

impl Tile {
    pub fn from_feet(column: u32, row: u32, feet: &[f32]) -> Self {
        let heights = feet.iter().map(|height| height * METRES_PER_FOOT).collect();
        Self { column, row, heights }
    }

    pub fn highest(&self) -> f32 {
        self.heights.iter().copied().fold(f32::MIN, f32::max)
    }
}
";
pub(crate) const CONTOURS: &str = "use crate::tiles::Tile;

const SPACING: f32 = 20.0;

pub struct Line {
    pub height: f32,
}

pub fn lines(tile: &Tile) -> Vec<Line> {
    let count = (tile.highest() / SPACING) as usize;
    (1..=count).map(|step| Line { height: step as f32 * SPACING }).collect()
}
";
const CONTOURS_IN_METRES: &str = "use crate::tiles::Tile;

const SPACING_METRES: f32 = 20.0;

pub struct Line {
    pub metres: f32,
}

pub fn lines(tile: &Tile) -> Vec<Line> {
    let count = (tile.highest() / SPACING_METRES) as usize;
    (1..=count).map(|step| Line { metres: step as f32 * SPACING_METRES }).collect()
}
";
pub(crate) const CONTOURS_LABELLED: &str = "use crate::tiles::Tile;

const SPACING_METRES: f32 = 20.0;
const LABEL_EVERY: usize = 5;

pub struct Line {
    pub metres: f32,
    pub label: Option<String>,
}

pub fn lines(tile: &Tile) -> Vec<Line> {
    let count = (tile.highest() / SPACING_METRES) as usize;
    (1..=count).map(line).collect()
}

fn line(step: usize) -> Line {
    let metres = step as f32 * SPACING_METRES;
    let label = (step % LABEL_EVERY == 0).then(|| format!(\"{metres} m\"));
    Line { metres, label }
}
";
const CONTOUR_TEST: &str = "use atlas::{contours::lines, tiles::Tile};

#[test]
fn a_hill_has_a_line_every_twenty() {
    let hill = Tile { column: 0, row: 0, heights: vec![10.0, 85.0] };
    assert_eq!(lines(&hill).len(), 4);
}
";
const LABEL_TEST: &str = "use atlas::{contours::lines, tiles::Tile};

#[test]
fn a_hill_has_a_line_every_twenty() {
    let hill = Tile { column: 0, row: 0, heights: vec![10.0, 85.0] };
    assert_eq!(lines(&hill).len(), 4);
}

#[test]
fn only_every_fifth_line_has_a_label() {
    let peak = Tile { column: 0, row: 0, heights: vec![230.0] };
    let labels: Vec<_> = lines(&peak).into_iter().filter_map(|line| line.label).collect();
    assert_eq!(labels, [\"100 m\", \"200 m\"]);
}
";
const GUIDE: &str = "# Reading an atlas sheet

Each sheet covers one tile.

## Contours

Lines join places of the same height.
";
pub(crate) const GUIDE_LABELLED: &str = "# Reading an atlas sheet

Each sheet covers one tile. Heights are in metres.

## Contours

Lines join places of the same height. They are 20 m apart, and every
fifth line carries a label.

| Line  | Height    | Label |
| ----- | --------- | ----- |
| thin  | 20 m      | no    |
| bold  | 100 m     | yes   |

See [the line spacing](../src/contours.rs) for the rule.
";
const CACHE: &str = "use crate::tiles::Tile;
use std::collections::HashMap;

pub type Cache = HashMap<(u32, u32), Tile>;
";
const SHADING: &str = "pub fn shade(slope: f32) -> u8 {
    (255.0 * (1.0 - slope.clamp(0.0, 1.0))) as u8
}
";
const LEGEND: &str = "pub const LEGEND: &[&str] = &[\"contour\", \"spot height\", \"path\"];\n";
pub(crate) const POINTER: &str = "version https://git-lfs.github.com/spec/v1
oid sha256:6d0c3a9ad0f1f7c5f6f2f5d6c2a0b3f1b7f8f5be4c0a7f1de3f3a4a8d9d0c1b2
size 5242880
";
pub(crate) const RELIEF: &[u8] = b"\x89\x50\x4e\x47\x0d\x0a\x1a\x0a\x00\x00\x00\x0d\x49\x48\x44\x52\x00\x00\x00\x10\x00\x00\x00\x0c\x08\x03\x00\x00\
    \x00\x5c\x39\xcd\xb3\x00\x00\x00\x06\x50\x4c\x54\x45\x2f\x6f\x8f\xd9\xb3\x5a\x3b\xcb\x03\xf3\x00\x00\x00\x22\x49\
    \x44\x41\x54\x78\xda\x63\x60\x20\x1a\x30\xa2\xf2\x20\x00\x9d\x0f\x17\x61\x64\x44\x13\x21\x2c\x80\x61\x06\xa6\x00\
    \x54\x08\xbb\x03\x01\x19\xdb\x00\x4a\x4d\x24\xef\x19\x00\x00\x00\x00\x49\x45\x4e\x44\xae\x42\x60\x82";

pub(crate) const START_MESSAGE: &str = "Start the atlas with tiles and a guide";
pub(crate) const METRES_MESSAGE: &str = "Convert tile heights to metres";
pub(crate) const LABELS_MESSAGE: &str = "Label contours every 100 m

A sheet with many lines is hard to read, because nothing says how high
any of them is. Every fifth line now carries its height.

The lines stay 20 m apart. Only the labels are new:

    20   40   60   80   [100 m]
    120  140  160  180  [200 m]

Labels use metres because the tiles do since the previous commit.";
pub(crate) const GUIDE_MESSAGE: &str = "Explain contour labels in the guide

Walkers asked what the bold lines mean.";

#[derive(Clone, Debug)]
enum Entry {
    File(Vec<u8>),
    Program(Vec<u8>),
    Link(Vec<u8>),
    Module(String),
    Gone,
}

#[derive(Clone, Debug)]
pub(crate) struct Edit {
    path: Vec<u8>,
    to: Entry,
}

impl Edit {
    pub(crate) fn write(path: impl AsRef<[u8]>, contents: impl AsRef<[u8]>) -> Self {
        Self { path: path.as_ref().to_vec(), to: Entry::File(contents.as_ref().to_vec()) }
    }

    pub(crate) fn program(path: &str, contents: &str) -> Self {
        Self { path: path.into(), to: Entry::Program(contents.into()) }
    }

    pub(crate) fn link(path: &str, target: &str) -> Self {
        Self { path: path.into(), to: Entry::Link(target.into()) }
    }

    pub(crate) fn module(path: &str, commit: &str) -> Self {
        Self { path: path.into(), to: Entry::Module(commit.to_owned()) }
    }

    pub(crate) fn remove(path: &str) -> Self {
        Self { path: path.into(), to: Entry::Gone }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Remote {
    Hosted,
    Plain,
    Absent,
}

pub(crate) struct Atlas {
    runner: Runner,
    pub(crate) root: PathBuf,
    pub(crate) bare: PathBuf,
    pub(crate) start: String,
    pub(crate) lines: String,
    pub(crate) cache: String,
    pub(crate) metres: String,
    pub(crate) labels: String,
    pub(crate) guide: String,
}

fn run(command: &mut Command, input: &[u8]) -> Result<String> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    if let Some(mut stdin) = child.stdin.take() {
        stdin.write_all(input).map_err(|error| error.to_string())?;
    }
    let output = child.wait_with_output().map_err(|error| error.to_string())?;
    if !output.status.success() {
        let args: Vec<_> = command.get_args().map(|arg| arg.to_string_lossy().into_owned()).collect();
        return Err(format!("git {args:?}: {}", String::from_utf8_lossy(&output.stderr).trim()));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

impl Atlas {
    pub(crate) fn build(dir: &Path, remote: Remote, runner: Runner) -> Result<Self> {
        let (root, bare) = (dir.join("atlas"), dir.join("atlas.git"));
        fs::create_dir(&root).map_err(|error| error.to_string())?;
        let mut atlas = Self {
            runner,
            root,
            bare,
            start: String::new(),
            lines: String::new(),
            cache: String::new(),
            metres: String::new(),
            labels: String::new(),
            guide: String::new(),
        };
        atlas.git(&["init", "-q", "-b", "main", "--object-format=sha1"])?;
        for (key, value) in [
            ("user.name", "Cedar Contributor"),
            ("user.email", "cedar@example.invalid"),
            ("core.hooksPath", "/dev/null"),
            ("commit.gpgSign", "false"),
            ("core.autocrlf", "false"),
            ("gc.auto", "0"),
            ("maintenance.auto", "false"),
        ] {
            atlas.git(&["config", "--local", key, value])?;
        }
        atlas.start = atlas.commit(0, &[], &[Edit::write("docs/guide.md", GUIDE), Edit::write("src/tiles.rs", TILES)], START_MESSAGE)?;
        atlas.lines = atlas.commit(
            1,
            &[&atlas.start],
            &[Edit::write("src/contours.rs", CONTOURS), Edit::write("tests/contours.rs", CONTOUR_TEST)],
            "Draw a contour line every 20",
        )?;
        atlas.metres = atlas.commit(
            2,
            &[&atlas.lines],
            &[Edit::write("src/tiles.rs", TILES_IN_METRES), Edit::write("src/contours.rs", CONTOURS_IN_METRES)],
            METRES_MESSAGE,
        )?;
        atlas.labels = atlas.commit(
            3,
            &[&atlas.metres],
            &[Edit::write("src/contours.rs", CONTOURS_LABELLED), Edit::write("tests/contours.rs", LABEL_TEST)],
            LABELS_MESSAGE,
        )?;
        atlas.cache = atlas.commit(4, &[&atlas.lines], &[Edit::write("src/cache.rs", CACHE)], "Keep decoded tiles in memory")?;
        atlas.guide = atlas.commit(5, &[&atlas.labels], &[Edit::write("docs/guide.md", GUIDE_LABELLED)], GUIDE_MESSAGE)?;
        atlas.branch("main", &atlas.cache)?;
        atlas.branch(FEATURE, &atlas.guide)?;
        atlas.git(&["symbolic-ref", "HEAD", &format!("refs/heads/{FEATURE}")])?;
        atlas.git(&["reset", "-q", "--hard"])?;
        if remote != Remote::Absent {
            atlas.publish(remote)?;
        }
        atlas.edit_files()?;
        Ok(atlas)
    }

    fn publish(&self, remote: Remote) -> Result<()> {
        let bare = self.bare.to_str().ok_or("The bare repository's path is not UTF-8")?;
        self.git(&["init", "-q", "--bare", "-b", "main", "--object-format=sha1", bare])?;
        let address = format!("{PAGE}.git");
        if remote == Remote::Hosted {
            self.git(&["config", "--local", &format!("url.{bare}.insteadOf"), &address])?;
        }
        self.git(&["remote", "add", "origin", if remote == Remote::Hosted { &address } else { bare }])?;
        self.git(&["push", "-q", "-u", "origin", "main"])?;
        self.git(&["remote", "set-head", "origin", "main"])?;
        Ok(())
    }

    fn edit_files(&self) -> Result<()> {
        let write = |path: &str, text: &str| fs::write(self.root.join(path), text).map_err(|error| error.to_string());
        write("src/contours.rs", STAGED)?;
        write("src/tiles.rs", STAGED)?;
        self.git(&["add", "--", "src/contours.rs", "src/tiles.rs"])?;
        write("src/contours.rs", UNSTAGED)?;
        write("docs/guide.md", UNSTAGED)
    }

    pub(crate) fn command(&self) -> Result<Command> {
        (self.runner)(&self.root)
    }

    pub(crate) fn git(&self, args: &[&str]) -> Result<String> {
        run(self.command()?.args(args), &[])
    }

    pub(crate) fn import(&self, stream: &[u8]) -> Result<()> {
        run(self.command()?.args(["fast-import", "--quiet"]), stream).map(drop)
    }

    pub(crate) fn branch(&self, name: &str, oid: &str) -> Result<()> {
        self.git(&["update-ref", &format!("refs/heads/{name}"), oid]).map(drop)
    }

    pub(crate) fn commit(&self, minute: u64, parents: &[&str], edits: &[Edit], message: &str) -> Result<String> {
        let index = self.root.join(".git/atlas-index");
        let indexed = |args: &[&str], input: &[u8]| -> Result<String> {
            run(self.command()?.env("GIT_INDEX_FILE", &index).args(args), input)
        };
        indexed(&["read-tree", parents.first().copied().unwrap_or("--empty")], &[])?;
        let mut entries = Vec::new();
        for Edit { path, to } in edits {
            let (mode, contents) = match to {
                Entry::File(contents) => ("100644", contents),
                Entry::Program(contents) => ("100755", contents),
                Entry::Link(target) => ("120000", target),
                Entry::Module(_) => ("160000", &Vec::new()),
                Entry::Gone => ("0", &Vec::new()),
            };
            let id = match to {
                Entry::Module(commit) => commit.clone(),
                Entry::Gone => "0".repeat(40),
                _ => run(self.command()?.args(["hash-object", "-w", "--stdin"]), contents)?.trim_end().to_owned(),
            };
            entries.extend_from_slice(format!("{mode} {id}\t").as_bytes());
            entries.extend_from_slice(path);
            entries.push(0);
        }
        indexed(&["update-index", "-z", "--index-info"], &entries)?;
        let tree = indexed(&["write-tree"], &[])?;
        fs::remove_file(&index).map_err(|error| error.to_string())?;
        let at = format!("{} +0000", FIRST_MINUTE + 60 * minute);
        let mut command = self.command()?;
        command.env("GIT_AUTHOR_DATE", &at).env("GIT_COMMITTER_DATE", &at).args(["commit-tree", tree.trim_end()]);
        for variable in ["GIT_AUTHOR_NAME", "GIT_AUTHOR_EMAIL", "GIT_COMMITTER_NAME", "GIT_COMMITTER_EMAIL"] {
            command.env_remove(variable);
        }
        for parent in parents {
            command.args(["-p", parent]);
        }
        Ok(run(&mut command, format!("{message}\n").as_bytes())?.trim_end().to_owned())
    }

    pub(crate) fn empty(&self) -> Result<String> {
        let oid = self.commit(20, &[&self.guide], &[], "Record the survey date\n\nThe heights were surveyed on 14 February. No file changes.")?;
        self.branch("note/survey", &oid)?;
        Ok(oid)
    }

    pub(crate) fn reverted(&self) -> Result<[String; 2]> {
        let added = self.commit(21, &[&self.lines], &[Edit::write("src/shading.rs", SHADING)], "Shade steep slopes")?;
        let message = format!("Revert \"Shade steep slopes\"\n\nThis reverts commit {added}.\n\nThe shading hid the contour lines.");
        let reverted = self.commit(22, &[&added], &[Edit::remove("src/shading.rs")], &message)?;
        self.branch("feature/shading", &reverted)?;
        Ok([added, reverted])
    }

    pub(crate) fn renamed(&self) -> Result<String> {
        let guide = format!("{GUIDE}\nFold the sheet along the marked edge.\n");
        let edits = [Edit::remove("docs/guide.md"), Edit::write("docs/reading a sheet.md", guide)];
        let oid = self.commit(23, &[&self.lines], &edits, "Rename the guide and say how to fold a sheet")?;
        self.branch("docs/rename", &oid)?;
        Ok(oid)
    }

    pub(crate) fn deleted(&self) -> Result<String> {
        let oid = self.commit(24, &[&self.lines], &[Edit::remove("tests/contours.rs")], "Remove the contour test")?;
        self.branch("tidy/tests", &oid)?;
        Ok(oid)
    }

    pub(crate) fn merged(&self) -> Result<[String; 2]> {
        let side = self.commit(25, &[&self.lines], &[Edit::write("src/legend.rs", LEGEND)], "List the legend entries")?;
        let legend = Edit::write("src/legend.rs", LEGEND);
        let merge = self.commit(26, &[&self.labels, &side], &[legend], "Merge branch 'side/legend'")?;
        self.branch("side/legend", &side)?;
        self.branch("feature/legend", &merge)?;
        Ok([side, merge])
    }

    pub(crate) fn imported(&self) -> Result<String> {
        let oid = self.commit(27, &[], &[Edit::write("survey.csv", "column,row,feet\n0,0,328\n")], "Import the survey")?;
        self.branch("imported/survey", &oid)?;
        Ok(oid)
    }

    #[cfg(test)]
    pub(crate) fn crossed(&self) -> Result<[String; 6]> {
        let (one, two) = (Edit::write("src/north.rs", "pub const NORTH: f32 = 0.0;\n"), Edit::write("src/south.rs", "pub const SOUTH: f32 = 180.0;\n"));
        let north = self.commit(30, &[&self.lines], std::slice::from_ref(&one), "Mark north")?;
        let south = self.commit(31, &[&self.lines], std::slice::from_ref(&two), "Mark south")?;
        let north_merge = self.commit(32, &[&north, &south], &[two], "Merge branch 'cross/south' into cross/north")?;
        let south_merge = self.commit(33, &[&south, &north], &[one], "Merge branch 'cross/north' into cross/south")?;
        let north_tip = self.commit(34, &[&north_merge], &[Edit::write("src/north.rs", "pub const NORTH: f32 = 360.0;\n")], "Count north as 360")?;
        let south_tip = self.commit(35, &[&south_merge], &[Edit::write("src/south.rs", "pub const SOUTH: f32 = -180.0;\n")], "Count south as -180")?;
        self.branch("cross/north", &north_tip)?;
        self.branch("cross/south", &south_tip)?;
        Ok([north, south, north_merge, south_merge, north_tip, south_tip])
    }

    #[cfg(test)]
    pub(crate) fn pushed_to_main(&self) -> Result<[String; 2]> {
        let cap = CACHE.replace("pub type", "pub const KEPT: usize = 64;\n\npub type");
        let capped = self.commit(40, &[&self.cache], &[Edit::write("src/cache.rs", cap)], "Keep 64 tiles at most")?;
        let noted = self.commit(41, &[&capped], &[Edit::write("docs/cache.md", "# Cache\n\nThe newest 64 tiles stay in memory.\n")], "Describe the cache")?;
        self.branch("main", &noted)?;
        self.git(&["push", "-q", "origin", "main"])?;
        Ok([capped, noted])
    }

    #[cfg(test)]
    pub(crate) fn force_pushed(&self) -> Result<[String; 4]> {
        let first = "pub fn hachure(slope: f32) -> f32 {\n    slope\n}\n";
        let kept = self.commit(42, &[&self.lines], &[Edit::write("src/hachures.rs", first)], "Draw hachures")?;
        let draft = self.commit(43, &[&kept], &[Edit::write("src/hachures.rs", first.replace("    slope", "    slope * 2.0"))], "Draw hachures twice as long")?;
        self.branch("feature/hachures", &draft)?;
        self.git(&["push", "-q", "origin", "feature/hachures"])?;
        let shorter = self.commit(44, &[&kept], &[Edit::write("src/hachures.rs", first.replace("    slope", "    slope * 0.5"))], "Draw hachures half as long")?;
        let steep = self.commit(45, &[&shorter], &[Edit::write("docs/hachures.md", "Hachures mark steep ground.\n")], "Describe hachures")?;
        self.branch("feature/hachures", &steep)?;
        self.git(&["push", "-q", "--force", "origin", "feature/hachures"])?;
        Ok([kept, draft, shorter, steep])
    }

    pub(crate) fn assets(&self) -> Result<String> {
        let edits = [
            Edit::write(".gitattributes", "*.terrain filter=lfs diff=lfs merge=lfs -text\n"),
            Edit::write("assets/hills.terrain", POINTER),
            Edit::write("assets/relief.png", RELIEF),
            Edit::link("docs/latest", "guide.md"),
            Edit::program("scripts/survey.sh", "#!/bin/sh\necho surveyed\n"),
            Edit::module("vendor/projection", &self.start),
        ];
        let oid = self.commit(50, &[&self.guide], &edits, "Add the relief picture and terrain data")?;
        self.branch("feature/assets", &oid)?;
        Ok(oid)
    }

    pub(crate) fn lose(&self, oid: &str) -> Result<()> {
        let (folder, name) = oid.split_at_checked(2).ok_or("Name an object by its full ID")?;
        fs::remove_file(self.root.join(".git/objects").join(folder).join(name)).map_err(|error| format!("Lose {oid}: {error}"))
    }

    pub(crate) fn id(&self, revision: &str) -> Result<String> {
        Ok(self.git(&["rev-parse", "--verify", revision])?.trim_end().to_owned())
    }

    pub(crate) fn bytes(&self, at: &str, path: &Path) -> Result<Vec<u8>> {
        let mut named = OsStr::new(at).to_owned();
        named.push(":");
        named.push(OsStr::from_bytes(path.as_os_str().as_bytes()));
        let output = self.command()?.args(["cat-file", "blob"]).arg(named).output().map_err(|error| error.to_string())?;
        if output.status.success() { Ok(output.stdout) } else { Err(String::from_utf8_lossy(&output.stderr).trim().to_owned()) }
    }
}

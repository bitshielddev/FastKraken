use super::{
    Change, Local, Message, Problem,
    local::Found,
    places::{self, Place},
};
use crate::{
    conflict::size,
    diff_doc::{self, Blob, DiffDoc, Kind, PatchState, Source},
    file_view::{self, Contents, Origin, Version},
    image_diff, lfs,
    notice::short,
    repository::{ChangedFile, DiffOptions},
    syntax,
    view::{self, Selection},
};
use std::path::Path;

const POINTER_LIMIT: u64 = 1024;
const KEPT_APART: &str = "Git keeps only a pointer to this file. Reading here never downloads the file itself.";
const UNMARKED: &str = "The diff of this file is larger than 1 MiB, so only the changes in its first part are marked.";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum View {
    #[default]
    File,
    Diff,
    Picture,
}

#[derive(Default)]
pub(crate) struct Sheet {
    pub(crate) doc: DiffDoc,
    pub(crate) said: Option<String>,
    pub(crate) warnings: Vec<String>,
    pub(crate) partial: bool,
    pub(crate) image: Option<image_diff::Request>,
}

impl Sheet {
    fn saying(text: impl Into<String>) -> Self {
        Self { said: Some(text.into()), ..Self::default() }
    }

    pub(crate) fn readable(&self) -> bool {
        self.image.is_some() || (self.said.is_none() && !self.doc.lines.is_empty())
    }
}

pub(crate) struct Page {
    pub(crate) change: Change,
    pub(crate) file: ChangedFile,
    pub(crate) whole: bool,
    pub(crate) kind: Option<&'static str>,
    pub(crate) text: Result<Sheet, Problem>,
    pub(crate) diff: Result<Sheet, Problem>,
    pub(crate) picture: Option<image_diff::Request>,
    pub(crate) changes: Vec<Place>,
    pub(crate) beyond: usize,
    pub(crate) latest: Option<(String, Message)>,
}

impl Page {
    pub(crate) fn read(local: &Local, change: &Change, file: &ChangedFile, whole: bool) -> Self {
        let ends = ends(change);
        let diff = document(local, change, file, whole);
        let changes = diff.as_ref().map(places::changes).unwrap_or_default();
        let mut kind = None;
        let mut text = result(local, change, file, diff.as_ref().ok(), &ends, &mut kind);
        if let (Ok(text), Err(problem)) = (&mut text, &diff) {
            text.warnings.push(format!("The changes are not marked. {}", problem.text()));
        }
        let mut picture = None;
        let diff = diff.map(|doc| {
            let request = image_diff::wanted(&doc, &ends, &local.repository().root);
            let (image, drawn) = request.map_or((None, None), |request| if request.binary { (Some(request), None) } else { (None, Some(request)) });
            picture = drawn;
            compared(doc, file, image, kind)
        });
        let past = |text: &Sheet| changes.iter().filter(|change| places::beyond(&text.doc, **change)).count();
        let beyond = text.as_ref().map_or(0, past);
        Self { change: change.clone(), file: file.clone(), whole, kind, text, diff, picture, changes, beyond, latest: None }
    }

    pub(crate) fn sheet(&self, view: View) -> Result<&Sheet, &Problem> {
        match view {
            View::Diff => self.diff.as_ref(),
            View::File | View::Picture => self.text.as_ref(),
        }
    }

    pub(crate) fn hidden(&self, view: View) -> usize {
        if view == View::File { self.beyond } else { 0 }
    }

    pub(crate) fn shown(&self, wanted: View) -> View {
        if wanted == View::Picture && self.picture.is_none() { View::File } else { wanted }
    }

    pub(crate) fn image(&self, view: View) -> Option<&image_diff::Request> {
        match view {
            View::Picture => self.picture.as_ref(),
            _ => self.sheet(view).ok()?.image.as_ref(),
        }
    }

    pub(crate) fn readable(&self) -> bool {
        self.text.as_ref().is_ok_and(Sheet::readable)
    }

    pub(super) fn docs(&mut self) -> impl Iterator<Item = (View, &mut DiffDoc)> {
        let sheets = [(View::File, &mut self.text), (View::Diff, &mut self.diff)];
        sheets.into_iter().filter_map(|(view, sheet)| Some((view, &mut sheet.as_mut().ok()?.doc)))
    }

    pub(super) fn colour(&mut self) -> Vec<(View, Vec<syntax::Request>)> {
        let rest = self.docs().map(|(view, doc)| {
            let wanted = syntax::requests(doc, None);
            (view, syntax::from_cache(doc, wanted))
        });
        rest.filter(|(_, wanted)| !wanted.is_empty()).collect()
    }
}

fn ends(change: &Change) -> Selection {
    Selection::Compare {
        from: crate::compare::Rev::Commit(change.from.clone()),
        to: crate::compare::Rev::Commit(change.to.clone()),
        since_fork: false,
    }
}

fn document(local: &Local, change: &Change, file: &ChangedFile, whole: bool) -> Result<DiffDoc, Problem> {
    let options = DiffOptions { whole_file: whole, ignore_whitespace: false };
    let diff = local.patch(change, Some(file), options)?;
    let blobs = diff_doc::binary_blobs(&diff.text);
    let sizes = if blobs.is_empty() { Default::default() } else { local.repository().object_sizes(&blobs).unwrap_or_default() };
    let mut doc = DiffDoc::build(&Source {
        text: &diff.text,
        stageable: false,
        truncated: diff.truncated,
        sizes: &sizes,
        working_size: None,
        options,
    });
    lfs::recognise(local.repository(), &mut doc, &ends(change));
    Ok(doc)
}

fn compared(doc: DiffDoc, file: &ChangedFile, image: Option<image_diff::Request>, kind: Option<&str>) -> Sheet {
    let mut warnings = Vec::new();
    let partial = doc.state == PatchState::Truncated;
    if partial {
        warnings.push(diff_doc::truncated_text(false).to_owned());
    }
    if doc.shortened {
        warnings.push(diff_doc::shortened_text(false).to_owned());
    }
    let mut said = view::state_text(&doc, None, file.from.is_some());
    if matches!(doc.state, PatchState::Lfs { .. }) {
        said = said.map(|text| format!("{text}\n\n{KEPT_APART}"));
    }
    if said.is_none() && doc.lines.is_empty() {
        said = Some(match kind {
            Some(_) => "There is nothing to compare here.".to_owned(),
            None => "No text changes to show.".to_owned(),
        });
    }
    Sheet { doc, said, warnings, partial, image }
}

fn mode_note(diff: &DiffDoc) -> Option<String> {
    if let PatchState::ModeOnly { old, new } = diff.state {
        return Some(diff_doc::mode_only_text(old, new));
    }
    let notes = diff.lines.iter().filter(|line| line.kind == Kind::Note).map(|line| diff.text(line));
    notes.filter(|text| text.contains("ile mode changed")).map(str::to_owned).next()
}

fn submodule(id: &str, earlier: Option<&Found>, before: bool) -> String {
    let here = "Its files are kept in a repository of their own.";
    match earlier {
        _ if before => format!("This submodule was at {} before it was removed. {here}", short(id)),
        Some(Found::Module(old)) if old != id => format!("This submodule moved from {} to {}. {here}", short(old), short(id)),
        _ => format!("This is a submodule at {}. {here}", short(id)),
    }
}

fn link(target: &Path, earlier: Option<&Found>, before: bool) -> String {
    let to = target.display();
    let only = "Only the link is kept here, not the file it leads to.";
    match earlier {
        _ if before => format!("This was a symbolic link to {to}. {only}"),
        Some(Found::Link(old)) if old != target => {
            format!("This is a symbolic link to {to}. It led to {} before. {only}", old.display())
        }
        _ => format!("This is a symbolic link to {to}. {only}"),
    }
}

fn pointer(diff: Option<&DiffDoc>, contents: &Contents) -> Option<String> {
    if contents.size > POINTER_LIMIT {
        return None;
    }
    let text = String::from_utf8_lossy(&contents.bytes);
    let found = lfs::parse(&text.lines().collect::<Vec<_>>())?;
    let summary = match diff.map(|diff| &diff.state) {
        Some(PatchState::Lfs { old, new }) => lfs::summary(old.as_ref(), new.as_ref()),
        _ => format!("LFS object · {}\nsha256 {}", size(found.size), found.oid.get(..12).unwrap_or(&found.oid)),
    };
    Some(format!("{summary}\n\n{KEPT_APART}"))
}

fn result(
    local: &Local,
    change: &Change,
    file: &ChangedFile,
    diff: Option<&DiffDoc>,
    ends: &Selection,
    kind: &mut Option<&'static str>,
) -> Result<Sheet, Problem> {
    let before = file.status == "Deleted";
    let found = local.file(if before { &change.from } else { &change.to }, &file.path)?;
    let earlier = || {
        let was = file.from.as_deref().unwrap_or(&file.path);
        local.file(&change.from, was).ok().filter(|_| !before && file.status != "Added")
    };
    let contents = match found {
        Found::Module(id) => {
            *kind = Some("Submodule");
            return Ok(Sheet::saying(submodule(&id, earlier().as_ref(), before)));
        }
        Found::Link(target) => {
            *kind = Some("Symbolic link");
            return Ok(Sheet::saying(link(&target, earlier().as_ref(), before)));
        }
        Found::File { contents, .. } => contents,
    };
    if let Some(text) = pointer(diff, &contents) {
        *kind = Some("Git LFS");
        return Ok(Sheet::saying(text));
    }
    let nothing = DiffDoc::default();
    let version = if before { Version::Before } else { Version::Changed };
    let origin = Origin::Stored(contents.blob.clone().unwrap_or_default());
    let (doc, image) = file_view::shape(diff.unwrap_or(&nothing), ends, &file.path, &origin, version, contents);
    let heading = if before { "Before it was deleted" } else { "After this change" };
    let image = image.filter(|image| image.binary).map(|image| image_diff::Request { heading: Some(heading), ..image });
    let mut warnings = Vec::new();
    if before {
        warnings.push("This file is deleted. Here it is as it was before.".to_owned());
    }
    warnings.extend(diff.and_then(mode_note));
    let partial = !matches!(doc.state, PatchState::Binary { .. }) && doc.file.as_ref().is_some_and(|shown| shown.cut);
    if partial {
        warnings.push(file_view::CUT.to_owned());
    }
    if doc.shortened {
        warnings.push(diff_doc::shortened_text(false).to_owned());
    }
    if diff.is_some_and(|diff| diff.state == PatchState::Truncated) {
        warnings.push(UNMARKED.to_owned());
    }
    let said = match &doc.state {
        PatchState::Binary { new: Blob::Bytes(bytes), .. } => {
            *kind = Some(if image.is_some() { "Image" } else { "Binary" });
            Some(format!("This is a binary file ({}), so it is not shown as text.", size(*bytes)))
        }
        PatchState::Empty(_) => Some(if before { diff_doc::EMPTY_DELETED } else { diff_doc::EMPTY_FILE }.to_owned()),
        _ => None,
    };
    Ok(Sheet { doc, said, warnings, partial, image })
}

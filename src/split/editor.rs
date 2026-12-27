use super::{
    Source,
    plan::{Mended, Part, Plan},
    units::{Change, Cut, File, Id, Kind, Unit},
};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap, HashSet},
    path::PathBuf,
    sync::Arc,
};

const REMEMBERED: usize = 100;
const EXCERPT: usize = 200;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Count {
    pub(crate) files: usize,
    pub(crate) added: usize,
    pub(crate) removed: usize,
}

impl Count {
    fn add(&mut self, (added, removed): (usize, usize)) {
        self.added += added;
        self.removed += removed;
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Listed {
    pub(crate) file: usize,
    pub(crate) path: PathBuf,
    pub(crate) from: Option<PathBuf>,
    pub(crate) status: &'static str,
    pub(crate) count: Count,
    pub(crate) here: usize,
    pub(crate) changes: usize,
    pub(crate) unshown: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Row {
    Unplaced,
    Part(usize),
    File(Listed),
    Change { id: Id, lines: String, text: String, count: Count },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum To {
    Part(usize),
    New,
    Unplaced,
}

#[derive(Clone, Debug)]
struct Step {
    plan: Plan,
    place: Option<usize>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Goal {
    pub(crate) old: Option<u32>,
    pub(crate) new: Option<u32>,
}

pub(crate) struct Editor {
    source: Arc<Source>,
    plan: Plan,
    mended: Mended,
    hidden: HashSet<Id>,
    units: HashMap<Id, (usize, usize)>,
    changes: usize,
    rows: Vec<Row>,
    counts: Vec<Count>,
    waiting: Count,
    place: Option<usize>,
    highlighted: usize,
    folded: bool,
    opened: HashSet<usize>,
    past: Vec<Step>,
    future: Vec<Step>,
    note: Option<String>,
    problem: Option<String>,
}

fn lines_of(unit: &Unit, file: &File) -> (usize, usize) {
    let sum = |units: &[Unit]| {
        units.iter().fold((0, 0), |(added, removed), unit| match &unit.kind {
            Kind::Lines { gone, came } => (added + came.len(), removed + gone.len()),
            _ => (added, removed),
        })
    };
    match (&unit.kind, &file.text) {
        (Kind::Whole, Some(text)) => sum(text.pieces()),
        _ => sum(std::slice::from_ref(unit)),
    }
}

fn numbers(range: &std::ops::Range<usize>) -> String {
    match range.len() {
        1 => format!("{}", range.start + 1),
        _ => format!("{}–{}", range.start + 1, range.end),
    }
}

fn excerpt<'a>(mut lines: impl Iterator<Item = &'a [u8]>) -> String {
    let line = lines.find(|line| !line.trim_ascii().is_empty()).unwrap_or_default().trim_ascii();
    String::from_utf8_lossy(&line[..line.len().min(EXCERPT)]).into_owned()
}

fn described(unit: &Unit, file: &File) -> (String, String) {
    match (&unit.kind, &file.text) {
        (Kind::Lines { gone, came }, Some(text)) if came.is_empty() => {
            (format!("−{}", numbers(gone)), excerpt(gone.clone().map(|at| text.old.line(at))))
        }
        (Kind::Lines { came, .. }, Some(text)) => (numbers(came), excerpt(came.clone().map(|at| text.new.line(at)))),
        (Kind::Rename, _) => ("Name".to_owned(), format!("Renamed from {}", file.old.display())),
        (Kind::Mode, _) => {
            let text = if file.mode == "100755" { "Made executable" } else { "No longer executable" };
            ("Mode".to_owned(), text.to_owned())
        }
        _ => ("File".to_owned(), "The whole file".to_owned()),
    }
}

fn renames(kind: &Kind) -> bool {
    matches!(kind, Kind::Rename | Kind::Whole)
}

pub(crate) fn counted(count: usize, one: &str, many: &str) -> String {
    match count {
        1 => format!("1 {one}"),
        n => format!("{n} {many}"),
    }
}

pub(super) fn told(change: Change) -> &'static str {
    match change {
        Change::Added => "Added",
        Change::Deleted => "Deleted",
        Change::Retyped => "Type changed",
        Change::Renamed => crate::repository::RENAMED,
        Change::Modified => "Modified",
    }
}

impl Editor {
    pub(crate) fn new(source: Arc<Source>, plan: Plan, mended: Mended) -> Self {
        let mut units = HashMap::new();
        for (file, held) in source.cut.files.iter().enumerate() {
            units.extend(held.units().iter().enumerate().map(|(at, unit)| (unit.id, (file, at))));
        }
        let mut editor = Self {
            source,
            plan,
            hidden: mended.hidden.iter().copied().collect(),
            mended,
            changes: units.len(),
            units,
            rows: Vec::new(),
            counts: Vec::new(),
            waiting: Count::default(),
            place: None,
            highlighted: 0,
            folded: false,
            opened: HashSet::new(),
            past: Vec::new(),
            future: Vec::new(),
            note: None,
            problem: None,
        };
        editor.recount();
        editor.settle_on(editor.plan.unplaced.is_empty().then_some(0));
        editor
    }

    pub(crate) fn source(&self) -> &Arc<Source> {
        &self.source
    }

    pub(crate) fn plan(&self) -> &Plan {
        &self.plan
    }

    pub(crate) fn rows(&self) -> &[Row] {
        &self.rows
    }

    pub(crate) fn highlighted(&self) -> usize {
        self.highlighted
    }

    pub(crate) fn current(&self) -> Option<&Row> {
        self.rows.get(self.highlighted)
    }

    pub(crate) fn place(&self) -> Option<usize> {
        self.place
    }

    pub(crate) fn part(&self) -> Option<&Part> {
        self.plan.parts.get(self.place?)
    }

    pub(crate) fn count_of(&self, place: Option<usize>) -> Count {
        match place {
            Some(at) => self.counts.get(at).copied().unwrap_or_default(),
            None => self.waiting,
        }
    }

    pub(crate) fn note(&self) -> Option<&str> {
        self.note.as_deref()
    }

    pub(crate) fn opened(&self, file: usize) -> bool {
        self.opened.contains(&file)
    }

    pub(crate) fn folded(&self) -> bool {
        self.folded
    }

    pub(crate) fn file(&self) -> Option<usize> {
        match self.current()? {
            Row::File(listed) => Some(listed.file),
            Row::Change { id, .. } => Some(self.units.get(id)?.0),
            Row::Unplaced | Row::Part(_) => None,
        }
    }

    fn withheld(&self, ids: &[Id]) -> bool {
        self.place.is_none() && ids.iter().all(|id| self.hidden.contains(id))
    }

    pub(crate) fn unshown(&self) -> bool {
        self.file().is_some() && self.withheld(&self.picked(self.highlighted))
    }

    pub(crate) fn can_undo(&self) -> bool {
        !self.past.is_empty()
    }

    pub(crate) fn can_redo(&self) -> bool {
        !self.future.is_empty()
    }

    pub(crate) fn heading(&self) -> String {
        format!("Split “{}”", self.source.summary)
    }

    pub(crate) fn summary(&self) -> String {
        format!(
            "{} from {} in {}",
            counted(self.plan.parts.len(), "commit", "commits"),
            counted(self.changes, "change", "changes"),
            counted(self.source.cut.files.len(), "file", "files"),
        )
    }

    pub(crate) fn mended(&self) -> Option<String> {
        if self.can_undo() {
            return None;
        }
        let were = |count: usize| if count == 1 { "was" } else { "were" };
        let told = |count: usize, rest: &str| {
            (count > 0).then(|| format!("{} {} {rest}", counted(count, "change", "changes"), were(count)))
        };
        let Mended { missing, hidden, repeated, gathered, dropped } = &self.mended;
        let said: Vec<String> = [
            told(missing.len(), "missing from the plan."),
            told(hidden.len(), "not shown to the model."),
            told(repeated.len(), "in the plan more than once."),
            told(gathered.len(), "moved to stay with the changes they are tied to."),
            (*dropped > 0).then(|| format!("{} without changes {} left out.", counted(*dropped, "commit", "commits"), were(*dropped))),
        ]
        .into_iter()
        .flatten()
        .collect();
        (!said.is_empty()).then(|| said.join(" "))
    }

    pub(crate) fn problem(&self) -> Option<String> {
        self.problem.clone()
    }

    fn cut(&self) -> &Cut {
        &self.source.cut
    }

    fn unit(&self, id: Id) -> Option<(&File, &Unit)> {
        let &(file, at) = self.units.get(&id)?;
        let file = &self.source.cut.files[file];
        Some((file, file.units().get(at)?))
    }

    fn held(&self, place: Option<usize>) -> &[Id] {
        match place {
            Some(at) => self.plan.parts.get(at).map_or(&[], |part| part.units.as_slice()),
            None => &self.plan.unplaced,
        }
    }

    fn count(&self, ids: &[Id]) -> Count {
        let mut count = Count::default();
        let mut files = HashSet::new();
        for id in ids {
            let Some((file, unit)) = self.unit(*id) else { continue };
            count.add(lines_of(unit, file));
            files.insert(unit.file);
        }
        count.files = files.len();
        count
    }

    fn recount(&mut self) {
        self.counts = self.plan.parts.iter().map(|part| self.count(&part.units)).collect();
        self.waiting = self.count(&self.plan.unplaced);
        self.problem = self.plan.problem(&self.source.cut);
    }

    fn taken_before(&self, place: Option<usize>) -> HashSet<Id> {
        let until = place.unwrap_or(self.plan.parts.len());
        self.plan.parts.iter().take(until).flat_map(|part| part.units.iter().copied()).collect()
    }

    fn named(&self, file: &File, taken: impl Fn(Id) -> bool) -> PathBuf {
        let moved = file.units().iter().any(|unit| renames(&unit.kind) && taken(unit.id));
        match file.change {
            Change::Renamed if !moved => file.old.clone(),
            _ => file.path.clone(),
        }
    }

    pub(crate) fn paths(&self, file: usize) -> Option<(PathBuf, Option<PathBuf>)> {
        let before = self.taken_before(self.place);
        let here: HashSet<Id> = self.held(self.place).iter().copied().collect();
        let file = self.cut().files.get(file)?;
        let old = self.named(file, |id| before.contains(&id));
        let new = self.named(file, |id| before.contains(&id) || here.contains(&id));
        let from = (old != new).then_some(old);
        Some((new, from))
    }

    fn listed(&self) -> Vec<Row> {
        let before = self.taken_before(self.place);
        let mut files: BTreeMap<usize, Vec<Id>> = BTreeMap::new();
        for id in self.held(self.place) {
            if let Some(&(file, _)) = self.units.get(id) {
                files.entry(file).or_default().push(*id);
            }
        }
        let mut rows = Vec::new();
        for (at, ids) in files {
            let file = &self.cut().files[at];
            let old = self.named(file, |id| before.contains(&id));
            let path = self.named(file, |id| before.contains(&id) || ids.contains(&id));
            let begun = file.units().iter().any(|unit| before.contains(&unit.id));
            let status = match file.change {
                Change::Added if begun => told(Change::Modified),
                Change::Renamed if old == path => told(Change::Modified),
                change => told(change),
            };
            let changes = file.units().len();
            let count = self.count(&ids);
            rows.push(Row::File(Listed { file: at, from: (old != path).then_some(old), path, status, count, here: ids.len(), changes, unshown: self.withheld(&ids) }));
            if changes < 2 || !self.opened.contains(&at) {
                continue;
            }
            for id in ids {
                let Some((file, unit)) = self.unit(id) else { continue };
                let (lines, text) = described(unit, file);
                rows.push(Row::Change { id, lines, text, count: self.count(&[id]) });
            }
        }
        rows
    }

    fn relist(&mut self) {
        let mut within = if self.folded { Vec::new() } else { self.listed() };
        let mut rows = Vec::with_capacity(self.plan.parts.len() + within.len() + 1);
        if !self.plan.unplaced.is_empty() {
            rows.push(Row::Unplaced);
            if self.place.is_none() {
                rows.append(&mut within);
            }
        }
        for at in 0..self.plan.parts.len() {
            rows.push(Row::Part(at));
            if self.place == Some(at) {
                rows.append(&mut within);
            }
        }
        self.rows = rows;
    }

    fn head(&self) -> usize {
        let wanted = self.place.map_or(Row::Unplaced, Row::Part);
        self.rows.iter().position(|row| *row == wanted).unwrap_or(0)
    }

    fn settled(&self, place: Option<usize>) -> Option<usize> {
        match place {
            None if self.plan.unplaced.is_empty() => Some(0),
            Some(at) => Some(at.min(self.plan.parts.len().saturating_sub(1))),
            None => None,
        }
    }

    fn settle_on(&mut self, place: Option<usize>) {
        self.place = self.settled(place);
        self.relist();
        self.highlighted = self.head();
    }

    fn stay(&mut self) {
        let row = self.highlighted;
        let same = self.settled(self.place) == self.place;
        self.place = self.settled(self.place);
        self.relist();
        let head = self.head();
        let within = self.rows[(head + 1).min(self.rows.len())..].iter().take_while(|row| matches!(row, Row::File(_) | Row::Change { .. })).count();
        self.highlighted = if same { row.clamp(head, head + within) } else { head };
    }

    pub(crate) fn highlight(&mut self, index: usize) {
        let index = index.min(self.rows.len().saturating_sub(1));
        let place = match self.rows.get(index) {
            Some(Row::Unplaced) => None,
            Some(Row::Part(at)) => Some(*at),
            _ => {
                self.highlighted = index;
                return;
            }
        };
        if place == self.place {
            self.highlighted = index;
        } else {
            self.note = None;
            self.settle_on(place);
        }
    }

    pub(crate) fn step(&mut self, delta: isize) {
        self.highlight(self.highlighted.saturating_add_signed(delta));
    }

    pub(crate) fn toggle(&mut self, index: usize) {
        let before = self.place;
        self.highlight(index);
        match self.current() {
            Some(Row::File(listed)) if listed.changes > 1 => {
                let file = listed.file;
                if !self.opened.remove(&file) {
                    self.opened.insert(file);
                }
                self.relist();
            }
            Some(Row::Unplaced | Row::Part(_)) => {
                self.folded = self.place == before && !self.folded;
                self.relist();
                self.highlighted = self.head();
            }
            _ => {}
        }
    }

    pub(crate) fn sideways(&mut self, open: bool) {
        let at = self.highlighted;
        match self.current() {
            Some(Row::File(listed)) if listed.changes > 1 && self.opened.contains(&listed.file) != open => self.toggle(at),
            Some(Row::Unplaced | Row::Part(_)) if self.folded == open => self.toggle(at),
            Some(Row::File(_)) if !open => self.highlighted = self.head(),
            Some(Row::Change { .. }) if !open => {
                let above = self.rows[..at].iter().rposition(|row| matches!(row, Row::File(_)));
                self.highlighted = above.unwrap_or(at);
            }
            _ => {}
        }
    }

    pub(crate) fn picked(&self, index: usize) -> Vec<Id> {
        match self.rows.get(index) {
            Some(Row::File(listed)) => {
                let here = self.held(self.place).iter().copied();
                here.filter(|id| self.units.get(id).is_some_and(|(file, _)| *file == listed.file)).collect()
            }
            Some(Row::Change { id, .. }) => vec![*id],
            Some(Row::Unplaced) => self.plan.unplaced.clone(),
            _ => Vec::new(),
        }
    }

    fn remember(&mut self) {
        self.past.push(Step { plan: self.plan.clone(), place: self.place });
        if self.past.len() > REMEMBERED {
            self.past.remove(0);
        }
        self.future.clear();
        self.note = None;
    }

    pub(crate) fn move_to(&mut self, index: usize, to: To) -> Option<usize> {
        let ids = self.picked(index);
        if ids.is_empty() {
            return None;
        }
        let (home, at) = match to {
            To::Part(at) if at >= self.plan.parts.len() || Some(at) == self.place => return None,
            To::Unplaced if self.place.is_none() => return None,
            To::Part(at) => (Some(at), None),
            To::Unplaced => (None, None),
            To::New => {
                let at = self.place.map_or(self.plan.parts.len(), |at| at + 1);
                (Some(at), Some(at))
            }
        };
        let source = self.source.clone();
        let mut plan = self.plan.clone();
        if let Some(at) = at {
            plan.parts.insert(at, Part::default());
        }
        let before: BTreeSet<Id> = held(&plan, home);
        let first = plan.place(&source.cut, &ids, home)?;
        let moved = held(&plan, home).difference(&before).count();
        self.remember();
        self.plan = plan;
        self.note = match moved.saturating_sub(ids.len()) {
            0 => None,
            1 => Some("1 tied change moved too, because the files only fit together that way.".to_owned()),
            n => Some(format!("{n} tied changes moved too, because the files only fit together that way.")),
        };
        self.recount();
        match at {
            Some(at) => self.settle_on(Some(at)),
            None => self.stay(),
        }
        Some(at.map_or(first, |at| first.min(at)))
    }

    pub(crate) fn move_part(&mut self, from: usize, to: usize) -> Option<usize> {
        if from == to || from.max(to) >= self.plan.parts.len() {
            return None;
        }
        self.remember();
        let part = self.plan.parts.remove(from);
        self.plan.parts.insert(to, part);
        self.recount();
        self.settle_on(Some(to));
        Some(from.min(to))
    }

    pub(crate) fn shift(&mut self, delta: isize) -> Option<usize> {
        let from = self.place?;
        self.move_part(from, from.saturating_add_signed(delta).min(self.plan.parts.len().saturating_sub(1)))
    }

    pub(crate) fn join(&mut self) -> Option<usize> {
        let at = self.place.filter(|at| *at > 0)?;
        self.remember();
        let source = self.source.clone();
        let units = self.plan.parts[at].units.clone();
        self.plan.place(&source.cut, &units, Some(at - 1));
        let gone = self.plan.parts.remove(at);
        let kept = &mut self.plan.parts[at - 1];
        let messages = [&*kept, &gone].map(|part| crate::rewrite::joined(&part.summary, &part.body).trim().to_owned());
        (kept.summary, kept.body) = crate::rewrite::split(&messages.join("\n\n"));
        kept.reason = [kept.reason.as_str(), gone.reason.as_str()].join(" ").trim().to_owned();
        self.recount();
        self.settle_on(Some(at - 1));
        Some(at - 1)
    }

    pub(crate) fn remove(&mut self) -> Option<usize> {
        let at = self.place.filter(|at| self.plan.parts[*at].units.is_empty())?;
        self.remember();
        self.plan.parts.remove(at);
        self.recount();
        self.settle_on(Some(at.min(self.plan.parts.len().saturating_sub(1))));
        Some(at)
    }

    pub(crate) fn edit(&mut self, at: usize, summary: &str, body: &str) -> bool {
        let Some(part) = self.plan.parts.get(at) else { return false };
        let (summary, body) = crate::rewrite::split(&crate::rewrite::joined(summary, body));
        if summary.is_empty() || (&part.summary, &part.body) == (&summary, &body) {
            return false;
        }
        self.remember();
        let part = &mut self.plan.parts[at];
        (part.summary, part.body) = (summary, body);
        self.problem = self.plan.problem(&self.source.cut);
        true
    }

    fn restore(&mut self, step: Step) -> usize {
        let place = self.place;
        let same = self.plan.parts.iter().zip(&step.plan.parts).take_while(|(now, then)| now.units == then.units).count();
        self.plan = step.plan;
        self.note = None;
        self.recount();
        if step.place == place { self.stay() } else { self.settle_on(step.place) }
        same
    }

    pub(crate) fn undo(&mut self) -> Option<usize> {
        let step = self.past.pop()?;
        self.future.push(Step { plan: self.plan.clone(), place: self.place });
        Some(self.restore(step))
    }

    pub(crate) fn redo(&mut self) -> Option<usize> {
        let step = self.future.pop()?;
        self.past.push(Step { plan: self.plan.clone(), place: self.place });
        Some(self.restore(step))
    }

    pub(crate) fn added_lines(&self, at: usize) -> Vec<String> {
        let Some(part) = self.plan.parts.get(at) else { return Vec::new() };
        let last = at + 1 == self.plan.parts.len();
        let carried = &self.source.carried;
        let written = carried.message(part, last);
        let typed = format!("{}\n{}", part.summary, part.body);
        carried
            .on(last)
            .filter(|line| written.matches(line).count() > typed.matches(line).count())
            .map(str::to_owned)
            .collect()
    }

    pub(crate) fn goal(&self) -> Option<Goal> {
        let Some(Row::Change { id, .. }) = self.current() else { return None };
        let (file, unit) = self.unit(*id)?;
        let Kind::Lines { gone, came } = &unit.kind else { return None };
        let before = self.taken_before(self.place);
        let here: HashSet<Id> = self.held(self.place).iter().copied().collect();
        let line = |taken: &dyn Fn(Id) -> bool| {
            let shift: isize = file
                .units()
                .iter()
                .take_while(|other| other.id != *id)
                .filter(|other| taken(other.id))
                .map(|other| match &other.kind {
                    Kind::Lines { gone, came } => came.len() as isize - gone.len() as isize,
                    _ => 0,
                })
                .sum();
            u32::try_from(gone.start.checked_add_signed(shift)? + 1).ok()
        };
        Some(match came.is_empty() {
            true => Goal { old: line(&|id| before.contains(&id)), new: None },
            false => Goal { old: None, new: line(&|id| before.contains(&id) || here.contains(&id)) },
        })
    }
}

fn held(plan: &Plan, place: Option<usize>) -> BTreeSet<Id> {
    let units = match place {
        Some(at) => plan.parts.get(at).map(|part| &part.units),
        None => Some(&plan.unplaced),
    };
    units.into_iter().flatten().copied().collect()
}

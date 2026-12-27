use super::{
    Result,
    carried::Carried,
    units::{Cut, Id},
};
use std::collections::{BTreeSet, HashMap};

pub(super) const STALE: &str = "This plan no longer fits the commit. Plan the split again.";

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Draft {
    pub(crate) summary: String,
    pub(crate) body: String,
    pub(crate) reason: String,
    pub(crate) units: Vec<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Part {
    pub(crate) summary: String,
    pub(crate) body: String,
    pub(crate) reason: String,
    pub(crate) units: Vec<Id>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) parts: Vec<Part>,
    pub(crate) unplaced: Vec<Id>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct Mended {
    pub(crate) missing: Vec<Id>,
    pub(crate) hidden: Vec<Id>,
    pub(crate) repeated: Vec<Id>,
    pub(crate) gathered: Vec<Id>,
    pub(crate) dropped: usize,
}

fn order(cut: &Cut) -> HashMap<Id, usize> {
    cut.units().enumerate().map(|(at, unit)| (unit.id, at)).collect()
}

pub(super) fn fits(cut: &Cut, parts: &[Part]) -> bool {
    let known = order(cut);
    let mut home = HashMap::new();
    for (at, part) in parts.iter().enumerate() {
        for id in &part.units {
            if !known.contains_key(id) || home.insert(*id, at).is_some() {
                return false;
            }
        }
    }
    cut.ties().iter().all(|group| group.iter().all(|id| home.get(id) == home.get(&group[0])))
}

pub(crate) fn check(cut: &Cut, carried: &Carried, drafts: Vec<Draft>) -> Result<(Plan, Mended)> {
    let known = order(cut);
    let mut homes: HashMap<Id, Vec<usize>> = HashMap::new();
    for (at, draft) in drafts.iter().enumerate() {
        for name in &draft.units {
            let id = Id::parse(name).filter(|id| known.contains_key(id));
            let id = id.ok_or_else(|| format!("The plan names a change that is not in this commit: {}.", name.trim().escape_debug()))?;
            homes.entry(id).or_default().push(at);
        }
    }
    let mut mended = Mended::default();
    let mut home: HashMap<Id, Option<usize>> = HashMap::new();
    for unit in cut.units() {
        let placed = match homes.get(&unit.id).map(Vec::as_slice) {
            Some(&[only]) => Some(only),
            Some(_) => {
                mended.repeated.push(unit.id);
                None
            }
            None => {
                mended.missing.push(unit.id);
                None
            }
        };
        home.insert(unit.id, placed);
    }
    for group in cut.ties() {
        let earliest = group.iter().map(|id| home[id]).min().flatten();
        for id in group {
            if home.insert(id, earliest) != Some(earliest) {
                mended.gathered.push(id);
            }
        }
    }
    mended.gathered.sort_by_key(|id| known[id]);
    let mut plan = Plan::default();
    for draft in drafts {
        let body = carried.taken_from(&draft.body);
        let (summary, body) = match draft.summary.trim() {
            "" => (String::new(), body),
            summary => crate::rewrite::split(&format!("{summary}\n{body}")),
        };
        plan.parts.push(Part { summary, body, reason: draft.reason.trim().to_owned(), units: Vec::new() });
    }
    for unit in cut.units() {
        match home[&unit.id] {
            Some(at) => plan.parts[at].units.push(unit.id),
            None => plan.unplaced.push(unit.id),
        }
    }
    let before = plan.parts.len();
    plan.parts.retain(|part| !part.units.is_empty());
    mended.dropped = before - plan.parts.len();
    Ok((plan, mended))
}

impl Plan {
    pub(crate) fn place(&mut self, cut: &Cut, ids: &[Id], to: Option<usize>) -> Option<usize> {
        if to.is_some_and(|to| to >= self.parts.len()) {
            return None;
        }
        let known = order(cut);
        let mut moving: BTreeSet<Id> = ids.iter().copied().filter(|id| known.contains_key(id)).collect();
        for group in cut.ties() {
            if group.iter().any(|id| moving.contains(id)) {
                moving.extend(group);
            }
        }
        let mut first = None;
        for (at, part) in self.parts.iter_mut().enumerate() {
            let held = part.units.len();
            if Some(at) == to {
                moving.retain(|id| !part.units.contains(id));
            } else {
                part.units.retain(|id| !moving.contains(id));
            }
            if part.units.len() != held {
                first = first.or(Some(at));
            }
        }
        let home = match to {
            Some(at) => {
                self.unplaced.retain(|id| !moving.contains(id));
                &mut self.parts[at].units
            }
            None => {
                moving.retain(|id| !self.unplaced.contains(id));
                &mut self.unplaced
            }
        };
        if moving.is_empty() {
            return first;
        }
        home.extend(&moving);
        home.sort_by_key(|id| known.get(id));
        match (first, to) {
            (Some(first), Some(to)) => Some(first.min(to)),
            (first, to) => first.or(to),
        }
    }

    pub(crate) fn problem(&self, cut: &Cut) -> Option<String> {
        if self.parts.len() < 2 {
            return Some("A split needs at least two commits.".to_owned());
        }
        match self.unplaced.len() {
            0 => {}
            1 => return Some("1 change is not placed yet. Move it into a commit first.".to_owned()),
            n => return Some(format!("{n} changes are not placed yet. Move them into a commit first.")),
        }
        for (at, part) in self.parts.iter().enumerate() {
            if part.units.is_empty() {
                return Some(format!("Commit {} holds no changes. Move a change into it or remove it.", at + 1));
            }
            if part.summary.trim().is_empty() {
                return Some(format!("Commit {} has no summary.", at + 1));
            }
            if part.summary.contains('\0') || part.body.contains('\0') {
                return Some("A commit message cannot hold a NUL character.".to_owned());
            }
        }
        let placed: usize = self.parts.iter().map(|part| part.units.len()).sum();
        (placed != cut.units().count() || !fits(cut, &self.parts)).then(|| STALE.to_owned())
    }
}

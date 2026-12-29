use super::{
    Resolved, Scope,
    brief::{self, Format},
    courier::Account,
    limits::{Limits, tokens},
    manifest::Manifest,
    material::{Key, Material, Part, plural},
};
use crate::{conflict::size, paging::grouped};
use sha2::{Digest, Sha256};
use std::collections::{BTreeSet, HashSet};

const LARGEST: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Identity {
    scope: Scope,
    resolved: Resolved,
    account: Account,
    format: Format,
    included: BTreeSet<Key>,
    print: String,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Request {
    pub(crate) identity: Identity,
    pub(crate) instruction: String,
    pub(crate) input: String,
    pub(crate) manifest: Manifest,
    pub(crate) omitted: usize,
    pub(crate) longest: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Basis {
    pub(super) resolved: Resolved,
    pub(super) single: bool,
    pub(super) format: Format,
    pub(super) manifest: Manifest,
    pub(super) longest: usize,
    pub(super) omitted: usize,
    pub(super) writer: String,
    pub(super) quiet: bool,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    Nothing,
    Large { bytes: usize, tokens: usize, largest: Vec<(String, usize)> },
    Account,
    Model,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Changed {
    Scope,
    Account,
    Model,
    Format,
    Sources,
}

impl Changed {
    pub(crate) fn text(self) -> &'static str {
        match self {
            Self::Scope => "The commits being read changed",
            Self::Account => "The account changed",
            Self::Model => "The model changed",
            Self::Format => "The format changed",
            Self::Sources => "What is included changed",
        }
    }
}

impl Identity {
    pub(crate) fn of(scope: &Scope, resolved: &Resolved, account: &Account, format: Format, included: &BTreeSet<Key>, material: &Material) -> Self {
        let mut print = Sha256::new();
        for part in material.parts.iter().filter(|part| included.contains(&part.key)) {
            print.update(part.text.as_bytes());
            print.update([0]);
        }
        Self { scope: scope.clone(), resolved: resolved.clone(), account: account.clone(), format, included: included.clone(), print: hex::encode(print.finalize()) }
    }

    pub(crate) fn new(scope: &Scope, resolved: &Resolved, account: &Account, outgoing: &Outgoing) -> Self {
        let mut print = Sha256::new();
        print.update(outgoing.instruction.as_bytes());
        print.update([0]);
        print.update(outgoing.input.as_bytes());
        Self {
            scope: scope.clone(),
            resolved: resolved.clone(),
            account: account.clone(),
            format: outgoing.format,
            included: outgoing.included.clone(),
            print: hex::encode(print.finalize()),
        }
    }

    pub(crate) fn account(&self) -> &Account {
        &self.account
    }

    pub(crate) fn format(&self) -> Format {
        self.format
    }

    pub(super) fn scope(&self) -> &Scope {
        &self.scope
    }

    pub(super) fn resolved(&self) -> &Resolved {
        &self.resolved
    }

    pub(super) fn basis(&self, manifest: Manifest, omitted: usize, longest: usize, writer: String) -> Basis {
        Basis { resolved: self.resolved.clone(), single: matches!(self.scope, Scope::Commit(_)), format: self.format, manifest, longest, omitted, writer, quiet: false }
    }

    pub(crate) fn changed(&self, now: &Self) -> Option<Changed> {
        if self.scope != now.scope || self.resolved != now.resolved {
            return Some(Changed::Scope);
        }
        if self.account != now.account {
            return Some(if self.account.pays_like(&now.account) { Changed::Model } else { Changed::Account });
        }
        if self.format != now.format {
            return Some(Changed::Format);
        }
        (self != now).then_some(Changed::Sources)
    }
}

impl Request {
    pub(super) fn basis(&self) -> Basis {
        self.identity.basis(self.manifest.clone(), self.omitted, self.longest, self.identity.account.service.clone())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Outgoing {
    pub(crate) format: Format,
    pub(crate) included: BTreeSet<Key>,
    pub(crate) instruction: String,
    pub(crate) input: String,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    pub(crate) messages: usize,
    pub(crate) files: usize,
    pub(crate) bytes: usize,
    pub(crate) tokens: usize,
    pub(crate) omitted: usize,
}

pub(super) fn head(material: &Material, included: &BTreeSet<Key>) -> String {
    let chosen = |message: bool| material.parts.iter().filter(|part| part.file.is_none() == message && included.contains(&part.key)).count();
    let (messages, files) = (chosen(true), chosen(false));
    let all = material.file_count();
    let mut head = format!("CHANGES\n{}\n{}, {} included\n", material.about, plural(material.commits, "commit"), plural(messages, "message"));
    head.push_str(&format!("{} changed, {files} included\n", plural(all, "file")));
    let parts = [(material.commits - messages, "message"), (all - files, "file")];
    let left: Vec<String> = parts.into_iter().filter(|(count, _)| *count > 0).map(|(count, one)| plural(count, one)).collect();
    let left = if left.is_empty() { "nothing".to_owned() } else { left.join(" and ") };
    head.push_str(&format!("left out: {left}\n"));
    material.notes.iter().for_each(|note| head.push_str(&format!("note: {note}\n")));
    head
}

fn body<'a>(material: &'a Material, included: &BTreeSet<Key>, mut write: impl FnMut(&str, &'a Part)) {
    let chosen = |message: bool| material.parts.iter().filter(move |part| part.file.is_none() == message);
    for (index, part) in chosen(true).filter(|part| included.contains(&part.key)).enumerate() {
        write(if index == 0 { "\nMESSAGES\n\n" } else { "\n" }, part);
    }
    let mut under = None;
    for part in chosen(false).filter(|part| included.contains(&part.key)) {
        let heading = if material.picked { format!("\nFILES OF COMMIT {} OF {}\n\n", part.nth, material.commits) } else { "\nFILES\n\n".to_owned() };
        write(if under.replace(part.nth) == Some(part.nth) { "\n" } else { &heading }, part);
    }
}

impl Tally {
    pub(crate) fn of(material: &Material, included: &BTreeSet<Key>, format: Format, limits: &Limits) -> Self {
        let fixed = [brief::instruction(format, limits), head(material, included)];
        let mut tally = Self { bytes: fixed.iter().map(String::len).sum(), tokens: fixed.iter().map(|text| tokens(text)).sum(), ..Self::default() };
        body(material, included, |before, part| {
            tally.bytes += before.len() + part.text.len();
            tally.tokens += tokens(before) + part.tokens;
            *(if part.file.is_some() { &mut tally.files } else { &mut tally.messages }) += 1;
        });
        tally.omitted = material.parts.len() + material.left.len() - tally.messages - tally.files;
        tally
    }
}

pub(crate) fn refused(material: &Material, included: &BTreeSet<Key>, tally: &Tally, account: Option<&Account>, limits: &Limits) -> Option<Refusal> {
    let mut chosen: Vec<&Part> = material.parts.iter().filter(|part| included.contains(&part.key)).collect();
    if !chosen.iter().any(|part| part.useful) {
        return Some(Refusal::Nothing);
    }
    if tally.bytes > limits.request || tally.tokens > limits.input {
        chosen.sort_by_key(|part| std::cmp::Reverse(part.text.len()));
        let largest = chosen.into_iter().take(LARGEST).map(|part| (part.title.clone(), part.text.len())).collect();
        return Some(Refusal::Large { bytes: tally.bytes, tokens: tally.tokens, largest });
    }
    match account {
        None => Some(Refusal::Account),
        Some(account) => account.model.is_none().then_some(Refusal::Model),
    }
}

impl Refusal {
    pub(crate) fn text(&self, limits: &Limits) -> String {
        match self {
            Self::Nothing => "Nothing here can be sent. Tick a message or a file with text in it.".to_owned(),
            Self::Large { bytes, tokens, largest } => {
                let named = largest.iter().map(|(title, bytes)| format!("{title} ({})", size(*bytes as u64))).collect::<Vec<_>>().join(", ");
                let held = if *bytes > limits.request {
                    format!("This is {}, and a request holds {} at most.", size(*bytes as u64), size(limits.request as u64))
                } else {
                    format!("This is about {} tokens, and a request holds {} at most.", grouped(*tokens), grouped(limits.input))
                };
                format!("{held} Agents can read all of it. For one request, untick some of it or read fewer commits. The largest: {named}.")
            }
            Self::Account => "Choose a connection to go on. Connecting sends nothing from this repository.".to_owned(),
            Self::Model => "Choose the model that writes the walkthrough first.".to_owned(),
        }
    }
}

impl Outgoing {
    pub(crate) fn new(material: &Material, included: &BTreeSet<Key>, format: Format, limits: &Limits) -> Self {
        let mut input = head(material, included);
        body(material, included, |before, part| {
            input.push_str(before);
            input.push_str(&part.text);
        });
        Self { format, included: included.clone(), instruction: brief::instruction(format, limits), input }
    }

    pub(crate) fn whole(&self) -> String {
        format!("{}\n{}", self.instruction, self.input)
    }

    pub(crate) fn addressed(self, scope: &Scope, resolved: &Resolved, account: &Account, material: &Material, limits: &Limits) -> Request {
        let identity = Identity::new(scope, resolved, account, &self);
        let parts = || material.parts.iter().filter(|part| self.included.contains(&part.key));
        let ids: HashSet<&str> = parts().flat_map(|part| part.ids.iter().map(String::as_str)).collect();
        let omitted = material.parts.len() + material.left.len() - parts().count();
        Request { identity, manifest: material.manifest.only(&ids), omitted, longest: limits.article, instruction: self.instruction, input: self.input }
    }
}

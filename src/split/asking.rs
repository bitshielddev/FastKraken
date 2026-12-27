use super::{
    Source,
    material::{Bar, Entry, GENERATED, Held, Material, TOO_LONG},
    request::{self, Identity, Place, Request},
    units::{Form, Id},
};
use crate::{
    conflict::size,
    paging::grouped,
    reader::{
        Account, Limits,
        material::{Why, plural},
        tokens,
    },
};
use std::{
    cmp::Reverse,
    collections::{BTreeSet, HashMap},
    sync::Arc,
};

const LARGEST: usize = 3;
const HEAD: usize = 1_000;
const WORTHWHILE: usize = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum State {
    Full,
    Named,
    Hidden,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Tally {
    pub(crate) full: usize,
    pub(crate) named: usize,
    pub(crate) hidden: usize,
    pub(crate) units: usize,
    pub(crate) choices: usize,
    pub(crate) bytes: usize,
    pub(crate) tokens: usize,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Refusal {
    Few,
    Large { bytes: usize, tokens: usize, largest: Vec<(String, usize)> },
    Account,
    Model,
}

impl Refusal {
    pub(crate) fn text(&self, limits: &Limits) -> String {
        match self {
            Self::Few => "The model would see only one change, so there is nothing to split. Send more files in full, or hide fewer.".to_owned(),
            Self::Large { bytes, tokens, largest } => {
                let held = if *bytes > limits.request {
                    format!("This is {}, and a request holds {} at most.", size(*bytes as u64), size(limits.request as u64))
                } else {
                    format!("This is about {} tokens, and a request holds {} at most.", grouped(*tokens), grouped(limits.input))
                };
                if largest.is_empty() {
                    return format!("{held} Sending more files by name only would not make enough room, so hide some of them.");
                }
                let named = largest.iter().map(|(path, bytes)| format!("{path} ({})", size(*bytes as u64))).collect::<Vec<_>>().join(", ");
                format!("{held} Send more files by name only, or hide some. The largest: {named}.")
            }
            Self::Account => "Choose a connection to go on. Connecting sends nothing from this repository.".to_owned(),
            Self::Model => "Choose the model that plans the split first.".to_owned(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Outgoing {
    pub(crate) instruction: String,
    pub(crate) input: String,
    pub(crate) form: &'static str,
    pub(super) names: Vec<Id>,
}

impl Outgoing {
    pub(crate) fn whole(&self) -> String {
        let parts = [self.instruction.as_str(), &self.input, self.form].into_iter().filter(|part| !part.is_empty());
        parts.map(|part| format!("{part}\n")).collect()
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Asking {
    source: Arc<Source>,
    material: Arc<Material>,
    groups: HashMap<usize, usize>,
    states: Vec<State>,
    message: bool,
    trimmed: BTreeSet<usize>,
    formless: bool,
    limits: Limits,
}

#[derive(Default)]
struct Page {
    text: Option<String>,
    bytes: usize,
    tokens: usize,
}

impl Page {
    fn put(&mut self, text: &str, tokens: usize) {
        self.bytes += text.len();
        self.tokens += tokens;
        if let Some(page) = &mut self.text {
            page.push_str(text);
        }
    }

    fn say(&mut self, text: &str) {
        self.put(text, tokens(text));
    }

    fn held(&mut self, held: &Held) {
        self.put(&held.text, held.tokens);
    }
}

fn started(entry: &Entry) -> State {
    if entry.bar.is_none() && !entry.suspect() { State::Full } else { State::Named }
}

impl Asking {
    pub(crate) fn new(source: Arc<Source>, limits: &Limits) -> Self {
        let room = limits.request.saturating_sub(request::INSTRUCTION.len() + request::FORM.len() + HEAD);
        let material = Material::read(&source, room);
        let groups = source.cut.tied().iter().enumerate().flat_map(|(group, files)| files.iter().map(move |file| (*file, group))).collect();
        let states = material.files.iter().map(started).collect();
        let message = material.message.findings.is_empty();
        let telling: Vec<usize> = (0..material.files.len()).filter(|file| material.files[*file].telling.is_some()).collect();
        let mut asking = Self { source, material: Arc::new(material), groups, states, message, trimmed: BTreeSet::new(), formless: false, limits: limits.clone() };
        for file in telling {
            asking.set(file, State::Hidden);
        }
        asking.trim();
        asking
    }

    pub(crate) fn source(&self) -> &Arc<Source> {
        &self.source
    }

    pub(crate) fn material(&self) -> &Material {
        &self.material
    }

    pub(crate) fn state(&self, file: usize) -> State {
        self.states[file]
    }

    pub(crate) fn shows_message(&self) -> bool {
        self.message
    }

    pub(crate) fn show_message(&mut self, shown: bool) -> bool {
        std::mem::replace(&mut self.message, shown) != shown
    }

    pub(crate) fn leave_form_out(&mut self, formless: bool) -> bool {
        std::mem::replace(&mut self.formless, formless) != formless
    }

    fn form(&self) -> &'static str {
        if self.formless { "" } else { request::FORM }
    }

    pub(crate) fn trimmed(&self) -> &BTreeSet<usize> {
        &self.trimmed
    }

    pub(crate) fn trimmed_generated(&self) -> usize {
        self.trimmed.iter().filter(|file| self.material.files[**file].generated).count()
    }

    pub(crate) fn held_back(&self, file: usize) -> Option<String> {
        let entry = self.material.files.get(file)?;
        match &entry.bar {
            Some(bar) => Some(bar.text()),
            None if !self.trimmed.contains(&file) => None,
            None if entry.generated => Some("Generated, so left out first to make room".to_owned()),
            None => Some(Bar::Kept(Why::Crowded).text()),
        }
    }

    pub(crate) fn tied(&self, file: usize) -> &[usize] {
        self.groups.get(&file).map_or(&[], |group| &self.source.cut.tied()[*group])
    }

    pub(crate) fn set(&mut self, file: usize, state: State) -> bool {
        let Some(entry) = self.material.files.get(file) else { return false };
        if self.states[file] == state || (state == State::Full && entry.bar.is_some()) {
            return false;
        }
        for other in self.tied(file).to_vec() {
            if state == State::Hidden || self.states[other] == State::Hidden {
                self.states[other] = if state == State::Hidden { state } else { State::Named };
                self.trimmed.remove(&other);
            }
        }
        self.states[file] = state;
        self.trimmed.remove(&file);
        true
    }

    pub(crate) fn resume(&mut self, before: &Self) {
        let same = |entry: &Entry| (entry.path.clone(), entry.from.clone(), entry.print.clone());
        let held: HashMap<_, usize> = before.material.files.iter().enumerate().map(|(at, entry)| (same(entry), at)).collect();
        for (at, entry) in self.material.clone().files.iter().enumerate() {
            let Some(&was) = held.get(&same(entry)) else { continue };
            self.set(at, before.states[was]);
            if before.trimmed.contains(&was) && self.states[at] == State::Named {
                self.trimmed.insert(at);
            }
        }
        self.formless = before.formless;
        if self.material.message == before.material.message {
            self.message = before.message;
        }
    }

    fn fits(&self) -> bool {
        let tally = self.tally();
        tally.bytes <= self.limits.request && tally.tokens <= self.limits.input
    }

    fn trim(&mut self) {
        let long: Vec<usize> = (0..self.states.len()).filter(|file| self.long(*file)).collect();
        self.withhold(long, State::Named, |entry| entry.bytes);
    }

    pub(crate) fn hide_to_fit(&mut self) -> bool {
        let short: Vec<usize> = (0..self.states.len()).filter(|file| self.states[*file] != State::Hidden && !self.long(*file)).collect();
        self.withhold(short, State::Hidden, |entry| entry.head.len())
    }

    fn long(&self, file: usize) -> bool {
        self.states[file] == State::Full && self.material.files[file].bytes > WORTHWHILE
    }

    fn withhold(&mut self, mut files: Vec<usize>, state: State, weight: impl Fn(&Entry) -> usize) -> bool {
        if self.fits() {
            return false;
        }
        let material = self.material.clone();
        files.sort_by_key(|file| (!material.files[*file].generated, Reverse(weight(&material.files[*file])), *file));
        let before = (self.states.clone(), self.trimmed.clone());
        let take = |asking: &mut Self, count: usize| {
            (asking.states, asking.trimmed) = before.clone();
            for file in &files[..count] {
                asking.set(*file, state);
                if state == State::Named {
                    asking.trimmed.insert(*file);
                }
            }
        };
        let (mut least, mut most) = (0, files.len());
        while least < most {
            let middle = (least + most) / 2;
            take(self, middle);
            if self.fits() { most = middle } else { least = middle + 1 }
        }
        take(self, least);
        least > 0
    }

    fn head(&self, page: &mut Page) {
        let count = |state: State| self.states.iter().filter(|held| **held == state).count();
        let (full, named, hidden) = (count(State::Full), count(State::Named), count(State::Hidden));
        page.say(&format!("COMMIT\n{} in {}, {} of them by name only\n", plural(self.units(), "unit"), plural(full + named, "file"), grouped(named)));
        if hidden > 0 {
            page.say(&format!("{} hidden, without a unit here\n", plural(hidden, "more file")));
        }
        page.say("\nMESSAGE\n");
        match &self.material.message {
            _ if !self.message => page.say("not shown\n"),
            said if said.empty => page.say("empty\n"),
            said => page.held(&said.lines),
        }
        page.say("\nFILES\n");
    }

    fn units(&self) -> usize {
        let units = |(entry, state): (&Entry, &State)| match state {
            State::Full => entry.pieces.len(),
            State::Named => 1,
            State::Hidden => 0,
        };
        self.material.files.iter().zip(&self.states).map(units).sum()
    }

    fn write(&self, page: &mut Page) -> (Vec<Id>, usize) {
        self.head(page);
        let (mut names, mut first, mut bound) = (Vec::new(), HashMap::new(), 0);
        let mut name = |id: Id, group: Option<usize>, note: &str| {
            names.push(id);
            let at = names.len();
            let with = group.and_then(|group| match first.get(&group) {
                Some(first) => Some(format!("goes with u{first}")),
                None => {
                    first.insert(group, at);
                    None
                }
            });
            bound += usize::from(with.is_some());
            let notes: Vec<&str> = [Some(note).filter(|note| !note.is_empty()), with.as_deref()].into_iter().flatten().collect();
            let space = if notes.is_empty() { "" } else { " " };
            format!("[u{at}]{space}{}\n", notes.join(", "))
        };
        for (at, (entry, state)) in self.material.files.iter().zip(&self.states).enumerate() {
            let group = self.groups.get(&at).copied();
            match state {
                State::Hidden => {}
                State::Named => {
                    let mode = entry.mode.as_ref().map(|mode| format!(", {mode}")).unwrap_or_default();
                    let told = match self.trimmed.contains(&at) {
                        true if entry.generated => GENERATED,
                        true => TOO_LONG,
                        false => entry.told(),
                    };
                    page.say(&format!("\n{}\n", entry.head));
                    page.say(&name(entry.whole, group, &format!("the whole file, {told}{mode}")));
                }
                State::Full => {
                    page.say(&format!("\n{}{}\n", entry.head, if entry.strange { ", \u{fffd} stands for bytes that are not UTF-8 text" } else { "" }));
                    for piece in &entry.pieces {
                        page.held(&piece.before);
                        page.say(&name(piece.id, group.filter(|_| piece.turns), &piece.note));
                        page.held(&piece.after);
                    }
                    page.held(&entry.end);
                }
            }
        }
        (names, bound)
    }

    pub(crate) fn tally(&self) -> Tally {
        let mut page = Page::default();
        page.say(request::INSTRUCTION);
        page.say(self.form());
        let (names, bound) = self.write(&mut page);
        let count = |state: State| self.states.iter().filter(|held| **held == state).count();
        Tally {
            full: count(State::Full),
            named: count(State::Named),
            hidden: count(State::Hidden),
            units: names.len(),
            choices: names.len() - bound,
            bytes: page.bytes,
            tokens: page.tokens,
        }
    }

    pub(crate) fn refusal(&self, tally: &Tally, account: Option<&Account>) -> Option<Refusal> {
        if tally.choices < 2 {
            return Some(Refusal::Few);
        }
        if tally.bytes > self.limits.request || tally.tokens > self.limits.input {
            let files = self.material.files.iter().enumerate().filter(|(at, _)| self.long(*at));
            let mut largest: Vec<(String, usize)> = files.map(|(_, entry)| (crate::reader::material::named(&entry.path), entry.bytes)).collect();
            largest.sort_by_key(|(_, bytes)| Reverse(*bytes));
            largest.truncate(LARGEST);
            return Some(Refusal::Large { bytes: tally.bytes, tokens: tally.tokens, largest });
        }
        match account {
            None => Some(Refusal::Account),
            Some(account) => account.model.is_none().then_some(Refusal::Model),
        }
    }

    pub(crate) fn outgoing(&self) -> Outgoing {
        let mut page = Page { text: Some(String::new()), ..Page::default() };
        let (names, _) = self.write(&mut page);
        Outgoing { instruction: request::INSTRUCTION.to_owned(), input: page.text.unwrap_or_default(), form: self.form(), names }
    }

    pub(crate) fn identity(&self, place: &Place, account: &Account, outgoing: &Outgoing) -> Identity {
        Identity::new(place, account, &self.states, self.message, outgoing)
    }

    pub(crate) fn request(&self, place: &Place, account: &Account) -> Request {
        let outgoing = self.outgoing();
        let identity = self.identity(place, account, &outgoing);
        let mut source = Source::clone(&self.source);
        for (at, state) in self.states.iter().enumerate() {
            source.cut.regroup(at, if *state == State::Full { Form::Pieces } else { Form::Whole });
        }
        let hidden = self.material.files.iter().zip(&self.states).filter(|(_, state)| **state == State::Hidden).map(|(entry, _)| entry.whole).collect();
        let Outgoing { instruction, input, form, names } = outgoing;
        Request { identity, instruction, input, form, longest: request::LONGEST, source: Arc::new(source), names, hidden }
    }
}

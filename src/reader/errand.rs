use super::{
    Change, Local,
    approval::{lasted, rounded},
    briefing::{self, READ, REVIEW, WRITE},
    courier::{Courier, Flight, Help, Model, Told},
    crew::{Cap, Ended, Pass, Role, Talk, Tools, Usage},
    desk::{Finding, Ground, Notes, Reader, Reviewer, Share, Writer, numbers},
    leaf::Leaf,
    limits::{Limits, tokens},
    material::{Key, Material, plural},
    request::{self, Basis, Identity},
    walkthrough::Walkthrough,
};
use crate::paging::grouped;
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    ops::RangeInclusive,
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicUsize, Ordering},
    },
    thread,
    time::Duration,
};

const SHARE: usize = 100_000;
const ROOM: usize = 200_000;
const NOTES: usize = 24_000;
const BRIEFEST: usize = 1_500;
const BYTES: usize = 3;
const INLINE: usize = 3;
const AT_ONCE: usize = 6;
const BASE: u64 = 400_000;
const KEPT: Cap = Cap { tokens: 200_000, time: Duration::from_secs(12 * 60) };
const TIME: Duration = Duration::from_secs(40 * 60);
const AROUND: Duration = Duration::from_secs(20 * 60);
const ROUND: Duration = Duration::from_secs(6 * 60);
const NAMED: usize = 200;
const TURNS: usize = 6;
const UNDONE: &str = "The agent that had it did not finish";
const LATE: &str = "The run came to its cap before an agent had read it";
const LONGER: RangeInclusive<usize> = 900..=2_000;

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Errand {
    pub(crate) identity: Identity,
    pub(crate) material: Arc<Material>,
    pub(crate) included: BTreeSet<Key>,
    pub(crate) limits: Limits,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Plan {
    pub(crate) readers: usize,
    pub(crate) glanced: usize,
    pub(crate) cap: Cap,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) enum Review {
    Missed,
    Late,
    Clean,
    Mended(usize),
    Unmended(usize),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(crate) struct Record {
    pub(crate) messages: (usize, usize),
    pub(crate) files: (usize, usize),
    pub(crate) partly: Vec<(String, usize, usize)>,
    pub(crate) clipped: Vec<String>,
    pub(crate) unread: Vec<(String, String)>,
    pub(crate) readers: usize,
    pub(crate) review: Review,
    pub(crate) usage: Usage,
    pub(crate) asked: usize,
    pub(crate) squeezed: usize,
    pub(crate) took: Duration,
}

struct Heard {
    notes: Vec<Notes>,
    lost: Vec<(Share, &'static str)>,
    begun: usize,
    trouble: Option<Told>,
}

fn weight(leaf: &Leaf, pages: usize) -> usize {
    leaf.pages.iter().take(pages).map(|page| tokens(page)).sum()
}

fn whole(leaves: &[Leaf]) -> usize {
    leaves.iter().map(|leaf| weight(leaf, usize::MAX)).sum()
}

fn share(room: Option<usize>) -> usize {
    (room.unwrap_or(ROOM) * 2 / 5).min(SHARE)
}

fn shared(leaves: &[Leaf], most: usize) -> Vec<Share> {
    let mut pieces = Vec::new();
    for (at, leaf) in leaves.iter().enumerate() {
        let pages = if leaf.recorded { leaf.pages.len().min(INLINE) } else { leaf.pages.len() };
        let size = weight(leaf, pages);
        if size <= most {
            pieces.push((at + 1, 0..pages, size));
        } else {
            pieces.extend((0..pages).map(|page| (at + 1, page..page + 1, tokens(&leaf.pages[page]))));
        }
    }
    let total: usize = pieces.iter().map(|(.., size)| size).sum();
    let even = total.div_ceil(total.div_ceil(most).max(1));
    let (mut shares, mut held) = (vec![Share::new()], 0);
    for (part, pages, size) in pieces {
        if held > 0 && (held + size > most || held + size / 2 > even) {
            shares.push(Share::new());
            held = 0;
        }
        held += size;
        if let Some(share) = shares.last_mut() {
            share.entry(part).and_modify(|given| given.end = pages.end).or_insert(pages);
        }
    }
    shares
}

fn divided(leaves: &[Leaf], most: usize) -> Result<Share, Vec<Share>> {
    if whole(leaves) <= most {
        return Ok(leaves.iter().enumerate().map(|(at, leaf)| (at + 1, 0..leaf.pages.len())).collect());
    }
    let mut shares = shared(leaves, most);
    match shares.pop() {
        Some(only) if shares.is_empty() => Ok(only),
        last => Err(shares.into_iter().chain(last).collect()),
    }
}

fn shut(material: &Material, included: &BTreeSet<Key>) -> HashSet<PathBuf> {
    let mut closed: HashSet<PathBuf> = material.parts.iter().filter(|part| !included.contains(&part.key)).filter_map(|part| part.file.as_ref()).flat_map(|file| file.from.iter().chain([&file.path]).cloned()).collect();
    let files = || material.parts.iter().filter_map(|part| part.file.as_ref()).chain(material.left.iter().map(|left| &left.file));
    let moved: Vec<(&PathBuf, &PathBuf)> = files().filter_map(|file| Some((file.from.as_ref()?, &file.path))).collect();
    loop {
        let more: Vec<PathBuf> = moved.iter().filter(|(from, path)| closed.contains(*from) != closed.contains(*path)).flat_map(|(from, path)| [(*from).clone(), (*path).clone()]).collect();
        if more.is_empty() {
            return closed;
        }
        closed.extend(more);
    }
}

fn capped(tokens: usize, readers: usize) -> Cap {
    Cap { tokens: BASE + tokens as u64 * 2, time: TIME.max(AROUND + ROUND * readers.div_ceil(AT_ONCE) as u32) }
}

fn leaves(material: &Material, included: &BTreeSet<Key>) -> Vec<Leaf> {
    material.parts.iter().filter(|part| included.contains(&part.key)).map(|part| Leaf::new(part, material.picked.then_some(material.commits))).collect()
}

pub(crate) fn plan(material: &Material, included: &BTreeSet<Key>, room: Option<usize>) -> Plan {
    let leaves = leaves(material, included);
    let whole = whole(&leaves);
    let most = share(room);
    let readers = divided(&leaves, most).err().map_or(0, |shares| shares.len());
    let glanced = if whole > most { leaves.iter().filter(|leaf| leaf.recorded && leaf.pages.len() > INLINE).count() } else { 0 };
    Plan { readers, glanced, cap: capped(whole, readers) }
}

struct Run<'a> {
    courier: &'a dyn Courier,
    flight: &'a Flight,
    model: Model,
    ground: Arc<Ground>,
    head: String,
    room: usize,
}

fn folder(path: &Path, depth: usize) -> String {
    let parent = path.parent().unwrap_or(Path::new(""));
    parent.components().take(depth).map(|part| part.as_os_str().to_string_lossy() + "/").collect()
}

fn folded(files: &[(usize, &Leaf)], depth: usize) -> String {
    let place = |leaf: &Leaf| leaf.path().map(|path| folder(path, depth)).unwrap_or_default();
    let one = |run: &[(usize, &Leaf)]| match run {
        [(at, leaf)] => leaf.listed(*at) + "\n",
        run => {
            let (added, removed) = run.iter().fold((0, 0), |(added, removed), (_, leaf)| (added + leaf.added, removed + leaf.removed));
            let place = Some(place(run[0].1)).filter(|place| !place.is_empty()).map(|place| format!(" in {}", super::material::safe(&place))).unwrap_or_default();
            format!("{} to {}. {}{place} +{added} -{removed}\n", run[0].0, run[run.len() - 1].0, plural(run.len(), "file"))
        }
    };
    files.chunk_by(|a, b| place(a.1) == place(b.1)).map(one).collect()
}

fn fitting(lines: Vec<String>, most: usize, name: &str) -> String {
    let (mut text, mut left) = (String::new(), lines.len());
    for line in &lines {
        if tokens(&text) + tokens(line) > most {
            text.push_str(&format!("and {} more\n", plural(left, name)));
            break;
        }
        text.push_str(line);
        left -= 1;
    }
    text
}

struct Asked {
    talk: Option<Box<dyn Talk>>,
    ended: Ended,
}

impl Run<'_> {
    fn once(&self, instruction: &str, tools: Arc<dyn Tools>, prompt: &str, tool: &str) -> Asked {
        tools.begin();
        let role = Role { instruction: instruction.to_owned(), model: self.model.clone(), tools };
        let mut talk = match self.courier.engage(role, self.flight) {
            Ok(talk) => talk,
            Err(told) => return Asked { talk: None, ended: Ended::Failed(told) },
        };
        let ended = self.pressed(&mut *talk, prompt, tool);
        Asked { talk: Some(talk), ended }
    }

    fn pressed(&self, talk: &mut dyn Talk, prompt: &str, tool: &str) -> Ended {
        match talk.ask(prompt, self.flight) {
            Ended::Quiet => talk.ask(&briefing::unfinished(tool), self.flight),
            ended => ended,
        }
    }

    fn ask(&self, instruction: &str, tools: Arc<dyn Tools>, prompt: &str, tool: &str) -> Asked {
        let mut first = self.once(instruction, tools.clone(), prompt, tool);
        let again = matches!(&first.ended, Ended::Failed(told) if !matches!(told.help, Some(Help::Usage | Help::Look))) && !self.flight.stopped() && !tools.settled();
        if again {
            drop(first.talk.take());
            first = self.once(instruction, tools, prompt, tool);
        }
        first
    }

    fn listed(&self) -> String {
        let (messages, files): (Vec<_>, Vec<_>) = self.ground.leaves.iter().enumerate().partition(|(_, leaf)| leaf.message());
        let messages = fitting(messages.into_iter().map(|(at, leaf)| leaf.listed(at + 1) + "\n").collect(), self.room / 20, "message");
        let files: Vec<(usize, &Leaf)> = files.into_iter().map(|(at, leaf)| (at + 1, leaf)).collect();
        let deepest = files.iter().filter_map(|(_, leaf)| leaf.path()).map(|path| path.components().count()).max().unwrap_or(0);
        let mut list: String = files.iter().map(|(at, leaf)| leaf.listed(*at) + "\n").collect();
        let mut depth = deepest;
        while tokens(&list) > self.room / 5 && depth > 0 {
            depth -= 1;
            list = folded(&files, depth);
        }
        let folds = if depth < deepest { ". A folder stands for its files, and read_part takes the number of any of them" } else { "" };
        format!("{}\nPARTS\nMESSAGES\n{messages}\nFILES, with lines added and taken away{folds}\n{list}", self.head)
    }

    fn shown(&self, share: &Share) -> String {
        share.iter().filter_map(|(part, pages)| Some(self.ground.leaf(*part)?.shown(*part, pages.clone()) + "\n")).collect()
    }

    fn read(&self, shares: &[Share]) -> Heard {
        let begun = |share: &Share, notes: &Notes| share.iter().filter(|(part, pages)| pages.start == 0 && !notes.untold.contains(part) && !notes.cut.contains(part) && self.ground.leaf(**part).is_some_and(|leaf| !leaf.message())).count();
        let subjects = fitting(self.ground.leaves.iter().filter(|leaf| leaf.message()).map(|leaf| format!("- {}\n", leaf.title)).collect(), self.room / 20, "message");
        let most = (self.room * BYTES * 3 / 10 / shares.len().max(1)).clamp(BRIEFEST, NOTES);
        let (instruction, next) = (briefing::reading(), AtomicUsize::new(0));
        let (notes, trouble) = (Mutex::new(BTreeMap::new()), Mutex::new(None));
        let (begun_by, undone) = (AtomicUsize::new(0), Mutex::new(BTreeSet::new()));
        thread::scope(|scope| {
            for _ in 0..shares.len().min(AT_ONCE) {
                scope.spawn(|| {
                    while let Some((at, share)) = Some(next.fetch_add(1, Ordering::Relaxed)).and_then(|at| Some((at, shares.get(at)?))) {
                        if self.flight.stopped() || self.flight.ledger().spent() {
                            return;
                        }
                        begun_by.fetch_add(1, Ordering::Relaxed);
                        let reader = Arc::new(Reader::new(self.ground.clone(), share.clone(), most));
                        let place = format!("You are reader {} of {}. Your share is {}. Your notes may have {} bytes in all.", at + 1, shares.len(), plural(share.len(), "part"), grouped(most));
                        let prompt = format!("{}\nTHE COMMITS\n{subjects}\nYOUR SHARE\n{place}\n\n{}\n{READ}", self.head, self.shown(share));
                        let asked = self.ask(&instruction, reader.clone(), &prompt, "hand_in_notes");
                        if let Some(taken) = reader.notes() {
                            self.flight.ledger().note(|progress| progress.read += begun(share, &taken));
                            notes.lock().unwrap_or_else(|held| held.into_inner()).insert(at, taken);
                        } else if asked.ended != Ended::Spent {
                            undone.lock().unwrap_or_else(|held| held.into_inner()).insert(at);
                            if let Ended::Failed(told) = asked.ended {
                                trouble.lock().unwrap_or_else(|held| held.into_inner()).get_or_insert(told);
                            }
                        }
                    }
                });
            }
        });
        let notes = notes.into_inner().unwrap_or_else(|held| held.into_inner());
        let undone = undone.into_inner().unwrap_or_else(|held| held.into_inner());
        let lost = shares.iter().enumerate().filter(|(at, _)| !notes.contains_key(at)).map(|(at, share)| (share.clone(), if undone.contains(&at) { UNDONE } else { LATE })).collect();
        Heard { notes: notes.into_values().collect(), lost, begun: begun_by.into_inner(), trouble: trouble.into_inner().unwrap_or_else(|held| held.into_inner()) }
    }

    fn noted(&self, Heard { notes, lost, .. }: &Heard) -> String {
        let mut ideas: Vec<_> = notes.iter().flat_map(|notes| &notes.ideas).collect();
        ideas.sort_by_key(|idea| std::cmp::Reverse(idea.weight));
        let mut text = "\nNOTES, the weightiest first\n".to_owned();
        let (mut room, mut full) = (self.room * 2 / 5, false);
        let (mut told, mut spared) = (BTreeSet::new(), BTreeSet::new());
        for (at, idea) in ideas.iter().enumerate() {
            let parts = self.ground.parts_of(idea);
            let list: Vec<String> = parts.iter().map(usize::to_string).collect();
            let one = format!("\n{}. [weight {}] {}\n{}\nparts {}: {}\n", at + 1, idea.weight, idea.idea, idea.told, list.join(", "), idea.sources.join(", "));
            full |= tokens(&one) > room;
            if full {
                spared.extend(parts);
                continue;
            }
            room -= tokens(&one);
            text.push_str(&one);
            told.extend(parts);
        }
        let passed = notes.iter().flat_map(|notes| &notes.passed_over).map(|passed| format!("- parts {}: {}\n", numbers(&passed.parts), passed.why)).collect();
        let passed = fitting(passed, room.max(self.room / 50), "group");
        if !passed.is_empty() {
            text.push_str(&format!("\nPASSED OVER, as holding nothing to tell\n{passed}"));
        }
        let untold: BTreeSet<usize> = notes.iter().flat_map(|notes| notes.untold.union(&notes.cut)).chain(lost.iter().flat_map(|(share, _)| share.keys())).chain(spared.difference(&told)).copied().collect();
        if !untold.is_empty() {
            let untold: Vec<usize> = untold.into_iter().collect();
            text.push_str(&format!("\nIN NO NOTE, because a reader did not finish, left them out or wrote too much. Open those that may matter\nparts {}\n", numbers(&untold)));
        }
        text
    }
}

fn told(findings: &[Finding]) -> String {
    let one = |(at, finding): (usize, &Finding)| {
        let parts: Vec<String> = finding.parts.iter().map(usize::to_string).collect();
        let parts = if parts.is_empty() { String::new() } else { format!(" (parts {})", parts.join(", ")) };
        format!("{}. [{}] {}: {}{parts}", at + 1, finding.kind, finding.place, finding.problem)
    };
    findings.iter().enumerate().map(one).collect::<Vec<_>>().join("\n")
}

fn ends(material: &Material, identity: &Identity) -> Change {
    let mut changes = material.manifest.sources().iter().filter_map(|source| if let super::manifest::Origin::File { change, .. } = &source.origin { Some(change) } else { None });
    let first = changes.next().cloned();
    let last = changes.last().or(first.as_ref()).map(|change| change.to.clone());
    match (&identity.resolved().net, first, last) {
        (Some(net), ..) => net.change.clone(),
        (None, Some(first), Some(last)) => Change { from: first.from, to: last },
        _ => {
            let tip = identity.resolved().commits.last().cloned().unwrap_or_default();
            Change { from: tip.clone(), to: tip }
        }
    }
}

impl Cap {
    pub(crate) fn shown(self) -> String {
        format!("{} tokens or {} minutes", rounded(self.tokens as usize), self.time.as_secs() / 60)
    }
}

fn named(all: &[String]) -> String {
    let more = all.len().saturating_sub(NAMED);
    let more = if more > 0 { format!("; and {} more", grouped(more)) } else { String::new() };
    format!("{}{more}", all[..all.len().min(NAMED)].join("; "))
}

impl Record {
    pub(super) fn whole(&self) -> bool {
        self.partly.is_empty() && self.clipped.is_empty() && self.unread.is_empty()
    }

    fn counted(&self) -> String {
        let one = |(read, all): (usize, usize), name: &str| if read == all { plural(all, name) } else { format!("{read} of {}", plural(all, name)) };
        let parts: Vec<String> = [(self.messages, "message"), (self.files, "file")].into_iter().filter(|((_, all), _)| *all > 0).map(|(count, name)| one(count, name)).collect();
        format!("{} read", parts.join(" and "))
    }

    pub(super) fn covered(&self) -> String {
        format!("{}{}.", self.counted(), if self.whole() { "" } else { ", and the end of the article names what was not" })
    }

    pub(super) fn checked(&self) -> String {
        match self.review {
            Review::Missed => "The check by a second agent did not finish, so only the sources were checked.".to_owned(),
            Review::Late => "The run came to its cap before a second agent had checked the article, so only the sources were checked.".to_owned(),
            Review::Clean => "A second agent checked the article against the code and found nothing to correct.".to_owned(),
            Review::Mended(count) => format!("A second agent checked the article against the code and raised {}. The writer then went over the article again.", plural(count, "point")),
            Review::Unmended(count) => format!("A second agent checked the article against the code and raised {}, but the run ended before the writer could go over them.", plural(count, "point")),
        }
    }

    pub(super) fn used(&self) -> String {
        let Usage { held, wrote, .. } = self.usage;
        let again = if held > 0 { format!(" Another {} were read again from the service's cache.", grouped(held as usize)) } else { String::new() };
        format!("{} tokens, {} of them written, in {} over {}.{again}", grouped(self.usage.fresh() as usize), grouped(wrote as usize), plural(self.asked, "request"), lasted(self.took))
    }

    pub(super) fn told(&self) -> Vec<(&'static str, Vec<String>)> {
        let readers = if self.readers > 0 { format!("{} shared out the reading. ", plural(self.readers, "agent")) } else { String::new() };
        let mut told = vec![("Read", vec![format!("{readers}{}.", self.counted())])];
        if !self.unread.is_empty() {
            let mut reasons: Vec<(&str, Vec<String>)> = Vec::new();
            for (title, why) in &self.unread {
                match reasons.iter_mut().find(|(reason, _)| reason == why) {
                    Some((_, titles)) => titles.push(title.clone()),
                    None => reasons.push((why, vec![title.clone()])),
                }
            }
            told.push(("Not read", reasons.iter().map(|(why, titles)| format!("{}: {}", why.trim_end_matches('.'), named(titles))).collect()));
        }
        if !self.partly.is_empty() {
            told.push(("Read in part", vec![named(&self.partly.iter().map(|(title, seen, of)| format!("{title} ({seen} of {} pages)", grouped(*of))).collect::<Vec<_>>())]));
        }
        if !self.clipped.is_empty() {
            told.push(("Cut short", vec![format!("Some lines were too long to show whole: {}", named(&self.clipped))]));
        }
        if self.squeezed > 0 {
            told.push(("Summed up", vec![format!("Pi replaced what an agent had read so far with a summary {}, to make room for more.", plural(self.squeezed, "time"))]));
        }
        told.push(("Checked", vec![self.checked()]));
        told.push(("Used", vec![self.used()]));
        told
    }
}

impl Errand {
    fn unfinished(&self, ended: Ended, cap: Cap) -> Told {
        match ended {
            Ended::Failed(told) => told,
            Ended::Spent => format!("The run came to its cap of {} before an article was ready, so it was stopped.", cap.shown()).into(),
            _ => Told::helped("The agents ended without handing in an article that can be shown. Another model may do better.", Help::Model),
        }
    }

    fn record(&self, ground: &Ground, readers: usize, silent: &BTreeMap<usize, &str>, review: Review, flight: &Flight) -> Record {
        let (mut partly, mut clipped, mut unread) = (Vec::new(), Vec::new(), Vec::new());
        for (at, leaf) in ground.leaves.iter().enumerate() {
            match (ground.seen(at + 1), leaf.pages.len()) {
                (0, _) => unread.push((leaf.title.clone(), silent.get(&(at + 1)).copied().unwrap_or(UNDONE).to_owned())),
                (seen, of) if seen < of => partly.push((leaf.title.clone(), seen, of)),
                _ if leaf.clipped => clipped.push(leaf.title.clone()),
                _ => {}
            }
        }
        let held = self.material.parts.iter().filter(|part| !self.included.contains(&part.key));
        unread.extend(held.map(|part| (part.title.clone(), "Held back, because it may hold a secret".to_owned())));
        unread.extend(self.material.left.iter().map(|left| (super::material::named(&left.file.path), left.why.text())));
        let read = |message: bool| ground.leaves.iter().enumerate().filter(|(at, leaf)| leaf.message() == message && ground.seen(at + 1) > 0).count();
        let messages = self.material.parts.iter().filter(|part| part.file.is_none()).count();
        Record {
            messages: (read(true), messages),
            files: (read(false), self.material.file_count()),
            partly,
            clipped,
            unread,
            readers,
            review,
            usage: flight.ledger().usage(),
            asked: flight.ledger().asked(),
            squeezed: flight.ledger().squeezed(),
            took: flight.lasted(),
        }
    }

    pub(crate) fn run(&self, local: Local, courier: &dyn Courier, flight: &Flight) -> Result<Walkthrough, Told> {
        let account = self.identity.account();
        let Some(model) = account.model.clone() else { return Err(Told::helped("No model is chosen. Nothing was sent.", Help::Model)) };
        let sign = Arc::new(AtomicBool::new(false));
        let local = local.stopped_by(sign.clone());
        flight.also_on_stop(move || sign.store(true, Ordering::Release));
        let leaves = leaves(&self.material, &self.included);
        let (whole, files) = (whole(&leaves), leaves.iter().filter(|leaf| !leaf.message()).count());
        let (all, shares) = match divided(&leaves, share(account.room)) {
            Ok(all) => (all, Vec::new()),
            Err(shares) => (Share::new(), shares),
        };
        let limits = if shares.is_empty() { self.limits.clone() } else { Limits { words: LONGER, ..self.limits.clone() } };
        let closed = shut(&self.material, &self.included);
        let ids: HashSet<&str> = leaves.iter().flat_map(|leaf| leaf.ids.iter().map(String::as_str)).collect();
        let omitted = self.material.parts.len() + self.material.left.len() - leaves.len();
        let basis = Basis { quiet: true, ..self.identity.basis(self.material.manifest.only(&ids), omitted, limits.article, model.name.clone()) };
        let ground = Arc::new(Ground::new(leaves, basis, local, ends(&self.material, &self.identity), closed, &limits));
        let run = Run { courier, flight, model, ground: ground.clone(), head: request::head(&self.material, &self.included), room: account.room.unwrap_or(ROOM) };
        let cap = capped(whole, shares.len());
        flight.ledger().within(cap);
        flight.ledger().note(|progress| (progress.files, progress.readers, progress.pass) = (files, shares.len(), if shares.is_empty() { Pass::Writing } else { Pass::Reading }));

        let (mut silent, mut readers) = (BTreeMap::new(), shares.len());
        let mut given = if shares.is_empty() { format!("{}\n{}", run.head, run.shown(&all)) } else { run.listed() };
        if !shares.is_empty() {
            let notes = (run.room * 3 / 10).min(shares.len() * NOTES / BYTES);
            let kept = KEPT.tokens + (TURNS * (tokens(&given) + notes)) as u64;
            flight.ledger().keep(Some(Cap { tokens: kept.min(cap.tokens / 2), ..KEPT }));
            let heard = run.read(&shares);
            readers = heard.begun;
            let spent = flight.ledger().spent();
            flight.ledger().keep(None);
            given.push_str(&run.noted(&heard));
            if heard.notes.is_empty() {
                return Err(heard.trouble.unwrap_or_else(|| self.unfinished(if spent { Ended::Spent } else { Ended::Quiet }, cap)));
            }
            for (share, why) in &heard.lost {
                silent.extend(share.keys().map(|part| (*part, *why)));
            }
            for notes in &heard.notes {
                silent.extend(notes.untold.iter().map(|part| (*part, "The agent that had it gave no account of it")));
                silent.extend(notes.cut.iter().map(|part| (*part, "The notes on it were too long to pass on")));
            }
        }

        flight.ledger().note(|progress| progress.pass = Pass::Writing);
        let writer = Arc::new(Writer::new(ground.clone()));
        let instruction = briefing::writing(self.identity.format(), &limits, !shares.is_empty());
        let mut wrote = run.ask(&instruction, writer.clone(), &format!("{given}\n{WRITE}"), "submit_article");
        let Some((number, draft)) = writer.draft().filter(|_| !flight.stopped()) else { return Err(self.unfinished(wrote.ended, cap)) };
        writer.count();
        all.iter().for_each(|(part, pages)| ground.opened(*part, pages.clone()));

        let missed = || if flight.ledger().spent() { Review::Late } else { Review::Missed };
        let (mut text, mut review) = (draft, missed());
        if let (false, Ok(article)) = (flight.ledger().spent(), ground.article(&text)) {
            flight.ledger().note(|progress| progress.pass = Pass::Reviewing);
            let reviewer = Arc::new(Reviewer::new(ground.clone(), !shares.is_empty()));
            let prompt = format!("{given}\nARTICLE\n{}\n\n{REVIEW}", article.prose.source);
            run.ask(&briefing::reviewing(), reviewer.clone(), &prompt, "report_findings");
            review = missed();
            if let Some(findings) = reviewer.findings() {
                review = if findings.is_empty() { Review::Clean } else { Review::Unmended(findings.len()) };
                if let (false, false, Some(talk)) = (findings.is_empty(), flight.ledger().spent(), &mut wrote.talk) {
                    flight.ledger().note(|progress| (progress.pass, progress.findings) = (Pass::Mending, findings.len()));
                    writer.again();
                    let ended = run.pressed(&mut **talk, &briefing::back(number, &told(&findings)), "submit_article");
                    if let (Ended::Settled, Some((_, mended))) = (ended, writer.draft()) {
                        (text, review) = (mended, Review::Mended(findings.len()));
                        writer.count();
                    }
                }
            }
        }
        if flight.stopped() {
            return Err("The walkthrough was stopped.".to_owned().into());
        }
        flight.whole();
        let mut article = ground.finished(&text).map_err(|fault| fault.told(&text))?;
        article.record = Some(self.record(&ground, readers, &silent, review, flight));
        Ok(article)
    }
}

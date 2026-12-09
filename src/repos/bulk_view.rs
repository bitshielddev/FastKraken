use super::{Action, Batch, Kind, Step, bulk, display_name, folder_name, repositories};
use crate::{
    Tab, jobs, kit, overview,
    prompt::{self, Answer, Field, ReviewGroup, Spec},
    theme::*,
    view::{self, Desk, Ui},
};
use gpui::{App, Context, Div, FontWeight, Stateful, div, prelude::*, rgb};
use std::{collections::{BTreeMap, BTreeSet}, path::{Path, PathBuf}, time::Instant};

#[derive(Clone, Debug)]
pub(crate) struct SignIn {
    pub(crate) reason: String,
    group: String,
}

impl SignIn {
    fn of(trouble: &overview::fetch::Trouble) -> Option<Self> {
        let asked = trouble.asked()?;
        let group = asked.host().or_else(|| asked.key()).unwrap_or_default().to_owned();
        Some(Self { reason: trouble.sentence(), group })
    }
}

#[derive(Clone, Debug)]
pub(crate) struct Candidate {
    work: Work,
    sign_in: Option<SignIn>,
    common: Option<PathBuf>,
}

#[derive(Clone, Debug)]
enum Work {
    Fetch,
    Reviewed { request: bulk::Request, result: Result<bulk::Prepared, String> },
}

impl Work {
    fn can_sign_in(&self) -> bool {
        matches!(self, Self::Fetch)
            || matches!(self, Self::Reviewed { request, .. } if requires_network(request))
    }

    fn confirmed(&self) -> Option<&Result<bulk::Prepared, String>> {
        match self {
            Self::Fetch => None,
            Self::Reviewed { result, .. } => Some(result),
        }
    }
}

#[derive(Debug)]
struct Row {
    path: PathBuf,
    name: String,
    hidden: bool,
    checked: Candidate,
}

#[derive(Debug)]
pub(crate) struct Review {
    kind: Kind,
    rows: Vec<Row>,
}

#[derive(Default)]
pub(crate) struct Run {
    pub(crate) candidates: BTreeMap<PathBuf, Candidate>,
    pub(crate) applied: BTreeMap<PathBuf, bulk::Applied>,
    session: Option<(u64, jobs::Link)>,
    allow_sign_in: bool,
}

fn requires_network(request: &bulk::Request) -> bool {
    matches!(request, bulk::Request::Pull | bulk::Request::Push
        | bulk::Request::Feature(super::features::Action::Push | super::features::Action::PullRequest, _))
}

pub(crate) fn count(kind: Kind, selected: &[PathBuf], cx: &App) -> usize {
    let Some(request) = request(kind) else { return selected.len() };
    let Some(model) = overview::shared(cx) else { return 0 };
    let cache = model.read(cx).cache();
    selected.iter().filter(|path| {
        let Some(record) = cache.record(path) else { return false };
        record.summary().is_some_and(|summary| bulk::eligible(&request, summary))
    }).count()
}

pub(crate) fn fetch(paths: &[PathBuf], cx: &App) -> Run {
    let model = overview::shared(cx);
    let cache = model.as_ref().map(|model| model.read(cx).cache());
    let candidates = paths.iter().map(|path| {
        let record = cache.and_then(|cache| cache.record(path));
        let sign_in = record.and_then(sign_in);
        let common = record.and_then(overview::Record::repository).map(|repo| repo.common_dir().to_owned());
        (path.clone(), Candidate { work: Work::Fetch, sign_in, common })
    }).collect();
    Run { candidates, allow_sign_in: true, ..Run::default() }
}

fn sign_in(record: &overview::Record) -> Option<SignIn> {
    record.fetch.as_deref()?.trouble.as_ref().and_then(SignIn::of)
}

fn request(kind: Kind) -> Option<bulk::Request> {
    match kind {
        Kind::Pull => Some(bulk::Request::Pull),
        Kind::Push => Some(bulk::Request::Push),
        Kind::Fetch | Kind::Switch | Kind::Restore | Kind::CreateFeature | Kind::OpenPullRequests => None,
    }
}

pub(crate) fn selected(ui: &Ui, cx: &App) -> Vec<PathBuf> {
    super::rows(ui, cx)
        .into_iter()
        .filter(|row| !row.missing && ui.repos.picked.contains(&row.path))
        .map(|row| row.path)
        .collect()
}

pub(crate) fn pull_or_push(tab: &mut Tab, kind: Kind, paths: Vec<PathBuf>, cx: &mut Context<Tab>) {
    if let Some(request) = request(kind) {
        check(tab, kind, paths.into_iter().map(|path| (path, request.clone())).collect(), cx);
    }
}

pub(crate) fn ask_switch(tab: &mut Tab, paths: Vec<PathBuf>, cx: &mut Context<Tab>) {
    if paths.is_empty() || !available(tab, cx) {
        return;
    }
    let mut branches = BTreeMap::new();
    if let Some(model) = overview::shared(cx) {
        let cache = model.read(cx).cache();
        for summary in paths.iter().filter_map(|path| cache.record(path).and_then(overview::Record::summary)) {
            if let overview::Place::Branch(name) = &summary.place {
                *branches.entry(name.clone()).or_insert(0) += 1;
            }
        }
    }
    prompt::ask(&mut tab.ui, prompt::Kind::Repos(super::Ask::Switch { paths, branches }), cx);
}

pub(crate) fn describe_switch(paths: &[PathBuf], branches: &BTreeMap<String, usize>) -> Spec {
    let mut spec = Spec::new(format!("Switch branch in {}", repositories(paths.len())), "Review switch")
        .line("Enter a local or remote branch. Each repository keeps its working changes when Git can switch safely.");
    if !branches.is_empty() {
        let names = branches.iter().take(5).map(|(name, count)| format!("{name} ({count})")).collect::<Vec<_>>().join(", ");
        spec = spec.line(format!("Currently checked out: {names}"));
    }
    spec.field = Some(Field {
        label: "Branch",
        placeholder: "Branch name",
        initial: String::new(),
        masked: false,
        validate: Box::new(|name, _| crate::refs::name_problem(crate::refs::Kind::Branch, name.trim(), std::iter::empty())),
    });
    spec
}

pub(crate) fn switch(tab: &mut Tab, paths: Vec<PathBuf>, name: String, cx: &mut Context<Tab>) {
    let name = name.trim().to_owned();
    check(tab, Kind::Switch, paths.into_iter().map(|path| (path, bulk::Request::Switch(name.clone()))).collect(), cx);
}

fn available(tab: &mut Tab, cx: &mut Context<Tab>) -> bool {
    let blocked = tab.ui.repos.running().then_some(super::BUSY)
        .or_else(|| tab.ui.repos.preview.is_some().then_some("Wait for the repository checks to finish."))
        .or_else(|| tab.ui.repos.signing.is_some().then_some("Finish signing in first."));
    if let Some(reason) = blocked {
        tab.refuse(reason.to_owned(), cx);
        return false;
    }
    true
}

pub(super) fn check(tab: &mut Tab, kind: Kind, paths: Vec<(PathBuf, bulk::Request)>, cx: &mut Context<Tab>) {
    if paths.is_empty() || !available(tab, cx) {
        return;
    }
    let shown = super::table::shown(&tab.ui, cx);
    let shown: BTreeSet<_> = shown.lines.iter().filter_map(super::table::Line::row).map(|row| &row.row.path).collect();
    let model = overview::shared(cx);
    let cache = model.as_ref().map(|model| model.read(cx).cache());
    let filtered = super::filtered(&tab.ui, cx);
    let mut seen = BTreeSet::new();
    let paths: Vec<_> = paths.into_iter().filter_map(|(path, request)| {
        if !seen.insert(path.clone()) {
            return None;
        }
        let record = cache.and_then(|cache| cache.record(&path));
        let common = record.and_then(overview::Record::repository).map(|repo| repo.common_dir().to_owned());
        let sign_in = requires_network(&request)
            .then(|| record.and_then(sign_in))
            .flatten();
        let name = display_name(&path, cx).unwrap_or_else(|| folder_name(&path));
        let hidden = filtered && !shown.contains(&path);
        Some((path, name, request, hidden, sign_in, common))
    }).collect();
    let ticket = tab.ui.repos.ticket();
    tab.ui.repos.preview = Some(ticket);
    Tab::work(cx, move || {
        let rows = paths.into_iter().map(|(path, name, request, hidden, sign_in, common)| {
            let result = bulk::preflight(&path, &request);
            let common = result.as_ref().ok().map(|prepared| prepared.common.clone()).or(common);
            let work = Work::Reviewed { request, result };
            Row { path, name, hidden, checked: Candidate { work, sign_in, common } }
        }).collect();
        Review { kind, rows }
    }, move |tab, review, cx| {
        if tab.ui.repos.preview != Some(ticket) {
            return;
        }
        tab.ui.repos.preview = None;
        if !tab.ui.prompt.open() {
            prompt::ask(&mut tab.ui, prompt::Kind::Repos(super::Ask::Review(review)), cx);
        } else {
            tab.refuse("The review is ready. Close the current prompt and start the action again.".into(), cx);
        }
        cx.notify();
    });
    cx.notify();
}

pub(crate) fn describe(review: &Review) -> Spec {
    let kind = review.kind;
    let mut ready = Vec::new();
    let mut signs = Vec::new();
    let mut skipped = Vec::new();
    let mut hidden = Vec::new();
    for row in &review.rows {
        let Some(checked) = row.checked.work.confirmed() else { continue };
        match checked {
            Err(reason) => skipped.push((row.name.clone(), reason.clone())),
            Ok(prepared) if row.hidden => hidden.push((row, prepared)),
            Ok(prepared) => match &row.checked.sign_in {
                Some(sign_in) => signs.push((row.name.clone(), format!("{} {}", sign_in.reason, prepared.detail))),
                None => ready.push((row.name.clone(), prepared.detail.clone())),
            },
        }
    }
    let shown = ready.len() + signs.len();
    let description = match kind {
        Kind::Pull => "Fast-forward only. Each pull fetches again and checks before moving the branch.",
        Kind::Push => "Pushes only commits on branches ahead of their upstream. Nothing is forced.",
        Kind::Switch | Kind::Restore => "Git checks the worktree again before switching. Nothing is stashed.",
        Kind::Fetch => "Updates remote-tracking references.",
        Kind::CreateFeature => "Creates the branch from the current checkout in each repository.",
        Kind::OpenPullRequests => "Opens the GitHub compare page for each ready repository.",
    };
    let mut spec = Spec::new(format!("{} {}", kind.label(), repositories(review.rows.len())), format!("{} repositories", kind.label()))
        .line(description);
    spec.can_review = shown != 0 || !hidden.is_empty();
    spec.require_ticks = shown == 0;
    if !signs.is_empty() || hidden.iter().any(|(row, _)| row.checked.sign_in.is_some()) {
        spec.tick = Some(("Ask to sign in after the other repositories finish".into(), true));
    }
    for (title, rows) in [("Ready", ready), ("Needs sign-in", signs), ("Will be skipped", skipped)] {
        if !rows.is_empty() {
            spec.review.push(ReviewGroup { heading: format!("{title} ({})", rows.len()), rows });
        }
    }
    if !hidden.is_empty() {
        spec.review.push(ReviewGroup {
            heading: format!("Hidden by the filter ({})", hidden.len()),
            rows: hidden.iter().map(|(row, _)| (row.name.clone(), "Select below to include this repository.".to_owned())).collect(),
        });
        for (row, prepared) in hidden {
            let detail = row.checked.sign_in.as_ref().map_or_else(|| prepared.detail.clone(), |sign_in| sign_in.reason.clone());
            spec = spec.item(&row.name, detail, false);
        }
    }
    spec
}

pub(crate) fn start(tab: &mut Tab, review: Review, answer: Answer, cx: &mut Context<Tab>) {
    if !available(tab, cx) {
        return;
    }
    let paths = review.rows.iter().map(|row| row.path.clone()).collect();
    let mut batch = Batch::new(review.kind, paths, tab.ui.repos.ticket());
    let signs = review.rows.iter().any(|row| row.checked.sign_in.is_some() && row.checked.work.confirmed().is_some_and(Result::is_ok));
    let mut run = Run { allow_sign_in: answer.tick || !signs, ..Run::default() };
    let mut hidden = answer.items.into_iter();
    for row in review.rows {
        let Some(checked) = row.checked.work.confirmed() else { continue };
        let chosen = !row.hidden || checked.is_err() || hidden.next().unwrap_or(false);
        let blocked = match checked {
            Err(reason) => Some(reason.clone()),
            Ok(_) if !chosen => Some("Hidden by the filter.".to_owned()),
            Ok(_) if row.checked.sign_in.is_some() && !answer.tick => Some("Sign-in was skipped.".to_owned()),
            Ok(_) => None,
        };
        if let Some(reason) = blocked
            && let Some((_, step)) = batch.rows.iter_mut().find(|(path, _)| *path == row.path)
        {
            *step = Step::SkippedWith(reason);
        }
        run.candidates.insert(row.path, row.checked);
    }
    batch.bulk = Some(run);
    if batch.finished() {
        batch.finished_at = Some(view::now());
    }
    tab.ui.repos.batch = Some(batch);
    tab.ui.repos.report = true;
    tab.ui.repos.report_output = None;
    super::hold(tab, cx);
    for _ in 0..super::LIMIT {
        super::next(tab, cx);
    }
    cx.notify();
}

pub(crate) fn take(batch: &Batch) -> Option<usize> {
    let run = batch.bulk.as_ref()?;
    let waiting = batch.rows.iter().enumerate().filter(|(_, (_, step))| *step == Step::Waiting);
    let serial = batch.rows.iter().any(|(path, step)| *step == Step::Running && run.candidates.get(path).is_some_and(|candidate| candidate.sign_in.is_some()));
    if serial {
        return None;
    }
    let common: BTreeSet<_> = batch.rows.iter()
        .filter(|(_, step)| *step == Step::Running)
        .filter_map(|(path, _)| run.candidates.get(path).and_then(|candidate| candidate.common.as_ref()))
        .collect();
    let unknown_running = common.len() < batch.running;
    let mut authenticating: Option<(usize, &str)> = None;
    for (index, (path, _)) in waiting {
        let Some(candidate) = run.candidates.get(path) else { continue };
        if let Some(sign_in) = candidate.sign_in.as_ref() {
            if authenticating.is_none_or(|(_, group)| sign_in.group.as_str() < group) {
                authenticating = Some((index, sign_in.group.as_str()));
            }
        } else if batch.running == 0 || !unknown_running && candidate.common.as_ref().is_some_and(|root| !common.contains(root)) {
            return Some(index);
        }
    }
    authenticating.filter(|_| batch.running == 0).map(|(index, _)| index)
}

pub(crate) fn execute(tab: &mut Tab, path: PathBuf, ticket: u64, candidate: Candidate, cx: &mut Context<Tab>) {
    if super::tabs::repository_held(&path, candidate.common.as_deref(), cx) {
        let problem = bulk::Problem::Changed("The repository is busy in its tab.".into());
        land(tab, path, ticket, Err(problem), None, cx);
        return;
    }
    let interactive = candidate.sign_in.is_some();
    let link = if interactive {
        if let Some(link) = session(tab, &path, cx) {
            link
        } else {
            land(tab, path, ticket, Err(bulk::Problem::Changed("Another network operation is using the sign-in prompt.".into())), None, cx);
            return;
        }
    } else {
        jobs::Link::noting_askpass()
    };
    let working = path.clone();
    let prune = crate::settings::settings(cx).prune_on_fetch;
    Tab::work(cx, move || {
        link.enter(|| {
            let mut result = match candidate.work {
                Work::Fetch => super::opened(&working).and_then(|repo| super::fetch_repository(&repo, prune))
                    .map(|detail| bulk::Applied { detail, before: String::new(), after: String::new(), switch_back: None, page: None })
                    .map_err(bulk::Problem::Failed),
                Work::Reviewed { result: Ok(ref prepared), .. } => bulk::execute(&working, prepared),
                Work::Reviewed { result: Err(problem), .. } => Err(bulk::Problem::Changed(problem)),
            };
            if result.is_err() && interactive && (link.declined() || link.cancelled()) {
                return (result, Some("Sign-in was cancelled.".to_owned()));
            }
            if let (Ok(applied), true, Some(session)) = (&mut result, interactive, link.session()) {
                let places = crate::keys::Places::here();
                let keys = session.unlocked();
                session.reuse_unlocked();
                let (_, details) = super::add_unlocked(keys, places.agent.as_deref(), places.keychain, crate::keys::add_to_agent);
                if !details.is_empty() {
                    applied.detail.push(' ');
                    applied.detail.push_str(&details.join(" "));
                }
            }
            (result, None)
        })
    }, move |tab, (result, stopped), cx| {
        land(tab, path, ticket, result, stopped, cx);
    });
}

fn session(tab: &mut Tab, path: &Path, cx: &mut Context<Tab>) -> Option<jobs::Link> {
    let existing = tab.ui.repos.batch.as_ref()?.bulk.as_ref()?.session.as_ref().map(|(_, link)| link.clone());
    let link = match existing {
        Some(link) => link,
        None => {
            if !tab.ui.jobs.idle() {
                return None;
            }
            let link = jobs::Link::interactive();
            if let Some(session) = link.session() {
                session.keep_by_default();
            }
            let id = tab.ui.jobs.start_network(jobs::Spec::fetch(None), "Signing in to repositories…", link.clone(), None);
            tab.ui.repos.batch.as_mut()?.bulk.as_mut()?.session = Some((id, link.clone()));
            jobs::tick(&mut tab.ui, Instant::now());
            jobs::watch(tab, cx);
            link
        }
    };
    if let Some(session) = link.session() {
        session.continue_from(path.to_owned());
    }
    Some(link)
}

fn land(
    tab: &mut Tab,
    path: PathBuf,
    ticket: u64,
    result: Result<bulk::Applied, bulk::Problem>,
    stopped: Option<String>,
    cx: &mut Context<Tab>,
) {
    let Some(batch) = tab.ui.repos.batch.as_mut().filter(|batch| batch.ticket == ticket) else { return };
    let Some(run) = batch.bulk.as_mut() else { return };
    let Some(candidate) = run.candidates.get_mut(&path) else { return };
    let Some((_, step)) = batch.rows.iter_mut().find(|(row, step)| *row == path && *step == Step::Running) else { return };
    let sign_in = match &result {
        Err(bulk::Problem::Failed(error))
            if !batch.stopped && run.allow_sign_in && candidate.sign_in.is_none() && candidate.work.can_sign_in() =>
        {
            SignIn::of(&overview::fetch::classify(error, &[]))
        }
        _ => None,
    };
    let mut open_page = None;
    let fetch_record = (matches!(candidate.work, Work::Fetch) && stopped.is_none() && sign_in.is_none())
        .then(|| result.as_ref().map(|_| ()).map_err(ToString::to_string));
    *step = if let Some(reason) = stopped {
        Step::SkippedWith(reason)
    } else if let Some(sign_in) = sign_in {
        candidate.sign_in = Some(sign_in);
        Step::Waiting
    } else {
        match result {
            Ok(applied) => {
                let detail = applied.detail.clone();
                open_page = applied.page.clone();
                run.applied.insert(path.clone(), applied);
                Step::Done(Ok(detail))
            }
            Err(problem @ bulk::Problem::Changed(_)) => Step::SkippedWith(problem.to_string()),
            Err(problem) => Step::Done(Err(problem.to_string().lines()
                .filter(|line| !line.trim_start().starts_with(crate::askpass::DECLINED))
                .collect::<Vec<_>>().join("\n"))),
        }
    };
    batch.running = batch.running.saturating_sub(1);
    if let Some(fetch_record) = fetch_record {
        overview::report_fetch(&path, fetch_record, cx);
    }
    super::finish_turn(tab, &path, cx);
    if let Some(page) = open_page {
        crate::handoff::open_url(cx, &page);
    }
}

pub(crate) fn finish_session(tab: &mut Tab, cx: &mut Context<Tab>) {
    if let Some((id, _)) = tab.ui.repos.batch.as_mut().and_then(|batch| batch.bulk.as_mut()).and_then(|run| run.session.take()) {
        tab.ui.jobs.end_network(id);
        crate::askpass::poll(tab, cx);
    }
}

pub(crate) fn retry(tab: &mut Tab, path: PathBuf, cx: &mut Context<Tab>) {
    let Some(batch) = tab.ui.repos.batch.as_ref().filter(|batch| batch.finished()) else { return };
    let kind = batch.kind;
    let request = batch.bulk.as_ref().and_then(|run| run.candidates.get(&path)).and_then(|candidate| match &candidate.work {
        Work::Fetch => None,
        Work::Reviewed { request, .. } => Some(request.clone()),
    });
    if let Some(request) = request {
        check(tab, kind, vec![(path, request)], cx);
    } else {
        super::run_paths(tab, kind, vec![path], true, cx);
    }
}

pub(crate) fn restore(tab: &mut Tab, cx: &mut Context<Tab>) {
    let Some(run) = tab.ui.repos.batch.as_ref().filter(|batch| batch.finished()).and_then(|batch| batch.bulk.as_ref()) else { return };
    let paths = run.applied.iter().filter_map(|(path, applied)| Some((path.clone(), bulk::Request::Restore(applied.switch_back.clone()?)))).collect();
    check(tab, Kind::Restore, paths, cx);
}

fn line(batch: &Batch, path: &Path, step: &Step) -> (String, super::Ink, String) {
    let (label, ink, detail) = super::step_text(batch.kind, step);
    if let Some(sign_in) = batch.bulk.as_ref().and_then(|run| run.candidates.get(path)).and_then(|candidate| candidate.sign_in.as_ref())
        && matches!(step, Step::Waiting | Step::Running)
    {
        let label = if *step == Step::Waiting { "Waiting to sign in" } else { "Signing in…" };
        return (label.to_owned(), super::Ink::Warn, sign_in.reason.clone());
    }
    (label, ink, detail.unwrap_or_default())
}

pub(crate) fn text(batch: &Batch, path: Option<&Path>, cx: &App) -> String {
    batch.rows.iter().filter(|(row, _)| path.is_none_or(|path| path == row))
        .map(|(path, step)| {
            let name = display_name(path, cx).unwrap_or_else(|| folder_name(path));
            let (label, _, detail) = line(batch, path, step);
            format!("{name} · {label}\n{detail}")
        }).collect::<Vec<_>>().join("\n\n")
}

pub(crate) fn bar<T: Desk>(ui: &Ui, cx: &Context<T>) -> Option<Div> {
    let batch = ui.repos.batch()?;
    let title = ui.repos.focus().map(|path| display_name(path, cx).unwrap_or_else(|| folder_name(path))).unwrap_or_else(|| "Repository".to_owned());
    let detail = kit::btn("overview-report-repository", super::capped(&title)).small();
    let report = kit::btn("overview-report-results", format!("{} report", batch.kind.label())).small();
    let detail = if ui.repos.report { detail.ghost() } else { detail.primary() };
    let report = if ui.repos.report { report.primary() } else { report.ghost() };
    Some(div().px_2().py_2().border_b_1().border_color(rgb(palette().line)).child(
        kit::segmented()
            .child(detail.on(view::Action::Repos(Action::Report(false)), cx))
            .child(report.on(view::Action::Repos(Action::Report(true)), cx)),
    ))
}

pub(crate) fn panel<T: Desk>(frame: Stateful<Div>, ui: &Ui, batch: &Batch, cx: &Context<T>) -> Stateful<Div> {
    let kind = batch.kind;
    let (done, failed, skipped) = batch.counts();
    let totals = if let Some(when) = batch.finished_at {
        format!("Finished {} · {done} {} · {failed} failed · {skipped} skipped", super::table::fetched_age(view::now() - when), kind.done().to_lowercase())
    } else {
        format!("{} · {done} finished · {} running", repositories(batch.rows.len()), batch.running)
    };
    let body = div()
        .id("overview-report-rows")
        .overflow_y_scroll()
        .flex_1()
        .min_h_0()
        .children(batch.rows.iter().enumerate().map(|(at, (path, step))| report_row(at, batch, path, step, ui, cx)));
    let restore = batch.finished() && batch.bulk.as_ref().is_some_and(|run| run.applied.values().any(|applied| applied.switch_back.is_some()));
    let action = if batch.finished() { Action::ClearReport } else { Action::Stop };
    let label = if batch.finished() { "Clear" } else { "Stop" };
    frame.children(bar::<T>(ui, cx))
        .child(div().flex_shrink_0().px_3().py_3().flex().flex_col().gap_1().border_b_1().border_color(rgb(palette().line))
            .child(div().font_weight(FontWeight::SEMIBOLD).child(format!("{} report", kind.label())))
            .child(kit::muted(totals)))
        .child(body)
        .child(div().flex_shrink_0().p_2().flex().flex_wrap().items_center().gap_1().border_t_1().border_color(rgb(palette().line))
            .child(kit::btn("overview-report-copy", "Copy report").ghost().small().on(view::Action::Repos(Action::CopyReport), cx))
            .when(restore, |d| d.child(kit::btn("overview-report-restore", "Switch them back").small().on(view::Action::Repos(Action::Restore), cx)))
            .child(kit::grow())
            .child(kit::btn("overview-report-clear", label).small().on(view::Action::Repos(action), cx)))
}

fn report_row<T: Desk>(at: usize, batch: &Batch, path: &Path, step: &Step, ui: &Ui, cx: &Context<T>) -> Div {
    let name = display_name(path, cx).unwrap_or_else(|| folder_name(path));
    let (label, ink, detail) = line(batch, path, step);
    let color = match ink {
        super::Ink::Good => palette().added,
        super::Ink::Warn => palette().modified,
        super::Ink::Bad => palette().deleted,
        super::Ink::Busy => palette().accent,
        _ => palette().text_3,
    };
    let applied = batch.bulk.as_ref().and_then(|run| run.applied.get(path));
    let abbreviated = |hash: &str| hash.get(..8).unwrap_or(hash).to_owned();
    let changed = applied.filter(|applied| !applied.before.is_empty() && !applied.after.is_empty())
        .map(|applied| format!("{} → {}", abbreviated(&applied.before), abbreviated(&applied.after)));
    let retry = batch.finished() && matches!(step, Step::Skipped | Step::SkippedWith(_) | Step::Done(Err(_)));
    let expanded = ui.repos.report_output.as_deref() == Some(path);
    let detail_shown = detail.lines().next().unwrap_or_default().to_owned();
    let item = div().px_3().py_2().flex().flex_col().gap_1().border_b_1().border_color(rgb(palette().line))
        .child(div().flex().items_center().gap_2().child(kit::fit(name).weight(FontWeight::SEMIBOLD).grow())
            .child(div().text_size(px(TEXT_TINY)).text_color(rgb(color)).child(label)))
        .when(!detail_shown.is_empty(), |d| d.child(kit::muted(if expanded { detail.clone() } else { detail_shown })))
        .children(changed.map(|change| div().h(px(18.)).flex().items_center().child(kit::fit(change).mono().size(TEXT_TINY).color(palette().text_3))));
    item.child(div().flex().flex_wrap().gap_1()
        .child(kit::btn(("overview-report-open", at), "Open").small().ghost().on(view::Action::Repos(Action::OpenRepository(path.to_owned())), cx))
        .when(retry, |d| d.child(kit::btn(("overview-report-retry", at), "Retry").small().ghost().on(view::Action::Repos(Action::RetryReport(path.to_owned())), cx)))
        .when(!detail.is_empty(), |d| d.child(kit::btn(("overview-report-output", at), if expanded { "Hide output" } else { "Show output" })
            .small().ghost().on(view::Action::Repos(Action::ReportOutput(path.to_owned())), cx))))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ready_repositories_run_first_and_sign_ins_share_one_slot() {
        let paths: Vec<PathBuf> = ["locked-z", "ready-one", "ready-two", "locked-a"].into_iter().map(PathBuf::from).collect();
        let mut batch = Batch::new(Kind::Fetch, paths.clone(), 1);
        let candidates = paths.iter().map(|path| {
            let name = path.to_str().unwrap();
            let sign_in = name.starts_with("locked").then(|| SignIn { reason: "A sign-in is needed.".into(), group: name.to_owned() });
            let common = name.starts_with("ready").then(|| PathBuf::from("shared"));
            (path.clone(), Candidate { work: Work::Fetch, sign_in, common })
        }).collect();
        batch.bulk = Some(Run { candidates, ..Run::default() });

        assert_eq!(batch.take_next().as_ref(), Some(&paths[1]));
        assert_eq!(batch.take_next(), None);
        batch.finish(&paths[1], Ok("Fetched.".into()));
        assert_eq!(batch.take_next().as_ref(), Some(&paths[2]));
        batch.finish(&paths[2], Ok("Fetched.".into()));
        assert_eq!(batch.take_next().as_ref(), Some(&paths[3]));
        assert_eq!(batch.take_next(), None);
        batch.finish(&paths[3], Ok("Fetched.".into()));
        assert_eq!(batch.take_next().as_ref(), Some(&paths[0]));
        batch.finish(&paths[0], Ok("Fetched.".into()));
        assert!(batch.finished());
    }
}

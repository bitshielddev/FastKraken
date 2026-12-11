use super::*;
use crate::{
    diff_doc::PatchState,
    repos::{
        self, Page, Segment,
        peek::{self, Peek},
        table::{Edge, Sides, TABLE_MIN},
    },
    settings::Memory,
    tabs,
};

const FRONDS: usize = 14;

fn frond(number: usize) -> String {
    format!("frond-{number:02}.txt")
}

fn shows(tab: &Tab, file: &Peek, line: &str) -> bool {
    let doc = &tab.ui.diff;
    peek::current(&tab.ui) == Some(file)
        && view::centre(&tab.ui) == view::Centre::Diff
        && doc.state == PatchState::Text
        && tab.ui.diff_title == file.path
        && doc.lines.iter().any(|row| doc.text(row).contains(line))
}

fn closed(tab: &Tab) -> bool {
    !peek::held(&tab.ui) && !tab.ui.diff_open && view::centre(&tab.ui) != view::Centre::Diff && tabs::is_overview(tab)
}

impl Replay<'_> {
    pub(super) async fn overview_files(&mut self, base: &Path) -> Result<()> {
        self.start("OVW63");
        let fixture = base.join("file-diffs");
        fs::create_dir_all(&fixture)?;
        let root = fs::canonicalize(init(&fixture, "Fern")?)?;
        for number in 1..=FRONDS {
            fs::write(root.join(frond(number)), "green\n")?;
        }
        fs::write(root.join("root.txt"), "deep\n")?;
        git(&root, &["add", "-A"])?;
        git(&root, &["commit", "-qm", "Plant the ferns"])?;
        for number in 1..=FRONDS {
            fs::write(root.join(frond(number)), format!("green\nunfurled {number}\n"))?;
        }
        fs::write(root.join("root.txt"), "deep\nspreading\n")?;
        git(&root, &["add", "root.txt"])?;
        let id = self.watch_as("Fernery", std::slice::from_ref(&root))?;
        self.until("the Fernery in the Overview", move |tab| tabs::is_overview(tab) && tab.ui.repos.page() == Page::Collection(id)).await?;
        self.action(Action::Repos(repos::Action::Segment(Segment::Repositories)))?;
        self.action(Action::Repos(repos::Action::Focus(root.clone())))?;
        let fern = root.clone();
        self.until("Fern's changed files read", move |tab| {
            tab.ui.repos.detail().is_some_and(|detail| {
                detail.path == fern && detail.read.as_ref().is_ok_and(|read| read.unstaged.len() == FRONDS && read.staged.len() == 1)
            })
        })
        .await?;
        let listed = self.tab.read_with(self.cx, |tab, _| repos::panel::listed(&tab.ui))?;
        if listed.len() != 13 || listed.first().is_none_or(|file| !file.staged || file.path != "root.txt") {
            return Err(format!("Before showing more, the panel lists {listed:?}").into());
        }
        self.action(Action::Repos(repos::Action::MoreFiles(root.clone())))?;
        let listed = self.tab.read_with(self.cx, |tab, _| repos::panel::listed(&tab.ui))?;
        if listed.len() != FRONDS + 1 || listed.last().is_none_or(|file| file.path != frond(FRONDS)) {
            return Err(format!("After showing more, the panel lists {listed:?}").into());
        }
        let file = |number: usize, staged: bool| Peek { repository: root.clone(), path: frond(number), staged };
        let first = file(1, false);
        self.action(Action::Repos(repos::Action::File(first.clone())))?;
        self.until("frond-01's changes in the centre", |tab| shows(tab, &first, "unfurled 1")).await?;
        self.key("down")?;
        let second = file(2, false);
        self.until("the next file's changes after Down", |tab| shows(tab, &second, "unfurled 2")).await?;
        self.key("up")?;
        self.until("the file before after Up", |tab| shows(tab, &first, "unfurled 1")).await?;
        self.key("up")?;
        let staged = Peek { repository: root.clone(), path: "root.txt".into(), staged: true };
        self.until("the staged file above the unstaged ones", |tab| shows(tab, &staged, "spreading")).await?;
        self.action(Action::Repos(repos::Action::File(second.clone())))?;
        self.until("frond-02 shown again", |tab| shows(tab, &second, "unfurled 2")).await?;
        fs::write(root.join(frond(2)), "green\nunfurled 2\nand again\n")?;
        self.until("the open file's changes refreshed after an edit", |tab| shows(tab, &second, "and again")).await?;
        git(&root, &["add", "--", &frond(2)])?;
        let moved = file(2, true);
        self.until("the open file followed into the staged list", |tab| shows(tab, &moved, "and again")).await?;
        self.key("escape")?;
        self.until("Escape back to the repositories", closed).await?;
        let third = file(3, false);
        self.action(Action::Repos(repos::Action::File(third.clone())))?;
        self.until("frond-03 shown", |tab| shows(tab, &third, "unfurled 3")).await?;
        self.key("cmd-w")?;
        self.until("Command-W closes the file and keeps the Overview", closed).await?;
        self.action(Action::Repos(repos::Action::File(third.clone())))?;
        self.until("frond-03 shown again", |tab| shows(tab, &third, "unfurled 3")).await?;
        self.action(Action::Repos(repos::Action::Unfocus))?;
        self.until("leaving the repository closes its file", closed).await?;
        self.action(Action::Repos(repos::Action::Focus(root.clone())))?;
        let fourth = file(4, false);
        self.action(Action::Repos(repos::Action::File(fourth.clone())))?;
        self.until("frond-04 shown", |tab| shows(tab, &fourth, "unfurled 4")).await?;
        git(&root, &["checkout", "--", &frond(4)])?;
        self.until("a file with no changes left closes", closed).await?;
        let drawn = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.drawn())?;
        if drawn.window < 1170. || !drawn.sidebar {
            return Err(format!("The Overview is drawn at {drawn:?}").into());
        }
        self.action(Action::Repos(repos::Action::Resize(Edge::Panel, drawn.window - 450.)))?;
        self.until("the panel dragged wider", |tab| tab.ui.repos.drawn().panel == 450.).await?;
        self.action(Action::Repos(repos::Action::Resize(Edge::Sidebar, 240.)))?;
        self.until("the sidebar dragged wider", |tab| tab.ui.repos.drawn().side == 240.).await?;
        let kept = self.cx.update(|cx| crate::settings::memory(cx).and_then(|memory| memory.overview_sides))?;
        if kept != Some(Sides { sidebar: 240., panel: 450. }) {
            return Err(format!("The dragged widths were kept as {kept:?}").into());
        }
        self.action(Action::Repos(repos::Action::Resize(Edge::Panel, 0.)))?;
        self.until("the table keeps its least width", |tab| (tab.ui.repos.drawn().table - TABLE_MIN).abs() < 0.5).await?;
        self.cx.update(|cx| Memory::update(cx, |memory| memory.overview_sides = None))?;
        let usual = repos::table::layout(drawn.window, None);
        self.until("the usual widths back", move |tab| tab.ui.repos.drawn() == usual).await?;
        self.pass();
        Ok(())
    }
}

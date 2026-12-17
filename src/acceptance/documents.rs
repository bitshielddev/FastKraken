use super::{
    reader::{kept, lines, same},
    *,
};
use crate::{
    diff_select::{self, Column},
    reader::{Action as Read, Base, Choice, Scope, View, atlas::{Atlas, Edit, Remote}},
};
use gpui::{MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point};

const BOOK: &str = "docs/handbook.md";
const SCRIPTS: &str = "docs/scripts.md";
const HEBREW: &str = "הקו מחבר מקומות באותו גובה ואינו חוצה קו אחר";
const FOLDER: &str = "This link leads to a folder";
const PLACE: &str = "The file this link leads to is not in this revision";
const REFUSED: &str = "This link cannot be followed";
const WEB: &str = "This link leads to a web page";

fn handbook(said: &[(usize, &str)]) -> String {
    let mut text = concat!(
        "# Field handbook\n\n",
        "Walk the **ridge** before noon, and keep `MAP_STEP` at hand. The [legend](legend.md#water) says what each *symbol* means, ",
        "and the rest of this long paragraph is here so that it wraps onto several lines on the page.\n\n",
        "<script>document.title = \"never run\"</script>\n\n",
        "![A relief of the hills](https://img.example.invalid/relief.png)\n\n",
        "- Pack a *rope*\n  - and a `spare knife`\n\n",
        "| Place | Height |\n| --- | ---: |\n| Cairn | 412 m |\n| Spring | 388 m |\n\n",
        "```rust\nfn climb() {\n\tlet step = 10; // metres\n}\n```\n\n",
        "[Old notes](old.md), [lost notes](gone.md), [outside](../../outside.md), [service](https://maps.example.invalid/ridge?a=1), ",
        "[plain page](http://plain.example.invalid/), [the rule](../src/contours.rs)\n",
    )
    .to_owned();
    text += &format!("\n```\n{}```\n", gates());
    for section in 1..=60 {
        let words = said.iter().find(|(at, _)| *at == section).map_or("as it was surveyed", |(_, said)| said);
        text += &format!("\n## Section {section}\n\nLeg {section} of the walk is {words}. Keep to the path, watch the weather, and count every gate you pass on the way up.\n");
    }
    text
}

fn hebrew() -> String {
    format!("{0}, {0} MAP_STEP {0}. {0}; {0} 412 {0}, {0}.", HEBREW)
}

fn scripts() -> String {
    let cells = |cell: &dyn Fn(usize) -> String| (1..=14).map(|column| format!("| {} ", cell(column))).collect::<String>() + "|\n";
    let mut text = format!("# Scripts\n\n{}\n\n- {}\n\n", hebrew(), hebrew());
    text += "So they\u{2019}re \u{201c}level\u{201d}; (as drawn); and \u{201c}closed\u{201d}! ".repeat(12).trim_end();
    text += &format!("\n\n{}{}{}", cells(&|column| format!("Column {column}")), cells(&|_| "---".into()), cells(&|column| format!("TILE_SETTING_{column}")));
    text += "\n| Row | Note |\n| --- | --- |\n";
    text += &(1..=300).map(|row| format!("| r{row} | stone {row} |\n")).collect::<String>();
    text
}

fn notes() -> String {
    let legs: String = (1..=60).map(|leg| format!("Old leg {leg}.\n\n")).collect();
    format!("# Old notes\n\n{legs}## Last words\n\n{legs}")
}

fn gates() -> String {
    (1..=90).map(|gate| format!("gate {gate} is shut\n")).collect()
}

impl Replay<'_> {
    pub(super) fn view_read(&mut self) -> Result<Option<View>> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.view())?)
    }

    pub(super) fn guest(&mut self) -> Result<Option<PathBuf>> {
        Ok(self.tab.read_with(self.cx, |tab, _| tab.ui.reader.guest().cloned())?)
    }

    pub(super) fn unit(&mut self, text: &str) -> Result<usize> {
        let found = self.tab.read_with(self.cx, |tab, _| {
            (0..crate::reader::units(&tab.ui)).find(|&unit| crate::reader::code_at(&tab.ui, unit).is_some_and(|held| held.contains(text)))
        })?;
        found.ok_or_else(|| format!("No text in the preview holds {text:?}").into())
    }

    pub(super) fn point(&mut self, unit: usize, at: usize) -> Result<Point<Pixels>> {
        self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear())?;
        let point = self.tab.update(self.cx, |tab, window, _| crate::reader::point_of(&tab.ui, window, unit, at))?;
        point.ok_or_else(|| format!("Letter {at} of text {unit} is not laid out").into())
    }

    pub(super) fn press_prose(&mut self, at: Point<Pixels>, clicks: usize) -> Result<()> {
        let press = MouseDownEvent { button: MouseButton::Left, position: at, modifiers: gpui::Modifiers::default(), click_count: clicks, first_mouse: false };
        self.tab.update(self.cx, |tab, window, cx| crate::reader::press(tab, &press, window, cx))?;
        Ok(())
    }

    pub(super) fn drag(&mut self, to: Point<Pixels>) -> Result<()> {
        let moved = MouseMoveEvent { position: to, pressed_button: Some(MouseButton::Left), modifiers: gpui::Modifiers::default() };
        self.tab.update(self.cx, |tab, window, cx| diff_select::moved(tab, &moved, window, cx))?;
        Ok(())
    }

    pub(super) async fn copied_by(&mut self, what: &str, keys: &str) -> Result<String> {
        let saved = self.cx.update(|cx| cx.read_from_clipboard())?;
        self.cx.update(|cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string("nothing copied".into())))?;
        self.key(keys)?;
        self.seen(what).await?;
        let copied = self.cx.update(|cx| cx.read_from_clipboard().and_then(|item| item.text()))?;
        self.cx.update(|cx| cx.write_to_clipboard(saved.unwrap_or_else(|| gpui::ClipboardItem::new_string(String::new()))))?;
        copied.ok_or_else(|| format!("Nothing was copied for {what}").into())
    }

    async fn link_says(&mut self, link: &str, title: &str, offers: &[&str]) -> Result<()> {
        self.read_action(Read::Follow(link.into()))?;
        self.seen(link).await?;
        let notice = self.tab.read_with(self.cx, |tab, _| {
            let notice = tab.ui.notices.newest()?;
            Some((notice.title.clone(), notice.actions.iter().map(|(label, _)| label.to_string()).collect::<Vec<_>>()))
        })?;
        let (said, offered) = notice.ok_or_else(|| format!("Following {link} says nothing"))?;
        same(&format!("What following {link} says"), &said, &title.to_owned())?;
        same(&format!("What following {link} offers"), &offered, &offers.iter().map(|offer| (*offer).to_owned()).collect())?;
        same(&format!("The file after following {link}"), &(self.chosen_file()?, self.guest()?), &(Some(BOOK.to_owned()), None))
    }

    pub(super) async fn read_documents(&mut self, dir: &Path) -> Result<()> {
        self.start("RDR06");
        let atlas = self.atlas(dir, "documents", Remote::Plain).await?;
        let legend = "# Legend\n\nEvery symbol.\n\n## Water\n\nBlue is water. Back to the [handbook](handbook.md).\n";
        let first = [Edit::write(BOOK, handbook(&[])), Edit::write("docs/legend.md", legend), Edit::write("docs/old.md", notes())];
        let base = atlas.commit(70, &[&atlas.lines], &first, "Write the handbook")?;
        let edited = handbook(&[(5, "steeper than it looks"), (45, "closed in winter")]);
        let tip = atlas.commit(71, &[&base], &[Edit::write(BOOK, &edited), Edit::write(SCRIPTS, scripts()), Edit::remove("docs/old.md")], "Correct two legs")?;
        atlas.branch("docs/handbook", &tip)?;
        self.tip_listed("docs/handbook", &tip).await?;
        fs::write(atlas.root.join("docs/legend.md"), "# On disk only\n")?;
        let before = kept(&atlas)?;
        let (mark, pages) = (crate::activity::newest(), crate::handoff::opened().len());
        let net: Vec<u32> = lines(&atlas, &["diff", "--unified=0", &base, &tip, "--", BOOK])?
            .iter()
            .filter_map(|line| line.strip_prefix("@@ ")?.split('+').nth(1)?.split([',', ' ']).next()?.parse().ok())
            .collect();

        self.read_action(Read::Open(Scope::Branch { branch: "docs/handbook".into(), base: Base::Commit(base.clone()) }))?;
        self.landed("the handbook").await?;
        same("How a document opens", &(self.chosen_file()?, self.view_read()?), &(Some(BOOK.to_owned()), Some(View::Preview)))?;
        same("The first change in the preview", &(self.line_read()?, self.steps()?), &(net[0], (Some(0), net.len())))?;
        self.cross_from_the_preview(&net).await?;
        self.copy_from_the_preview(&atlas, &tip).await?;
        self.find_in_the_preview().await?;
        self.follow_links(&atlas, &tip, &base).await?;
        self.resize_the_preview().await?;
        self.read_other_scripts_and_tables(&tip).await?;
        self.nothing_sent_since(mark, pages + 1)?;
        same("The repository after reading a document", &kept(&atlas)?, &before)?;
        self.keep_the_passage(&atlas, &tip, &edited).await?;
        self.read_closed().await?;
        self.read_chapters(&atlas).await?;
        self.read_walkthroughs(dir).await?;
        self.pass();
        Ok(())
    }

    async fn cross_from_the_preview(&mut self, net: &[u32]) -> Result<()> {
        self.key("alt-down")?;
        self.landed("the second change in the preview").await?;
        same("The second change in the preview", &(self.line_read()?, self.steps()?), &(net[1], (Some(1), net.len())))?;
        let before = self.top()?;
        for (key, view) in [("v", View::Diff), ("v", View::Preview), ("p", View::File), ("v", View::Diff), ("v", View::File), ("p", View::Preview)] {
            self.key(key)?;
            self.landed("the same passage in another view").await?;
            same(&format!("The view after {key}"), &(self.view_read()?, self.line_read()?), &(Some(view), net[1]))?;
        }
        same("The place after every view", &self.top()?, &before)?;
        self.key("home")?;
        self.landed("the top of the preview").await?;
        for _ in 0..3 {
            self.key("pagedown")?;
            self.landed("a page further down").await?;
        }
        let (line, top) = (self.line_read()?, self.top()?);
        self.key("p")?;
        self.landed("the source of this passage").await?;
        if self.line_read()?.abs_diff(line) > 2 {
            return Err(format!("Line {line} of the preview became line {} of the source", self.line_read()?).into());
        }
        self.key("p")?;
        self.landed("the passage in the preview").await?;
        same("The preview after its source", &self.top()?, &top)?;
        self.key("end")?;
        self.landed("the end of the preview").await?;
        let last = self.unit("Leg 60")?;
        let seen = self.tab.read_with(self.cx, |tab, _| crate::reader::in_view(&tab.ui, last, 0))?;
        same("The last leg at the end of the page", &seen, &true)?;
        self.key("home")?;
        self.read_action(Read::Set(Choice::Body, false))?;
        self.landed("the top of the preview again").await
    }

    async fn copy_from_the_preview(&mut self, atlas: &Atlas, tip: &str) -> Result<()> {
        self.key("cmd-a")?;
        let said = self.tab.read_with(self.cx, |tab, _| tab.ui.notices.newest().map(|notice| notice.title.clone()))?;
        same("Select all before a block is chosen", &said, &Some("Click a paragraph, heading or cell first to select all of it".to_owned()))?;
        let paragraph = "Walk the ridge before noon, and keep MAP_STEP at hand. The legend says what each symbol means, and the rest of this long paragraph is here so that it wraps onto several lines on the page.";
        let blocks = [
            ("Field handbook", "handbook", "Field handbook"),
            (paragraph, "MAP_STEP", paragraph),
            ("Pack a rope", "rope", "Pack a rope"),
            ("and a spare knife", "knife", "and a spare knife"),
            ("Place", "Place", "Place"),
            ("412 m", "412", "412 m"),
            ("fn climb() {\n\tlet step = 10; // metres\n}", "step", "\tlet step = 10; // metres"),
            ("<script>document.title = \"never run\"</script>", "never", "<script>document.title = \"never run\"</script>"),
            ("A relief of the hills", "relief", "A relief of the hills"),
        ];
        for (text, word, whole) in blocks {
            let unit = self.unit(text)?;
            self.tab.update(self.cx, |tab, _, _| crate::reader::reveal(&mut tab.ui, unit, text.len() - 1..text.len()))?;
            self.landed("the block in view").await?;
            let shown = self.tab.read_with(self.cx, |tab, _| crate::reader::code_at(&tab.ui, unit).map(str::to_owned))?;
            same("The text of a block", &shown, &Some(text.to_owned()))?;
            let at = text.find(word).ok_or("The word is not in its block")?;
            let inside = self.point(unit, at + 1)?;
            self.press_prose(inside, 2)?;
            self.action(Action::Text(diff_select::Action::Release))?;
            same("A word chosen by two clicks", &self.copied_by("a word", "cmd-c").await?, &word.to_owned())?;
            let inside = self.point(unit, at + 1)?;
            self.press_prose(inside, 3)?;
            self.action(Action::Text(diff_select::Action::Release))?;
            same("What three clicks choose", &self.copied_by("a whole block", "cmd-c").await?, &whole.to_owned())?;
            self.key("cmd-a")?;
            same("What select all chooses", &self.copied_by("all of the block", "cmd-c").await?, &text.to_owned())?;
            let (from, to) = (self.point(unit, 1)?, self.point(unit, text.len() - 1)?);
            self.press_prose(from, 1)?;
            self.drag(to)?;
            self.action(Action::Text(diff_select::Action::Release))?;
            same("What dragging chooses", &self.copied_by("the part dragged over", "cmd-c").await?, &text[1..text.len() - 1].to_owned())?;
        }
        let (unit, other) = (self.unit("Walk the ridge")?, self.unit("Pack a rope")?);
        self.key("home")?;
        self.landed("the first blocks in view").await?;
        let (from, to) = (self.point(unit, 5)?, self.point(other, 3)?);
        self.press_prose(from, 1)?;
        self.drag(to)?;
        let column = self.tab.read_with(self.cx, |tab, _| diff_select::current(&tab.ui).map(|chosen| (chosen.column, chosen.head.row)))?;
        same("The block a selection stays in", &column, &Some((Column::Prose, unit)))?;
        self.action(Action::Text(diff_select::Action::Release))?;
        same("A selection dragged past its block", &self.copied_by("the rest of the block", "cmd-c").await?, &paragraph[5..].to_owned())?;
        self.drag_past_the_window().await?;
        self.key("escape")?;
        self.until("the selection cleared", |tab| diff_select::current(&tab.ui).is_none() && tab.ui.reader.open()).await?;

        let source = atlas.git(&["show", &format!("{tip}:{BOOK}")])?;
        same("The source of the document", &self.page_text()?, &source)?;
        self.read_action(Read::Follow("#section-30".into()))?;
        self.landed("a heading further down").await?;
        let start = source.find("## Section 30\n").ok_or("The fixture has no section 30")?;
        let end = source.find("\n## Section 31\n").ok_or("The fixture has no section 31")?;
        same("A section copied as it is written", &self.copied_by("a section", "shift-cmd-c").await?, &source[start..end].trim_end().to_owned())
    }

    async fn drag_past_the_window(&mut self) -> Result<()> {
        let text = gates();
        let unit = self.unit("gate 1 is shut")?;
        self.tab.update(self.cx, |tab, _, _| crate::reader::reveal(&mut tab.ui, unit, 0..4))?;
        self.landed("the gates in view").await?;
        let (from, top) = (self.point(unit, 5)?, self.top()?.0);
        self.press_prose(from, 1)?;
        self.drag(gpui::point(from.x, from.y + gpui::px(4_000.)))?;
        self.until("dragging below the page scrolling it down", |tab| {
            tab.ui.reader.top().0 > top + 400. && diff_select::current(&tab.ui).is_some_and(|chosen| chosen.head.at > 900)
        })
        .await?;
        self.action(Action::Text(diff_select::Action::Release))?;
        let chosen = self.tab.read_with(self.cx, |tab, _| diff_select::current(&tab.ui).map(|chosen| (chosen.anchor, chosen.head)))?;
        let (anchor, head) = chosen.ok_or("The selection was lost while the page scrolled")?;
        same("The block dragged through", &(anchor.row, anchor.at, head.row), &(unit, 5, unit))?;
        same("The gates dragged over", &self.copied_by("the gates dragged over", "cmd-c").await?, &text[5..head.at].to_owned())
    }

    async fn find_in_the_preview(&mut self) -> Result<()> {
        self.key("home")?;
        self.landed("the top before finding").await?;
        for (words, text) in [("388", "388 m"), ("// metres", "fn climb()"), ("leg 52 of", "Leg 52"), ("spare knife", "and a spare knife")] {
            let unit = self.unit(text)?;
            self.look_for(words).await?;
            same(&format!("Where {words:?} is found"), &self.found()?, &(Some("1 of 1".to_owned()), Some(unit), true))?;
        }
        self.look_for("count every gate").await?;
        same("The places found in the preview", &self.found()?.0.map(|said| said.ends_with(" of 60")), &Some(true))?;
        self.key("escape")?;
        self.until("only the find bar closed", |tab| crate::find::shown(&tab.ui).is_none() && tab.ui.reader.open()).await
    }

    async fn follow_links(&mut self, atlas: &Atlas, tip: &str, base: &str) -> Result<()> {
        self.key("home")?;
        self.landed("the top before following links").await?;
        self.link_says("old.md", "The file this link leads to is deleted here", &["Read it as it was"]).await?;
        self.link_says("gone.md", PLACE, &[]).await?;
        self.link_says("../docs", FOLDER, &[]).await?;
        self.link_says("pictures", PLACE, &[]).await?;
        self.link_says("../../outside.md", REFUSED, &[]).await?;
        self.link_says("file:///etc/hosts", REFUSED, &[]).await?;
        self.link_says("#nowhere", "This heading is not in this file", &[]).await?;
        self.link_says("http://plain.example.invalid/", WEB, &["Copy address"]).await?;
        let pages = crate::handoff::opened().len();
        self.link_says("https://maps.example.invalid/ridge?a=1", WEB, &["Open in browser", "Copy address"]).await?;
        same("The pages opened by following a link", &crate::handoff::opened().len(), &pages)?;
        self.take_notice(WEB, "Open in browser")?;
        self.seen("the page opened on request").await?;
        same("The page opened on request", &crate::handoff::opened().split_off(pages), &vec!["https://maps.example.invalid/ridge?a=1".to_owned()])?;

        self.key("pagedown")?;
        self.landed("a little further down").await?;
        self.key("n")?;
        self.landed("a link chosen with the keyboard").await?;
        let link = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.link())?;
        if link.is_none() {
            return Err("N chose no link".into());
        }
        self.key("escape")?;
        self.until("the link let go", |tab| tab.ui.reader.link().is_none() && tab.ui.reader.open()).await?;
        self.key("home")?;
        self.landed("the top before choosing a link").await?;
        self.key("left")?;
        self.key("n")?;
        let link = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.link())?;
        same("The first link", &link, &Some("legend.md#water".into()))?;
        let before = self.top()?;
        self.key("enter")?;
        self.until("the legend", |tab| tab.ui.reader.settled() && tab.ui.reader.guest().is_some_and(|path| path == Path::new("docs/legend.md"))).await?;
        self.landed("the legend laid out").await?;
        same("The legend at the revision being read", &self.page_text()?, &atlas.git(&["show", &format!("{tip}:docs/legend.md")])?)?;
        same("The chapter the legend was opened from", &(self.chosen_file()?, self.view_read()?), &(Some(BOOK.to_owned()), Some(View::Preview)))?;
        self.key("v")?;
        self.landed("the diff of a file left alone").await?;
        let said = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.blank())?;
        same("The diff of a file left alone", &said, &Some("These changes leave this file as it was.".to_owned()))?;
        self.key("escape")?;
        self.until("the handbook again", |tab| tab.ui.reader.settled() && tab.ui.reader.guest().is_none()).await?;
        self.landed("the handbook as it was").await?;
        same("The place after a link and back", &(self.view_read()?, self.top()?), &(Some(View::Preview), before))?;

        self.read_action(Read::Follow("legend.md".into()))?;
        self.landed("the legend once more").await?;
        same("The file opened beside the changes", &self.guest()?, &Some(PathBuf::from("docs/legend.md")))?;
        self.read_action(Read::Follow("handbook.md#section-40".into()))?;
        self.landed("a section of a changed file").await?;
        let section = self.unit("Section 40")?;
        let seen = self.tab.read_with(self.cx, |tab, _| crate::reader::in_view(&tab.ui, section, 0))?;
        same("The changed file a link leads to", &(self.chosen_file()?, self.guest()?, self.view_read()?, seen), &(Some(BOOK.to_owned()), None, Some(View::Preview), true))?;
        same("The text of the changed file", &self.page_text()?, &atlas.git(&["show", &format!("{tip}:{BOOK}")])?)?;

        self.read_action(Read::Follow("../src/contours.rs".into()))?;
        self.landed("the code a link leads to").await?;
        same("The code a link leads to", &self.page_text()?, &atlas.git(&["show", &format!("{tip}:src/contours.rs")])?)?;
        self.read_action(Read::Return)?;
        self.landed("the handbook after the code").await?;
        self.read_action(Read::Follow("#section-30".into()))?;
        self.landed("a section to come back to").await?;
        let section = self.unit("Section 30")?;
        let before = self.point(section, 0)?.y;
        self.read_action(Read::Follow("../src/contours.rs".into()))?;
        self.landed("the code from that section").await?;
        self.read_action(Read::Commit(tip.to_owned()))?;
        self.landed("a commit chosen while a linked file is open").await?;
        self.read_action(Read::Together)?;
        self.landed("all changes after that commit").await?;
        same("What is read after a linked file and a commit", &(self.view_read()?, self.guest()?), &(Some(View::Preview), None))?;
        let after = self.point(section, 0)?.y;
        if f32::from(after - before).abs() > 1. {
            return Err(format!("The section moved from {before} to {after} down the window after a linked file and a commit").into());
        }
        self.read_action(Read::Follow("old.md".into()))?;
        self.take_notice("The file this link leads to is deleted here", "Read it as it was")?;
        self.landed("the deleted notes").await?;
        same("The deleted notes", &(self.view_read()?, self.page_text()?), &(Some(View::Preview), atlas.git(&["show", &format!("{base}:docs/old.md")])?))?;
        let held = |line: usize| notes().lines().nth(line - 1).unwrap_or_default().to_owned();
        for (link, text) in [("#L41", held(41)), ("#last-words", "Last words".to_owned())] {
            self.read_action(Read::Follow(link.into()))?;
            self.landed("a place in the deleted notes").await?;
            let unit = self.unit(&text)?;
            let seen = self.tab.read_with(self.cx, |tab, _| crate::reader::in_view(&tab.ui, unit, 0))?;
            same(&format!("Whether {link} shows {text:?}"), &seen, &true)?;
        }
        self.read_action(Read::Follow("#last-words".into()))?;
        self.key("p")?;
        self.landed("the source of the deleted notes").await?;
        let row = notes().lines().position(|line| line == "## Last words").ok_or("The notes have no last words")?;
        let seen = self.tab.read_with(self.cx, |tab, _| crate::reader::in_view(&tab.ui, row, 0))?;
        same("The heading in the source of the deleted notes", &(self.view_read()?, seen), &(Some(View::File), true))?;
        self.read_action(Read::File(SCRIPTS.into()))?;
        self.landed("another document opened from the source").await?;
        same("The view of the next document after Source", &(self.chosen_file()?, self.view_read()?), &(Some(SCRIPTS.to_owned()), Some(View::File)))?;
        self.key("p")?;
        self.read_action(Read::File(BOOK.into()))?;
        self.landed("the handbook chosen again").await?;
        same("The view of the next document after Preview", &self.view_read()?, &Some(View::Preview))
    }

    fn overrun(&mut self) -> Result<Option<String>> {
        self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear())?;
        Ok(self.tab.update(self.cx, |tab, window, _| crate::reader::overrun(&tab.ui, window))?)
    }

    async fn read_other_scripts_and_tables(&mut self, tip: &str) -> Result<()> {
        self.read_action(Read::File(SCRIPTS.into()))?;
        self.landed("the page of other scripts").await?;
        self.key("home")?;
        self.landed("the top of the page of other scripts").await?;
        same("A line wider than its column", &self.overrun()?, &None)?;
        let text = hebrew();
        let unit = self.unit(HEBREW)?;
        let letter = |nth: usize| text.char_indices().nth(nth).map_or(text.len(), |(at, _)| at);
        for (from, to) in [(letter(3), letter(130)), (0, text.len()), (letter(130), letter(137)), (letter(48), letter(100))] {
            let (start, end) = (self.point(unit, from)?, self.point(unit, to)?);
            self.press_prose(start, 1)?;
            self.drag(end)?;
            self.action(Action::Text(diff_select::Action::Release))?;
            same("Hebrew text dragged over", &self.copied_by("the Hebrew text dragged over", "cmd-c").await?, &text[from..to].to_owned())?;
        }

        let (unit, width) = (self.unit("TILE_SETTING_14")?, 1180.);
        self.tab.update(self.cx, |tab, _, _| crate::reader::reveal(&mut tab.ui, unit, 0..4))?;
        self.landed("the last column of a wide table").await?;
        let at = self.point(unit, 6)?;
        if !(0. ..width).contains(&f32::from(at.x)) {
            return Err(format!("The last column of a wide table is drawn at {}", at.x).into());
        }
        self.press_prose(at, 2)?;
        self.action(Action::Text(diff_select::Action::Release))?;
        same("A name in the last column", &self.copied_by("a name in the last column", "cmd-c").await?, &"TILE_SETTING_14".to_owned())?;
        let last = self.point(unit, 0)?.x;
        self.key("shift-left")?;
        self.landed("the wide table slid left").await?;
        let slid = self.point(unit, 0)?.x;
        if f32::from(slid - last) < 100. {
            return Err(format!("Shift Left moved the last column from {last} to {slid}").into());
        }
        self.key("shift-right")?;
        self.key("shift-right")?;
        self.landed("the wide table slid right").await?;
        same("The last column after Shift Right", &self.point(unit, 0)?.x, &last)?;

        self.read_action(Read::Follow("#L250".into()))?;
        self.landed("a row of a long table").await?;
        let before = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.spot())?.ok_or("No row is being read")?;
        self.read_action(Read::Commit(tip.to_owned()))?;
        self.landed("a commit chosen while a table is read").await?;
        self.read_action(Read::Together)?;
        self.landed("the table after that commit").await?;
        let after = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.spot())?.ok_or("The row was lost")?;
        same("The row read after a commit", &after.0, &before.0)?;
        if (after.1 - before.1).abs() > 1. {
            return Err(format!("The row moved from {} to {} down the window", before.1, after.1).into());
        }
        self.read_action(Read::File(BOOK.into()))?;
        self.landed("the handbook after the tables").await
    }

    async fn resize_the_preview(&mut self) -> Result<()> {
        self.read_action(Read::Follow("#section-20".into()))?;
        self.landed("a section to hold on to").await?;
        let line = self.line_read()?;
        for step in [Read::Size(1), Read::Size(1), Read::Size(-2), Read::ToggleFocus, Read::ToggleFocus] {
            let said = format!("{step:?}");
            self.read_action(step)?;
            self.landed("the same section").await?;
            if self.line_read()?.abs_diff(line) > 4 {
                return Err(format!("{said} moved the passage from line {line} to {}", self.line_read()?).into());
            }
        }
        for (width, height) in [(620., 560.), (1180., 760.)] {
            self.cx.update_window(self.tab.into(), |_, window, _| window.resize(gpui::size(gpui::px(width), gpui::px(height))))?;
            self.landed("the same section in another window").await?;
            if self.line_read()?.abs_diff(line) > 4 {
                return Err(format!("A window of {width} moved the passage from line {line} to {}", self.line_read()?).into());
            }
        }
        Ok(())
    }

    async fn keep_the_passage(&mut self, atlas: &Atlas, tip: &str, edited: &str) -> Result<()> {
        self.read_action(Read::Follow("#section-45".into()))?;
        self.landed("the passage to keep").await?;
        let before = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.spot())?.ok_or("No passage is being read")?;
        let longer = edited.replacen("\n## Section 1\n", "\nOne more paragraph.\n\nAnd another.\n\n## Section 1\n", 1);
        let next = atlas.commit(72, &[tip], &[Edit::write(BOOK, &longer)], "Say more at the start")?;
        atlas.branch("docs/handbook", &next)?;
        self.tip_listed("docs/handbook", &next).await?;
        let wanted = next.clone();
        self.until("the longer handbook", move |tab| {
            tab.ui.reader.settled() && tab.ui.reader.resolved().is_some_and(|found| found.commits.last() == Some(&wanted))
        })
        .await?;
        self.landed("the longer handbook").await?;
        same("The handbook once the branch moved", &self.page_text()?, &longer)?;
        let after = self.tab.read_with(self.cx, |tab, _| tab.ui.reader.spot())?.ok_or("The passage was lost")?;
        let words = |text: &str, line: u32| text.lines().nth(line as usize - 1).map(str::to_owned);
        same("The passage once the branch moved", &words(&longer, after.0.line), &words(edited, before.0.line))?;
        if (after.1 - before.1).abs() > 1. {
            return Err(format!("The passage moved from {} to {} pixels down the window", before.1, after.1).into());
        }
        Ok(())
    }
}

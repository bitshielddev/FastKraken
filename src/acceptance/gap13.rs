use super::*;
use crate::{
    accessibility::Display,
    appearance::{self, Choice, Contrast},
    commands::{self, Availability, Target},
    photos, prompt,
    preferences::{self, Section},
    theme::{self, Shade},
    view::Column,
    zoom,
};
use gpui::{MenuItem, WindowAppearance};

fn in_use() -> (Shade, bool) {
    let shade = theme::shade();
    let palette = theme::palette();
    let matches = match shade {
        Shade::Light => std::ptr::eq(palette, &theme::LIGHT),
        Shade::Dark => std::ptr::eq(palette, &theme::DARK),
        Shade::LightContrast => std::ptr::eq(palette, &theme::LIGHT_CONTRAST),
        Shade::DarkContrast => std::ptr::eq(palette, &theme::DARK_CONTRAST),
    };
    (shade, matches)
}

fn saved_appearance(state: &Path) -> Result<serde_json::Value> {
    let written: serde_json::Value = serde_json::from_slice(&fs::read(state.join("settings.json"))?)?;
    Ok(written["appearance"].clone())
}

fn saved(state: &Path, file: &str, path: &[&str]) -> Result<serde_json::Value> {
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(state.join(file))?)?;
    for key in path {
        value = value[*key].clone();
    }
    Ok(value)
}

fn near(a: f32, b: f32) -> bool {
    (a - b).abs() < 0.01
}

fn view_menu(menus: &[gpui::Menu]) -> Vec<String> {
    let Some(view) = menus.iter().find(|menu| menu.name.as_ref() == "View") else { return Vec::new() };
    view.items
        .iter()
        .map(|item| match item {
            MenuItem::Separator => "-".to_owned(),
            MenuItem::Submenu(menu) => format!("{} >", menu.name),
            MenuItem::SystemMenu(_) => "system".to_owned(),
            MenuItem::Action { name, .. } => name.to_string(),
        })
        .collect()
}

impl Replay<'_> {
    fn expect_shade(&self, shade: Shade, when: &str) -> Result<()> {
        let (now, matches) = in_use();
        if now != shade || !matches {
            return Err(format!("{when}: the palette in use is {now:?} (its table matches: {matches})").into());
        }
        Ok(())
    }

    fn choice(&mut self) -> Result<Choice> {
        Ok(self.cx.update(|cx| settings::settings(cx).appearance)?)
    }

    fn system_turns(&mut self, appearance: WindowAppearance) -> Result<()> {
        self.cx.update(|cx| appearance::system_changed(appearance, cx))?;
        self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear())?;
        Ok(())
    }

    fn display_turns(&mut self, display: Display) -> Result<()> {
        self.cx.update(|cx| appearance::display_changed(display, cx))?;
        self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear())?;
        Ok(())
    }

    fn zoomed(&mut self) -> Result<u16> {
        Ok(self.cx.update(|cx| zoom::chosen(&settings::settings(cx)))?)
    }

    fn drawn(&mut self) -> Result<(f32, f32, (f32, f32))> {
        let (rem, viewport) = self.cx.update_window(self.tab.into(), |_, window, cx| {
            window.draw(cx).clear();
            (f32::from(window.rem_size()), window.viewport_size())
        })?;
        let row = self.tab.read_with(self.cx, |tab, _| {
            let items = crate::paging::items(&tab.ui);
            let list = tab.ui.history_scroll.0.borrow();
            list.last_item_size.filter(|_| items > 0).map(|size| f32::from(size.contents.height) / items as f32)
        })?;
        let row = row.ok_or("The history list was not laid out")?;
        Ok((row, rem, (f32::from(viewport.width), f32::from(viewport.height))))
    }

    async fn expect_zoom(&mut self, percent: u16, when: &str) -> Result<(f32, f32, (f32, f32))> {
        self.until(when, |_| theme::zoom() == percent as f32 / 100.).await?;
        if self.zoomed()? != percent {
            return Err(format!("{when}: the saved zoom is {}%, not {percent}%", self.zoomed()?).into());
        }
        let (row, rem, viewport) = self.drawn()?;
        let factor = percent as f32 / 100.;
        if row != (theme::ROW * factor).round() || !near(rem, 16. * factor) {
            return Err(format!("{when}: rows are {row} high and the rem is {rem} at {percent}%").into());
        }
        Ok((row, rem, viewport))
    }

    fn laid_out(&mut self, factor: f32) -> Result<(f32, f32, f32, f32)> {
        Ok(self.tab.update(self.cx, |tab, window, _| {
            let viewport = f32::from(window.viewport_size().width) / factor;
            let (sidebar, centre, _) = tab.ui.columns_drawn(viewport);
            let changes = crate::columns::drawn(&tab.ui, centre).changes;
            (tab.ui.column_widths().0, tab.ui.graph_columns.layout.changes, sidebar, changes)
        })?)
    }

    pub(super) async fn gap13(&mut self, dir: &Path) -> Result<()> {
        self.start("GAP1301");
        let state = storage::override_directory().ok_or("No state folder for the replay")?;
        let root = init(dir, "Lantern")?;
        record(&root, "trail.txt", TRAIL, "Light the lantern trail")?;
        let head = oid(&root, "HEAD")?;
        self.open(&root)?;
        self.until("Lantern open", |tab| tab.ui.repo == "Lantern" && tab.ui.history.len() == 1).await?;
        if self.choice()? != Choice::Dark {
            return Err(format!("A new state folder starts on {:?}", self.choice()?).into());
        }
        self.expect_shade(Shade::Dark, "Before any choice")?;

        self.key("cmd-,")?;
        self.key("down")?;
        let at = self.tab.read_with(self.cx, |tab, _| (tab.ui.preferences.open(), tab.ui.preferences.section()))?;
        if at != (true, Section::Appearance) || preferences::sections(true, false)[1] != Section::Appearance {
            return Err(format!("Down from General went to {at:?}").into());
        }
        self.action(Action::Appearance(appearance::Action::Choose(Choice::Light)))?;
        self.until("the light palette drawn in Preferences", |tab| {
            tab.ui.preferences.open() && theme::shade() == Shade::Light
        })
        .await?;
        self.expect_shade(Shade::Light, "After choosing Light")?;
        if self.choice()? != Choice::Light {
            return Err(format!("Choosing Light saved {:?}", self.choice()?).into());
        }
        let offered = self.tab.read_with(self.cx, |tab, cx| {
            ["app.appearance-system", "app.appearance-light", "app.appearance-dark"].map(|id| {
                commands::find(id).map(|command| (command.when)(&tab.ui, &Target::Repo, cx))
            })
        })?;
        if !matches!(
            offered,
            [Some(Availability::Enabled), Some(Availability::Disabled(_)), Some(Availability::Enabled)]
        ) {
            return Err(format!("With Light chosen the palette offers {offered:?}").into());
        }
        self.key("escape")?;
        self.action(Action::Run("app.appearance-dark"))?;
        self.until("the dark palette back from the command", |tab| !tab.ui.preferences.open()).await?;
        self.expect_shade(Shade::Dark, "After Use the dark appearance")?;
        self.action(Action::Run("app.appearance-light"))?;
        self.until("the light palette from the command", |_| theme::shade() == Shade::Light).await?;
        self.cx.update(|cx| settings::flush(cx))?;
        if saved_appearance(&state)? != "light" {
            return Err(format!("settings.json holds the appearance {}", saved_appearance(&state)?).into());
        }

        theme::use_shade(Shade::Dark);
        self.relaunch().await?;
        self.until("Lantern reopened after the relaunch", |tab| tab.ui.repo == "Lantern" && tab.ui.history.len() == 1)
            .await?;
        self.expect_shade(Shade::Light, "After the relaunch")?;
        if self.choice()? != Choice::Light {
            return Err(format!("After the relaunch the choice is {:?}", self.choice()?).into());
        }
        git_is(&root, &["rev-parse", "HEAD"], &format!("{head}\n"))?;
        git_is(&root, &["status", "--porcelain=v1"], "")?;
        self.pass();

        self.start("GAP1302");
        self.system_turns(WindowAppearance::Dark)?;
        self.expect_shade(Shade::Light, "Light chosen while the system turns dark")?;
        self.key("cmd-,")?;
        self.action(Action::Preferences(preferences::Action::Show(Section::Appearance)))?;
        self.action(Action::Appearance(appearance::Action::Choose(Choice::System)))?;
        self.until("System chosen in Preferences", |tab| tab.ui.preferences.section() == Section::Appearance).await?;
        self.expect_shade(Shade::Dark, "System chosen while the system is dark")?;
        let help = self.cx.update(|cx| appearance::help(settings::settings(cx).appearance, appearance::system(cx)))?;
        if !help.ends_with("which is dark now.") {
            return Err(format!("The Appearance help reads {help:?}").into());
        }
        self.system_turns(WindowAppearance::Light)?;
        self.expect_shade(Shade::Light, "The system turned light")?;
        self.system_turns(WindowAppearance::VibrantDark)?;
        self.expect_shade(Shade::Dark, "The system turned to its vibrant dark")?;
        self.system_turns(WindowAppearance::VibrantLight)?;
        self.expect_shade(Shade::Light, "The system turned to its vibrant light")?;

        self.action(Action::Appearance(appearance::Action::Choose(Choice::Dark)))?;
        self.expect_shade(Shade::Dark, "Dark chosen while the system is light")?;
        self.system_turns(WindowAppearance::Light)?;
        self.expect_shade(Shade::Dark, "Dark chosen and the system turned light again")?;
        self.action(Action::Appearance(appearance::Action::Choose(Choice::System)))?;
        self.expect_shade(Shade::Light, "System chosen again while the system is light")?;
        let contrast_on = Display { contrast: true, reduce_motion: false };
        self.display_turns(contrast_on)?;
        self.expect_shade(Shade::LightContrast, "The system turned on Increase contrast")?;
        let help = self.cx.update(|cx| appearance::contrast_help(settings::settings(cx).contrast, appearance::system_display(cx)))?;
        if !help.contains("which is on now.") {
            return Err(format!("The Contrast help reads {help:?}").into());
        }
        self.action(Action::Appearance(appearance::Action::Contrast(Contrast::Standard)))?;
        self.expect_shade(Shade::Light, "Standard contrast chosen while the system increases it")?;
        self.display_turns(Display::default())?;
        self.action(Action::Appearance(appearance::Action::Contrast(Contrast::Increased)))?;
        self.expect_shade(Shade::LightContrast, "Increased contrast chosen while the system does not")?;
        self.action(Action::Appearance(appearance::Action::Contrast(Contrast::System)))?;
        self.expect_shade(Shade::Light, "System contrast chosen while Increase contrast is off")?;
        self.display_turns(Display { contrast: false, reduce_motion: true })?;
        if !theme::still() || theme::shade() != Shade::Light {
            return Err(format!("With Reduce motion on, still is {} and the shade {:?}", theme::still(), theme::shade()).into());
        }
        self.display_turns(Display::default())?;
        if theme::still() {
            return Err("Reduce motion was turned off but the app still holds still".into());
        }
        self.key("escape")?;
        self.until("Preferences closed", |tab| !tab.ui.preferences.open()).await?;
        self.cx.update(|cx| settings::flush(cx))?;
        if saved_appearance(&state)? != "system" {
            return Err(format!("settings.json holds the appearance {}", saved_appearance(&state)?).into());
        }
        if saved(&state, "settings.json", &["contrast"])? != "system" {
            return Err(format!("settings.json holds the contrast {}", saved(&state, "settings.json", &["contrast"])?).into());
        }
        git_is(&root, &["rev-parse", "HEAD"], &format!("{head}\n"))?;
        git_is(&root, &["status", "--porcelain=v1"], "")?;
        self.pass();
        self.zoom_scenarios(dir, &state).await
    }

    async fn zoom_scenarios(&mut self, dir: &Path, state: &Path) -> Result<()> {
        self.start("GAP1303");
        let root = init(dir, "Lens")?;
        record(&root, "trail.txt", TRAIL, "Grind the lens")?;
        record(&root, "focus.txt", "near\n", "Set the focus")?;
        record(&root, "glass.txt", "clear\n", "Polish the glass")?;
        let head = oid(&root, "HEAD")?;
        self.open(&root)?;
        self.until("Lens open with its three commits", |tab| tab.ui.repo == "Lens" && tab.ui.history.len() == 3).await?;
        let (actual_row, actual_rem, _) = self.expect_zoom(100, "Lens at actual size").await?;
        if actual_row != theme::ROW || actual_rem != 16. {
            return Err(format!("At actual size rows are {actual_row} high and the rem is {actual_rem}").into());
        }
        let menu = self.tab.read_with(self.cx, |tab, cx| view_menu(&view::menu_bar(&tab.ui, &[], false, cx)))?;
        let at = menu.iter().position(|name| name == "Zoom In");
        let wanted = ["-", "Zoom In", "Zoom Out", "Actual Size"];
        if at.is_none_or(|at| at == 0 || menu[at - 1..].iter().take(4).ne(wanted.iter())) {
            return Err(format!("The View menu reads {menu:?}").into());
        }
        let actual = self.tab.read_with(self.cx, |tab, cx| {
            commands::find("view.actual-size").map(|command| (command.when)(&tab.ui, &Target::Repo, cx))
        })?;
        if actual != Some(Availability::Disabled("FastKraken is already at its actual size.".into())) {
            return Err(format!("At actual size, Actual Size is {actual:?}").into());
        }

        self.key("cmd-=")?;
        self.expect_zoom(110, "One Cmd-=").await?;
        for _ in 0..4 {
            self.key("cmd-=")?;
        }
        let (row, _, _) = self.expect_zoom(150, "Five Cmd-=").await?;
        if row != 42. || zoom::min_window() != (1290., 780.) {
            return Err(format!("At 150% rows are {row} high and the smallest window is {:?}", zoom::min_window()).into());
        }
        let screen = self.cx.update_window(self.tab.into(), |_, window, cx| {
            window.display(cx).map(|display| display.bounds().size).map(|size| (f32::from(size.width), f32::from(size.height)))
        })?;
        let (least_w, least_h) = screen.map_or((1290., 780.), |(w, h)| (w.min(1290.), h.min(780.)));
        let started = Instant::now();
        loop {
            let (_, _, viewport) = self.drawn()?;
            if viewport.0 + 0.5 >= least_w && viewport.1 + 0.5 >= least_h {
                break;
            }
            if started.elapsed() > Duration::from_secs(5) {
                return Err(format!("At 150% the window is {viewport:?}, smaller than {least_w} by {least_h}").into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
        self.key("cmd-=")?;
        self.until("the largest size said", |tab| tab.ui.notice_text().contains("largest size, 150%")).await?;
        self.expect_zoom(150, "Cmd-= at 150%").await?;
        self.cx.update(|cx| settings::flush(cx))?;
        if saved(state, "settings.json", &["zoom"])? != 150 {
            return Err(format!("settings.json holds the zoom {}", saved(state, "settings.json", &["zoom"])?).into());
        }

        self.key("cmd-0")?;
        let (row, rem, _) = self.expect_zoom(100, "Cmd-0").await?;
        if row.to_bits() != actual_row.to_bits() || rem.to_bits() != actual_rem.to_bits() {
            return Err(format!("Back at actual size rows are {row} high and the rem is {rem}").into());
        }
        for _ in 0..3 {
            self.key("cmd--")?;
        }
        let (row, _, _) = self.expect_zoom(80, "Three Cmd--").await?;
        if row != 22. {
            return Err(format!("At 80% rows are {row} high").into());
        }
        self.key("cmd--")?;
        self.until("the smallest size said", |tab| tab.ui.notice_text().contains("smallest size, 80%")).await?;
        self.expect_zoom(80, "Cmd-- at 80%").await?;

        self.key("cmd-,")?;
        self.action(Action::Preferences(preferences::Action::Show(Section::Appearance)))?;
        self.action(Action::Zoom(zoom::Action::Set(120)))?;
        self.until("120% chosen in Preferences > Appearance", |tab| {
            tab.ui.preferences.section() == Section::Appearance && theme::zoom() == 1.2
        })
        .await?;
        self.key("escape")?;
        self.until("Preferences closed", |tab| !tab.ui.preferences.open()).await?;
        self.expect_zoom(120, "120% chosen in Preferences").await?;

        theme::use_zoom(100);
        self.relaunch().await?;
        self.until("Lens reopened after the relaunch", |tab| tab.ui.repo == "Lens" && tab.ui.history.len() == 3).await?;
        self.expect_zoom(120, "After the relaunch").await?;
        self.action(Action::Run("view.actual-size"))?;
        let (row, rem, _) = self.expect_zoom(100, "Actual Size from the palette").await?;
        if row.to_bits() != actual_row.to_bits() || rem.to_bits() != actual_rem.to_bits() {
            return Err(format!("After Actual Size rows are {row} high and the rem is {rem}").into());
        }
        self.cx.update(|cx| settings::flush(cx))?;
        if !saved(state, "settings.json", &["zoom"])?.is_null() {
            return Err(format!("settings.json still holds the zoom {}", saved(state, "settings.json", &["zoom"])?).into());
        }
        git_is(&root, &["rev-parse", "HEAD"], &format!("{head}\n"))?;
        git_is(&root, &["status", "--porcelain=v1"], "")?;
        self.pass();

        self.start("GAP1304");
        self.action(Action::Zoom(zoom::Action::Set(150)))?;
        self.expect_zoom(150, "Lens at 150%").await?;
        if self.tab.read_with(self.cx, |tab, _| !tab.ui.panel_hidden)? {
            self.action(Action::TogglePanel)?;
        }
        self.until("the details panel hidden", |tab| tab.ui.panel_hidden).await?;
        self.tab.update(self.cx, |tab, window, cx| {
            view::resize_column(tab, Column::Sidebar, gpui::px(273.75), window, cx)
        })?;
        let header = self.tab.update(self.cx, |tab, window, _| {
            let viewport = f32::from(window.viewport_size().width) / 1.5;
            gpui::px(tab.ui.columns_drawn(viewport).1 * 1.5)
        })?;
        self.tab.update(self.cx, |tab, _, cx| {
            crate::columns::drag(tab, crate::columns::Column::Changes, header - gpui::px(420.), header, cx)
        })?;
        let (sidebar, changes, _, _) = self.laid_out(1.5)?;
        if !near(sidebar, 180.) || !near(changes, 196.) {
            return Err(format!("Dragging at 150% stored the sidebar at {sidebar} and Changes at {changes}").into());
        }
        let stored = (sidebar, changes);
        for (percent, action) in [(100, zoom::Action::Actual), (80, zoom::Action::Set(80)), (150, zoom::Action::Set(150))] {
            self.action(Action::Zoom(action))?;
            self.expect_zoom(percent, "Zoom changed after the drags").await?;
            let (sidebar, changes, drawn_sidebar, drawn_changes) = self.laid_out(percent as f32 / 100.)?;
            if (sidebar, changes) != stored || !near(drawn_sidebar, 180.) || !near(drawn_changes, 196.) {
                return Err(format!(
                    "At {percent}% the sidebar is stored {sidebar} and drawn {drawn_sidebar}, Changes stored {changes} and drawn {drawn_changes}"
                )
                .into());
            }
        }
        self.cx.update(|cx| settings::flush(cx))?;
        let on_disk = (saved(state, "state.json", &["columns", "sidebar"])?, saved(state, "settings.json", &["graph_columns", "changes"])?);
        if on_disk.0.as_f64().is_none_or(|width| (width - 180.).abs() > 0.01)
            || on_disk.1.as_f64().is_none_or(|width| (width - 196.).abs() > 0.01)
        {
            return Err(format!("state.json and settings.json hold the sidebar {} and Changes {}", on_disk.0, on_disk.1).into());
        }
        self.action(Action::TogglePanel)?;
        self.action(Action::Zoom(zoom::Action::Actual))?;
        self.expect_zoom(100, "Back at actual size").await?;
        git_is(&root, &["rev-parse", "HEAD"], &format!("{head}\n"))?;
        git_is(&root, &["status", "--porcelain=v1"], "")?;
        self.pass();
        self.absolute_dates(dir, state).await?;
        self.photos_wait_for_their_choice(dir, state).await?;
        self.crash_report(dir, state).await
    }

    fn row_dates(&mut self) -> Result<Vec<(String, String, String)>> {
        Ok(self.tab.read_with(self.cx, |tab, cx| {
            let dates = settings::settings(cx).dates;
            let now = view::now();
            tab.ui
                .history
                .iter()
                .map(|row| (row.oid.clone(), crate::dates::in_graph(row.time, &row.date, now, dates), view::when(row.time, &row.date, now)))
                .collect()
        })?)
    }

    async fn absolute_dates(&mut self, dir: &Path, state: &Path) -> Result<()> {
        self.start("GAP1305");
        let root = init(dir, "Almanac")?;
        fs::write(root.join("equinox.txt"), "spring\n")?;
        git(&root, &["add", "--", "equinox.txt"])?;
        git(&root, &["commit", "-qm", "Mark the equinox", "--date", "2025-03-14T09:26:53"])?;
        let equinox = oid(&root, "HEAD")?;
        record(&root, "solstice.txt", "summer\n", "Mark the solstice")?;
        let head = oid(&root, "HEAD")?;
        self.open(&root)?;
        self.until("Almanac open with its two commits", |tab| tab.ui.repo == "Almanac" && tab.ui.history.len() == 2).await?;
        let relative = self.row_dates()?;
        let expected_relative = [(head.clone(), "now".to_owned()), (equinox.clone(), "14 Mar 2025".to_owned())];
        if relative.iter().map(|(oid, shown, _)| (oid.clone(), shown.clone())).ne(expected_relative.iter().cloned())
            && !relative[0].1.ends_with("min ago")
        {
            return Err(format!("Before any choice the rows show {relative:?}").into());
        }
        let standard = self.tab.read_with(self.cx, |tab, _| tab.ui.graph_columns.layout.date)?;

        self.key("cmd-,")?;
        self.action(Action::Preferences(preferences::Action::Show(Section::Appearance)))?;
        self.action(Action::Appearance(appearance::Action::Dates(appearance::Dates::Absolute)))?;
        self.until("absolute dates chosen", |tab| tab.ui.preferences.section() == Section::Appearance).await?;
        self.key("escape")?;
        self.until("Preferences closed", |tab| !tab.ui.preferences.open()).await?;
        let absolute = self.row_dates()?;
        let parts = git(&root, &["log", "-1", "--format=%ad", "--date=format-local:%d %M %Y %H", &equinox])?;
        let parts: Vec<&str> = parts.split_whitespace().collect();
        let [day, minute, year, hour] = parts[..] else { return Err(format!("git gave the date parts {parts:?}").into()) };
        let shown = absolute.iter().find(|(oid, _, _)| *oid == equinox).map(|(_, shown, _)| shown.clone()).unwrap_or_default();
        let hour_shown = shown.contains(hour) || shown.contains(hour.trim_start_matches('0')) || shown.contains(&((hour.parse::<u32>()? + 11) % 12 + 1).to_string());
        if shown != crate::dates::short(self.tab.read_with(self.cx, |tab, _| tab.ui.history[1].time)?)
            || shown.contains("ago")
            || shown.contains("Mar 2025")
            || !shown.contains(day.trim_start_matches('0'))
            || !shown.contains(minute)
            || !(shown.contains(year) || shown.contains(&year[2..]))
            || !hour_shown
        {
            return Err(format!("With absolute dates the equinox row shows {shown:?}; git dates it {parts:?}").into());
        }
        if absolute.iter().any(|(_, shown, relative)| shown == relative) {
            return Err(format!("With absolute dates some rows still show the relative date: {absolute:?}").into());
        }
        let (column, needed) = self.tab.update(self.cx, |tab, window, _| {
            let texts = absolute.iter().map(|(_, shown, _)| shown.clone()).collect();
            (tab.ui.graph_columns.layout.date, crate::columns::widest(window, texts, theme::TEXT_SMALL, false))
        })?;
        if column < standard || column < needed {
            return Err(format!("The Date column is {column} wide for dates {needed} wide (it was {standard})").into());
        }
        self.cx.update(|cx| settings::flush(cx))?;
        if saved(state, "settings.json", &["dates"])? != "absolute" {
            return Err(format!("settings.json holds the dates {}", saved(state, "settings.json", &["dates"])?).into());
        }
        self.relaunch().await?;
        self.until("Almanac reopened after the relaunch", |tab| tab.ui.repo == "Almanac" && tab.ui.history.len() == 2).await?;
        let reopened = self.row_dates()?;
        if reopened.iter().map(|(_, shown, _)| shown).ne(absolute.iter().map(|(_, shown, _)| shown)) {
            return Err(format!("After the relaunch the rows show {reopened:?}, not {absolute:?}").into());
        }
        self.action(Action::Appearance(appearance::Action::Dates(appearance::Dates::Relative)))?;
        let back = self.row_dates()?;
        if back.get(1).map(|(_, shown, _)| shown.as_str()) != Some("14 Mar 2025") {
            return Err(format!("Back on relative dates the rows show {back:?}").into());
        }
        git_is(&root, &["rev-parse", "HEAD"], &format!("{head}\n"))?;
        git_is(&root, &["status", "--porcelain=v1"], "")?;
        self.pass();
        Ok(())
    }

    async fn until_app(&mut self, description: &str, predicate: impl Fn(&gpui::App) -> bool) -> Result<()> {
        let started = Instant::now();
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear())?;
            if self.cx.update(|cx| predicate(cx))? {
                return Ok(());
            }
            if started.elapsed() > Duration::from_secs(10) {
                return Err(format!("Timed out waiting for {description}").into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
    }

    async fn settle_frames(&mut self) -> Result<()> {
        for _ in 0..20 {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear())?;
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
        Ok(())
    }

    async fn photos_wait_for_their_choice(&mut self, dir: &Path, state: &Path) -> Result<()> {
        use super::hosting_mock::{Hosting, TOKEN};
        self.start("GAP1306");
        let recorder = self.cx.update(|cx| photos::recorder(cx))?.ok_or("The replay has no picture recorder")?;
        let folder = self.cx.update(|cx| photos::folder(cx))?.ok_or("The replay has no picture folder")?;
        if !folder.starts_with(state) {
            return Err(format!("Pictures would be kept in {}", folder.display()).into());
        }
        let hosting = Hosting::start()?;
        crate::github::serve_replay_from(&hosting.base())?;
        let client = crate::auth::configure("replay-client", "fastkraken-replay")?;
        crate::auth::save(&client, 11, &crate::github::Tokens { access_token: TOKEN.into(), refresh_token: None, expires_at: None })?;
        let root = init(dir, PORTRAITS)?;
        for (name, email, file) in [
            ("Moss Keeper", MOSS, "moss.txt"),
            ("Fern Walker", FERN, "fern.txt"),
            ("Cedar Contributor", CEDAR, "cedar.txt"),
        ] {
            fs::write(root.join(file), format!("{name}\n"))?;
            git(&root, &["add", "--", file])?;
            git(&root, &["-c", &format!("user.name={name}"), "-c", &format!("user.email={email}"), "commit", "-qm", &format!("Sit for {name}")])?;
        }
        git(&root, &["branch", "-m", "main", "trunk"])?;
        let origin = super::gap12::hosted(dir, PORTRAITS, "origin", PORTRAITS_PAGE)?;
        git(&root, &["push", "-q", "-u", "origin", "trunk"])?;
        let rewrite = format!("url.{origin}.insteadOf");
        git(&root, &["config", "--local", "--unset", &rewrite])?;
        crate::auth::bind(&crate::repository::Repository::open(&root)?, "origin", &format!("{PORTRAITS_PAGE}.git"), &client, 11)?;
        git(&root, &["config", "--local", &rewrite, &format!("{PORTRAITS_PAGE}.git")])?;
        hosting.change(|hosted| {
            hosted.commits.insert(
                PORTRAITS_REPO.into(),
                vec![serde_json::json!({"commit": {"author": {"email": CEDAR}}, "author": {"avatar_url": CEDAR_AVATAR}})],
            );
        });
        let head = oid(&root, "HEAD")?;
        let commits_asked = |hosting: &Hosting| hosting.asked().iter().filter(|asked| asked.path.contains("/commits?")).count();

        if self.cx.update(|cx| settings::settings(cx).pictures)? != photos::Pictures::Initials {
            return Err("A new state folder does not start on Initials".into());
        }
        self.open(&root)?;
        self.until("Portraits open with its pull requests read", |tab| {
            tab.ui.repo == PORTRAITS && tab.ui.history.len() == 3 && tab.ui.pulls.loaded()
        })
        .await?;
        let author = crate::columns::Column::Author;
        if !self.tab.read_with(self.cx, |tab, _| tab.ui.graph_columns.layout.shows(author))? {
            self.action(Action::Columns(crate::columns::Action::Toggle(author)))?;
        }
        self.action(Action::Select(Selection::Commit(head.clone())))?;
        self.until("the newest portrait's details", |tab| tab.ui.inspection.subject.as_deref() == Some("Sit for Cedar Contributor")).await?;
        self.settle_frames().await?;
        let painted = self.cx.update(|cx| [CEDAR, FERN, MOSS].map(|email| photos::photo(email, cx).is_some()))?;
        if !recorder.asked().is_empty() || commits_asked(&hosting) != 0 || folder.exists() || painted.contains(&true) {
            return Err(format!(
                "With Initials chosen pictures were asked for {:?}, GitHub was asked for commits {} times, the folder exists: {}, painted {painted:?}",
                recorder.asked(),
                commits_asked(&hosting),
                folder.exists()
            )
            .into());
        }

        let fern_url = "https://avatars.githubusercontent.com/u/583231?s=80&v=4";
        let cedar_url = format!("{CEDAR_AVATAR}&s=80");
        let moss_url = format!("https://gravatar.com/avatar/{MOSS_SHA256}?s=80&d=404");
        for url in [fern_url, cedar_url.as_str(), moss_url.as_str()] {
            recorder.answer(url, PICTURE.to_vec());
        }
        self.key("cmd-,")?;
        self.action(Action::Preferences(preferences::Action::Show(Section::Appearance)))?;
        self.action(Action::Appearance(appearance::Action::Pictures(photos::Pictures::GitHub)))?;
        self.key("escape")?;
        self.until("Preferences closed on GitHub pictures", |tab| !tab.ui.preferences.open()).await?;
        if let Err(error) = self.until_app("the GitHub pictures shown", |cx| photos::shown(CEDAR, cx) && photos::shown(FERN, cx)).await {
            let shown = self.cx.update(|cx| (photos::shown(CEDAR, cx), photos::shown(FERN, cx), settings::settings(cx).pictures))?;
            return Err(format!("{error}: asked {:?}, commits {}, shown {shown:?}", recorder.asked(), commits_asked(&hosting)).into());
        }
        self.settle_frames().await?;
        let asked = recorder.asked();
        if asked.iter().any(|url| url.contains("gravatar")) || !asked.contains(&cedar_url) || !asked.contains(&fern_url.to_owned()) {
            return Err(format!("With GitHub chosen pictures were asked for {asked:?}").into());
        }
        if commits_asked(&hosting) != 1 || self.cx.update(|cx| photos::shown(MOSS, cx))? {
            return Err(format!("GitHub was asked for commits {} times", commits_asked(&hosting)).into());
        }
        for url in [fern_url, cedar_url.as_str()] {
            if !photos::cache_path(&folder, url).is_file() {
                return Err(format!("{url} is not kept in {}", folder.display()).into());
            }
        }
        self.action(Action::Appearance(appearance::Action::Pictures(photos::Pictures::Gravatar)))?;
        self.until_app("Moss's Gravatar picture shown", |cx| photos::shown(MOSS, cx)).await?;
        if !recorder.asked().contains(&moss_url) {
            return Err(format!("With Gravatar chosen pictures were asked for {:?}", recorder.asked()).into());
        }
        self.action(Action::Appearance(appearance::Action::Pictures(photos::Pictures::GitHub)))?;
        self.settle_frames().await?;
        let painted = self.cx.update(|cx| [CEDAR, FERN, MOSS].map(|email| photos::photo(email, cx).is_some()))?;
        if painted != [true, true, false] {
            return Err(format!("Back on GitHub pictures the avatars painted {painted:?}").into());
        }

        self.key("cmd-,")?;
        self.action(Action::Preferences(preferences::Action::Show(Section::Appearance)))?;
        self.action(Action::Appearance(appearance::Action::Pictures(photos::Pictures::Initials)))?;
        self.key("escape")?;
        self.until("Preferences closed on Initials", |tab| !tab.ui.preferences.open()).await?;
        self.cx.update(|cx| settings::flush(cx))?;
        if saved(state, "settings.json", &["pictures"])? != "initials" {
            return Err(format!("settings.json holds the pictures {}", saved(state, "settings.json", &["pictures"])?).into());
        }
        let (asked_before, commits_before) = (recorder.asked().len(), commits_asked(&hosting));
        fs::write(root.join("rowan.txt"), "Rowan\n")?;
        git(&root, &["add", "--", "rowan.txt"])?;
        git(&root, &["-c", "user.name=Rowan Ash", "-c", &format!("user.email={ROWAN}"), "commit", "-qm", "Sit for Rowan Ash"])?;
        let newest = oid(&root, "HEAD")?;
        self.action(Action::Refresh)?;
        self.until("Rowan's commit in the graph", |tab| tab.ui.history.len() == 4).await?;
        self.action(Action::Select(Selection::Commit(newest.clone())))?;
        self.until("Rowan's commit details", |tab| tab.ui.inspection.subject.as_deref() == Some("Sit for Rowan Ash")).await?;
        self.relaunch().await?;
        self.until("Portraits reopened after the relaunch", |tab| tab.ui.repo == PORTRAITS && tab.ui.history.len() == 4 && tab.ui.pulls.loaded())
            .await?;
        self.settle_frames().await?;
        let painted = self.cx.update(|cx| [CEDAR, FERN, MOSS, ROWAN].map(|email| photos::photo(email, cx).is_some()))?;
        if recorder.asked().len() != asked_before || commits_asked(&hosting) != commits_before || painted.contains(&true) {
            return Err(format!(
                "Back on Initials pictures were asked for {:?}, GitHub was asked for commits {} times, painted {painted:?}",
                &recorder.asked()[asked_before..],
                commits_asked(&hosting) - commits_before
            )
            .into());
        }
        git_is(&root, &["rev-parse", "HEAD"], &format!("{newest}\n"))?;
        git_is(&root, &["status", "--porcelain=v1"], "")?;
        self.pass();
        Ok(())
    }
}

impl Replay<'_> {
    fn notice_id_titled(&mut self, title: &str) -> Result<Option<u64>> {
        Ok(self.tab.read_with(self.cx, |tab, _| {
            tab.ui.notices.items().iter().find(|notice| notice.title == title).map(|notice| notice.id)
        })?)
    }

    async fn crash_report(&mut self, dir: &Path, state: &Path) -> Result<()> {
        self.start("GAP1308");
        let logs = state.join("Logs");
        if crate::diagnostics::folder().as_deref() != Some(logs.as_path()) {
            return Err(format!("The replay keeps its logs in {:?}, not {}", crate::diagnostics::folder(), logs.display()).into());
        }
        if !crate::diagnostics::reports(&logs).is_empty() {
            return Err("A report was written before anything went wrong".into());
        }
        let root = init(dir, BEACON)?;
        record(&root, "trail.txt", TRAIL, "Light the beacon")?;
        let head = oid(&root, "HEAD")?;
        self.open(&root)?;
        self.until("Beacon open", |tab| tab.ui.repo == BEACON && tab.ui.history.len() == 1).await?;
        self.action(Action::Run("repo.check"))?;
        self.until("the repository checked", |tab| {
            tab.ui.notices.items().iter().any(|notice| notice.title == crate::maintenance::SOUND)
        })
        .await?;
        let repo = self.tab.read_with(self.cx, |tab, _| tab.repo.clone())?.ok_or("Beacon has no repository")?;
        let mirror = format!("https://{BEACON_USER}:{BEACON_PASSWORD}@example.invalid/beacon.git");
        crate::repository::checked(repo.command().args(["config", "--local", "beacon.mirror", &mirror]))?;
        let thread: std::thread::JoinHandle<()> = std::thread::Builder::new()
            .name(BEACON_THREAD.into())
            .spawn(move || panic!("Lost the beacon while reading {mirror} with password={BEACON_PASSWORD} and {BEACON_TOKEN}"))?;
        if thread.join().is_ok() {
            return Err("The thread that went wrong finished as if nothing had happened".into());
        }
        let written = crate::diagnostics::reports(&logs);
        let [report] = written.as_slice() else {
            return Err(format!("The logs folder holds the reports {written:?}").into());
        };
        let text = fs::read_to_string(report)?;
        for expected in [
            "FastKraken problem report".to_owned(),
            format!("FastKraken {}", env!("CARGO_PKG_VERSION")),
            format!("Thread: {BEACON_THREAD}"),
            "\nmacOS ".to_owned(),
            "Lost the beacon while reading https://•••@example.invalid/beacon.git with password=••• and ghp_•••\n".to_owned(),
            "config --local beacon.mirror https://•••@example.invalid/beacon.git · exit 0".to_owned(),
            "Backtrace".to_owned(),
        ] {
            if !text.contains(&expected) {
                return Err(format!("The report does not say {expected:?}:\n{text}").into());
            }
        }
        for secret in [BEACON_PASSWORD, BEACON_TOKEN, BEACON_USER] {
            if text.contains(secret) {
                return Err(format!("The report holds the credential {secret:?}").into());
            }
        }
        use std::os::unix::fs::PermissionsExt;
        if fs::metadata(report)?.permissions().mode() & 0o777 != 0o600 {
            return Err("The report can be read by other users".into());
        }

        self.relaunch().await?;
        self.until("Beacon reopened with the problem offered", |tab| {
            tab.ui.repo == BEACON && tab.ui.notices.items().iter().any(|notice| notice.title == crate::diagnostics::RECORDED)
        })
        .await?;
        let offered = self.tab.read_with(self.cx, |tab, _| {
            tab.ui.notices.items().iter().find(|notice| notice.title == crate::diagnostics::RECORDED).cloned()
        })?;
        let offered = offered.ok_or("The problem notice went")?;
        let reveals = matches!(
            offered.actions.as_slice(),
            [(label, Action::Handoff(crate::handoff::Action::RevealSaved(path)))] if label.as_ref() == crate::diagnostics::REVEAL_REPORT && path == report
        );
        if !reveals || !offered.detail.contains("nothing was sent") {
            return Err(format!("The problem notice reads {:?} and offers {:?}", offered.detail, offered.actions).into());
        }
        let revealed = |path: &Path| vec!["reveal".to_owned(), path.to_string_lossy().into_owned()];
        self.action(Action::Notice(crate::notice::Action::Take(offered.id, 0)))?;
        if crate::tools::launched().last() != Some(&revealed(report)) {
            return Err(format!("Reveal report showed {:?}", crate::tools::launched().last()).into());
        }
        if self.notice_id_titled(crate::diagnostics::RECORDED)?.is_some() {
            return Err("The problem notice stayed after Reveal report".into());
        }
        let seen = self.cx.update(|cx| settings::memory(cx).and_then(|memory| memory.report_seen.clone()))?;
        if seen.as_deref() != report.file_name().and_then(|name| name.to_str()) {
            return Err(format!("FastKraken remembers the report {seen:?} as seen").into());
        }

        self.relaunch().await?;
        self.until("Beacon reopened a second time", |tab| tab.ui.repo == BEACON && tab.ui.history.len() == 1).await?;
        self.settle_frames().await?;
        if self.notice_id_titled(crate::diagnostics::RECORDED)?.is_some() {
            return Err("The same problem was offered again on the next launch".into());
        }

        self.action(Action::Run("app.logs"))?;
        let activity = logs.join(crate::diagnostics::ACTIVITY_LOG);
        if crate::tools::launched().last() != Some(&revealed(&activity)) {
            return Err(format!("Reveal Logs showed {:?}", crate::tools::launched().last()).into());
        }
        let logged = fs::read_to_string(&activity)?;
        if !logged.contains("beacon.mirror https://•••@example.invalid") || logged.contains(BEACON_PASSWORD) {
            return Err(format!("The activity log reads:\n{logged}").into());
        }
        if crate::diagnostics::reports(&logs).len() != 1 {
            return Err("Revealing the logs wrote another report".into());
        }
        git_is(&root, &["rev-parse", "HEAD"], &format!("{head}\n"))?;
        git_is(&root, &["status", "--porcelain=v1"], "")?;
        self.pass();
        self.clone_link(dir, &root).await
    }
}

fn encoded(value: &str) -> String {
    url::form_urlencoded::byte_serialize(value.as_bytes()).collect()
}

fn listed(folder: &Path) -> Result<Vec<PathBuf>> {
    Ok(fs::read_dir(folder)?.map(|entry| entry.map(|entry| entry.path())).collect::<std::io::Result<_>>()?)
}

impl Replay<'_> {
    fn follow(&mut self, link: &str) -> Result<()> {
        let urls = vec![link.to_owned()];
        self.cx.update(|cx| crate::links::follow(urls, cx))?;
        Ok(())
    }

    fn titled_in(&mut self, index: usize, title: &str) -> Result<bool> {
        Ok(self
            .tab
            .read_tab(self.cx, index, |tab, _| tab.ui.notices.items().iter().any(|notice| notice.title == title))?
            .unwrap_or(false))
    }

    async fn clone_link(&mut self, dir: &Path, beacon: &Path) -> Result<()> {
        self.start("GAP1309");
        let beacon_head = oid(beacon, "HEAD")?;
        if self.tab.tabs(self.cx)? != (1, 0) || self.tab.read_with(self.cx, |tab, _| tab.ui.repo.clone())? != BEACON {
            return Err("Beacon is not open alone before the link".into());
        }
        let harbour = init(dir, HARBOUR)?;
        record(&harbour, "trail.txt", TRAIL, "Chart the harbour")?;
        let harbour_head = oid(&harbour, "HEAD")?;
        let harbour = fs::canonicalize(&harbour)?;
        let bare = dir.join("Harbour-origin.git");
        let address = bare.to_str().ok_or("The sandbox path is not UTF-8")?.to_owned();
        git(dir, &["clone", "-q", "--bare", harbour.to_str().ok_or("The sandbox path is not UTF-8")?, &address])?;
        let clones = dir.join("link-clones");
        fs::create_dir(&clones)?;
        let parent = clones.clone();
        self.cx.update(|cx| settings::Memory::update(cx, |memory| memory.set_clone_parent(&parent)))?;

        self.follow(&format!("fastkraken://clone?url={}", encoded(&address)))?;
        self.until("the clone dialog filled from the link", |tab| tab.ui.cloning.linked()).await?;
        let (request, ready, repo) = self.tab.read_with(self.cx, |tab, cx| {
            let request = tab.ui.cloning.request(cx);
            let ready = request.problem().is_none();
            (request, ready, tab.ui.repo.clone())
        })?;
        if request.address != address || request.name != "Harbour-origin" || request.parent != clones || !ready {
            return Err(format!("The link filled the dialog with {request:?}, ready {ready}").into());
        }
        if repo != BEACON || self.tab.tabs(self.cx)? != (1, 0) {
            return Err(format!("The link's dialog opened over {repo:?} in {:?}", self.tab.tabs(self.cx)?).into());
        }
        self.settle_frames().await?;
        let still = self.tab.read_with(self.cx, |tab, _| (tab.ui.cloning.linked(), tab.ui.jobs.refusal()))?;
        if still != (true, None) {
            return Err(format!("After the link the dialog and jobs are {still:?}").into());
        }
        if !listed(&clones)?.is_empty() {
            return Err(format!("The link cloned into {:?}", listed(&clones)?).into());
        }
        self.action(Action::Clone(crate::clone::Action::Close))?;
        self.until("the dialog cancelled", |tab| !tab.ui.cloning.open()).await?;
        self.settle_frames().await?;
        if !listed(&clones)?.is_empty() {
            return Err(format!("Cancelling the dialog cloned into {:?}", listed(&clones)?).into());
        }

        let marker = dir.join("link-ran");
        let command = format!("ext::sh -c touch% {}", marker.display());
        self.follow(&format!("fastkraken://clone?url={}", encoded(&command)))?;
        self.until("the dangerous link refused", |tab| {
            tab.ui.notices.items().iter().any(|notice| notice.title == crate::links::CANNOT_FOLLOW && notice.detail.contains("cannot be cloned"))
        })
        .await?;
        self.settle_frames().await?;
        if self.tab.read_with(self.cx, |tab, _| tab.ui.cloning.open())? || marker.exists() || !listed(&clones)?.is_empty() {
            return Err("A clone link with a command opened the dialog or ran".into());
        }
        if let Some(id) = self.notice_id_titled(crate::links::CANNOT_FOLLOW)? {
            self.action(Action::Notice(crate::notice::Action::Dismiss(id)))?;
        }

        let open = format!("fastkraken://open?path={}", encoded(harbour.to_str().ok_or("The sandbox path is not UTF-8")?));
        let asked = format!("Open {HARBOUR}?");
        self.follow(&open)?;
        self.until("FastKraken asking to open Harbour", |tab| tab.ui.notices.items().iter().any(|notice| notice.title == asked))
            .await?;
        self.settle_frames().await?;
        if self.tab.tabs(self.cx)? != (1, 0) || self.tab.read_with(self.cx, |tab, _| tab.ui.repo.clone())? != BEACON {
            return Err("The open link opened something before it was confirmed".into());
        }
        let id = self.notice_id_titled(&asked)?.ok_or("The question went")?;
        self.action(Action::Notice(crate::notice::Action::Take(id, 0)))?;
        self.until("Harbour open in a new tab", |tab| tab.ui.repo == HARBOUR && tab.ui.history.len() == 1).await?;
        let beside = self.tab.read_tab(self.cx, 0, |tab, _| tab.ui.repo.clone())?;
        if self.tab.tabs(self.cx)? != (2, 1) || beside.as_deref() != Some(BEACON) {
            return Err(format!("After Open the tabs are {:?} with {beside:?} first", self.tab.tabs(self.cx)?).into());
        }

        self.action(Action::Tabs(crate::tabs::Action::Show(0)))?;
        self.until("Beacon back in front", |tab| tab.ui.repo == BEACON).await?;
        self.follow(&open)?;
        self.until("Harbour brought forward by the same link", |tab| tab.ui.repo == HARBOUR).await?;
        self.settle_frames().await?;
        if self.tab.tabs(self.cx)? != (2, 1) || self.titled_in(0, &asked)? || self.titled_in(1, &asked)? {
            return Err("The link to an open repository asked again or opened another tab".into());
        }

        let dropped = vec![harbour.join("trail.txt")];
        self.cx.update(|cx| crate::links::dropped(&dropped, cx))?;
        self.until("a dropped file explained", |tab| {
            tab.ui.notices.items().iter().any(|notice| notice.title == crate::links::FOLDERS_ONLY)
        })
        .await?;
        self.settle_frames().await?;
        if self.tab.tabs(self.cx)? != (2, 1) {
            return Err("Dropping a file opened a tab".into());
        }

        self.action(Action::Tabs(crate::tabs::Action::Close(None)))?;
        self.until("Beacon alone again", |tab| tab.ui.repo == BEACON).await?;
        let folder = vec![harbour.clone()];
        self.cx.update(|cx| crate::links::dropped(&folder, cx))?;
        self.until("Harbour open from a dropped folder", |tab| tab.ui.repo == HARBOUR && tab.ui.history.len() == 1).await?;
        if self.tab.tabs(self.cx)? != (2, 1) {
            return Err(format!("The dropped folder opened as {:?}", self.tab.tabs(self.cx)?).into());
        }
        self.action(Action::Tabs(crate::tabs::Action::Close(None)))?;
        self.until("Beacon alone at the end", |tab| tab.ui.repo == BEACON).await?;

        let unreadable = "fastkraken://pull".to_owned();
        let gone = dir.join("Gone");
        let wrong = unreadable.clone();
        self.cx.update(|cx| {
            crate::tabs::ask(cx, crate::tabs::Request::Handed(gone));
            crate::links::follow(vec![wrong], cx);
        })?;
        self.until("a link that came while a folder failed to open still explained", |tab| {
            tab.ui.opening.is_none()
                && tab.ui.repo.is_empty()
                && tab.ui.notices.items().iter().any(|notice| notice.title == crate::links::CANNOT_FOLLOW)
        })
        .await?;
        if self.tab.tabs(self.cx)? != (2, 1) {
            return Err(format!("The missing folder opened as {:?}", self.tab.tabs(self.cx)?).into());
        }
        self.action(Action::Tabs(crate::tabs::Action::Close(None)))?;
        self.until("Beacon alone after the missing folder", |tab| tab.ui.repo == BEACON).await?;

        let folder = harbour.clone();
        let links = vec![unreadable, format!("fastkraken://clone?url={}", encoded(&address))];
        self.cx.update(|cx| {
            crate::tabs::ask(cx, crate::tabs::Request::Handed(folder));
            crate::links::follow(links, cx);
        })?;
        self.until("a link that came while Harbour opened shown beside the clone dialog", |tab| {
            tab.ui.cloning.linked() && tab.ui.notices.items().iter().any(|notice| notice.title == crate::links::CANNOT_FOLLOW)
        })
        .await?;
        let behind = self.tab.read_tab(self.cx, 1, |tab, _| tab.ui.repo.clone())?;
        if self.tab.tabs(self.cx)? != (3, 2) || behind.as_deref() != Some(HARBOUR) {
            return Err(format!("While Harbour opened the links gave {:?} with {behind:?} second", self.tab.tabs(self.cx)?).into());
        }
        self.action(Action::Clone(crate::clone::Action::Close))?;
        self.until("the second dialog cancelled", |tab| !tab.ui.cloning.open()).await?;
        self.action(Action::Tabs(crate::tabs::Action::Close(None)))?;
        self.until("Harbour in front again", |tab| tab.ui.repo == HARBOUR).await?;
        self.action(Action::Tabs(crate::tabs::Action::Close(None)))?;
        self.until("Beacon alone after the clone tab", |tab| tab.ui.repo == BEACON).await?;
        if self.tab.tabs(self.cx)? != (1, 0) {
            return Err(format!("After the links the tabs are {:?}", self.tab.tabs(self.cx)?).into());
        }

        if !listed(&clones)?.is_empty() || marker.exists() {
            return Err("Something was cloned or run by the links".into());
        }
        git_is(beacon, &["rev-parse", "HEAD"], &format!("{beacon_head}\n"))?;
        git_is(beacon, &["status", "--porcelain=v1"], "")?;
        git_is(&harbour, &["rev-parse", "HEAD"], &format!("{harbour_head}\n"))?;
        git_is(&harbour, &["status", "--porcelain=v1"], "")?;
        git_is(&bare, &["rev-parse", "HEAD"], &format!("{harbour_head}\n"))?;
        self.pass();
        self.reopen_tab(beacon, &harbour).await?;
        self.fetch_three(dir, beacon).await?;
        self.trash_tracked(dir).await
    }
}

impl Replay<'_> {
    fn strip_now(&mut self) -> Result<(usize, usize, Vec<String>)> {
        let (count, front) = self.tab.tabs(self.cx)?;
        let titles = self.cx.update(|cx| {
            crate::tabs::strip(cx).map_or_else(Vec::new, |strip| strip.tabs.iter().map(|shown| shown.title.clone()).collect())
        })?;
        Ok((count, front, titles))
    }

    async fn until_strip(&mut self, description: &str, count: usize, front: usize, titles: &[&str]) -> Result<()> {
        let wanted: Vec<String> = titles.iter().map(|title| title.to_string()).collect();
        let started = Instant::now();
        loop {
            self.cx.update_window(self.tab.into(), |_, window, cx| window.draw(cx).clear())?;
            let strip = self.strip_now()?;
            let settled = self.tab.read_with(self.cx, |tab, _| tab.settled())?;
            if settled && strip == (count, front, wanted.clone()) {
                return Ok(());
            }
            if started.elapsed() > Duration::from_secs(10) {
                return Err(format!("Timed out waiting for {description}: the strip is {strip:?}").into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
    }

    async fn answer_prompt(&mut self, text: &str) -> Result<()> {
        self.during("the name prompt", |tab| tab.ui.prompt.open() && tab.ui.prompt.field().is_some()).await?;
        let typed = text.to_owned();
        self.tab.update(self.cx, move |tab, _, cx| {
            if let Some(field) = tab.ui.prompt.field().cloned() {
                field.update(cx, |field, cx| field.set_text(&typed, cx));
            }
        })?;
        self.action(Action::Prompt(prompt::Action::Confirm))?;
        self.during("the name prompt closed", |tab| !tab.ui.prompt.open()).await
    }

    fn tab_menu(&mut self, index: usize) -> Result<Vec<(&'static str, bool)>> {
        Ok(self.tab.read_with(self.cx, move |tab, cx| {
            let mut entries: Vec<(&'static str, bool)> = commands::menu(&tab.ui, &Target::Tab(index), cx)
                .into_iter()
                .map(|entry| (entry.id, entry.disabled.is_none()))
                .collect();
            entries.sort();
            entries
        })?)
    }

    fn root_in(&mut self, index: usize) -> Result<Option<PathBuf>> {
        Ok(self.tab.read_tab(self.cx, index, |tab, _| tab.repo.as_ref().map(|repo| repo.root.clone()))?.flatten())
    }

    async fn reopen_tab(&mut self, beacon: &Path, harbour: &Path) -> Result<()> {
        self.start("GAP1310");
        let state = storage::override_directory().ok_or("No state folder for the replay")?;
        let beacon = fs::canonicalize(beacon)?;
        let (beacon_head, harbour_head) = (oid(&beacon, "HEAD")?, oid(harbour, "HEAD")?);
        self.until_strip("Beacon alone before the tabs", 1, 0, &[BEACON]).await?;
        self.key("cmd-,")?;
        self.until("Preferences open over Beacon", |tab| tab.ui.preferences.open()).await?;
        let folder = harbour.to_owned();
        self.cx.update(|cx| crate::tabs::ask(cx, crate::tabs::Request::Handed(folder)))?;
        let behind = format!("Opening {HARBOUR} in a new tab");
        self.until_strip("Harbour opened behind Preferences", 2, 0, &[BEACON, HARBOUR]).await?;
        self.until("Beacon told that Harbour waits behind it", |tab| {
            tab.ui.preferences.open() && tab.ui.notices.items().iter().any(|notice| notice.title == behind)
        })
        .await?;
        self.key("escape")?;
        self.until("Preferences closed", |tab| !tab.ui.preferences.open()).await?;
        let id = self.notice_id_titled(&behind)?.ok_or("The notice about Harbour went")?;
        self.action(Action::Notice(crate::notice::Action::Take(id, 0)))?;
        self.until("Harbour open in a second tab", |tab| tab.ui.repo == HARBOUR && tab.ui.history.len() == 1).await?;
        self.until_strip("Beacon and Harbour side by side", 2, 1, &[BEACON, HARBOUR]).await?;
        let marked = self.tab.read_with(self.cx, |tab, cx| crate::start::others(&tab.ui, cx, crate::start::IN_MENU))?;
        if !marked.iter().any(|(title, path)| title == "Beacon (open)" && *path == beacon) {
            return Err(format!("From Harbour the recent repositories read {marked:?}").into());
        }

        self.action(Action::Tabs(crate::tabs::Action::Rename(None)))?;
        self.answer_prompt(HARBOUR_TAB).await?;
        self.until_strip("the renamed tab", 2, 1, &[BEACON, HARBOUR_TAB]).await?;
        let window_menu = self.cx.update(|cx| crate::tabs::bar_titles(cx))?;
        if window_menu != [BEACON, HARBOUR_TAB] {
            return Err(format!("The Window menu lists {window_menu:?}").into());
        }
        self.cx.update(|cx| settings::flush(cx))?;
        let names = saved(&state, "state.json", &["tab_names"])?;
        if names.as_array().map(Vec::len) != Some(1) || names[0]["name"] != HARBOUR_TAB {
            return Err(format!("state.json keeps the tab names {names}").into());
        }

        let menu = self.tab_menu(1)?;
        let wanted = [
            ("collection.add", true),
            ("collection.from-tabs", true),
            ("tab.close", true),
            ("tab.close-others", true),
            ("tab.close-right", false),
            ("tab.move-left", true),
            ("tab.move-right", false),
            ("tab.rename", true),
        ];
        let shown: Vec<_> = menu.iter().filter(|(id, _)| *id != "tab.reopen").cloned().collect();
        if shown != wanted || !menu.iter().any(|(id, _)| *id == "tab.reopen") {
            return Err(format!("Right-clicking Harbour's tab offers {menu:?}").into());
        }

        self.action(Action::Tabs(crate::tabs::Action::Move { from: 1, to: 0 }))?;
        self.until_strip("Harbour dragged before Beacon", 2, 0, &[HARBOUR_TAB, BEACON]).await?;

        self.key("cmd-w")?;
        self.until_strip("Harbour's tab closed", 1, 0, &[BEACON]).await?;
        self.until("Beacon in front again", |tab| tab.ui.repo == BEACON).await?;
        self.key("cmd-shift-t")?;
        self.until("Harbour reopened", |tab| tab.ui.repo == HARBOUR && tab.ui.history.len() == 1).await?;
        self.until_strip("Harbour back where it was, with its name", 2, 0, &[HARBOUR_TAB, BEACON]).await?;
        if self.root_in(0)?.as_deref() != Some(harbour) || self.root_in(1)?.as_deref() != Some(beacon.as_path()) {
            return Err(format!("After reopening the tabs hold {:?} and {:?}", self.root_in(0)?, self.root_in(1)?).into());
        }

        self.action(Action::Tabs(crate::tabs::Action::CloseOthers(None)))?;
        self.until_strip("only Harbour left", 1, 0, &[HARBOUR_TAB]).await?;
        self.action(Action::Run("tab.reopen"))?;
        self.until_strip("Beacon reopened after Harbour", 2, 1, &[HARBOUR_TAB, BEACON]).await?;
        self.until("Beacon open again", |tab| tab.ui.repo == BEACON && tab.ui.history.len() == 1).await?;
        self.action(Action::Tabs(crate::tabs::Action::CloseRight(Some(0))))?;
        self.until_strip("the tab to the right of Harbour closed", 1, 0, &[HARBOUR_TAB]).await?;
        self.key("cmd-shift-t")?;
        self.until_strip("Beacon reopened once more", 2, 1, &[HARBOUR_TAB, BEACON]).await?;
        self.until("Beacon open once more", |tab| tab.ui.repo == BEACON && tab.ui.history.len() == 1).await?;

        self.action(Action::Tabs(crate::tabs::Action::Shift(None, -1)))?;
        self.until_strip("Beacon moved back to the left", 2, 0, &[BEACON, HARBOUR_TAB]).await?;
        self.action(Action::Tabs(crate::tabs::Action::Close(Some(1))))?;
        self.until_strip("Beacon alone at the end", 1, 0, &[BEACON]).await?;
        self.cx.update(|cx| settings::flush(cx))?;
        let names = saved(&state, "state.json", &["tab_names"])?;
        if names.as_array().is_none_or(|names| !names.is_empty()) {
            return Err(format!("After Harbour closed state.json keeps the tab names {names}").into());
        }

        self.key("cmd-t")?;
        self.until_strip("an empty tab beside Beacon", 2, 1, &[BEACON, "New tab"]).await?;
        self.key("cmd-,")?;
        self.until("Preferences open over the empty tab", |tab| tab.ui.preferences.open()).await?;
        let folder = harbour.to_owned();
        self.cx.update(|cx| crate::tabs::ask(cx, crate::tabs::Request::Handed(folder)))?;
        self.until_strip("Harbour opened behind the empty tab's Preferences", 3, 1, &[BEACON, "New tab", HARBOUR]).await?;
        self.until("the empty tab told that Harbour waits behind it", |tab| {
            tab.ui.preferences.open() && tab.ui.repo.is_empty() && tab.ui.notices.items().iter().any(|notice| notice.title == behind)
        })
        .await?;
        self.key("escape")?;
        self.until("Preferences closed over the empty tab", |tab| !tab.ui.preferences.open()).await?;
        self.action(Action::Tabs(crate::tabs::Action::Show(2)))?;
        self.until("Harbour open in the third tab", |tab| tab.ui.repo == HARBOUR && tab.ui.history.len() == 1).await?;
        self.action(Action::Tabs(crate::tabs::Action::Close(None)))?;
        self.until_strip("Harbour closed beside the empty tab", 2, 1, &[BEACON, "New tab"]).await?;
        self.action(Action::Tabs(crate::tabs::Action::Close(None)))?;
        self.until_strip("Beacon alone once more", 1, 0, &[BEACON]).await?;
        git_is(&beacon, &["rev-parse", "HEAD"], &format!("{beacon_head}\n"))?;
        git_is(&beacon, &["status", "--porcelain=v1"], "")?;
        git_is(harbour, &["rev-parse", "HEAD"], &format!("{harbour_head}\n"))?;
        git_is(harbour, &["status", "--porcelain=v1"], "")?;
        self.pass();
        Ok(())
    }

    fn manager(&mut self) -> Result<Vec<(String, crate::repos::Section, bool)>> {
        Ok(self.tab.read_with(self.cx, |tab, cx| {
            crate::repos::rows(&tab.ui, cx).into_iter().map(|row| (row.name, row.section, row.favourite)).collect()
        })?)
    }

    async fn fetch_three(&mut self, dir: &Path, beacon: &Path) -> Result<()> {
        self.start("GAP1311");
        let beacon_head = oid(beacon, "HEAD")?;
        let projects = dir.join("projects");
        let origins = dir.join("origins");
        let work = dir.join("upstream-work");
        for folder in [&projects, &origins, &work, &projects.join("team/apps"), &projects.join("a/b/c"), &projects.join("notes")] {
            fs::create_dir_all(folder)?;
        }
        let projects = fs::canonicalize(&projects)?;
        let deep = init(&projects.join("a/b/c"), "Deep")?;
        record(&deep, "trail.txt", TRAIL, "Too deep to find")?;
        let mut planted = Vec::new();
        for (name, at) in [("Alder", "Alder"), ("Birch", "team/Birch"), ("Hazel", "team/apps/Hazel")] {
            let source = init(&work, name)?;
            record(&source, "trail.txt", TRAIL, &format!("Plant {name}"))?;
            let bare = origins.join(format!("{name}.git"));
            let path = |path: &Path| path.to_str().map(str::to_owned).ok_or("The sandbox path is not UTF-8");
            git(dir, &["clone", "-q", "--bare", &path(&source)?, &path(&bare)?])?;
            let clone = projects.join(at);
            git(dir, &["clone", "-q", &path(&bare)?, &path(&clone)?])?;
            let before = oid(&clone, "HEAD")?;
            record(&source, "growth.txt", "rings\n", &format!("Grow {name}"))?;
            git(&source, &["push", "-q", &path(&bare)?, "main"])?;
            let after = oid(&source, "HEAD")?;
            planted.push((name, clone, before, after));
        }

        self.action(Action::Run("repo.manage"))?;
        self.until("the Overview's Library in a tab of its own", |tab| tab.ui.repo.is_empty() && tab.ui.repos.open).await?;
        if self.tab.tabs(self.cx)? != (2, 0) {
            return Err(format!("The Library opened as {:?}", self.tab.tabs(self.cx)?).into());
        }
        self.action(Action::Repos(crate::repos::Action::UseProjects(projects.clone())))?;
        self.until("the projects folder searched", |tab| !tab.ui.repos.scanning() && !tab.ui.repos.found().is_empty()).await?;
        let found = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.found().to_vec())?;
        let wanted: Vec<PathBuf> = planted.iter().map(|(_, clone, _, _)| clone.clone()).collect();
        if found != wanted {
            return Err(format!("The projects folder gave {found:?}").into());
        }
        let kept = self.cx.update(|cx| settings::memory(cx).and_then(settings::Memory::projects))?;
        if kept.as_deref() != Some(projects.as_path()) {
            return Err(format!("The projects folder kept is {kept:?}").into());
        }
        let listed: Vec<String> = self
            .manager()?
            .into_iter()
            .filter(|(_, section, _)| *section == crate::repos::Section::Projects)
            .map(|(name, _, _)| name)
            .collect();
        if listed != ["Alder", "Birch", "Hazel"] {
            return Err(format!("The manager lists {listed:?} from the projects folder").into());
        }

        for path in &wanted {
            self.action(Action::Repos(crate::repos::Action::Pick(path.clone())))?;
        }
        let ticked = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.picked().iter().cloned().collect::<Vec<_>>())?;
        if ticked.len() != 3 || wanted.iter().any(|path| !ticked.contains(path)) {
            return Err(format!("Ticking the three left {ticked:?} ticked").into());
        }
        self.action(Action::Repos(crate::repos::Action::Run(crate::repos::Kind::Fetch)))?;
        let started = self.tab.read_with(self.cx, |tab, _| tab.ui.repos.batch().map(|batch| (batch.running, batch.peak, batch.rows.len())))?;
        if started != Some((3, 3, 3)) {
            return Err(format!("Fetch started as {started:?}").into());
        }
        self.until("the three fetched", |tab| {
            !tab.ui.repos.running() && tab.ui.notices.items().iter().any(|notice| notice.title == "Fetched 3 repositories")
        })
        .await?;
        let (peak, detail) = self.tab.read_with(self.cx, |tab, _| {
            let peak = tab.ui.repos.batch().map(|batch| batch.peak);
            let detail = tab.ui.notices.items().iter().find(|notice| notice.title == "Fetched 3 repositories").map(|notice| notice.detail.clone());
            (peak, detail)
        })?;
        if peak.is_none_or(|peak| peak > crate::repos::LIMIT) || detail.as_deref() != Some("Fetched Alder, Birch and Hazel.") {
            return Err(format!("The fetch ran {peak:?} at once and said {detail:?}").into());
        }
        for (name, clone, before, after) in &planted {
            git_is(clone, &["rev-parse", "refs/remotes/origin/main"], &format!("{after}\n")).map_err(|e| format!("{name}: {e}"))?;
            git_is(clone, &["rev-parse", "HEAD"], &format!("{before}\n")).map_err(|e| format!("{name}: {e}"))?;
            git_is(clone, &["status", "--porcelain=v1"], "")?;
        }

        self.action(Action::Repos(crate::repos::Action::Run(crate::repos::Kind::Pull)))?;
        self.action(Action::Tabs(crate::tabs::Action::Close(None)))?;
        let kept = self.tab.read_with(self.cx, |tab, _| {
            tab.ui.repos.running() && tab.ui.notices.items().iter().any(|notice| notice.title == crate::tabs::PINNED)
        })?;
        if !kept {
            return Err("Closing the Overview's tab while it pulled was not refused".into());
        }
        self.action(Action::Repos(crate::repos::Action::Close))?;
        self.during("the question before closing the Overview mid-pull", |tab| {
            matches!(tab.ui.prompt.asked(), Some(prompt::Kind::Repos(crate::repos::Ask::Close { .. })))
        })
        .await?;
        self.action(Action::Prompt(prompt::Action::Cancel))?;
        self.during("the question dismissed", |tab| !tab.ui.prompt.open()).await?;
        if !self.tab.read_with(self.cx, |tab, _| tab.ui.repos.open && tab.ui.repos.running())? {
            return Err("Keeping the Overview open stopped the pull".into());
        }
        self.action(Action::Repos(crate::repos::Action::OpenRepository(wanted[0].clone())))?;
        self.until_strip("Alder opened in a tab of its own while the pull ran", 3, 2, &[crate::repos::LIBRARY, BEACON, "Alder"]).await?;
        let started = Instant::now();
        loop {
            let pulled = self.tab.read_tab(self.cx, 0, |tab, _| {
                !tab.ui.repos.running() && tab.ui.notices.items().iter().any(|notice| notice.title == "Pulled 3 repositories")
            })?;
            if pulled == Some(true) {
                break;
            }
            if started.elapsed() > Duration::from_secs(10) {
                return Err("The manager never said it pulled the three".into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }
        self.action(Action::Tabs(crate::tabs::Action::Close(None)))?;
        self.until_strip("Beacon in front after Alder closed", 2, 1, &[crate::repos::LIBRARY, BEACON]).await?;
        self.action(Action::Run("overview.show"))?;
        self.until_strip("the Overview in front again", 2, 0, &[crate::repos::LIBRARY, BEACON]).await?;
        for (name, clone, _, after) in &planted {
            git_is(clone, &["rev-parse", "HEAD"], &format!("{after}\n")).map_err(|e| format!("{name}: {e}"))?;
            git_is(clone, &["status", "--porcelain=v1"], "")?;
            if fs::read_to_string(clone.join("growth.txt"))? != "rings\n" {
                return Err(format!("{name} has not got the pulled file").into());
            }
        }
        git_is(&deep, &["remote"], "")?;

        let alder = wanted[0].clone();
        self.action(Action::Repos(crate::repos::Action::Favourite(alder.clone(), true)))?;
        self.action(Action::Repos(crate::repos::Action::Rename(alder.clone())))?;
        self.answer_prompt("Alder (docs)").await?;
        let first = self.manager()?.into_iter().next();
        if first != Some(("Alder (docs)".to_owned(), crate::repos::Section::Favourites, true)) {
            return Err(format!("After starring and naming Alder the list starts with {first:?}").into());
        }
        let start_first = self.tab.read_with(self.cx, |tab, cx| {
            crate::start::rows(&tab.ui, cx).into_iter().next().map(|row| (row.name, row.favourite))
        })?;
        if start_first != Some(("Alder (docs)".to_owned(), true)) {
            return Err(format!("The start screen lists {start_first:?} first").into());
        }
        self.action(Action::Repos(crate::repos::Action::OpenRepository(alder.clone())))?;
        self.until("Alder open under its display name", |tab| tab.ui.repo == "Alder" && tab.ui.history.len() == 2).await?;
        self.until_strip("the tab named after the display name", 3, 2, &[crate::repos::LIBRARY, BEACON, "Alder (docs)"]).await?;
        self.until("Alder's branch read", |tab| tab.ui.branch == "main").await?;
        let started = Instant::now();
        loop {
            let title = self.window_title()?;
            if title == "Alder (docs) — main" {
                break;
            }
            if started.elapsed() > Duration::from_secs(10) {
                return Err(format!("The window is called {title:?}").into());
            }
            self.cx.background_executor().timer(Duration::from_millis(12)).await;
        }

        self.action(Action::Repos(crate::repos::Action::Rename(alder.clone())))?;
        self.answer_prompt("").await?;
        self.action(Action::Repos(crate::repos::Action::Favourite(alder.clone(), false)))?;
        self.until_strip("Alder by its folder name again", 3, 2, &[crate::repos::LIBRARY, BEACON, "Alder"]).await?;
        self.action(Action::Tabs(crate::tabs::Action::Close(None)))?;
        self.until_strip("Beacon beside the Overview after Alder", 2, 1, &[crate::repos::LIBRARY, BEACON]).await?;
        self.action(Action::Run("repo.manage"))?;
        self.until("the Library again", |tab| tab.ui.repo.is_empty() && tab.ui.repos.open).await?;
        self.action(Action::Repos(crate::repos::Action::ForgetProjects))?;
        let left = self.cx.update(|cx| settings::memory(cx).map(|memory| (memory.projects(), memory.favourites.len(), memory.names.len())))?;
        if left != Some((None, 0, 0)) {
            return Err(format!("After tidying up the memory keeps {left:?}").into());
        }
        self.action(Action::Repos(crate::repos::Action::Close))?;
        self.until_strip("Beacon alone at the end", 1, 0, &[BEACON]).await?;
        for (name, clone, _, after) in &planted {
            git_is(clone, &["rev-parse", "HEAD"], &format!("{after}\n")).map_err(|e| format!("{name}: {e}"))?;
        }
        git_is(beacon, &["rev-parse", "HEAD"], &format!("{beacon_head}\n"))?;
        git_is(beacon, &["status", "--porcelain=v1"], "")?;
        self.pass();
        Ok(())
    }
}

impl Replay<'_> {
    fn menu_entry(&mut self, target: &Target, id: &str) -> Result<(String, Option<String>, Option<Action>)> {
        let found = self.tab.read_with(self.cx, |tab, cx| {
            commands::menu(&tab.ui, target, cx).into_iter().find(|entry| entry.id == id).map(|entry| (entry.title, entry.disabled, entry.action))
        })?;
        found.ok_or_else(|| format!("{target:?} offers no {id}").into())
    }

    async fn trash_tracked(&mut self, dir: &Path) -> Result<()> {
        self.start("GAP1312");
        let sandbox = crate::acceptance::sandbox().ok_or("The replay has no sandbox")?;
        let trash = sandbox.join("Trash");
        if crate::file_ops::Bin::current() != Ok(crate::file_ops::Bin::Folder(trash.clone())) {
            return Err(format!("The replay would move files to {:?}", crate::file_ops::Bin::current()).into());
        }
        let root = init(dir, "Ferry")?;
        fs::create_dir_all(root.join("docs"))?;
        record(&root, "docs/timetable.txt", TIMETABLE, "Post the ferry timetable")?;
        record(&root, "docs/fares.txt", FARES, "Post the fares")?;
        let head = oid(&root, "HEAD")?;
        let index = git(&root, &["ls-files", "--stage"])?;
        let edited = format!("{TIMETABLE}Sunday: no crossings.\n");
        fs::write(root.join("docs/timetable.txt"), &edited)?;
        self.open(&root)?;
        self.until("Ferry open with the timetable edited", |tab| {
            tab.ui.repo == "Ferry" && files(tab, &[], &["docs/timetable.txt"])
        })
        .await?;
        let target = Target::File { path: "docs/timetable.txt".into(), side: commands::Side::Unstaged };
        let rows: Vec<(&str, String, Option<String>)> =
            self.menu_rows(&target)?.into_iter().filter(|row| ["file.new", "file.rename", "file.trash"].contains(&row.0)).collect();
        let wanted = [("file.new", "New file…"), ("file.rename", "Rename…"), ("file.trash", "Move to Trash")]
            .map(|(id, title)| (id, title.to_owned(), None));
        if rows != wanted {
            return Err(format!("The timetable's menu offers {rows:?}").into());
        }
        let (_, _, action) = self.menu_entry(&target, "file.trash")?;
        let action = action.ok_or("Move to Trash cannot run")?;
        if !matches!(&action, Action::Files(crate::file_ops::Action::Trash(path)) if path == Path::new("docs/timetable.txt")) {
            return Err(format!("Move to Trash would run {action:?}").into());
        }
        self.action(action)?;
        self.until("the timetable deleted and unstaged", |tab| {
            files(tab, &[], &["docs/timetable.txt"])
                && tab.ui.files.iter().any(|row| !row.staged && row.path == Path::new("docs/timetable.txt") && row.status == "Deleted")
                && tab.ui.notices.items().iter().any(|notice| notice.title == "Moved timetable.txt to the Trash")
        })
        .await?;
        git_is(&root, &["status", "--porcelain=v1"], " D docs/timetable.txt\n")?;
        git_is(&root, &["ls-files", "--stage"], &index)?;
        git_is(&root, &["rev-parse", "HEAD"], &format!("{head}\n"))?;
        if root.join("docs/timetable.txt").symlink_metadata().is_ok() {
            return Err("docs/timetable.txt is still in the working tree".into());
        }
        let trashed = trash.join("timetable.txt");
        if fs::read_to_string(&trashed).ok().as_deref() != Some(edited.as_str()) {
            return Err(format!("The Trash does not hold the edited timetable at {}", trashed.display()).into());
        }
        let deleted = Target::File { path: "docs/timetable.txt".into(), side: commands::Side::Unstaged };
        let (_, refused, _) = self.menu_entry(&deleted, "file.trash")?;
        if refused.as_deref() != Some("timetable.txt is not in the working tree") {
            return Err(format!("On the deleted timetable Move to Trash says {refused:?}").into());
        }

        let id = self.notice_id_titled("Moved timetable.txt to the Trash")?.ok_or("The Trash notice went")?;
        self.action(Action::Notice(crate::notice::Action::Take(id, 0)))?;
        self.until("the timetable put back", |tab| {
            files(tab, &[], &["docs/timetable.txt"])
                && tab.ui.files.iter().any(|row| row.path == Path::new("docs/timetable.txt") && row.status == "Modified")
        })
        .await?;
        git_is(&root, &["status", "--porcelain=v1"], " M docs/timetable.txt\n")?;
        if fs::read_to_string(root.join("docs/timetable.txt"))? != edited || trashed.exists() {
            return Err("Put back did not return the edited timetable from the Trash".into());
        }
        git(&root, &["checkout", "-q", "--", "docs/timetable.txt"])?;
        git_is(&root, &["ls-files", "--stage"], &index)?;
        git_is(&root, &["rev-parse", "HEAD"], &format!("{head}\n"))?;
        fs::remove_dir_all(&trash)?;
        self.pass();
        Ok(())
    }
}

const TIMETABLE: &str = "Ferry: hourly crossings.\n";
const FARES: &str = "Fares: one shell each way.\n";
const BEACON: &str = "Beacon";
const HARBOUR: &str = "Harbour";
const HARBOUR_TAB: &str = "Harbour review";
const BEACON_USER: &str = "cedar-keeper";
const BEACON_PASSWORD: &str = "hunter2-beacon";
const BEACON_TOKEN: &str = "ghp_beacon0123456789secret";
const BEACON_THREAD: &str = "beacon-worker";
const PORTRAITS: &str = "Portraits";
const PORTRAITS_PAGE: &str = "https://github.com/cedar/portraits";
const PORTRAITS_REPO: &str = "cedar/portraits";
const CEDAR: &str = "cedar@example.invalid";
const CEDAR_AVATAR: &str = "https://avatars.githubusercontent.com/u/7?v=4";
const FERN: &str = "583231+fern@users.noreply.github.com";
const MOSS: &str = "moss@example.invalid";
const MOSS_SHA256: &str = "67e951cf5714042ce2e3a62b0e116f8c4c065f1e2eae5624924b891b79920ba7";
const ROWAN: &str = "rowan@example.invalid";
const PICTURE: &[u8] = &[
    0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a, 0x00, 0x00, 0x00, 0x0d, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00, 0x02,
    0x00, 0x00, 0x00, 0x02, 0x08, 0x06, 0x00, 0x00, 0x00, 0x72, 0xb6, 0x0d, 0x24, 0x00, 0x00, 0x00, 0x11, 0x49, 0x44, 0x41,
    0x54, 0x78, 0x9c, 0x63, 0xf8, 0x7a, 0x54, 0xe2, 0x3f, 0x08, 0x33, 0xc0, 0x18, 0x00, 0x66, 0x94, 0x0b, 0x45, 0x2c, 0x8e,
    0xb7, 0x49, 0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4e, 0x44, 0xae, 0x42, 0x60, 0x82,
];

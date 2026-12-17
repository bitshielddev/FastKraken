use super::{
    Action, Look,
    article::{Align, Note, Style, Words},
    galley::{Column, Scale, Setter},
    pieces::{Form, Inset, Marker, Piece, Prose, Role},
    state::Open,
    steer::Frame,
    target::{self, Target},
};
use crate::{
    diff_select::{self, Edge, Spot, Unit},
    diff_text::{Face, expanded, shown_runs, stored_at},
    file_view::Touch,
    find::{self, Pane, Surface},
    kit,
    syntax::Spans,
    theme::*,
    view::{self, ActivateControl, Desk, Ui},
};
use gpui::{
    AnyElement, Bounds, Context, CursorStyle, Div, Font, FontStyle, FontWeight, HitboxBehavior, MouseButton, MouseDownEvent, Pixels, Point,
    ShapedLine, SharedString, StrikethroughStyle, TextRun, UnderlineStyle, Window, canvas, div, fill, point, prelude::*, rgb, size,
};
use std::ops::Range;
use unicode_segmentation::UnicodeSegmentation;

pub(super) const SPARE: f32 = 240.;
const APART: f32 = 0.9999;

pub(super) fn scale(look: &Look, face: &Face, frame: &Frame, margin: f32) -> Scale {
    let zoom = zoom();
    let wide = ((frame.width - frame.gutter - margin) * zoom).max(1.);
    Scale {
        body: look.body().size * zoom,
        code: face.size as f32 * zoom,
        code_line: (face.line() * zoom).round(),
        cell: frame.cell * zoom,
        tab: face.tab,
        measure: (look.measure() * zoom).min(wide),
        wide,
        zoom,
    }
}

pub(super) struct Press<'a> {
    window: &'a Window,
    font: Font,
    mono: SharedString,
    scale: Scale,
}

struct Inks<'a> {
    base: u32,
    focus: &'a [Range<usize>],
    colours: Option<&'a [(Range<usize>, crate::syntax::Token)]>,
}

fn note_ink(note: Note) -> u32 {
    match note {
        Note::Note => palette().remote,
        Note::Tip => palette().added,
        Note::Important => palette().tag,
        Note::Warning => palette().modified,
        Note::Caution => palette().deleted,
    }
}

impl<'a> Press<'a> {
    pub(super) fn new(window: &'a Window, face: &Face, scale: Scale) -> Self {
        Self { window, font: window.text_style().font(), mono: face.family.clone(), scale }
    }

    fn font(&self, role: Role, style: Style) -> Font {
        let mut font = self.font.clone();
        if style.code || style.raw || matches!(role, Role::Code | Role::Raw) {
            font.family = self.mono.clone();
        }
        if matches!(role, Role::Heading(_) | Role::Head | Role::Label) {
            font.weight = FontWeight::SEMIBOLD;
        }
        if style.strong {
            font.weight = FontWeight::BOLD;
        }
        if style.slanted {
            font.style = FontStyle::Italic;
        }
        font
    }

    fn runs(&self, words: &Words, role: Role, range: &Range<usize>, inks: Option<&Inks>) -> Vec<TextRun> {
        let (start, end) = (range.start, range.end);
        let styles = &words.styles[words.styles.partition_point(|(held, _)| held.end <= start)..];
        let styles = &styles[..styles.partition_point(|(held, _)| held.start < end)];
        let links = &words.links[words.links.partition_point(|link| link.range.end <= start)..];
        let links = &links[..links.partition_point(|link| link.range.start < end)];
        let focus = inks.map_or(&[][..], |inks| inks.focus);
        let colours = inks.and_then(|inks| inks.colours).unwrap_or_default();
        let mut stops = vec![start, end];
        let mut stop = |held: &Range<usize>| stops.extend([held.start.clamp(start, end), held.end.clamp(start, end)]);
        styles.iter().for_each(|(held, _)| stop(held));
        links.iter().for_each(|link| stop(&link.range));
        focus.iter().for_each(&mut stop);
        colours.iter().for_each(|(held, _)| stop(held));
        stops.sort_unstable();
        stops.dedup();
        let (mut style_at, mut link_at, mut colour_at) = (0, 0, 0);
        let pairs = stops.windows(2).map(|pair| {
            let (from, to) = (pair[0], pair[1]);
            while styles.get(style_at).is_some_and(|(held, _)| held.end <= from) {
                style_at += 1;
            }
            while links.get(link_at).is_some_and(|link| link.range.end <= from) {
                link_at += 1;
            }
            while colours.get(colour_at).is_some_and(|(held, _)| held.end <= from) {
                colour_at += 1;
            }
            let style = styles.get(style_at).filter(|(held, _)| held.start <= from).map_or(Style::default(), |(_, style)| *style);
            let linked = links.get(link_at).is_some_and(|link| link.range.start <= from);
            let token = colours.get(colour_at).filter(|(held, _)| held.start <= from).map(|(_, token)| *token);
            let base = inks.map_or(palette().text, |inks| inks.base);
            let ink = match () {
                _ if focus.iter().any(|hit| hit.start <= from && hit.end > from) => palette().find_current_ink,
                _ if linked => palette().accent,
                _ if style.raw => palette().text_3,
                _ if style.picture => palette().text_2,
                _ if style.code => palette().text,
                _ => token.map_or(base, |token| token.color()),
            };
            let line = |color: u32| UnderlineStyle { thickness: px(1.), color: Some(rgb(color).into()), wavy: false };
            TextRun {
                len: to - from,
                font: self.font(role, style),
                color: rgb(ink).into(),
                background_color: None,
                underline: linked.then(|| line(ink)),
                strikethrough: style.struck.then(|| StrikethroughStyle { thickness: px(1.), color: Some(rgb(ink).into()) }),
            }
        });
        let mut runs: Vec<TextRun> = pairs.collect();
        for at in 1..runs.len() {
            let (before, run) = (&runs[at - 1], &runs[at]);
            if before.font != run.font && before.color == run.color {
                runs[at].color.a = if before.color.a < 1. { 1. } else { APART };
            }
        }
        runs
    }

    fn line(&self, words: &Words, role: Role, range: Range<usize>, inks: Option<&Inks>) -> ShapedLine {
        let text = words.text.get(range.clone()).unwrap_or_default();
        let mut runs = self.runs(words, role, &range, inks);
        let size = gpui::px(self.scale.size(role));
        if !text.contains('\t') {
            return self.window.text_system().shape_line(text.to_owned().into(), size, &runs, None);
        }
        let mut at = 0;
        let placed = runs.drain(..).map(|run| {
            at += run.len;
            (at - run.len..at, run)
        });
        let placed = shown_runs(text, placed.collect(), self.scale.tab);
        let runs: Vec<TextRun> = placed.into_iter().map(|(range, run)| TextRun { len: range.len(), ..run }).collect();
        self.window.text_system().shape_line(expanded(text, self.scale.tab).into_owned().into(), size, &runs, None)
    }
}

impl Setter for Press<'_> {
    fn breaks(&self, words: &Words, role: Role, width: f32) -> Vec<usize> {
        let runs = self.runs(words, role, &(0..words.text.len()), None);
        let text = SharedString::from(words.text.clone());
        let size = gpui::px(self.scale.size(role));
        let Ok(lines) = self.window.text_system().shape_text(text, size, &runs, Some(gpui::px(width)), None) else { return Vec::new() };
        let (mut cuts, mut start) = (Vec::new(), 0);
        for line in &lines {
            if start > 0 {
                cuts.push(start);
            }
            for boundary in line.wrap_boundaries() {
                let at = start + line.runs()[boundary.run_ix].glyphs[boundary.glyph_ix].index;
                if at > cuts.last().copied().unwrap_or(0) && words.text.is_char_boundary(at) {
                    cuts.push(at);
                }
            }
            start += line.len() + 1;
        }
        cuts
    }

    fn width(&self, words: &Words, role: Role) -> f32 {
        let runs = self.runs(words, role, &(0..words.text.len()), None);
        let size = gpui::px(self.scale.size(role));
        let lines = self.window.text_system().shape_text(words.text.clone().into(), size, &runs, None, None);
        lines.map_or(0., |lines| lines.iter().map(|line| f32::from(line.width())).fold(0., f32::max))
    }
}

struct Plate {
    bounds: Bounds<Pixels>,
    ground: Option<u32>,
    border: Option<u32>,
    radius: f32,
}

fn plate(x: f32, y: f32, width: f32, height: f32, ground: u32) -> Plate {
    let bounds = Bounds::new(point(gpui::px(x), gpui::px(y)), size(gpui::px(width.max(0.)), gpui::px(height.max(0.))));
    Plate { bounds, ground: Some(ground), border: None, radius: 0. }
}

struct Written {
    at: Point<Pixels>,
    height: f32,
    line: ShapedLine,
}

#[derive(Default)]
struct Drawn {
    under: Vec<Plate>,
    written: Vec<Written>,
    texts: Vec<Bounds<Pixels>>,
    over: Vec<AnyElement>,
}

fn shifted(column: &Column, line: f32) -> f32 {
    match column.align {
        Align::Left => 0.,
        Align::Centre => ((column.width - line) / 2.).max(0.),
        Align::Right => (column.width - line).max(0.),
    }
}

fn across(press: &Press, text: &str, line: &ShapedLine, at: usize) -> f32 {
    f32::from(line.x_for_index(crate::diff_text::shown_at(text, at, press.scale.tab)))
}

fn told(to: &str, from: &std::path::Path) -> String {
    let whole = match target::of(to, from) {
        Target::File { path, .. } => match to.split_once('#') {
            Some((_, name)) if !name.is_empty() => format!("{}#{name}", path.display()),
            _ => path.display().to_string(),
        },
        Target::Web(url) => url,
        Target::Here(_) | Target::Refused(_) => to.to_owned(),
    };
    super::follow::brief(&whole)
}

struct Sheet<'a> {
    ui: &'a Ui,
    open: &'a Open,
    prose: &'a Prose,
    press: Press<'a>,
    seen: Range<f32>,
}

impl Sheet<'_> {
    fn ink(&self, piece: &Piece, role: Role) -> u32 {
        let quoted = piece.insets.iter().rev().find_map(|inset| match inset {
            Inset::Quote { note, .. } => Some(*note),
            Inset::List(_) => None,
        });
        match role {
            Role::Label => quoted.flatten().map_or(palette().text_2, note_ink),
            Role::Heading(6) | Role::Caption => palette().text_2,
            Role::Raw => palette().text_3,
            Role::Body if quoted.is_some() => palette().text_2,
            _ => palette().text,
        }
    }

    fn colours(&self, unit: usize, column: &Column, row: usize) -> Option<Vec<(Range<usize>, crate::syntax::Token)>> {
        let lines: &Vec<Spans> = self.prose.colours.get(&unit)?;
        let (nth, start) = column.line_of(row);
        Some(lines.get(nth)?.iter().map(|(span, token)| (start + span.start..start + span.end, *token)).collect())
    }

    fn unit<T: Desk>(&self, index: usize, piece: &Piece, top: f32, column: &Column, drawn: &mut Drawn, cx: &mut Context<T>) {
        let Some(unit) = self.prose.units.get(index) else { return };
        let (words, role, text) = (&unit.words, unit.role, &unit.words.text);
        let y = top + column.y;
        drawn.texts.push(Bounds::new(
            point(gpui::px(column.x), gpui::px(y)),
            size(gpui::px(column.width), gpui::px(column.height())),
        ));
        let chosen = diff_select::span(self.ui, index, diff_select::Column::Prose);
        let (found, focus) = find::marks_on(self.ui, Surface::Reader, Pane::Diff, index);
        let first = column.row_at(self.seen.start - top);
        let last = column.row_at(self.seen.end - top);
        for row in first..=last {
            let range = column.range(text, row);
            let part = &text[range.clone()];
            let colours = if role == Role::Code { self.colours(index, column, row) } else { None };
            let inks = Inks { base: self.ink(piece, role), focus: &focus, colours: colours.as_deref() };
            let line = self.press.line(words, role, range.clone(), Some(&inks));
            let x = column.x + column.hang(row) + shifted(column, f32::from(line.width));
            let top = y + row as f32 * column.line;
            let within = |held: &Range<usize>| {
                let (from, to) = (held.start.max(range.start), held.end.min(range.end));
                (from < to).then(|| (x + across(&self.press, part, &line, from - range.start), x + across(&self.press, part, &line, to - range.start)))
            };
            let size = self.press.scale.size(role);
            for (from, to) in words.styles.iter().filter(|(_, style)| style.code || (style.picture && role != Role::Caption)).filter_map(|(held, _)| within(held)) {
                let (high, side) = ((size * 1.42).round(), (size * 0.12).round());
                let chip = plate(from - side, top + ((column.line - high) / 2.).round(), to - from + side * 2., high, palette().hover);
                drawn.under.push(Plate { radius: 4. * self.press.scale.zoom, ..chip });
            }
            let grounds = chosen.iter().map(|held| (held, palette().text_selection));
            let hits = &found[found.partition_point(|hit| hit.end <= range.start)..];
            let hits = &hits[..hits.partition_point(|hit| hit.start < range.end)];
            let grounds = grounds.chain(hits.iter().map(|held| (held, palette().find_match)));
            for (held, ground) in grounds.chain(focus.iter().map(|held| (held, palette().find_current))) {
                drawn.under.extend(within(held).map(|(from, to)| plate(from, top, to - from, column.line, ground)));
            }
            for (nth, link) in words.links.iter().enumerate() {
                let Some((from, to)) = within(&link.range) else { continue };
                let part = Part { id: (index, nth), first: link.range.start >= range.start, x: from, y: top, width: to - from, height: column.line };
                drawn.over.push(self.link(part, &link.to, cx));
            }
            drawn.written.push(Written { at: point(gpui::px(x), gpui::px(top)), height: column.line, line });
        }
    }

    fn link<T: Desk>(&self, part: Part, to: &str, cx: &mut Context<T>) -> AnyElement {
        let (unit, nth) = part.id;
        let chosen = self.open.text.link == Some(part.id);
        let path = self.open.page.as_ref().map(|page| page.file.path.clone()).unwrap_or_default();
        let (pressed, activated) = (to.to_owned(), to.to_owned());
        div()
            .id(SharedString::from(format!("reader-link-{unit}-{nth}-{}", part.y)))
            .absolute()
            .left(gpui::px(part.x - 2.))
            .top(gpui::px(part.y))
            .w(gpui::px(part.width + 4.))
            .h(gpui::px(part.height))
            .rounded(px(RADIUS_CHIP))
            .border_1()
            .border_color(kit::clear())
            .when(chosen, |d| d.border_color(rgb(palette().accent)))
            .cursor(CursorStyle::PointingHand)
            .focusable()
            .focus(kit::ring)
            .key_context("DeskButton")
            .tab_stop(part.first)
            .tooltip(kit::tip(told(to, &path)))
            .on_click(cx.listener(move |app, event: &gpui::ClickEvent, w, cx| {
                if !event.is_keyboard() && diff_select::current(app.ui()).is_none() {
                    app.dispatch(view::Action::Reader(Action::Follow(pressed.clone())), w, cx);
                }
            }))
            .on_action(cx.listener(move |app, _: &ActivateControl, w, cx| {
                app.dispatch(view::Action::Reader(Action::Follow(activated.clone())), w, cx);
            }))
            .into_any_element()
    }

    fn markers(&self, piece: &Piece, top: f32, drawn: &mut Drawn) {
        let scale = &self.press.scale;
        let line = scale.line(Role::Body);
        for (depth, marker) in &piece.markers {
            let end = scale.left(piece, depth + 1);
            let start = scale.left(piece, *depth);
            match marker {
                Marker::Bullet => {
                    let dot = (scale.body * 0.34).round();
                    let x = end - scale.body - dot / 2.;
                    let bullet = plate(x, top + ((line - dot) / 2.).round(), dot, dot, palette().text_3);
                    drawn.under.push(Plate { radius: dot / 2., ..bullet });
                }
                Marker::Number(number) => {
                    let words = Words::plain(&format!("{number}."));
                    let inks = Inks { base: palette().text_3, focus: &[], colours: None };
                    let shaped = self.press.line(&words, Role::Body, 0..words.text.len(), Some(&inks));
                    let x = end - scale.body * 0.5 - f32::from(shaped.width);
                    drawn.written.push(Written { at: point(gpui::px(x.max(start - scale.body)), gpui::px(top)), height: line, line: shaped });
                }
                Marker::Done(done) => {
                    let side = 14. * scale.zoom;
                    let mark = kit::checkbox(*done).absolute().left(gpui::px(end - scale.body * 0.5 - side)).top(gpui::px(top + ((line - side) / 2.).round()));
                    drawn.over.push(mark.into_any_element());
                }
            }
        }
    }

    fn bars(&self, piece: &Piece, top: f32, height: f32, drawn: &mut Drawn) {
        let scale = &self.press.scale;
        for (depth, inset) in piece.insets.iter().enumerate() {
            let Inset::Quote { note, .. } = inset else { continue };
            let gap = if depth < piece.joined { (piece.gap * scale.body).round() } else { 0. };
            let bar = plate(scale.left(piece, depth), top - gap, 3. * scale.zoom, height + gap, note.map_or(palette().line_strong, note_ink));
            drawn.under.push(bar);
        }
    }

    fn mark(&self, piece: &Piece, top: f32, height: f32, drawn: &mut Drawn) {
        let Some(mark) = piece.mark.filter(|_| self.ui.reader.look.marks) else { return };
        let scale = &self.press.scale;
        let lane = self.open.text.frame.gutter - self.open.text.frame.number;
        let at = |width: f32| (-lane + ((lane - width) / 2.).floor()) * scale.zoom;
        drawn.under.push(match mark {
            Touch::Removed => plate(at(10.), top, 10. * scale.zoom, 2. * scale.zoom, palette().deleted),
            Touch::Added => plate(at(3.), top, 3. * scale.zoom, height, palette().added),
            Touch::Changed => plate(at(3.), top, 3. * scale.zoom, height, palette().modified),
        });
    }

    fn piece<T: Desk>(&self, index: usize, drawn: &mut Drawn, cx: &mut Context<T>) {
        let galley = &self.open.text.galley;
        let (Some(piece), Some(laid)) = (self.prose.pieces.get(index), galley.laid(index)) else { return };
        let (top, height, zoom) = (galley.top(index), laid.height, self.press.scale.zoom);
        self.mark(piece, top, height, drawn);
        self.bars(piece, top, height, drawn);
        let raw = self.prose.units.get(piece.units.start).is_some_and(|unit| unit.role == Role::Raw);
        match piece.form {
            Form::Text => {}
            Form::Rule => drawn.under.push(plate(laid.left, top, laid.width, height, palette().line_strong)),
            Form::Code | Form::Picture => {
                let ground = plate(laid.left, top, laid.width, height, if raw { palette().canvas } else { palette().panel });
                drawn.under.push(Plate { border: Some(palette().line), radius: RADIUS * zoom, ..ground });
            }
            Form::Row { row, .. } => {
                let line = if row == 0 { palette().line_strong } else { palette().line };
                drawn.under.push(plate(laid.left, top + height - zoom, laid.width, zoom, line));
            }
        }
        if piece.form == Form::Picture {
            let side = 14. * zoom;
            let icon = kit::icon("file").absolute().left(gpui::px(laid.left + 12. * zoom)).top(gpui::px(top + ((height - side) / 2.).round()));
            drawn.over.push(icon.into_any_element());
        }
        self.markers(piece, top, drawn);
        for (column, unit) in laid.columns.iter().zip(piece.units.clone()) {
            self.unit(unit, piece, top, column, drawn, cx);
        }
        if self.prose.heads(index)
            && let Some(column) = laid.columns.first()
        {
            drawn.over.push(self.copier(index, top, column, cx));
        }
    }

    fn copier<T: Desk>(&self, index: usize, top: f32, column: &Column, cx: &mut Context<T>) -> AnyElement {
        let unit = &self.prose.units[self.prose.pieces[index].units.start];
        let row = column.rows() - 1;
        let end = self.press.line(&unit.words, unit.role, column.range(&unit.words.text, row), None).width;
        let copy = view::Action::Reader(Action::CopySection(Some(index)));
        div()
            .absolute()
            .left(gpui::px(column.x))
            .top(gpui::px(top + row as f32 * column.line))
            .h(gpui::px(column.line))
            .pl(end + px(8.))
            .pr(px(8.))
            .flex()
            .items_center()
            .group("reader-section")
            .child(
                kit::icon_btn(("reader-section-copy", index), "copy", "Copy section (⇧⌘C)", copy, cx)
                    .opacity(0.)
                    .group_hover("reader-section", |s| s.opacity(1.))
                    .focus(|s| kit::ring_clear(s.opacity(1.))),
            )
            .into_any_element()
    }
}

struct Part {
    id: (usize, usize),
    first: bool,
    x: f32,
    y: f32,
    width: f32,
    height: f32,
}

pub(super) fn body<T: Desk>(ui: &Ui, open: &Open, prose: &Prose, window: &Window, cx: &mut Context<T>) -> Div {
    let (text, face) = (&open.text, super::face(ui));
    let galley = &text.galley;
    let from = text.sight.top - text.sight.head;
    let seen = from - SPARE..from + text.sight.height + SPARE;
    let sheet = Sheet { ui, open, prose, press: Press::new(window, &face, galley.scale()), seen: seen.clone() };
    let mut drawn = Drawn::default();
    for index in galley.within(seen.start, seen.end) {
        sheet.piece(index, &mut drawn, cx);
    }
    let Drawn { under, written, texts, over } = drawn;
    let origin = text.origin.clone();
    let paper = canvas(
        move |bounds, window, _| {
            origin.set(bounds.origin);
            let moved = |text: Bounds<Pixels>| Bounds::new(text.origin + bounds.origin, text.size);
            texts.into_iter().map(|text| window.insert_hitbox(moved(text), HitboxBehavior::Normal)).collect::<Vec<_>>()
        },
        move |bounds, texts, window, cx| {
            for text in &texts {
                window.set_cursor_style(CursorStyle::IBeam, text);
            }
            for plate in under {
                let placed = Bounds::new(plate.bounds.origin + bounds.origin, plate.bounds.size);
                let mut quad = fill(placed, plate.ground.map_or(kit::clear(), rgb)).corner_radii(gpui::px(plate.radius));
                if let Some(border) = plate.border {
                    quad = quad.border_widths(px(1.)).border_color(rgb(border));
                }
                window.paint_quad(quad);
            }
            for Written { at, height, line } in written {
                let _ = line.paint(at + bounds.origin, gpui::px(height), window, cx);
            }
        },
    );
    div()
        .w_full()
        .pl(px(text.frame.gutter))
        .child(
            div()
                .id("reader-prose")
                .relative()
                .w_full()
                .h(gpui::px(galley.height()))
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, event: &MouseDownEvent, window, cx| press(app, event, window, cx)),
                )
                .child(paper.absolute().size_full())
                .children(over),
        )
}

fn nearest(line: &ShapedLine, x: Pixels) -> usize {
    let at = line.closest_index_for_x(x);
    let last = line.text.grapheme_indices(true).next_back().map_or(0, |(last, _)| last);
    if at == line.len() && x - line.x_for_index(last) < line.width - x { last } else { at }
}

pub(crate) fn press<T: Desk>(app: &mut T, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<T>) {
    view::focus(app.ui(), window);
    let press = match hit(app.ui(), window, event.position, None, Unit::of(event.click_count)) {
        Some(spot) => diff_select::Action::Press {
            column: diff_select::Column::Prose,
            spot,
            clicks: event.click_count,
            extend: event.modifiers.shift,
        },
        None => diff_select::Action::Clear,
    };
    app.dispatch(view::Action::Text(press), window, cx);
}

pub(crate) fn point_of(ui: &Ui, window: &Window, unit: usize, at: usize) -> Option<Point<Pixels>> {
    let open = ui.reader.open.as_ref()?;
    let (prose, galley) = (open.prose()?, &open.text.galley);
    let held = prose.units.get(unit)?;
    let column = galley.laid(held.piece)?.columns.get(unit - prose.pieces[held.piece].units.start)?;
    let (top, height) = galley.place(prose, unit, at)?;
    let row = column.row_of(at);
    let range = column.range(&held.words.text, row);
    let press = Press::new(window, &super::face(ui), galley.scale());
    let line = press.line(&held.words, held.role, range.clone(), None);
    let x = column.x + column.hang(row) + shifted(column, f32::from(line.width)) + across(&press, &held.words.text[range.clone()], &line, at - range.start);
    Some(open.text.origin.get() + point(gpui::px(x), gpui::px(top + height / 2.)))
}

fn hit(ui: &Ui, window: &Window, position: Point<Pixels>, only: Option<usize>, by: Unit) -> Option<Spot> {
    let open = ui.reader.open.as_ref()?;
    let (prose, text) = (open.prose()?, &open.text);
    let at = position - text.origin.get();
    let (x, y) = (f32::from(at.x), f32::from(at.y));
    let galley = &text.galley;
    let index = match only {
        Some(unit) => prose.units.get(unit)?.piece,
        None => galley.at(y),
    };
    let (piece, laid, top) = (prose.pieces.get(index)?, galley.laid(index)?, galley.top(index));
    if only.is_none() && !(top..top + laid.height).contains(&y) {
        return None;
    }
    let column = match only {
        Some(unit) => unit - piece.units.start,
        None => laid.columns.iter().rposition(|column| column.x - column.width.min(12.) <= x).unwrap_or(0),
    };
    let (row, column) = (piece.units.start + column, laid.columns.get(column)?);
    let unit = prose.units.get(row)?;
    let (words, whole) = (&unit.words, unit.words.text.len());
    if only.is_some() && y < top {
        return Some(Spot { row, at: 0 });
    }
    if only.is_some() && y >= top + laid.height {
        return Some(Spot { row, at: whole });
    }
    let nth = column.row_at(y - top);
    let range = column.range(&words.text, nth);
    let press = Press::new(window, &super::face(ui), galley.scale());
    let line = press.line(words, unit.role, range.clone(), None);
    let x = gpui::px(x - column.x - column.hang(nth) - shifted(column, f32::from(line.width)));
    let (shown, nearest) = match by {
        Unit::Character => (nearest(&line, x), true),
        Unit::Word | Unit::Line => (line.index_for_x(x).unwrap_or(line.len()), false),
    };
    let at = range.start + stored_at(&words.text[range.clone()], shown, galley.scale().tab, nearest);
    Some(Spot { row, at: words.text.floor_char_boundary(at.min(whole)) })
}

pub(crate) fn dragged(ui: &Ui, window: &Window, position: Point<Pixels>, unit: usize) -> Option<(Spot, Edge)> {
    let view = ui.reader.open.as_ref()?.text.scroll.bounds();
    let edge = match position.y {
        y if y < view.top() => Edge::Above,
        y if y >= view.bottom() => Edge::Below,
        _ => Edge::Inside,
    };
    let inside = point(position.x, position.y.max(view.top()).min(view.bottom() - px(1.)));
    Some((hit(ui, window, inside, Some(unit), Unit::Character)?, edge))
}

pub(crate) fn rolled(ui: &Ui, unit: usize, edge: Edge) -> Option<Spot> {
    let open = ui.reader.open.as_ref()?;
    let (prose, text) = (open.prose()?, &open.text);
    let held = prose.units.get(unit)?;
    let (piece, galley) = (held.piece, &text.galley);
    let column = galley.laid(piece)?.columns.get(unit - prose.pieces[piece].units.start)?;
    let (start, height) = (text.sight.head + galley.top(piece) + column.y, text.sight.height);
    let top = text.top();
    let wanted = match edge {
        Edge::Above if start < top => top - column.line,
        Edge::Below if start + column.height() > top + height => top + column.line,
        _ => return None,
    };
    let wanted = wanted.clamp(0., f32::from(text.scroll.max_offset().height));
    text.set_top(wanted);
    let reached = if edge == Edge::Above { wanted } else { wanted + height - 1. };
    let row = column.row_at(reached - start + column.y);
    let range = column.range(&held.words.text, row);
    Some(Spot { row: unit, at: if edge == Edge::Above { range.start } else { range.end } })
}

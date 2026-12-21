use super::{
    Action, Look,
    article::{Align, Cutout, Note, Passage, Style, To, Words},
    breaks::{self, Cluster},
    galley::{Column, Galley, Laid, SIGN, Scale, Setter},
    pieces::{Form, Holder, Inset, Marker, Panel, Piece, Prose, Role},
    state::Open,
    steer::Frame,
    target::{self, Target},
};
use crate::{
    diff_doc::Kind,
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
    AnyElement, BorderStyle, Bounds, Context, CursorStyle, Div, Font, FontStyle, FontWeight, HitboxBehavior, MouseButton, MouseDownEvent, Pixels, Point,
    ScrollHandle, ShapedLine, SharedString, StrikethroughStyle, TextRun, UnderlineStyle, Window, canvas, div, fill, point, prelude::*, rgb, size,
};
use std::{cell::Cell, collections::BTreeMap, ops::Range, rc::Rc};
use unicode_segmentation::UnicodeSegmentation;

pub(super) const SPARE: f32 = 240.;
const APART: f32 = 0.9999;

pub(super) fn scale(look: &Look, face: &Face, frame: &Frame, margin: f32) -> Scale {
    let zoom = zoom();
    let wide = ((frame.width - frame.gutter - margin) * zoom).max(1.);
    Scale {
        body: (look.body().size + frame.larger) * zoom,
        code: face.size as f32 * zoom,
        code_line: (face.line() * zoom).round(),
        cell: frame.cell * zoom,
        tab: face.tab,
        measure: (frame.measure * zoom).min(wide),
        wide,
        zoom,
        numbers: look.numbers,
        margin: (frame.margin * zoom).round(),
        beyond: (frame.beyond * zoom).floor(),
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
        if style.code || style.raw || matches!(role, Role::Code | Role::Raw | Role::Fixed) {
            font.family = self.mono.clone();
        }
        if matches!(role, Role::Heading(_) | Role::Head | Role::Label | Role::Tag | Role::Value | Role::Kicker | Role::Pull) {
            font.weight = FontWeight::SEMIBOLD;
        }
        if style.strong || role == Role::Title {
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
            let link = links.get(link_at).filter(|link| link.range.start <= from);
            let (linked, cited) = (link.is_some(), link.is_some_and(|link| matches!(link.to, To::Cite(_))));
            let token = colours.get(colour_at).filter(|(held, _)| held.start <= from).map(|(_, token)| *token);
            let base = inks.map_or(palette().text, |inks| inks.base);
            let ink = match () {
                _ if focus.iter().any(|hit| hit.start <= from && hit.end > from) => palette().find_current_ink,
                _ if cited && style.slanted => palette().text_3,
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
                underline: (linked && !cited).then(|| line(ink)),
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

fn placed(layout: &gpui::LineLayout) -> Vec<(usize, f32)> {
    layout.runs.iter().flat_map(|run| &run.glyphs).map(|glyph| (glyph.index, f32::from(glyph.position.x))).collect()
}

impl Press<'_> {
    fn lines<'t>(&self, words: &'t Words, role: Role) -> Vec<(usize, &'t str, Vec<f32>)> {
        let runs = self.runs(words, role, &(0..words.text.len()), None);
        let size = gpui::px(self.scale.size(role));
        let Ok(lines) = self.window.text_system().shape_text(words.text.clone().into(), size, &runs, None, None) else { return Vec::new() };
        let mut start = 0;
        let lines = lines.iter().filter_map(|line| {
            let from = start;
            start += line.len() + 1;
            let (text, glyphs) = (words.text.get(from..from + line.len())?, placed(&line.unwrapped_layout));
            let ends = glyphs.iter().skip(1).map(|(_, x)| *x).chain([f32::from(line.unwrapped_layout.width)]);
            let widths = glyphs.iter().zip(ends).map(|((at, x), end)| (*at, end - x));
            Some((from, text, breaks::reach(text, widths)))
        });
        lines.collect()
    }
}

impl Setter for Press<'_> {
    fn breaks(&self, words: &Words, role: Role, width: f32) -> Vec<usize> {
        let mut cuts = Vec::new();
        for (from, text, reach) in self.lines(words, role) {
            cuts.extend((from > 0).then_some(from));
            cuts.extend(breaks::cuts(text, &reach, width).into_iter().map(|at| from + at));
        }
        cuts
    }

    fn widths(&self, words: &Words, role: Role) -> (f32, f32) {
        let lines = self.lines(words, role);
        let widths = lines.iter().map(|(_, text, reach)| (reach[text.len()], breaks::longest(text, reach)));
        widths.fold((0., 0.), |most, held| (most.0.max(held.0), most.1.max(held.1)))
    }
}

struct Plate {
    bounds: Bounds<Pixels>,
    ground: Option<u32>,
    border: Option<u32>,
    dashed: bool,
    radius: f32,
}

fn plate(x: f32, y: f32, width: f32, height: f32, ground: u32) -> Plate {
    let bounds = Bounds::new(point(gpui::px(x), gpui::px(y)), size(gpui::px(width.max(0.)), gpui::px(height.max(0.))));
    Plate { bounds, ground: Some(ground), border: None, dashed: false, radius: 0. }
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

struct Row<'a> {
    text: &'a str,
    line: ShapedLine,
    bent: Option<Vec<Cluster>>,
    tab: usize,
}

impl<'a> Row<'a> {
    fn new(press: &Press, words: &'a Words, role: Role, range: Range<usize>, inks: Option<&Inks>) -> Self {
        let line = press.line(words, role, range.clone(), inks);
        let bent = if line.text.is_ascii() { None } else { breaks::clusters(&line.text, f32::from(line.width), &placed(&line)) };
        Self { text: words.text.get(range).unwrap_or_default(), line, bent, tab: press.scale.tab }
    }

    fn shown(&self, at: usize) -> usize {
        crate::diff_text::shown_at(self.text, at, self.tab)
    }

    fn across(&self, at: usize) -> f32 {
        let at = self.shown(at);
        self.bent.as_ref().map_or_else(|| f32::from(self.line.x_for_index(at)), |bent| breaks::place(bent, at))
    }

    fn spans(&self, range: &Range<usize>) -> Vec<Range<f32>> {
        match &self.bent {
            Some(bent) => breaks::spans(bent, &(self.shown(range.start)..self.shown(range.end))),
            None => vec![self.across(range.start)..self.across(range.end)],
        }
    }

    fn width(&self) -> f32 {
        let end = self.text.trim_end().len();
        if self.bent.is_some() || end == self.text.len() { f32::from(self.line.width) } else { self.across(end) }
    }

    fn at(&self, x: f32, by: Unit) -> usize {
        let character = by == Unit::Character;
        let shown = match (&self.bent, character) {
            (Some(bent), true) => breaks::nearest(bent, x),
            (Some(bent), false) => breaks::letter(bent, x),
            (None, true) => nearest(&self.line, gpui::px(x)),
            (None, false) => self.line.index_for_x(gpui::px(x)).unwrap_or(self.line.len()),
        };
        stored_at(self.text, shown, self.tab, character)
    }
}

fn written(to: &str, from: &std::path::Path) -> String {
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

impl Open {
    fn told(&self, to: &To) -> String {
        if let (Some(told), To::Cite(_) | To::Source(_)) = (self.telling(), to) {
            return told.tip(to).unwrap_or_default();
        }
        match to {
            To::Cite(_) => String::new(),
            To::Written(to) => written(to, self.page.as_ref().map_or(std::path::Path::new(""), |page| &page.file.path)),
            To::Fold(file) => self.chapter().map(|chapter| chapter.fold_tip(*file)).unwrap_or_default(),
            To::Source(source) => self.chapter().and_then(|chapter| chapter.source_tip(*source)).unwrap_or_default(),
        }
    }
}

struct Sheet<'a> {
    ui: &'a Ui,
    open: &'a Open,
    prose: &'a Prose,
    press: Press<'a>,
    seen: Range<f32>,
}

fn cutout_ink(cutout: Cutout) -> u32 {
    match cutout {
        Cutout::Key | Cutout::Pull => palette().accent,
        Cutout::Example => palette().remote,
        Cutout::Inference => palette().tag,
        Cutout::Gap => palette().modified,
        Cutout::Aside => palette().text_2,
    }
}

fn cutout_icon(cutout: Cutout) -> Option<&'static str> {
    match cutout {
        Cutout::Key => Some("star"),
        Cutout::Example => Some("crosshair"),
        Cutout::Inference => Some("search"),
        Cutout::Gap => Some("alert"),
        Cutout::Pull | Cutout::Aside => None,
    }
}

impl Sheet<'_> {
    fn panel(&self, panel: &Panel, page: &mut Drawn) {
        let (galley, scale) = (&self.open.text.galley, &self.press.scale);
        let (Some(first), Some(last)) = (self.prose.pieces.get(panel.pieces.start), panel.pieces.end.checked_sub(1)) else { return };
        let (left, width) = scale.holds(self.prose, panel);
        let top = galley.top(panel.pieces.start) - scale.lead(first);
        let bottom = galley.top(last) + galley.tall(last) + scale.tail(&self.prose.pieces[last]);
        if bottom < self.seen.start || top > self.seen.end {
            return;
        }
        let (height, zoom, bar) = (bottom - top, scale.zoom, 3. * scale.zoom);
        let whole = Plate { radius: RADIUS * zoom, ..plate(left, top, width, height, palette().panel) };
        let Holder::Cutout(cutout) = panel.holder else {
            page.under.push(Plate { ground: Some(palette().raised), border: Some(palette().line_strong), ..whole });
            return;
        };
        let ink = cutout_ink(cutout);
        match cutout {
            Cutout::Pull => page.under.push(plate(left, top + bar, bar, height - bar * 2., ink)),
            Cutout::Key => {
                page.under.push(Plate { radius: 0., ..whole });
                page.under.push(plate(left, top, width, bar, ink));
            }
            Cutout::Example | Cutout::Aside => page.under.push(Plate { border: Some(palette().line), ..whole }),
            Cutout::Inference | Cutout::Gap => page.under.push(Plate { ground: None, border: Some(ink), dashed: true, ..whole }),
        }
        if let Some(icon) = cutout_icon(cutout) {
            let side = 14. * zoom;
            let right = left + width - scale.body * 1.2 - side;
            let icon = kit::icon(icon).absolute().left(gpui::px(right)).top(gpui::px(galley.top(panel.pieces.start) + (scale.line(Role::Tag) - side) / 2.));
            page.over.push(icon.size(px(14.)).text_color(rgb(ink)).into_any_element());
        }
    }

    fn ink(&self, piece: &Piece, role: Role) -> u32 {
        let quoted = piece.insets.iter().rev().find_map(|inset| match inset {
            Inset::Quote { note, .. } => Some(*note),
            Inset::List(_) | Inset::Panel(_) => None,
        });
        match role {
            Role::Label => quoted.flatten().map_or(palette().text_2, note_ink),
            Role::Tag => {
                let within = |panel: &&Panel| panel.pieces.start == self.prose.units.get(piece.units.start).map_or(usize::MAX, |unit| unit.piece);
                match self.prose.panels.iter().find(within).map(|panel| panel.holder) {
                    Some(Holder::Cutout(cutout)) => cutout_ink(cutout),
                    _ => palette().text_2,
                }
            }
            Role::Kicker => palette().accent,
            Role::Heading(6) | Role::Caption | Role::Standfirst | Role::Under => palette().text_2,
            Role::Raw | Role::Aside | Role::Name => palette().text_3,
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
            let colours = if role == Role::Code { self.colours(index, column, row) } else { None };
            let inks = Inks { base: self.ink(piece, role), focus: &focus, colours: colours.as_deref() };
            let set = Row::new(&self.press, words, role, range.clone(), Some(&inks));
            let x = column.x + column.hang(row) + shifted(column, set.width());
            let top = y + row as f32 * column.line;
            let within = |held: &Range<usize>| {
                let (from, to) = (held.start.max(range.start), held.end.min(range.end));
                let spans = if from < to { set.spans(&(from - range.start..to - range.start)) } else { Vec::new() };
                spans.into_iter().map(move |span| (x + span.start, x + span.end))
            };
            let size = self.press.scale.size(role);
            let cited = words.links.iter().filter(|link| role != Role::Aside && matches!(link.to, To::Cite(at) if self.open.telling().is_some_and(|told| told.opened(at))));
            for (from, to) in cited.flat_map(|link| within(&link.range)) {
                let chip = plate(from - 2. * self.press.scale.zoom, top + 2., to - from + 4. * self.press.scale.zoom, column.line - 4., palette().text_selection);
                drawn.under.push(Plate { radius: 4. * self.press.scale.zoom, ..chip });
            }
            for (from, to) in words.styles.iter().filter(|(_, style)| style.code || (style.picture && role != Role::Caption)).flat_map(|(held, _)| within(held)) {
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
                for (span, (from, to)) in within(&link.range).enumerate() {
                    let first = span == 0 && link.range.start >= range.start;
                    let part = Part { id: (index, nth), place: (row, span), first, x: from, y: top, width: to - from, height: column.line };
                    drawn.over.push(self.link(part, &link.to, cx));
                }
            }
            drawn.written.push(Written { at: point(gpui::px(x), gpui::px(top)), height: column.line, line: set.line });
        }
    }

    fn passage(&self, unit: usize, passage: &Passage, laid: &Laid, top: f32, drawn: &mut Drawn) {
        let (Some(column), scale) = (laid.columns.first(), &self.press.scale) else { return };
        let digits = scale.digits(passage);
        for row in column.row_at(self.seen.start - top)..=column.row_at(self.seen.end - top) {
            let (nth, start) = column.line_of(row);
            let Some((kind, number)) = passage.rows.get(nth) else { continue };
            let y = top + column.y + row as f32 * column.line;
            if let Some(ground) = view::diff_background(*kind) {
                drawn.under.push(plate(laid.left + scale.zoom, y, laid.width - scale.zoom * 2., column.line, ground));
            }
            if column.range(&self.prose.units[unit].words.text, row).start != start {
                continue;
            }
            let sign = match kind {
                Kind::Added => "+",
                Kind::Deleted => "−",
                _ => " ",
            };
            let number = number.filter(|_| scale.numbers).map(|number| number.to_string()).unwrap_or_default();
            let words = Words::plain(&format!("{number:>digits$} {sign}"));
            let inks = Inks { base: palette().text_3, focus: &[], colours: None };
            let line = self.press.line(&words, Role::Code, 0..words.text.len(), Some(&inks));
            let x = column.x - (digits + SIGN + 1) as f32 * scale.cell;
            drawn.written.push(Written { at: point(gpui::px(x), gpui::px(y)), height: column.line, line });
        }
    }

    fn link<T: Desk>(&self, part: Part, to: &To, cx: &mut Context<T>) -> AnyElement {
        let ((unit, nth), (row, span)) = (part.id, part.place);
        let chosen = self.open.text.link == Some(part.id);
        let (pressed, activated) = (to.clone(), to.clone());
        div()
            .id(SharedString::from(format!("reader-link-{unit}-{nth}-{row}-{span}")))
            .absolute()
            .left(gpui::px(part.x - 1.))
            .top(gpui::px(part.y))
            .w(gpui::px(part.width + 1.))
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
            .tooltip(kit::tip(self.open.told(to)))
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

    fn markers<T: Desk>(&self, piece: &Piece, top: f32, drawn: &mut Drawn, cx: &mut Context<T>) {
        let scale = &self.press.scale;
        let line = scale.line(Role::Body);
        for (depth, marker) in &piece.markers {
            let end = scale.start(self.prose, piece, depth + 1);
            let start = scale.start(self.prose, piece, *depth);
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
                Marker::Step(number) => {
                    let side = (scale.body * 1.75).round();
                    let y = top + ((line - side) / 2.).round();
                    drawn.under.push(Plate { border: Some(palette().accent), ground: None, radius: side / 2., ..plate(start, y, side, side, palette().panel) });
                    let words = Words::plain(&number.to_string());
                    let inks = Inks { base: palette().accent, focus: &[], colours: None };
                    let shaped = self.press.line(&words, Role::Tag, 0..words.text.len(), Some(&inks));
                    let x = start + (side - f32::from(shaped.width)) / 2.;
                    drawn.written.push(Written { at: point(gpui::px(x), gpui::px(top)), height: line, line: shaped });
                }
                Marker::Done(done) => {
                    let side = 14. * scale.zoom;
                    let mark = kit::checkbox(*done).absolute().left(gpui::px(end - scale.body * 0.5 - side)).top(gpui::px(top + ((line - side) / 2.).round()));
                    drawn.over.push(mark.into_any_element());
                }
                Marker::File { file, status, open } => {
                    let fold = view::Action::Reader(Action::Follow(To::Fold(*file)));
                    let mark = div()
                        .id(("reader-fold-file", *file))
                        .absolute()
                        .left(gpui::px(start))
                        .top(gpui::px(top))
                        .h(gpui::px(line))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .cursor_pointer()
                        .child(kit::icon(if *open { "chevron-down" } else { "chevron-right" }).size(px(14.)).text_color(rgb(palette().text_3)))
                        .child(kit::badge(status))
                        .on_click(cx.listener(move |app, _, w, cx| app.dispatch(fold.clone(), w, cx)));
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
            let bar = plate(scale.start(self.prose, piece, depth), top - gap, 3. * scale.zoom, height + gap, note.map_or(palette().line_strong, note_ink));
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

    fn piece<T: Desk>(&self, index: usize, page: &mut Drawn, slides: &mut BTreeMap<usize, Slide>, cx: &mut Context<T>) {
        let galley = &self.open.text.galley;
        let (Some(piece), Some(laid)) = (self.prose.pieces.get(index), galley.laid(index)) else { return };
        let (top, height, zoom) = (galley.top(index), laid.height, self.press.scale.zoom);
        if self.open.cited().is_some_and(|cited| cited.meets(&piece.lines)) {
            page.under.push(plate(laid.left - zoom * 8., top - zoom * 2., laid.room + zoom * 16., height + zoom * 4., super::sheet::tinted(None)));
        }
        self.mark(piece, top, height, page);
        self.bars(piece, top, height, page);
        self.markers(piece, top, page, cx);
        let drawn = match galley.slid(self.prose, index) {
            Some((grid, room)) => {
                let whole = Bounds::new(point(gpui::px(laid.left), gpui::px(top)), size(gpui::px(laid.width), gpui::px(0.)));
                let slide = slides.entry(grid).or_insert_with(|| Slide { whole, room, drawn: Drawn::default() });
                slide.whole.size.height = gpui::px(top + height) - slide.whole.origin.y;
                &mut slide.drawn
            }
            None => page,
        };
        let raw = self.prose.units.get(piece.units.start).is_some_and(|unit| unit.role == Role::Raw);
        match piece.form {
            Form::Text | Form::Lines | Form::Fixed => {}
            Form::Opener => {
                drawn.under.push(plate(laid.left, (top + zoom).round(), laid.width, zoom.max(1.), palette().line_strong));
                drawn.under.push(plate(laid.left, top, self.press.scale.body * 3.4, height, palette().accent));
            }
            Form::Fact => {
                drawn.under.push(plate(laid.left, top - (self.press.scale.body * 0.55).round(), laid.width, zoom.max(1.), palette().line_strong));
            }
            Form::Rule => drawn.under.push(plate(laid.left, top, laid.width, height, palette().line_strong)),
            Form::Code | Form::Excerpt | Form::Picture => {
                let held = raw || piece.insets.iter().any(|inset| matches!(inset, Inset::Panel(_)));
                let ground = plate(laid.left, top, laid.width, height, if held { palette().canvas } else { palette().panel });
                drawn.under.push(Plate { border: Some(palette().line), radius: RADIUS * zoom, ..ground });
            }
            Form::Row { row, .. } => {
                let line = if row == 0 { palette().line_strong } else { palette().line };
                drawn.under.push(plate(laid.left, top + height - laid.rail - zoom, laid.width, zoom, line));
            }
        }
        if piece.form == Form::Picture {
            let side = 14. * zoom;
            let icon = kit::icon("file").absolute().left(gpui::px(laid.left + 12. * zoom)).top(gpui::px(top + ((height - side) / 2.).round()));
            drawn.over.push(icon.into_any_element());
        }
        if let Some(passage) = self.prose.passages.get(&piece.units.start).filter(|_| piece.form == Form::Excerpt) {
            self.passage(piece.units.start, passage, laid, top, drawn);
        }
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
                kit::icon_btn(("reader-section-copy", index), "copy", self.open.copied(), copy, cx)
                    .opacity(0.)
                    .group_hover("reader-section", |s| s.opacity(1.))
                    .focus(|s| kit::ring_clear(s.opacity(1.))),
            )
            .into_any_element()
    }
}

struct Slide {
    whole: Bounds<Pixels>,
    room: f32,
    drawn: Drawn,
}

struct Part {
    id: (usize, usize),
    place: (usize, usize),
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
    let (mut drawn, mut slides) = (Drawn::default(), BTreeMap::new());
    prose.panels.iter().for_each(|panel| sheet.panel(panel, &mut drawn));
    for index in galley.within(seen.start, seen.end) {
        sheet.piece(index, &mut drawn, &mut slides, cx);
    }
    let below = from + text.sight.height;
    let slides = slides.into_iter().filter_map(|(grid, slide)| Some(slid(grid, slide, below, text.slides.get(&grid)?))).collect::<Vec<_>>();
    let (paper, over) = paper(drawn, Some(text.origin.clone()));
    let beyond = gpui::px(-galley.scale().beyond);
    div()
        .w_full()
        .pl(px(text.frame.gutter))
        .child(
            div()
                .id("reader-prose")
                .relative()
                .w_full()
                .h(gpui::px(galley.height()))
                .child(div().absolute().top_0().bottom_0().left(beyond).right(beyond).on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|app, event: &MouseDownEvent, window, cx| press(app, event, window, cx)),
                ))
                .child(paper)
                .children(over)
                .children(slides.into_iter().flatten()),
        )
}

fn slid(grid: usize, slide: Slide, below: f32, handle: &ScrollHandle) -> [AnyElement; 2] {
    let Slide { whole, room, drawn } = slide;
    let (paper, over) = paper(drawn, None);
    let page = div().absolute().left(-whole.origin.x).top(-whole.origin.y).w(whole.right()).h(whole.bottom()).child(paper).children(over);
    let height = whole.size.height.min(gpui::px(below) - whole.origin.y).max(Pixels::ZERO);
    let mut window = div()
        .id(("reader-table", grid))
        .absolute()
        .left(whole.origin.x)
        .top(whole.origin.y)
        .w(gpui::px(room))
        .h(height)
        .overflow_x_scroll()
        .track_scroll(handle)
        .child(div().relative().w(whole.size.width).h(whole.size.height).child(page));
    window.style().restrict_scroll_to_axis = Some(true);
    [window.into_any_element(), kit::scrollbar(("reader-table-bar", grid), handle).horizontal().into_any_element()]
}

fn paper(drawn: Drawn, origin: Option<Rc<Cell<Point<Pixels>>>>) -> (AnyElement, Vec<AnyElement>) {
    let Drawn { under, written, texts, over } = drawn;
    let paper = canvas(
        move |bounds, window, _| {
            if let Some(origin) = &origin {
                origin.set(bounds.origin);
            }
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
                    quad.border_style = if plate.dashed { BorderStyle::Dashed } else { BorderStyle::Solid };
                }
                window.paint_quad(quad);
            }
            for Written { at, height, line } in written {
                let _ = line.paint(at + bounds.origin, gpui::px(height), gpui::TextAlign::Left, None, window, cx);
            }
        },
    );
    (paper.absolute().size_full().into_any_element(), over)
}

fn nearest(line: &ShapedLine, x: Pixels) -> usize {
    let at = line.closest_index_for_x(x);
    let last = line.text.grapheme_indices(true).next_back().map_or(0, |(last, _)| last);
    if at == line.len() && x - line.x_for_index(last) < line.width - x { last } else { at }
}

pub(crate) fn press<T: Desk>(app: &mut T, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<T>) {
    view::focus(app.ui(), window, cx);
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

pub(crate) fn overrun(ui: &Ui, window: &Window) -> Option<String> {
    let open = ui.reader.open.as_ref()?;
    let (prose, galley) = (open.prose()?, &open.text.galley);
    let press = Press::new(window, &super::face(ui), galley.scale());
    let units = prose.units.iter().enumerate().filter(|(_, unit)| !matches!(unit.role, Role::Code | Role::Raw | Role::Fixed));
    let columns = units.filter_map(|(index, unit)| Some((unit, galley.laid(unit.piece)?.columns.get(index - prose.pieces[unit.piece].units.start)?)));
    let mut rows = columns.flat_map(|(unit, column)| (0..column.rows()).map(move |row| (unit, column, column.range(&unit.words.text, row))));
    rows.find_map(|(unit, column, range)| {
        let range = range.start..range.start + unit.words.text[range].trim_end().len();
        let width = f32::from(press.line(&unit.words, unit.role, range.clone(), None).width);
        (width > column.width + 2.).then(|| format!("{:?} is {width} wide in a column of {}", &unit.words.text[range], column.width))
    })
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
    let set = Row::new(&press, &held.words, held.role, range.clone(), None);
    let x = column.x + column.hang(row) + shifted(column, set.width()) + set.across(at - range.start) + open.text.slide(prose, held.piece);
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
        None => galley.under(x, y)?,
    };
    let x = x - text.slide(prose, index);
    let (piece, laid, top) = (prose.pieces.get(index)?, galley.laid(index)?, galley.top(index));
    if only.is_none() && !(top..top + laid.height).contains(&y) {
        return None;
    }
    let column = match only {
        Some(unit) => unit - piece.units.start,
        None if piece.form == Form::Fact => laid.columns.iter().rposition(|column| top + column.y <= y).unwrap_or(0),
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
    let set = Row::new(&press, words, unit.role, range.clone(), None);
    let at = range.start + set.at(x - column.x - column.hang(nth) - shifted(column, set.width()), by);
    Some(Spot { row, at: words.text.floor_char_boundary(at.min(whole)) })
}

fn unit_in(prose: &Prose, galley: &Galley, unit: usize, y: f32) -> usize {
    let run = prose.run(unit);
    if run.len() == 1 {
        return unit;
    }
    let piece = galley.at(prose, y).clamp(prose.units[run.start].piece, prose.units[run.end - 1].piece);
    prose.pieces[piece].units.start
}

pub(crate) fn dragged(ui: &Ui, window: &Window, position: Point<Pixels>, unit: usize) -> Option<(Spot, Edge)> {
    let open = ui.reader.open.as_ref()?;
    let view = open.text.scroll.bounds();
    let edge = match position.y {
        y if y < view.top() => Edge::Above,
        y if y >= view.bottom() => Edge::Below,
        _ => Edge::Inside,
    };
    let inside = point(position.x, position.y.max(view.top()).min(view.bottom() - px(1.)));
    let unit = unit_in(open.prose()?, &open.text.galley, unit, f32::from(inside.y - open.text.origin.get().y));
    Some((hit(ui, window, inside, Some(unit), Unit::Character)?, edge))
}

pub(crate) fn rolled(ui: &Ui, unit: usize, edge: Edge) -> Option<Spot> {
    let open = ui.reader.open.as_ref()?;
    let (prose, text) = (open.prose()?, &open.text);
    let galley = &text.galley;
    let column = |unit: usize| {
        let piece = prose.units.get(unit)?.piece;
        let column = galley.laid(piece)?.columns.get(unit - prose.pieces[piece].units.start)?;
        Some((text.sight.head + galley.top(piece), column))
    };
    let (line, run) = (column(unit).map_or(text.sight.line, |(_, column)| column.line), prose.run(unit));
    let first = column(run.start).map_or(0., |(start, column)| start + column.y);
    let last = column(run.end - 1).map_or(f32::MAX, |(start, column)| start + column.y + column.height());
    let (top, height) = (text.top(), text.sight.height);
    let wanted = match edge {
        Edge::Above if first < top => top - line,
        Edge::Below if last > top + height => top + line,
        _ => return None,
    };
    let wanted = wanted.clamp(0., f32::from(text.scroll.max_offset().y));
    text.set_top(wanted);
    let reached = if edge == Edge::Above { wanted } else { wanted + height - 1. };
    let unit = unit_in(prose, galley, unit, reached - text.sight.head);
    let (start, column) = column(unit)?;
    let range = column.range(&prose.units[unit].words.text, column.row_at(reached - start));
    Some(Spot { row: unit, at: if edge == Edge::Above { range.start } else { range.end } })
}

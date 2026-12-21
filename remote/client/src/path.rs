use std::collections::HashMap;

use gpui::{
    Bounds, ContentMask, FillOptions, FillRule, PaintedPath, PathBuilder, PathCurve, PathPaint,
    PathStyle, Pixels, Point, point, px, size,
};

type Corner = (u32, u32);

struct Segment {
    from: Point<f32>,
    to: Point<f32>,
    control: Option<Point<f32>>,
}

fn corner(at: Point<f32>) -> Corner {
    ((at.x + 0.).to_bits(), (at.y + 0.).to_bits())
}

fn pixels(at: Point<f32>) -> Point<Pixels> {
    point(px(at.x), px(at.y))
}

fn segment(curve: &PathCurve) -> Segment {
    let (from, to) = if curve.sign < 0. { (curve.p1, curve.p0) } else { (curve.p0, curve.p1) };
    let straight = curve.a.x == 0. && curve.a.y == 0.;
    let control = point(curve.p0.x + curve.b.x / 2., curve.p0.y + curve.b.y / 2.);
    Segment { from, to, control: (!straight).then_some(control) }
}

pub fn rebuild(paint: &PathPaint, curves: &[PathCurve]) -> Option<PaintedPath> {
    let segments: Vec<Segment> = curves.iter().map(segment).collect();
    let mut starting: HashMap<Corner, Vec<usize>> = HashMap::new();
    for (index, segment) in segments.iter().enumerate().rev() {
        starting.entry(corner(segment.from)).or_default().push(index);
    }
    let fill_rule = if paint.even_odd.as_bool() { FillRule::EvenOdd } else { FillRule::NonZero };
    let mut builder = PathBuilder::fill().with_style(PathStyle::Fill(FillOptions { fill_rule }));
    let mut used = vec![false; segments.len()];
    for first in 0..segments.len() {
        if used[first] {
            continue;
        }
        let start = segments[first].from;
        builder.move_to(pixels(start));
        let mut at = start;
        while let Some(next) = starting.get_mut(&corner(at)).and_then(Vec::pop) {
            used[next] = true;
            let segment = &segments[next];
            match segment.control {
                Some(control) => builder.curve_to(pixels(segment.to), pixels(control)),
                None => builder.line_to(pixels(segment.to)),
            }
            at = segment.to;
        }
        if corner(at) != corner(start) {
            return None;
        }
        builder.close();
    }
    let mask = paint.content_mask.bounds;
    let mask = ContentMask {
        bounds: Bounds {
            origin: point(px(mask.origin.x.0), px(mask.origin.y.0)),
            size: size(px(mask.size.width.0), px(mask.size.height.0)),
        },
    };
    Some(PaintedPath::new(builder.build().ok()?, 1., mask, paint.color))
}

#[path = "../../client/src/bytes.rs"]
mod bytes;
#[path = "../../client/src/path.rs"]
mod path;

use fk_remote_host::encode::encode_frame;
use fk_remote_protocol::{BatchKind, Binary, FrameHeader, decode};
use gpui::{
    Background, Bounds, ContentMask, FillOptions, FillRule, PaintedPath, PathBuilder, PathCurve,
    PathPaint, PathStyle, PathTile, Pixels, Point, Scene, point, px, rgb, size,
};

const NEGLIGIBLE: f32 = 0.001;

fn parts(path: &PaintedPath) -> (PathPaint, Vec<PathCurve>, Vec<PathTile>) {
    let (mut paints, mut curves, mut tiles) = (Vec::new(), Vec::new(), Vec::new());
    path.append_to(&mut paints, &mut curves, &mut tiles);
    (paints[0], curves, tiles)
}

fn listed(tile: &PathTile, curves: &[PathCurve]) -> Vec<PathCurve> {
    let start = tile.curve_start as usize;
    curves[start..start + tile.curve_count as usize].to_vec()
}

fn corners(tile: &PathTile) -> [Point<f32>; 5] {
    [tile.top_left, tile.bottom_right, tile.reference, tile.curves_top_left, tile.curves_bottom_right]
}

fn values(curve: &PathCurve) -> [f32; 8] {
    [curve.p0.x, curve.p0.y, curve.p1.x, curve.p1.y, curve.a.x, curve.a.y, curve.b.x, curve.b.y]
}

fn matches(curve: &PathCurve, other: &PathCurve) -> bool {
    curve.sign == other.sign
        && values(curve).iter().zip(values(other)).all(|(value, other)| (value - other).abs() < NEGLIGIBLE)
}

fn is_visible(curve: &PathCurve) -> bool {
    (curve.p1.x - curve.p0.x).abs().max((curve.p1.y - curve.p0.y).abs()) >= NEGLIGIBLE
}

fn unmatched(mut curves: Vec<PathCurve>, others: Vec<PathCurve>) -> Vec<PathCurve> {
    let mut extra = Vec::new();
    for other in others {
        match curves.iter().position(|curve| matches(curve, &other)) {
            Some(index) => drop(curves.swap_remove(index)),
            None => extra.push(other),
        }
    }
    curves.append(&mut extra);
    curves.retain(is_visible);
    curves
}

fn sent(original: &PaintedPath) -> (PathPaint, Vec<PathCurve>) {
    let mut scene = Scene::default();
    scene.insert_primitive(original.clone());
    scene.finish();
    let header = FrameHeader { number: 1, seq: 0, width: 260., height: 128., scale: 1. };
    let encoded = encode_frame(&scene, header);
    assert!(encoded.skipped.is_empty());
    let Ok(Binary::Frame(frame)) = decode(&encoded.bytes) else { panic!("not a frame") };
    assert_eq!(frame.batches.len(), 1);
    assert_eq!((frame.batches[0].kind, frame.batches[0].count), (BatchKind::Path, 1));
    let entry = frame.batches[0].paths().unwrap()[0];
    let curves = bytes::read_vec::<PathCurve>(entry.curves);
    assert_eq!(curves.len(), entry.curve_count as usize);
    (bytes::read_vec::<PathPaint>(entry.paint)[0], curves)
}

fn assert_same(name: &str, original: &PaintedPath, tolerance: f32) {
    let (sent_paint, sent_curves) = sent(original);
    let rebuilt = path::rebuild(&sent_paint, &sent_curves).unwrap_or_else(|| panic!("{name}: an outline is open"));
    let (paint, curves, tiles) = parts(original);
    let (rebuilt_paint, rebuilt_curves, rebuilt_tiles) = parts(&rebuilt);

    let mut distinct: Vec<PathCurve> = Vec::new();
    for curve in &curves {
        if !distinct.contains(curve) {
            distinct.push(*curve);
        }
    }
    assert_eq!(sent_curves, distinct, "{name}: a curve was sent twice or left out");
    assert_eq!(rebuilt_paint.bounds, paint.bounds, "{name}");
    assert_eq!(rebuilt_paint.content_mask, paint.content_mask, "{name}");
    assert_eq!(rebuilt_paint.color, paint.color, "{name}");
    assert_eq!(rebuilt_paint.even_odd.as_bool(), paint.even_odd.as_bool(), "{name}");

    assert!(!tiles.is_empty(), "{name}");
    assert_eq!(rebuilt_tiles.len(), tiles.len(), "{name}");
    for (tile, rebuilt_tile) in tiles.iter().zip(&rebuilt_tiles) {
        assert_eq!(rebuilt_tile.backdrop, tile.backdrop, "{name}");
        for (corner, rebuilt_corner) in corners(tile).into_iter().zip(corners(rebuilt_tile)) {
            let moved = (corner.x - rebuilt_corner.x).abs().max((corner.y - rebuilt_corner.y).abs());
            assert!(corner == rebuilt_corner || moved <= tolerance, "{name}: {tile:?} became {rebuilt_tile:?}");
        }
        let different = unmatched(listed(tile, &curves), listed(rebuilt_tile, &rebuilt_curves));
        assert!(different.is_empty(), "{name}: {tile:?} differs by {different:?}");
    }
}

fn mask() -> ContentMask<Pixels> {
    ContentMask { bounds: Bounds { origin: point(px(0.), px(100.)), size: size(px(260.), px(28.)) } }
}

fn yellow() -> Background {
    rgb(0xffcc00).into()
}

fn connector(scale: f32, dx: f32, dy: f32) -> PaintedPath {
    let from = point(px(200.3), px(100.));
    let to = point(from.x + px(dx), from.y + px(dy));
    let bend = px(dy * 0.7);
    let mut path = PathBuilder::stroke(px(2.));
    path.move_to(from);
    path.cubic_bezier_to(to, point(from.x, from.y + bend), point(to.x, to.y - bend));
    PaintedPath::new(path.build().unwrap(), scale, mask(), yellow())
}

fn star(corners: usize) -> Vec<Point<Pixels>> {
    (0..corners)
        .map(|corner| {
            let angle = (corner * 2) as f32 * std::f32::consts::TAU / corners as f32;
            point(px(100. + 40. * angle.sin()), px(114. - 40. * angle.cos()))
        })
        .collect()
}

#[test]
fn connectors_look_the_same_after_the_wire() {
    for scale in [1., 1.5, 2., 2.625] {
        for (dx, dy) in [(16., 14.), (-16., 14.), (48., 14.), (160., 17.), (-96., 13.5)] {
            assert_same(&format!("connector ({dx}, {dy}) at {scale}"), &connector(scale, dx, dy), 0.);
        }
    }
}

#[test]
fn filled_shapes_look_the_same_after_the_wire() {
    for scale in [1., 1.5, 2., 2.625] {
        for fill_rule in [FillRule::NonZero, FillRule::EvenOdd] {
            let filled = || PathBuilder::fill().with_style(PathStyle::Fill(FillOptions { fill_rule }));

            let mut path = filled();
            path.add_polygon(&star(5), true);
            let path = PaintedPath::new(path.build().unwrap(), scale, mask(), yellow());
            assert_same(&format!("star {fill_rule:?} at {scale}"), &path, NEGLIGIBLE);

            let mut path = filled();
            for inset in [0., 6.] {
                path.move_to(point(px(60. + inset), px(90. + inset)));
                path.line_to(point(px(120. - inset), px(90. + inset)));
                path.curve_to(point(px(60. + inset), px(140. - inset)), point(px(130. - inset), px(150. - inset)));
                path.close();
            }
            let path = PaintedPath::new(path.build().unwrap(), scale, mask(), yellow());
            assert_same(&format!("ring {fill_rule:?} at {scale}"), &path, NEGLIGIBLE);
        }
    }
}

#[test]
fn an_open_outline_is_refused() {
    let (paint, curves) = sent(&connector(2., 48., 14.));
    assert!(path::rebuild(&paint, &curves).is_some());
    for missing in 0..curves.len() {
        let mut curves = curves.clone();
        curves.remove(missing);
        assert!(path::rebuild(&paint, &curves).is_none(), "without curve {missing}");
    }
}

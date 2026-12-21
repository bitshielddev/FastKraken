use std::collections::HashSet;
use std::mem::size_of;

use fk_remote_protocol::{BatchKind, FrameEncoder, FrameHeader, SIZES, Sizes, append_path};
use gpui::{
    MonochromeSprite, PaintedPath, PathCurve, PathPaint, PolychromeSprite, PrimitiveBatch, Quad,
    Scene, Shadow, Underline,
};

const _: () = {
    assert!(size_of::<Quad>() == SIZES.quad as usize);
    assert!(size_of::<Shadow>() == SIZES.shadow as usize);
    assert!(size_of::<Underline>() == SIZES.underline as usize);
    assert!(size_of::<MonochromeSprite>() == SIZES.mono as usize);
    assert!(size_of::<PolychromeSprite>() == SIZES.poly as usize);
    assert!(size_of::<PathCurve>() == SIZES.path_curve as usize);
    assert!(size_of::<PathPaint>() == SIZES.path_paint as usize);
};

pub fn sizes() -> Sizes {
    Sizes {
        quad: size_of::<Quad>() as u32,
        shadow: size_of::<Shadow>() as u32,
        underline: size_of::<Underline>() as u32,
        mono: size_of::<MonochromeSprite>() as u32,
        poly: size_of::<PolychromeSprite>() as u32,
        path_curve: size_of::<PathCurve>() as u32,
        path_paint: size_of::<PathPaint>() as u32,
    }
}

#[derive(Default)]
pub struct Encoded {
    pub bytes: Vec<u8>,
    pub skipped: Vec<(&'static str, usize)>,
}

fn bytes_of<T: Copy>(items: &[T]) -> &[u8] {
    unsafe { std::slice::from_raw_parts(items.as_ptr() as *const u8, std::mem::size_of_val(items)) }
}

fn path_parts(path: &PaintedPath) -> (PathPaint, Vec<PathCurve>) {
    let (mut paints, mut curves, mut tiles) = (Vec::new(), Vec::new(), Vec::new());
    path.append_to(&mut paints, &mut curves, &mut tiles);
    let mut seen = HashSet::new();
    curves.retain(|curve| {
        seen.insert([
            curve.p0.x, curve.p0.y, curve.p1.x, curve.p1.y, curve.a.x, curve.a.y, curve.b.x, curve.b.y, curve.sign,
        ].map(f32::to_bits))
    });
    (paints[0], curves)
}

pub fn encode_frame(scene: &Scene, header: FrameHeader) -> Encoded {
    let mut frame = FrameEncoder::new(header);
    let mut skipped = Vec::new();
    for batch in scene.batches() {
        match batch {
            PrimitiveBatch::Shadows(range) => {
                frame.batch(BatchKind::Shadow, range.len(), bytes_of(&scene.shadows[range]));
            }
            PrimitiveBatch::Quads(range) => {
                frame.batch(BatchKind::Quad, range.len(), bytes_of(&scene.quads[range]));
            }
            PrimitiveBatch::Underlines(range) => {
                frame.batch(BatchKind::Underline, range.len(), bytes_of(&scene.underlines[range]));
            }
            PrimitiveBatch::MonochromeSprites { range, .. } => {
                let sprites = &scene.monochrome_sprites[range];
                frame.batch(BatchKind::MonochromeSprite, sprites.len(), bytes_of(sprites));
            }
            PrimitiveBatch::PolychromeSprites { range, .. } => {
                let sprites = &scene.polychrome_sprites[range];
                frame.batch(BatchKind::PolychromeSprite, sprites.len(), bytes_of(sprites));
            }
            PrimitiveBatch::Paths(range) => {
                let mut payload = Vec::new();
                let count = range.len();
                for path in &scene.paths[range] {
                    let (paint, curves) = path_parts(path);
                    append_path(&mut payload, bytes_of(&[paint]), bytes_of(&curves));
                }
                frame.batch(BatchKind::Path, count, &payload);
            }
            PrimitiveBatch::SubpixelSprites { range, .. } => skipped.push(("subpixel sprite", range.len())),
            PrimitiveBatch::Surfaces(range) => skipped.push(("surface", range.len())),
            PrimitiveBatch::NativeViews(range) => skipped.push(("native view", range.len())),
        }
    }
    Encoded { bytes: frame.finish(), skipped }
}

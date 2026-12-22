use std::borrow::Cow;
use std::fmt;

use lz4_flex::block::{compress_into, decompress_into, get_maximum_output_size};

use crate::SIZES;

const TILE: u8 = 1;
const REMOVE_TILE: u8 = 2;
const FRAME: u8 = 3;
const PACKED_FRAME: u8 = 4;

pub const LARGEST_MESSAGE: usize = 32 * 1024 * 1024;

pub const TILE_HEADER_BYTES: usize = 20;
pub const REMOVE_TILE_BYTES: usize = 8;
pub const FRAME_HEADER_BYTES: usize = 28;
pub const PACKED_FRAME_HEADER_BYTES: usize = 16;
pub const BATCH_HEADER_BYTES: usize = 12;

pub const FRAME_NUMBER_AT: usize = 4;
pub const FRAME_SEQ_AT: usize = 8;
pub const FRAME_WIDTH_AT: usize = 12;
pub const FRAME_SCALE_AT: usize = 20;
pub const FRAME_BATCHES_AT: usize = 24;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum TextureKind {
    Monochrome = 0,
    Polychrome = 1,
}

impl TextureKind {
    pub fn bytes_per_pixel(self) -> usize {
        match self {
            Self::Monochrome => 1,
            Self::Polychrome => 4,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Tile<'a> {
    pub id: u32,
    pub kind: TextureKind,
    pub is_image: bool,
    pub width: i32,
    pub height: i32,
    pub pixels: &'a [u8],
}

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq)]
#[repr(u8)]
pub enum BatchKind {
    Shadow = 1,
    Quad = 2,
    Path = 3,
    Underline = 4,
    MonochromeSprite = 5,
    PolychromeSprite = 6,
}

impl BatchKind {
    pub fn primitive_bytes(self) -> Option<usize> {
        let bytes = match self {
            Self::Shadow => SIZES.shadow,
            Self::Quad => SIZES.quad,
            Self::Path => return None,
            Self::Underline => SIZES.underline,
            Self::MonochromeSprite => SIZES.mono,
            Self::PolychromeSprite => SIZES.poly,
        };
        Some(bytes as usize)
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct FrameHeader {
    pub number: u32,
    pub seq: u32,
    pub width: f32,
    pub height: f32,
    pub scale: f32,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct Batch<'a> {
    pub kind: BatchKind,
    pub count: u32,
    pub payload: &'a [u8],
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct PathEntry<'a> {
    pub paint: &'a [u8],
    pub curve_count: u32,
    pub curves: &'a [u8],
}

#[derive(Clone, Debug, PartialEq)]
pub struct Frame<'a> {
    pub header: FrameHeader,
    pub batches: Vec<Batch<'a>>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Binary<'a> {
    Tile(Tile<'a>),
    RemoveTile(u32),
    Frame(Frame<'a>),
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum DecodeError {
    Truncated { needed: usize, left: usize },
    Trailing(usize),
    Reserved,
    UnknownMessage(u8),
    UnknownTexture(u8),
    UnknownBatch(u8),
    InvalidFlag(u8),
    TileSize { width: i32, height: i32, bytes: usize },
    BatchSize { kind: BatchKind, count: u32, bytes: usize },
    TooLarge(usize),
    Packing,
}

impl fmt::Display for DecodeError {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Truncated { needed, left } => write!(formatter, "{needed} bytes needed but {left} left"),
            Self::Trailing(bytes) => write!(formatter, "{bytes} bytes after the end of the message"),
            Self::Reserved => write!(formatter, "a reserved byte is not zero"),
            Self::UnknownMessage(kind) => write!(formatter, "unknown message kind {kind}"),
            Self::UnknownTexture(kind) => write!(formatter, "unknown texture kind {kind}"),
            Self::UnknownBatch(kind) => write!(formatter, "unknown batch kind {kind}"),
            Self::InvalidFlag(value) => write!(formatter, "{value} is not 0 or 1"),
            Self::TileSize { width, height, bytes } => {
                write!(formatter, "a {width} x {height} tile cannot have {bytes} bytes")
            }
            Self::BatchSize { kind, count, bytes } => {
                write!(formatter, "a batch of {count} {kind:?} cannot have {bytes} bytes")
            }
            Self::TooLarge(bytes) => write!(formatter, "a frame of {bytes} bytes is too large"),
            Self::Packing => write!(formatter, "a packed frame cannot be unpacked"),
        }
    }
}

impl std::error::Error for DecodeError {}

pub fn encode_tile(tile: &Tile) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(TILE_HEADER_BYTES + tile.pixels.len());
    bytes.extend_from_slice(&[TILE, tile.kind as u8, tile.is_image as u8, 0]);
    bytes.extend_from_slice(&tile.id.to_le_bytes());
    bytes.extend_from_slice(&tile.width.to_le_bytes());
    bytes.extend_from_slice(&tile.height.to_le_bytes());
    bytes.extend_from_slice(&(tile.pixels.len() as u32).to_le_bytes());
    bytes.extend_from_slice(tile.pixels);
    bytes
}

pub fn encode_remove_tile(id: u32) -> Vec<u8> {
    let mut bytes = Vec::with_capacity(REMOVE_TILE_BYTES);
    bytes.extend_from_slice(&[REMOVE_TILE, 0, 0, 0]);
    bytes.extend_from_slice(&id.to_le_bytes());
    bytes
}

pub struct FrameEncoder {
    bytes: Vec<u8>,
    batches: u32,
}

impl FrameEncoder {
    pub fn new(header: FrameHeader) -> Self {
        let mut bytes = Vec::with_capacity(FRAME_HEADER_BYTES);
        bytes.extend_from_slice(&[FRAME, 0, 0, 0]);
        bytes.extend_from_slice(&header.number.to_le_bytes());
        bytes.extend_from_slice(&header.seq.to_le_bytes());
        bytes.extend_from_slice(&header.width.to_le_bytes());
        bytes.extend_from_slice(&header.height.to_le_bytes());
        bytes.extend_from_slice(&header.scale.to_le_bytes());
        bytes.extend_from_slice(&0u32.to_le_bytes());
        Self { bytes, batches: 0 }
    }

    pub fn batch(&mut self, kind: BatchKind, count: usize, payload: &[u8]) {
        self.bytes.extend_from_slice(&[kind as u8, 0, 0, 0]);
        self.bytes.extend_from_slice(&(count as u32).to_le_bytes());
        self.bytes.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        self.bytes.extend_from_slice(payload);
        self.batches += 1;
    }

    pub fn finish(mut self) -> Vec<u8> {
        self.bytes[FRAME_BATCHES_AT..FRAME_HEADER_BYTES].copy_from_slice(&self.batches.to_le_bytes());
        self.bytes
    }
}

pub fn pack_frame(frame: &[u8]) -> Vec<u8> {
    let (head, rest) = frame.split_at(FRAME_WIDTH_AT);
    let mut packed = vec![0; PACKED_FRAME_HEADER_BYTES + get_maximum_output_size(rest.len())];
    packed[..FRAME_WIDTH_AT].copy_from_slice(head);
    packed[0] = PACKED_FRAME;
    packed[FRAME_WIDTH_AT..PACKED_FRAME_HEADER_BYTES].copy_from_slice(&(rest.len() as u32).to_le_bytes());
    let written = compress_into(rest, &mut packed[PACKED_FRAME_HEADER_BYTES..]).unwrap_or_default();
    packed.truncate(PACKED_FRAME_HEADER_BYTES + written);
    packed
}

pub fn frame_seq(message: &[u8]) -> Option<u32> {
    let is_frame = matches!(message.first(), Some(&(FRAME | PACKED_FRAME)));
    let seq = message.get(FRAME_SEQ_AT..FRAME_WIDTH_AT).filter(|_| is_frame)?;
    Some(u32::from_le_bytes(seq.try_into().ok()?))
}

pub fn unpack(message: &[u8]) -> Result<Cow<'_, [u8]>, DecodeError> {
    if message.first() != Some(&PACKED_FRAME) {
        return Ok(Cow::Borrowed(message));
    }
    let (head, packed) = message
        .split_at_checked(PACKED_FRAME_HEADER_BYTES)
        .ok_or(DecodeError::Truncated { needed: PACKED_FRAME_HEADER_BYTES, left: message.len() })?;
    let mut reader = Reader { bytes: &head[FRAME_WIDTH_AT..] };
    let length = (reader.u32()? as usize).saturating_add(FRAME_WIDTH_AT);
    if length > LARGEST_MESSAGE {
        return Err(DecodeError::TooLarge(length));
    }
    let mut frame = vec![0; length];
    frame[..FRAME_WIDTH_AT].copy_from_slice(&head[..FRAME_WIDTH_AT]);
    frame[0] = FRAME;
    match decompress_into(packed, &mut frame[FRAME_WIDTH_AT..]) {
        Ok(written) if written + FRAME_WIDTH_AT == length => Ok(Cow::Owned(frame)),
        _ => Err(DecodeError::Packing),
    }
}

pub fn append_path(payload: &mut Vec<u8>, paint: &[u8], curves: &[u8]) {
    let count = curves.len() / SIZES.path_curve as usize;
    payload.extend_from_slice(paint);
    payload.extend_from_slice(&(count as u32).to_le_bytes());
    payload.extend_from_slice(curves);
}

struct Reader<'a> {
    bytes: &'a [u8],
}

impl<'a> Reader<'a> {
    fn take(&mut self, needed: usize) -> Result<&'a [u8], DecodeError> {
        let (taken, rest) = self
            .bytes
            .split_at_checked(needed)
            .ok_or(DecodeError::Truncated { needed, left: self.bytes.len() })?;
        self.bytes = rest;
        Ok(taken)
    }

    fn array<const N: usize>(&mut self) -> Result<[u8; N], DecodeError> {
        let mut array = [0; N];
        array.copy_from_slice(self.take(N)?);
        Ok(array)
    }

    fn byte(&mut self) -> Result<u8, DecodeError> {
        self.array::<1>().map(|[byte]| byte)
    }

    fn u32(&mut self) -> Result<u32, DecodeError> {
        self.array().map(u32::from_le_bytes)
    }

    fn i32(&mut self) -> Result<i32, DecodeError> {
        self.array().map(i32::from_le_bytes)
    }

    fn f32(&mut self) -> Result<f32, DecodeError> {
        self.array().map(f32::from_le_bytes)
    }

    fn zeros(&mut self, count: usize) -> Result<(), DecodeError> {
        if self.take(count)?.iter().all(|byte| *byte == 0) { Ok(()) } else { Err(DecodeError::Reserved) }
    }

    fn finish(self) -> Result<(), DecodeError> {
        if self.bytes.is_empty() { Ok(()) } else { Err(DecodeError::Trailing(self.bytes.len())) }
    }
}

pub fn decode(bytes: &[u8]) -> Result<Binary<'_>, DecodeError> {
    let mut reader = Reader { bytes };
    let message = match reader.byte()? {
        TILE => Binary::Tile(decode_tile(&mut reader)?),
        REMOVE_TILE => {
            reader.zeros(3)?;
            Binary::RemoveTile(reader.u32()?)
        }
        FRAME => Binary::Frame(decode_frame(&mut reader)?),
        unknown => return Err(DecodeError::UnknownMessage(unknown)),
    };
    reader.finish()?;
    Ok(message)
}

fn decode_tile<'a>(reader: &mut Reader<'a>) -> Result<Tile<'a>, DecodeError> {
    let kind = match reader.byte()? {
        0 => TextureKind::Monochrome,
        1 => TextureKind::Polychrome,
        unknown => return Err(DecodeError::UnknownTexture(unknown)),
    };
    let is_image = match reader.byte()? {
        0 => false,
        1 => true,
        other => return Err(DecodeError::InvalidFlag(other)),
    };
    reader.zeros(1)?;
    let id = reader.u32()?;
    let width = reader.i32()?;
    let height = reader.i32()?;
    let bytes = reader.u32()? as usize;
    let expected = u64::try_from(width)
        .ok()
        .zip(u64::try_from(height).ok())
        .and_then(|(width, height)| (width * height).checked_mul(kind.bytes_per_pixel() as u64));
    if expected != Some(bytes as u64) {
        return Err(DecodeError::TileSize { width, height, bytes });
    }
    Ok(Tile { id, kind, is_image, width, height, pixels: reader.take(bytes)? })
}

fn decode_frame<'a>(reader: &mut Reader<'a>) -> Result<Frame<'a>, DecodeError> {
    reader.zeros(3)?;
    let header = FrameHeader {
        number: reader.u32()?,
        seq: reader.u32()?,
        width: reader.f32()?,
        height: reader.f32()?,
        scale: reader.f32()?,
    };
    let count = reader.u32()?;
    let mut batches = Vec::new();
    for _ in 0..count {
        batches.push(decode_batch(reader)?);
    }
    Ok(Frame { header, batches })
}

fn decode_batch<'a>(reader: &mut Reader<'a>) -> Result<Batch<'a>, DecodeError> {
    let kind = match reader.byte()? {
        1 => BatchKind::Shadow,
        2 => BatchKind::Quad,
        3 => BatchKind::Path,
        4 => BatchKind::Underline,
        5 => BatchKind::MonochromeSprite,
        6 => BatchKind::PolychromeSprite,
        unknown => return Err(DecodeError::UnknownBatch(unknown)),
    };
    reader.zeros(3)?;
    let count = reader.u32()?;
    let bytes = reader.u32()? as usize;
    let batch = Batch { kind, count, payload: reader.take(bytes)? };
    match kind.primitive_bytes() {
        Some(size) if count as u64 * size as u64 != bytes as u64 => {
            Err(DecodeError::BatchSize { kind, count, bytes })
        }
        Some(_) => Ok(batch),
        None => batch.paths().map(|_| batch),
    }
}

impl<'a> Batch<'a> {
    pub fn paths(&self) -> Result<Vec<PathEntry<'a>>, DecodeError> {
        let (kind, count, bytes) = (self.kind, self.count, self.payload.len());
        if kind != BatchKind::Path {
            return Err(DecodeError::BatchSize { kind, count, bytes });
        }
        let mut reader = Reader { bytes: self.payload };
        let mut paths = Vec::new();
        for _ in 0..count {
            let paint = reader.take(SIZES.path_paint as usize)?;
            let curve_count = reader.u32()?;
            let curves = (curve_count as usize)
                .checked_mul(SIZES.path_curve as usize)
                .ok_or(DecodeError::BatchSize { kind, count, bytes })?;
            paths.push(PathEntry { paint, curve_count, curves: reader.take(curves)? });
        }
        reader.finish()?;
        Ok(paths)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HEADER: FrameHeader = FrameHeader { number: 7, seq: 41, width: 1440., height: 860.5, scale: 2.625 };

    fn filled(kind: BatchKind, count: usize) -> Vec<u8> {
        (0..kind.primitive_bytes().unwrap() * count).map(|index| index as u8).collect()
    }

    fn path_payload() -> Vec<u8> {
        let mut payload = Vec::new();
        append_path(&mut payload, &[9; 112], &[4; 120]);
        append_path(&mut payload, &[8; 112], &[]);
        payload
    }

    fn whole_frame() -> Vec<u8> {
        let mut frame = FrameEncoder::new(HEADER);
        frame.batch(BatchKind::Shadow, 2, &filled(BatchKind::Shadow, 2));
        frame.batch(BatchKind::Quad, 3, &filled(BatchKind::Quad, 3));
        frame.batch(BatchKind::Path, 2, &path_payload());
        frame.batch(BatchKind::Underline, 1, &filled(BatchKind::Underline, 1));
        frame.batch(BatchKind::MonochromeSprite, 4, &filled(BatchKind::MonochromeSprite, 4));
        frame.batch(BatchKind::PolychromeSprite, 1, &filled(BatchKind::PolychromeSprite, 1));
        frame.batch(BatchKind::Quad, 0, &[]);
        frame.finish()
    }

    fn messages() -> Vec<Vec<u8>> {
        let mono = Tile { id: 5, kind: TextureKind::Monochrome, is_image: false, width: 3, height: 2, pixels: &[1, 2, 3, 4, 5, 6] };
        let poly = Tile { id: u32::MAX, kind: TextureKind::Polychrome, is_image: true, width: 1, height: 2, pixels: &[1, 2, 3, 4, 5, 6, 7, 8] };
        vec![encode_tile(&mono), encode_tile(&poly), encode_remove_tile(5), whole_frame()]
    }

    #[test]
    fn a_tile_has_the_agreed_layout() {
        let tile = Tile {
            id: 0x01020304,
            kind: TextureKind::Polychrome,
            is_image: true,
            width: 2,
            height: 1,
            pixels: &[10, 20, 30, 40, 50, 60, 70, 80],
        };
        let bytes = encode_tile(&tile);
        assert_eq!(
            bytes,
            [1, 1, 1, 0, 4, 3, 2, 1, 2, 0, 0, 0, 1, 0, 0, 0, 8, 0, 0, 0, 10, 20, 30, 40, 50, 60, 70, 80]
        );
        assert_eq!(bytes.len(), TILE_HEADER_BYTES + 8);
        assert_eq!(decode(&bytes), Ok(Binary::Tile(tile)));
    }

    #[test]
    fn an_empty_tile_survives() {
        let tile = Tile { id: 1, kind: TextureKind::Monochrome, is_image: false, width: 0, height: 0, pixels: &[] };
        assert_eq!(decode(&encode_tile(&tile)), Ok(Binary::Tile(tile)));
    }

    #[test]
    fn a_removed_tile_has_the_agreed_layout() {
        let bytes = encode_remove_tile(0x01020304);
        assert_eq!(bytes, [2, 0, 0, 0, 4, 3, 2, 1]);
        assert_eq!(bytes.len(), REMOVE_TILE_BYTES);
        assert_eq!(decode(&bytes), Ok(Binary::RemoveTile(0x01020304)));
    }

    #[test]
    fn a_frame_has_the_agreed_layout() {
        let mut encoder = FrameEncoder::new(HEADER);
        let underline = filled(BatchKind::Underline, 1);
        encoder.batch(BatchKind::Underline, 1, &underline);
        let bytes = encoder.finish();
        assert_eq!(bytes[..4], [3, 0, 0, 0]);
        assert_eq!(bytes[FRAME_NUMBER_AT..8], 7u32.to_le_bytes());
        assert_eq!(bytes[FRAME_SEQ_AT..12], 41u32.to_le_bytes());
        assert_eq!(bytes[FRAME_WIDTH_AT..16], 1440f32.to_le_bytes());
        assert_eq!(bytes[16..20], 860.5f32.to_le_bytes());
        assert_eq!(bytes[FRAME_SCALE_AT..24], 2.625f32.to_le_bytes());
        assert_eq!(bytes[FRAME_BATCHES_AT..28], 1u32.to_le_bytes());
        assert_eq!(bytes[28..32], [4, 0, 0, 0]);
        assert_eq!(bytes[32..36], 1u32.to_le_bytes());
        assert_eq!(bytes[36..40], 64u32.to_le_bytes());
        assert_eq!(bytes[FRAME_HEADER_BYTES + BATCH_HEADER_BYTES..], underline);
    }

    #[test]
    fn a_frame_with_every_kind_of_batch_survives() {
        let bytes = whole_frame();
        let Ok(Binary::Frame(frame)) = decode(&bytes) else { panic!("not a frame") };
        assert_eq!(frame.header, HEADER);
        let kinds: Vec<_> = frame.batches.iter().map(|batch| (batch.kind, batch.count)).collect();
        assert_eq!(
            kinds,
            [
                (BatchKind::Shadow, 2),
                (BatchKind::Quad, 3),
                (BatchKind::Path, 2),
                (BatchKind::Underline, 1),
                (BatchKind::MonochromeSprite, 4),
                (BatchKind::PolychromeSprite, 1),
                (BatchKind::Quad, 0),
            ]
        );
        for batch in &frame.batches {
            match batch.kind.primitive_bytes() {
                Some(_) => {
                    assert_eq!(batch.payload, filled(batch.kind, batch.count as usize));
                    assert!(batch.paths().is_err());
                }
                None => assert_eq!(
                    batch.paths().unwrap(),
                    [
                        PathEntry { paint: &[9; 112], curve_count: 3, curves: &[4; 120] },
                        PathEntry { paint: &[8; 112], curve_count: 0, curves: &[] },
                    ]
                ),
            }
        }
    }

    #[test]
    fn a_frame_without_batches_survives() {
        let bytes = FrameEncoder::new(HEADER).finish();
        assert_eq!(bytes.len(), FRAME_HEADER_BYTES);
        assert_eq!(decode(&bytes), Ok(Binary::Frame(Frame { header: HEADER, batches: Vec::new() })));
    }

    #[test]
    fn a_packed_frame_has_the_agreed_layout_and_comes_back_whole() {
        let frame = whole_frame();
        let packed = pack_frame(&frame);
        assert_eq!(packed[..4], [4, 0, 0, 0]);
        assert_eq!(packed[FRAME_NUMBER_AT..8], 7u32.to_le_bytes());
        assert_eq!(packed[FRAME_SEQ_AT..12], 41u32.to_le_bytes());
        assert_eq!(packed[12..PACKED_FRAME_HEADER_BYTES], (frame.len() as u32 - 12).to_le_bytes());
        assert_eq!(unpack(&packed).unwrap(), frame);
        assert_eq!(unpack(&frame).unwrap(), frame);
        assert_eq!([frame_seq(&frame), frame_seq(&packed), frame_seq(&packed[..11])], [Some(41), Some(41), None]);
        assert!(messages()[..3].iter().all(|message| frame_seq(message).is_none()));
        let mut repeated = FrameEncoder::new(HEADER);
        repeated.batch(BatchKind::Quad, 1000, &[7; 160_000]);
        let repeated = repeated.finish();
        assert!(pack_frame(&repeated).len() * 100 < repeated.len());
        assert_eq!(unpack(&pack_frame(&repeated)).unwrap(), repeated);
    }

    #[test]
    fn a_packed_frame_cannot_unpack_to_more_or_less_than_it_says() {
        let packed = pack_frame(&whole_frame());
        let length = u32::from_le_bytes(packed[12..16].try_into().unwrap());
        let saying = |length: u32| {
            let mut packed = packed.clone();
            packed[12..16].copy_from_slice(&length.to_le_bytes());
            unpack(&packed).map(|_| ())
        };
        assert_eq!(saying(length), Ok(()));
        assert_eq!(saying(length - 1), Err(DecodeError::Packing));
        assert_eq!(saying(length + 1), Err(DecodeError::Packing));
        assert_eq!(saying(0), Err(DecodeError::Packing));
        let most = (LARGEST_MESSAGE - FRAME_WIDTH_AT) as u32;
        assert_eq!(saying(most), Err(DecodeError::Packing));
        assert_eq!(saying(most + 1), Err(DecodeError::TooLarge(LARGEST_MESSAGE + 1)));
        assert!(matches!(saying(u32::MAX), Err(DecodeError::TooLarge(_))));
    }

    #[test]
    fn a_damaged_packed_frame_is_an_error_or_another_frame_but_never_a_panic() {
        let packed = pack_frame(&whole_frame());
        for length in 1..packed.len() {
            assert!(unpack(&packed[..length]).is_err(), "{length}");
        }
        for at in 0..packed.len() {
            for value in [0, 1, 0x7f, 0xf0, 0xff] {
                let mut damaged = packed.clone();
                damaged[at] = value;
                if let Ok(frame) = unpack(&damaged) {
                    decode(&frame).ok();
                }
            }
        }
    }

    #[test]
    fn every_truncated_message_is_an_error() {
        for message in messages() {
            assert!(decode(&message).is_ok());
            for length in 0..message.len() {
                assert!(
                    matches!(decode(&message[..length]), Err(DecodeError::Truncated { .. })),
                    "{length} of {} bytes gave {:?}",
                    message.len(),
                    decode(&message[..length])
                );
            }
        }
    }

    #[test]
    fn bytes_after_the_end_are_an_error() {
        for mut message in messages() {
            message.push(0);
            assert_eq!(decode(&message), Err(DecodeError::Trailing(1)));
        }
    }

    #[test]
    fn unknown_values_are_errors() {
        let [tile, _, removed, frame] = messages().try_into().unwrap();
        let changed = |message: &[u8], at: usize, value: u8| {
            let mut message = message.to_vec();
            message[at] = value;
            decode(&message).map(|_| ()).unwrap_err()
        };
        assert_eq!(changed(&tile, 0, 0), DecodeError::UnknownMessage(0));
        assert_eq!(changed(&tile, 0, 4), DecodeError::UnknownMessage(4));
        assert_eq!(changed(&tile, 0, 5), DecodeError::UnknownMessage(5));
        assert_eq!(changed(&tile, 1, 2), DecodeError::UnknownTexture(2));
        assert_eq!(changed(&tile, 2, 2), DecodeError::InvalidFlag(2));
        assert_eq!(changed(&tile, 3, 1), DecodeError::Reserved);
        assert_eq!(changed(&removed, 2, 1), DecodeError::Reserved);
        assert_eq!(changed(&frame, 1, 1), DecodeError::Reserved);
        assert_eq!(changed(&frame, 28, 0), DecodeError::UnknownBatch(0));
        assert_eq!(changed(&frame, 28, 7), DecodeError::UnknownBatch(7));
        assert_eq!(changed(&frame, 29, 1), DecodeError::Reserved);
    }

    #[test]
    fn counts_that_disagree_with_the_bytes_are_errors() {
        let tile = messages().swap_remove(0);
        let resized = |width: i32| {
            let mut tile = tile.clone();
            tile[8..12].copy_from_slice(&width.to_le_bytes());
            decode(&tile).map(|_| ()).unwrap_err()
        };
        assert_eq!(resized(4), DecodeError::TileSize { width: 4, height: 2, bytes: 6 });
        assert_eq!(resized(-3), DecodeError::TileSize { width: -3, height: 2, bytes: 6 });

        let mut frame = FrameEncoder::new(HEADER);
        frame.batch(BatchKind::Quad, 2, &filled(BatchKind::Quad, 1));
        assert_eq!(
            decode(&frame.finish()),
            Err(DecodeError::BatchSize { kind: BatchKind::Quad, count: 2, bytes: 160 })
        );

        let mut frame = FrameEncoder::new(HEADER);
        frame.batch(BatchKind::Path, 1, &path_payload());
        assert!(matches!(decode(&frame.finish()), Err(DecodeError::Trailing(_))));

        let mut frame = FrameEncoder::new(HEADER);
        frame.batch(BatchKind::Path, 3, &path_payload());
        assert!(matches!(decode(&frame.finish()), Err(DecodeError::Truncated { .. })));
    }

    #[test]
    fn huge_counts_do_not_allocate_or_panic() {
        let mut frame = whole_frame();
        frame[FRAME_BATCHES_AT..28].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(matches!(decode(&frame), Err(DecodeError::Truncated { .. })));
        let mut tile = encode_remove_tile(1);
        tile[0] = 1;
        tile.extend_from_slice(&[0xff; 12]);
        assert!(decode(&tile).is_err());
    }
}

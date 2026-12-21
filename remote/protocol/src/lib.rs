mod binary;
mod text;

pub use binary::{
    BATCH_HEADER_BYTES, Batch, BatchKind, Binary, DecodeError, FRAME_BATCHES_AT, FRAME_HEADER_BYTES,
    FRAME_NUMBER_AT, FRAME_SCALE_AT, FRAME_SEQ_AT, FRAME_WIDTH_AT, Frame, FrameEncoder, FrameHeader,
    PathEntry, REMOVE_TILE_BYTES, TILE_HEADER_BYTES, TextureKind, Tile, append_path, decode,
    encode_remove_tile, encode_tile,
};
pub use text::{
    ClientMessage, HostMessage, Modifiers, MouseButton, PROTOCOL, SIZES, Sizes, TouchPhase,
};

pub const GPUI: &str = "0.3.0";

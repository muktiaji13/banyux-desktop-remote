// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use remote_core::error::RemoteError;
use ruzstd::StreamingDecoder;
use std::io::Read;

pub const CODEC_DIRTY_TILES: u8 = 1;
pub const CODEC_OPENH264: u8 = 2;

const TILE_ZSTD_LOSSLESS: u8 = 1;
const TILE_TURBOJPEG_444: u8 = 2;
const MAX_DIMENSION: u32 = 4096;
const MAX_TILES_PER_FRAME: usize = 2048;
const MAX_ZSTD_TILE_PIXELS: u32 = 64 * 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DirtyBounds {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

impl DirtyBounds {
    pub fn is_empty(self) -> bool {
        self.width == 0 || self.height == 0
    }

    pub fn union(self, other: Self) -> Self {
        if self.is_empty() {
            return other;
        }
        if other.is_empty() {
            return self;
        }
        let x1 = self.x.min(other.x);
        let y1 = self.y.min(other.y);
        let x2 = self
            .x
            .saturating_add(self.width)
            .max(other.x.saturating_add(other.width));
        let y2 = self
            .y
            .saturating_add(self.height)
            .max(other.y.saturating_add(other.height));
        Self {
            x: x1,
            y: y1,
            width: x2.saturating_sub(x1),
            height: y2.saturating_sub(y1),
        }
    }
}

pub struct AndroidDirtyTilesCompositor {
    width: u32,
    height: u32,
    canvas_rgba: Vec<u8>,
}

impl Default for AndroidDirtyTilesCompositor {
    fn default() -> Self {
        Self::new()
    }
}

impl AndroidDirtyTilesCompositor {
    pub fn new() -> Self {
        Self {
            width: 0,
            height: 0,
            canvas_rgba: Vec::new(),
        }
    }

    pub fn dimensions(&self) -> (u32, u32) {
        (self.width, self.height)
    }

    pub fn rgba_bytes(&self) -> &[u8] {
        &self.canvas_rgba
    }

    pub fn apply_wire_packet<F>(
        &mut self,
        raw_video_frame: &[u8],
        decode_jpeg_rgba: F,
    ) -> Result<(u32, u32), RemoteError>
    where
        F: FnMut(&[u8], u32, u32) -> Result<Vec<u8>, RemoteError>,
    {
        let (w, h, _) = self.apply_wire_packet_bounds(raw_video_frame, decode_jpeg_rgba)?;
        Ok((w, h))
    }

    pub fn apply_wire_packet_bounds<F>(
        &mut self,
        raw_video_frame: &[u8],
        mut decode_jpeg_rgba: F,
    ) -> Result<(u32, u32, DirtyBounds), RemoteError>
    where
        F: FnMut(&[u8], u32, u32) -> Result<Vec<u8>, RemoteError>,
    {
        if raw_video_frame.len() < 10 {
            return Err(RemoteError::ProtocolViolation(
                "Truncated DirtyTiles video packet".to_string(),
            ));
        }
        let codec_id = raw_video_frame[0];
        if codec_id != CODEC_DIRTY_TILES {
            return Err(RemoteError::ProtocolViolation(format!(
                "Expected DirtyTiles codec_id 1, got {codec_id}"
            )));
        }
        let is_keyframe = raw_video_frame[1] != 0;
        let width = u32::from(u16::from_be_bytes([raw_video_frame[2], raw_video_frame[3]]));
        let height = u32::from(u16::from_be_bytes([raw_video_frame[4], raw_video_frame[5]]));
        if width == 0 || height == 0 || width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(RemoteError::ProtocolViolation(
                "Invalid DirtyTiles frame dimensions".to_string(),
            ));
        }

        let resized = self.width != width || self.height != height;
        if resized {
            self.width = width;
            self.height = height;
            self.canvas_rgba = vec![0u8; (width as usize) * (height as usize) * 4];
        }

        let mut dirty_union = if resized || is_keyframe {
            DirtyBounds {
                x: 0,
                y: 0,
                width,
                height,
            }
        } else {
            DirtyBounds::default()
        };

        let buf = &raw_video_frame[8..];
        let tile_count = usize::from(u16::from_be_bytes([buf[0], buf[1]]));
        if tile_count > MAX_TILES_PER_FRAME {
            return Err(RemoteError::ProtocolViolation(
                "DirtyTiles packet exceeded 2048 tile limit".to_string(),
            ));
        }

        let max_decoded_pixels = (self.width as usize)
            .saturating_mul(self.height as usize)
            .saturating_mul(2);
        let mut cumulative_pixels = 0usize;
        let mut cursor = 2usize;

        for _ in 0..tile_count {
            let Some(hdr_end) = cursor.checked_add(13) else {
                return Err(RemoteError::ProtocolViolation(
                    "DirtyTiles cursor overflow".to_string(),
                ));
            };
            if hdr_end > buf.len() {
                return Err(RemoteError::ProtocolViolation(
                    "Truncated DirtyTiles tile header".to_string(),
                ));
            }
            let kind = buf[cursor];
            let rx = u32::from(u16::from_be_bytes([buf[cursor + 1], buf[cursor + 2]]));
            let ry = u32::from(u16::from_be_bytes([buf[cursor + 3], buf[cursor + 4]]));
            let rw = u32::from(u16::from_be_bytes([buf[cursor + 5], buf[cursor + 6]]));
            let rh = u32::from(u16::from_be_bytes([buf[cursor + 7], buf[cursor + 8]]));
            let data_len = u32::from_be_bytes([
                buf[cursor + 9],
                buf[cursor + 10],
                buf[cursor + 11],
                buf[cursor + 12],
            ]) as usize;
            cursor = hdr_end;

            let Some(tile_end) = cursor.checked_add(data_len) else {
                return Err(RemoteError::ProtocolViolation(
                    "DirtyTiles tile data_len overflow".to_string(),
                ));
            };
            if tile_end > buf.len()
                || rw == 0
                || rh == 0
                || rx.saturating_add(rw) > self.width
                || ry.saturating_add(rh) > self.height
            {
                return Err(RemoteError::ProtocolViolation(
                    "Out-of-bounds DirtyTiles tile rectangle".to_string(),
                ));
            }

            let tile_pixels = (rw as usize).saturating_mul(rh as usize);
            cumulative_pixels = cumulative_pixels.saturating_add(tile_pixels);
            if cumulative_pixels > max_decoded_pixels {
                return Err(RemoteError::ProtocolViolation(
                    "DirtyTiles cumulative pixel budget exceeded".to_string(),
                ));
            }

            let tile_data = &buf[cursor..tile_end];
            cursor = tile_end;

            let expected_bytes = tile_pixels.saturating_mul(4);
            let tile_rgba = match kind {
                TILE_ZSTD_LOSSLESS => {
                    if rw.saturating_mul(rh) > MAX_ZSTD_TILE_PIXELS {
                        return Err(RemoteError::ProtocolViolation(
                            "Zstd lossless sub-tile exceeds 64x64 pixel safety cap".to_string(),
                        ));
                    }
                    decompress_zstd_exact(tile_data, expected_bytes)?
                }
                TILE_TURBOJPEG_444 => {
                    let rgba = decode_jpeg_rgba(tile_data, rw, rh)?;
                    if rgba.len() != expected_bytes {
                        return Err(RemoteError::ProtocolViolation(
                            "Decoded JPEG tile RGBA buffer size mismatch".to_string(),
                        ));
                    }
                    rgba
                }
                other => {
                    return Err(RemoteError::ProtocolViolation(format!(
                        "Unknown DirtyTiles tile encoding {other}"
                    )));
                }
            };

            let row_bytes = (rw as usize) * 4;
            let stride = (self.width as usize) * 4;
            for row in 0..(rh as usize) {
                let src_off = row * row_bytes;
                let dst_off = ((ry as usize) + row) * stride + (rx as usize) * 4;
                self.canvas_rgba[dst_off..dst_off + row_bytes]
                    .copy_from_slice(&tile_rgba[src_off..src_off + row_bytes]);
            }
            dirty_union = dirty_union.union(DirtyBounds {
                x: rx,
                y: ry,
                width: rw,
                height: rh,
            });
        }

        Ok((self.width, self.height, dirty_union))
    }
}

fn decompress_zstd_exact(compressed: &[u8], expected_len: usize) -> Result<Vec<u8>, RemoteError> {
    let mut decoder = StreamingDecoder::new(compressed)
        .map_err(|e| RemoteError::ProtocolViolation(format!("Invalid Zstd tile header: {e}")))?;
    let mut out = vec![0u8; expected_len];
    let mut filled = 0usize;
    while filled < expected_len {
        let n = decoder.read(&mut out[filled..]).map_err(|e| {
            RemoteError::ProtocolViolation(format!("Zstd tile decompression failed: {e}"))
        })?;
        if n == 0 {
            return Err(RemoteError::ProtocolViolation(
                "Truncated Zstd tile payload".to_string(),
            ));
        }
        filled += n;
    }
    let mut extra = [0u8; 1];
    let extra_n = decoder
        .read(&mut extra)
        .map_err(|e| RemoteError::ProtocolViolation(format!("Zstd trailing check failed: {e}")))?;
    if extra_n != 0 {
        return Err(RemoteError::ProtocolViolation(
            "Zstd tile expanded beyond declared rectangle bytes".to_string(),
        ));
    }
    Ok(out)
}

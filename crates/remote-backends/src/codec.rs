// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use crate::capture::DamageRect;
use remote_core::error::RemoteError;
use serde::{Deserialize, Serialize};
use std::ffi::{c_int, c_void};
use std::ptr;

extern "C" {
    fn bdr_tj_compress_rgba_ex(
        rgba: *const u8,
        width: c_int,
        pitch: c_int,
        height: c_int,
        use_420: c_int,
        quality: c_int,
        out_buf: *mut u8,
        out_cap: usize,
        out_len: *mut usize,
    ) -> c_int;

    fn bdr_tj_decompress_rgba(
        jpeg_buf: *const u8,
        jpeg_len: usize,
        out_rgba: *mut u8,
        expected_w: c_int,
        expected_h: c_int,
    ) -> c_int;

    fn bdr_zstd_compress_buf(
        src: *const u8,
        src_len: usize,
        dst: *mut u8,
        dst_cap: usize,
        out_len: *mut usize,
    ) -> c_int;

    fn bdr_zstd_decompress_buf(
        src: *const u8,
        src_len: usize,
        dst: *mut u8,
        dst_cap: usize,
        out_len: *mut usize,
    ) -> c_int;

    fn bdr_h264_enc_open(
        width: c_int,
        height: c_int,
        fps: c_int,
        bitrate_bps: c_int,
    ) -> *mut c_void;

    fn bdr_h264_enc_encode(
        handle: *mut c_void,
        rgba: *const u8,
        force_idr: c_int,
        out_buf: *mut u8,
        out_cap: usize,
        out_len: *mut usize,
    ) -> c_int;

    fn bdr_h264_enc_close(handle: *mut c_void);

    fn bdr_h264_dec_open() -> *mut c_void;

    fn bdr_h264_dec_decode(
        handle: *mut c_void,
        nal_buf: *const u8,
        nal_len: usize,
        out_rgba: *mut u8,
        out_cap: usize,
        out_w: *mut c_int,
        out_h: *mut c_int,
    ) -> c_int;

    fn bdr_h264_dec_close(handle: *mut c_void);
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CodecKind {
    DirtyTiles = 1,
    OpenH264 = 2,
}

impl CodecKind {
    pub fn from_u8(v: u8) -> Result<Self, RemoteError> {
        match v {
            1 => Ok(Self::DirtyTiles),
            2 => Ok(Self::OpenH264),
            other => Err(RemoteError::ProtocolViolation(format!(
                "Unknown video codec id {other}"
            ))),
        }
    }
}

#[derive(Debug, Clone)]
pub struct EncodedVideoPacket {
    pub codec: CodecKind,
    pub is_keyframe: bool,
    pub width: u32,
    pub height: u32,
    pub payload: Vec<u8>,
}

impl EncodedVideoPacket {
    pub fn to_wire_bytes(&self) -> Vec<u8> {
        let mut out = Vec::with_capacity(8 + self.payload.len());
        out.push(self.codec as u8);
        out.push(u8::from(self.is_keyframe));
        out.extend_from_slice(&(self.width as u16).to_be_bytes());
        out.extend_from_slice(&(self.height as u16).to_be_bytes());
        out.extend_from_slice(&0u16.to_be_bytes());
        out.extend_from_slice(&self.payload);
        out
    }

    pub fn from_wire_bytes(raw: &[u8]) -> Result<Self, RemoteError> {
        if raw.len() < 8 {
            return Err(RemoteError::ProtocolViolation(
                "Truncated video packet header".to_string(),
            ));
        }
        let codec = CodecKind::from_u8(raw[0])?;
        let is_keyframe = raw[1] != 0;
        let width = u32::from(u16::from_be_bytes([raw[2], raw[3]]));
        let height = u32::from(u16::from_be_bytes([raw[4], raw[5]]));
        if width == 0 || height == 0 || width > 4096 || height > 4096 {
            return Err(RemoteError::ProtocolViolation(
                "Invalid video frame dimensions".to_string(),
            ));
        }
        Ok(Self {
            codec,
            is_keyframe,
            width,
            height,
            payload: raw[8..].to_vec(),
        })
    }
}

#[derive(Debug, Clone)]
pub struct DecodedRgbaFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
}

pub trait FrameEncoder: Send {
    fn encode_rgba(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        damage_rects: &[DamageRect],
        force_keyframe: bool,
    ) -> Result<EncodedVideoPacket, RemoteError>;
}

pub trait FrameDecoder: Send {
    fn decode_packet(&mut self, pkt: &EncodedVideoPacket) -> Result<DecodedRgbaFrame, RemoteError>;
}

pub fn create_encoder(
    kind: CodecKind,
    width: u32,
    height: u32,
    quality: u8,
) -> Result<Box<dyn FrameEncoder>, RemoteError> {
    match kind {
        CodecKind::DirtyTiles => Ok(Box::new(DirtyTilesEncoder {
            quality: quality.clamp(35, 95),
            scratch: vec![0u8; 1_850_000],
        })),
        CodecKind::OpenH264 => {
            let even_w = (width & !1).max(2);
            let even_h = (height & !1).max(2);
            let bitrate = ((even_w * even_h * 4).clamp(400_000, 4_500_000)) as c_int;
            let handle =
                unsafe { bdr_h264_enc_open(even_w as c_int, even_h as c_int, 20, bitrate) };
            if handle.is_null() {
                return Err(RemoteError::Io(
                    "Failed initializing OpenH264 real-time encoder".to_string(),
                ));
            }
            Ok(Box::new(OpenH264Encoder {
                handle,
                width: even_w,
                height: even_h,
                scratch: vec![0u8; 1_850_000],
            }))
        }
    }
}

pub fn create_decoder(kind: CodecKind) -> Result<Box<dyn FrameDecoder>, RemoteError> {
    match kind {
        CodecKind::DirtyTiles => Ok(Box::new(DirtyTilesDecoder {
            width: 0,
            height: 0,
            canvas_rgba: Vec::new(),
        })),
        CodecKind::OpenH264 => {
            let handle = unsafe { bdr_h264_dec_open() };
            if handle.is_null() {
                return Err(RemoteError::Io(
                    "Failed initializing OpenH264 decoder".to_string(),
                ));
            }
            Ok(Box::new(OpenH264Decoder {
                handle,
                out_rgba: Vec::new(),
            }))
        }
    }
}

const TILE_ZSTD_LOSSLESS: u8 = 1;
const TILE_TURBOJPEG_444: u8 = 2;

struct DirtyTilesEncoder {
    quality: u8,
    scratch: Vec<u8>,
}

impl FrameEncoder for DirtyTilesEncoder {
    fn encode_rgba(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        damage_rects: &[DamageRect],
        force_keyframe: bool,
    ) -> Result<EncodedVideoPacket, RemoteError> {
        let needed = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if width == 0 || height == 0 || width > 4096 || height > 4096 || rgba.len() < needed {
            return Err(RemoteError::ProtocolViolation(
                "Input RGBA buffer invalid or smaller than width*height*4".to_string(),
            ));
        }
        let full = [DamageRect {
            x: 0,
            y: 0,
            width: width as u16,
            height: height as u16,
        }];
        let rects = if force_keyframe || damage_rects.is_empty() {
            &full[..]
        } else {
            damage_rects
        };

        let mut payload = Vec::with_capacity(4096);
        payload.extend_from_slice(&(rects.len() as u16).to_be_bytes());

        for r in rects {
            let rx = u32::from(r.x).min(width.saturating_sub(1));
            let ry = u32::from(r.y).min(height.saturating_sub(1));
            let rw = u32::from(r.width).min(width - rx).max(1);
            let rh = u32::from(r.height).min(height - ry).max(1);

            let use_zstd = rw * rh <= 64 * 64;
            let (tile_kind, tile_len) = if use_zstd {
                let mut sub_rgba = vec![0u8; (rw * rh * 4) as usize];
                for row in 0..rh {
                    let src_off = (((ry + row) * width + rx) * 4) as usize;
                    let dst_off = ((row * rw) * 4) as usize;
                    let row_bytes = (rw * 4) as usize;
                    sub_rgba[dst_off..dst_off + row_bytes]
                        .copy_from_slice(&rgba[src_off..src_off + row_bytes]);
                }
                let mut out_len: usize = 0;
                let rc = unsafe {
                    bdr_zstd_compress_buf(
                        sub_rgba.as_ptr(),
                        sub_rgba.len(),
                        self.scratch.as_mut_ptr(),
                        self.scratch.len(),
                        &mut out_len,
                    )
                };
                if rc != 0 {
                    return Err(RemoteError::Io("Zstd tile compression failed".to_string()));
                }
                (TILE_ZSTD_LOSSLESS, out_len)
            } else {
                // Zero-copy strided TurboJPEG directly from source RGBA buffer;
                // large window/fullscreen updates (>384x384) use 4:2:0 to halve Tailscale wire size.
                let strided_offset = (((ry * width) + rx) * 4) as usize;
                let strided_ptr = unsafe { rgba.as_ptr().add(strided_offset) };
                let full_pitch = (width * 4) as c_int;
                let use_420: c_int = c_int::from(rw * rh > 384 * 384);
                let mut out_len: usize = 0;
                let mut q = if use_420 != 0 {
                    c_int::from(self.quality.min(74))
                } else {
                    c_int::from(self.quality)
                };
                let mut rc = unsafe {
                    bdr_tj_compress_rgba_ex(
                        strided_ptr,
                        rw as c_int,
                        full_pitch,
                        rh as c_int,
                        use_420,
                        q,
                        self.scratch.as_mut_ptr(),
                        self.scratch.len(),
                        &mut out_len,
                    )
                };
                if rc != 0 {
                    q = 45;
                    rc = unsafe {
                        bdr_tj_compress_rgba_ex(
                            strided_ptr,
                            rw as c_int,
                            full_pitch,
                            rh as c_int,
                            1,
                            q,
                            self.scratch.as_mut_ptr(),
                            self.scratch.len(),
                            &mut out_len,
                        )
                    };
                }
                if rc != 0 {
                    return Err(RemoteError::Io(
                        "TurboJPEG tile compression failed".to_string(),
                    ));
                }
                (TILE_TURBOJPEG_444, out_len)
            };

            payload.push(tile_kind);
            payload.extend_from_slice(&(rx as u16).to_be_bytes());
            payload.extend_from_slice(&(ry as u16).to_be_bytes());
            payload.extend_from_slice(&(rw as u16).to_be_bytes());
            payload.extend_from_slice(&(rh as u16).to_be_bytes());
            payload.extend_from_slice(&(tile_len as u32).to_be_bytes());
            payload.extend_from_slice(&self.scratch[..tile_len]);
        }

        Ok(EncodedVideoPacket {
            codec: CodecKind::DirtyTiles,
            is_keyframe: force_keyframe,
            width,
            height,
            payload,
        })
    }
}

struct DirtyTilesDecoder {
    width: u32,
    height: u32,
    canvas_rgba: Vec<u8>,
}

impl FrameDecoder for DirtyTilesDecoder {
    fn decode_packet(&mut self, pkt: &EncodedVideoPacket) -> Result<DecodedRgbaFrame, RemoteError> {
        if pkt.width == 0 || pkt.height == 0 || pkt.width > 4096 || pkt.height > 4096 {
            return Err(RemoteError::ProtocolViolation(
                "Invalid DirtyTiles frame dimensions".to_string(),
            ));
        }
        if self.width != pkt.width || self.height != pkt.height {
            self.width = pkt.width;
            self.height = pkt.height;
            self.canvas_rgba = vec![0u8; (pkt.width as usize) * (pkt.height as usize) * 4];
        }

        let buf = &pkt.payload;
        if buf.len() < 2 {
            return Err(RemoteError::ProtocolViolation(
                "Truncated DirtyTiles payload".to_string(),
            ));
        }
        let tile_count = usize::from(u16::from_be_bytes([buf[0], buf[1]]));
        if tile_count > 2048 {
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
                    "DirtyTiles data_len overflow".to_string(),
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
            if kind == TILE_ZSTD_LOSSLESS && (rw * rh > 64 * 64) {
                return Err(RemoteError::ProtocolViolation(
                    "Zstd lossless sub-tile exceeds 64x64 pixel safety cap".to_string(),
                ));
            }
            cumulative_pixels = cumulative_pixels.saturating_add((rw as usize) * (rh as usize));
            if cumulative_pixels > max_decoded_pixels {
                return Err(RemoteError::ProtocolViolation(
                    "DirtyTiles cumulative decoded pixel budget exceeded".to_string(),
                ));
            }

            let tile_src = &buf[cursor..tile_end];
            cursor = tile_end;

            let expected_bytes = (rw * rh * 4) as usize;
            let mut tile_rgba = vec![0u8; expected_bytes];
            match kind {
                TILE_ZSTD_LOSSLESS => {
                    let mut out_len: usize = 0;
                    let rc = unsafe {
                        bdr_zstd_decompress_buf(
                            tile_src.as_ptr(),
                            tile_src.len(),
                            tile_rgba.as_mut_ptr(),
                            tile_rgba.len(),
                            &mut out_len,
                        )
                    };
                    if rc != 0 || out_len != expected_bytes {
                        return Err(RemoteError::ProtocolViolation(
                            "Zstd dirty tile decompression failed".to_string(),
                        ));
                    }
                }
                TILE_TURBOJPEG_444 => {
                    let rc = unsafe {
                        bdr_tj_decompress_rgba(
                            tile_src.as_ptr(),
                            tile_src.len(),
                            tile_rgba.as_mut_ptr(),
                            rw as c_int,
                            rh as c_int,
                        )
                    };
                    if rc != 0 {
                        return Err(RemoteError::ProtocolViolation(
                            "TurboJPEG dirty tile decompression failed".to_string(),
                        ));
                    }
                }
                other => {
                    return Err(RemoteError::ProtocolViolation(format!(
                        "Unknown DirtyTiles sub-codec {other}"
                    )));
                }
            }

            for row in 0..rh {
                let src_off = ((row * rw) * 4) as usize;
                let dst_off = (((ry + row) * self.width + rx) * 4) as usize;
                let row_bytes = (rw * 4) as usize;
                self.canvas_rgba[dst_off..dst_off + row_bytes]
                    .copy_from_slice(&tile_rgba[src_off..src_off + row_bytes]);
            }
        }

        Ok(DecodedRgbaFrame {
            width: self.width,
            height: self.height,
            rgba: self.canvas_rgba.clone(),
        })
    }
}

struct OpenH264Encoder {
    handle: *mut c_void,
    width: u32,
    height: u32,
    scratch: Vec<u8>,
}

unsafe impl Send for OpenH264Encoder {}

impl FrameEncoder for OpenH264Encoder {
    fn encode_rgba(
        &mut self,
        rgba: &[u8],
        width: u32,
        height: u32,
        _damage_rects: &[DamageRect],
        force_keyframe: bool,
    ) -> Result<EncodedVideoPacket, RemoteError> {
        let input_needed = (width as usize)
            .saturating_mul(height as usize)
            .saturating_mul(4);
        if width == 0 || height == 0 || width > 4096 || height > 4096 || rgba.len() < input_needed {
            return Err(RemoteError::ProtocolViolation(
                "RGBA frame invalid or smaller than width*height*4".to_string(),
            ));
        }
        let src_slice: Vec<u8>;
        let rgba_ptr = if width == self.width && height == self.height {
            rgba.as_ptr()
        } else {
            // Crop/pad to encoder's even dimensions
            let mut tmp = vec![0u8; (self.width * self.height * 4) as usize];
            let copy_w = width.min(self.width) as usize;
            let copy_h = height.min(self.height) as usize;
            for y in 0..copy_h {
                let s = y * (width as usize) * 4;
                let d = y * (self.width as usize) * 4;
                tmp[d..d + copy_w * 4].copy_from_slice(&rgba[s..s + copy_w * 4]);
            }
            src_slice = tmp;
            src_slice.as_ptr()
        };

        let mut out_len: usize = 0;
        let rc = unsafe {
            bdr_h264_enc_encode(
                self.handle,
                rgba_ptr,
                c_int::from(force_keyframe),
                self.scratch.as_mut_ptr(),
                self.scratch.len(),
                &mut out_len,
            )
        };
        if rc != 0 || out_len == 0 {
            return Err(RemoteError::Io(format!(
                "OpenH264 frame encode failed (code {rc})"
            )));
        }

        Ok(EncodedVideoPacket {
            codec: CodecKind::OpenH264,
            is_keyframe: force_keyframe,
            width: self.width,
            height: self.height,
            payload: self.scratch[..out_len].to_vec(),
        })
    }
}

impl Drop for OpenH264Encoder {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                bdr_h264_enc_close(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

struct OpenH264Decoder {
    handle: *mut c_void,
    out_rgba: Vec<u8>,
}

unsafe impl Send for OpenH264Decoder {}

impl FrameDecoder for OpenH264Decoder {
    fn decode_packet(&mut self, pkt: &EncodedVideoPacket) -> Result<DecodedRgbaFrame, RemoteError> {
        let needed = (pkt.width * pkt.height * 4) as usize;
        if self.out_rgba.len() < needed {
            self.out_rgba.resize(needed, 0);
        }
        let mut out_w: c_int = 0;
        let mut out_h: c_int = 0;
        let rc = unsafe {
            bdr_h264_dec_decode(
                self.handle,
                pkt.payload.as_ptr(),
                pkt.payload.len(),
                self.out_rgba.as_mut_ptr(),
                self.out_rgba.len(),
                &mut out_w,
                &mut out_h,
            )
        };
        if rc != 0 || out_w <= 0 || out_h <= 0 {
            return Err(RemoteError::ProtocolViolation(format!(
                "OpenH264 frame decode failed (code {rc})"
            )));
        }
        let w = out_w as u32;
        let h = out_h as u32;
        Ok(DecodedRgbaFrame {
            width: w,
            height: h,
            rgba: self.out_rgba[..(w * h * 4) as usize].to_vec(),
        })
    }
}

impl Drop for OpenH264Decoder {
    fn drop(&mut self) {
        if !self.handle.is_null() {
            unsafe {
                bdr_h264_dec_close(self.handle);
            }
            self.handle = ptr::null_mut();
        }
    }
}

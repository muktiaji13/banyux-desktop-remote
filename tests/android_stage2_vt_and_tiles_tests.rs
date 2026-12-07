// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mukutist

use banyux_remote_jni::dirty_tiles_android::AndroidDirtyTilesCompositor;
use banyux_remote_jni::vt_screen::{VtScreen, DEFAULT_BG_ARGB, DEFAULT_FG_ARGB};
use remote_backends::capture::DamageRect;
use remote_backends::codec::{create_decoder, create_encoder, CodecKind, EncodedVideoPacket};

#[test]
fn test_vt_screen_sgr_truecolor_alt_screen_and_scrollback() {
    let mut vt = VtScreen::new(20, 4, 2_000);
    vt.feed_bytes(b"line-1\r\nline-2\r\nline-3\r\n\x1b[38;2;56;189;248mBANYUX\x1b[0m$ ");

    assert!(vt.row_text(3).starts_with("BANYUX$"));
    let c0 = vt.cell_at(0, 3);
    assert_eq!(c0.ch, 'B');
    assert_eq!(c0.fg_argb, 0xFF38_BDF8);
    assert_eq!(c0.bg_argb, DEFAULT_BG_ARGB);

    // Push 2 more lines so line-1 & line-2 enter scrollback
    vt.feed_bytes(b"\r\nnext-a\r\nprompt> ");
    assert!(vt.scrollback_len() >= 2);
    let packed_scrolled = vt.pack_visible_cells(2);
    assert_eq!(packed_scrolled.len(), 20 * 4 * 4);
    assert_eq!(packed_scrolled[0] as u32, 'l' as u32);

    // Enter vim alternate screen (?1049h), draw fullscreen UI, then exit (?1049l)
    let saved_bottom = vt.row_text(3);
    vt.feed_bytes(b"\x1b[?1049h\x1b[2J\x1b[1;1H~ VIM ALT SCREEN ~");
    assert!(vt.row_text(0).starts_with("~ VIM ALT SCREEN ~"));
    vt.feed_bytes(b"\x1b[?1049l");
    assert_eq!(vt.row_text(3), saved_bottom);

    // Special key encoding check
    assert_eq!(VtScreen::encode_special_key("UP", false, false), b"\x1b[A");
    assert_eq!(VtScreen::encode_special_key("c", true, false), vec![0x03]);
    assert_eq!(
        VtScreen::encode_special_key("x", false, true),
        vec![0x1b, b'x']
    );
    assert_eq!(vt.cell_at(6, 3).fg_argb, DEFAULT_FG_ARGB);
}

#[test]
fn test_vt_screen_split_utf8_and_csi_across_chunks() {
    let mut vt = VtScreen::new(24, 4, 100);
    let box_char = "─".as_bytes(); // 3-byte UTF-8: E2 94 80
    assert_eq!(box_char.len(), 3);

    vt.feed_bytes(b"Halo ");
    vt.feed_bytes(&box_char[..1]);
    vt.feed_bytes(&box_char[1..2]);
    vt.feed_bytes(&box_char[2..]);
    vt.feed_bytes(b" \x1b[31");
    vt.feed_bytes(b";1mERR\x1b[0m");

    assert_eq!(vt.row_text(0).trim_end(), "Halo ─ ERR");
    assert_eq!(vt.cell_at(5, 0).ch, '─');
    let err_cell = vt.cell_at(7, 0);
    assert_eq!(err_cell.ch, 'E');
    assert_ne!(err_cell.fg_argb, DEFAULT_FG_ARGB);
}

#[test]
fn test_dirty_tiles_compositor_decodes_real_host_zstd_and_jpeg_packets() {
    let w = 128u32;
    let h = 128u32;
    let mut rgba = vec![0u8; (w * h * 4) as usize];
    // Top-left 64x64: solid Stitch dark slate (lossless Zstd sub-tile path)
    // Bottom-right 64x64: rich RGB gradient (>24 colors -> TurboJPEG 4:4:4 sub-tile path)
    for y in 0..h {
        for x in 0..w {
            let idx = ((y * w + x) * 4) as usize;
            if x < 64 && y < 64 {
                rgba[idx] = 11;
                rgba[idx + 1] = 18;
                rgba[idx + 2] = 32;
                rgba[idx + 3] = 255;
            } else {
                rgba[idx] = ((x * 2) & 0xFF) as u8;
                rgba[idx + 1] = ((y * 2) & 0xFF) as u8;
                rgba[idx + 2] = (((x + y) * 3) & 0xFF) as u8;
                rgba[idx + 3] = 255;
            }
        }
    }

    let mut enc = create_encoder(CodecKind::DirtyTiles, w, h, 88).unwrap();
    let full_damage = [
        DamageRect {
            x: 0,
            y: 0,
            width: 64,
            height: 64,
        },
        DamageRect {
            x: 64,
            y: 0,
            width: 64,
            height: 128,
        },
    ];
    let pkt = enc
        .encode_rgba(&rgba, w, h, &full_damage, false)
        .expect("host DirtyTiles encode");
    let wire = pkt.to_wire_bytes();

    // Reference Linux decoder helper to simulate Android BitmapFactory JPEG decode in host test
    let mut comp = AndroidDirtyTilesCompositor::new();
    let mut jpeg_tiles_decoded = 0usize;
    let (dw, dh) = comp
        .apply_wire_packet(&wire, |jpeg_bytes, tw, th| {
            jpeg_tiles_decoded += 1;
            // Wrap single JPEG tile into a minimal 1-tile DirtyTiles packet so Linux TurboJPEG decodes it
            let mut single_payload = Vec::with_capacity(2 + 13 + jpeg_bytes.len());
            single_payload.extend_from_slice(&1u16.to_be_bytes());
            single_payload.push(2u8); // TILE_TURBOJPEG_444
            single_payload.extend_from_slice(&0u16.to_be_bytes());
            single_payload.extend_from_slice(&0u16.to_be_bytes());
            single_payload.extend_from_slice(&(tw as u16).to_be_bytes());
            single_payload.extend_from_slice(&(th as u16).to_be_bytes());
            single_payload.extend_from_slice(&(jpeg_bytes.len() as u32).to_be_bytes());
            single_payload.extend_from_slice(jpeg_bytes);
            let mut linux_dec = create_decoder(CodecKind::DirtyTiles)?;
            let frame = linux_dec.decode_packet(&EncodedVideoPacket {
                codec: CodecKind::DirtyTiles,
                is_keyframe: true,
                width: tw,
                height: th,
                payload: single_payload,
            })?;
            Ok(frame.rgba)
        })
        .expect("AndroidDirtyTilesCompositor decode");

    assert_eq!((dw, dh), (128, 128));
    assert_eq!(jpeg_tiles_decoded, 1);
    let out = comp.rgba_bytes();
    assert_eq!(&out[0..4], &[11, 18, 32, 255]);
    assert_eq!(out[((100 * w + 100) * 4 + 3) as usize], 255);

    // Oversized >64x64 Zstd bomb packet must be rejected cleanly
    let mut bomb_payload = Vec::new();
    bomb_payload.extend_from_slice(&1u16.to_be_bytes());
    bomb_payload.push(1u8); // TILE_ZSTD_LOSSLESS
    bomb_payload.extend_from_slice(&0u16.to_be_bytes());
    bomb_payload.extend_from_slice(&0u16.to_be_bytes());
    bomb_payload.extend_from_slice(&128u16.to_be_bytes());
    bomb_payload.extend_from_slice(&128u16.to_be_bytes());
    bomb_payload.extend_from_slice(&4u32.to_be_bytes());
    bomb_payload.extend_from_slice(&[0, 0, 0, 0]);
    let bomb_wire = EncodedVideoPacket {
        codec: CodecKind::DirtyTiles,
        is_keyframe: false,
        width: 128,
        height: 128,
        payload: bomb_payload,
    }
    .to_wire_bytes();
    assert!(comp
        .apply_wire_packet(&bomb_wire, |_, _, _| Ok(Vec::new()))
        .is_err());
}

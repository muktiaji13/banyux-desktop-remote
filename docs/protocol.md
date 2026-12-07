# Wire Protocol Specification (`BDR-Proto v1`)

`BDR-Proto v1` is a compact binary-framed multiplexed protocol running strictly over **TLS 1.3** on a single configurable TCP port (default `49420`).

---

## TLS 1.3 ALPN Modes

| ALPN Identifier | Purpose | Certificate Verification |
| :--- | :--- | :--- |
| `"banyux-remote-pair/1"` | One-time device pairing & mutual SPKI pinning | Both peers present self-signed Ed25519 X.509v3 certificates (`verify_ed25519_self_signed`) bound via TLS 1.3 Key Exporter HMAC proof |
| `"banyux-remote/1"` | Authenticated remote shell, desktop, input, clipboard & file transfer | Mutual TLS 1.3 handshake verifying exact pinned SPKI SHA-256 hashes on both client and host, followed by `ControlMessage::SessionReady` |

---

## Binary Frame Header (8 Bytes, Big-Endian)

Every frame begins with a fixed 8-byte header:

```text
 0                   1                   2                   3
 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1 2 3 4 5 6 7 8 9 0 1
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|    channel    |   msg_type    |           stream_id           |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                          payload_len                          |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
|                     payload (0..=2 MiB) ...                   |
+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+-+
```

- **`MAX_PAYLOAD_LEN = 2,097,152` bytes (`2 MiB`)**: Enforced in `read_frame` **before** allocating the payload buffer to prevent memory-exhaustion DoS attacks.

---

## Logical Channels & Message Types

| Channel ID | Name | Priority | Message Types (`msg_type`) |
| :--- | :--- | :--- | :--- |
| `0x01` | `Control` | `P0` | `0x01` JSON `ControlMessage` (`SessionReady`, `Ping`, `Pong`, `DesktopProbe`, `DesktopProbeResult`, `PermissionsUpdated`, `Error`, `Revoked`, `Goodbye`) |
| `0x02` | `ShellPty` | `P0` | `0x01 OPEN`, `0x02 OPENED`, `0x03 DATA` (raw PTY bytes), `0x04 RESIZE` (`cols:u16, rows:u16`), `0x05 EXIT`, `0x06 CLOSE` |
| `0x03` | `FileTransfer` | `P0` meta / `P2` chunks | `0x01 UPLOAD_OFFER`, `0x02 UPLOAD_READY`, `0x03 CHUNK` (`64 KiB`), `0x04 UPLOAD_FINISH`, `0x05 UPLOAD_DONE`, `0x06 DOWNLOAD_REQ`, `0x07 DOWNLOAD_META`, `0x08 DOWNLOAD_EOF`, `0x09 CANCEL`, `0x0A ERROR` |
| `0x04` | `DesktopInput` | `P0` | `0x01 EVENT_FIRE` (zero-RTT), `0x02 EVENT_SYNC` (acked), `0x03 ACK`, `0x04 ERROR` (`Move`, `Button`, `Scroll`, `Key`) |
| `0x05` | `DesktopVideo` | `P0` ctrl / `P1` video | `0x01 START`, `0x02 STARTED`, `0x03 FRAME` (8-byte `EncodedVideoPacket` header + `DirtyTiles` or `OpenH264` bitstream), `0x04 STOP`, `0x05 ERROR` |
| `0x06` | `Clipboard` | `P0` | `0x01 PUSH` (UTF-8 `<= 256 KiB`), `0x02 ACK`, `0x03 ERROR` |

---

## Video Packet Wire Sub-Header (`Channel::DesktopVideo` `FRAME`)

Each `video_msg::FRAME` payload begins with an 8-byte header:
- Byte `0`: `codec_id` (`1 = DirtyTiles`, `2 = OpenH264`)
- Byte `1`: `is_keyframe` (`0` or `1`)
- Bytes `2..4`: `width` (`u16` BE)
- Bytes `4..6`: `height` (`u16` BE)
- Bytes `6..8`: reserved (`0u16`)
- Bytes `8..`:
  - **`DirtyTiles` (`1`)**: `tile_count: u16`, followed by `tile_count` tiles `[kind: u8, x: u16, y: u16, w: u16, h: u16, len: u32, compressed_bytes...]`, where `kind = 1` is lossless `Zstd` RGBA (used automatically for `<= 64x64` crisp UI/cursor rects) and `kind = 2` is `TurboJPEG` `TJSAMP_444` (chroma 4:4:4 for sharp terminal/desktop text).
  - **`OpenH264` (`2`)**: Annex-B H.264 NAL bitstream (`00 00 00 01` start codes, `CAMERA_VIDEO_REAL_TIME`).

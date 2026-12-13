// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Sony Wave64 fix-up. FFmpeg 8.1's w64 muxer writes each chunk size INCLUDING the 8-byte alignment
//! padding, so when the audio payload is not a multiple of 8 bytes, FFmpeg's own demuxer (and others)
//! read the padding as up to one extra frame of silence. Per the W64 layout the size field is the
//! chunk's real size (24-byte header + payload) and the padding simply follows. This rewrites the
//! `data` chunk size to the true value; the padding bytes stay in place.

use std::fs::OpenOptions;
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

const DATA_GUID: [u8; 16] = [
    b'd', b'a', b't', b'a', 0xF3, 0xAC, 0xD3, 0x11, 0x8C, 0xD1, 0x00, 0xC0, 0x4F, 0x8E, 0xDB, 0x8A,
];

pub fn fix_data_size(path: &Path, payload_bytes: u64) -> io::Result<()> {
    let mut f = OpenOptions::new().read(true).write(true).open(path)?;
    let len = f.metadata()?.len();
    let mut pos = 40u64; // riff guid + size + wave guid
    while pos + 24 <= len {
        f.seek(SeekFrom::Start(pos))?;
        let mut hdr = [0u8; 24];
        f.read_exact(&mut hdr)?;
        let size = u64::from_le_bytes(hdr[16..24].try_into().unwrap());
        if size < 24 {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "corrupt w64 chunk size"));
        }
        if hdr[..16] == DATA_GUID {
            let want = 24 + payload_bytes;
            if size != want {
                if size < want || size - want >= 8 {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("w64 data chunk is {size} bytes, expected {want} (+<8 padding)"),
                    ));
                }
                f.seek(SeekFrom::Start(pos + 16))?;
                f.write_all(&want.to_le_bytes())?;
            }
            return Ok(());
        }
        pos += (size + 7) & !7;
    }
    Err(io::Error::new(io::ErrorKind::InvalidData, "w64 data chunk not found"))
}

// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Gapless fix-up for AAC-in-MP4 written by FFmpeg's `ipod` muxer:
//! 1. the edit list (`elst`) segment duration is set to the exact source length, so decoders trim the
//!    encoder's trailing padding as well as its priming (FFmpeg 8.1 only trims the priming);
//! 2. an iTunes `iTunSMPB` freeform atom (priming, padding, original sample count) is added for
//!    players that use it instead of the edit list.
//! The muxer runs with `movie_timescale = sample rate`, so both values are sample-exact.
//! Requires `moov` to be the last top-level box (FFmpeg's default, no faststart): growing it then never
//! moves `mdat`, so chunk offsets stay valid.

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Seek, SeekFrom, Write};
use std::path::Path;

fn bad(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, msg.to_string())
}

#[derive(Clone, Copy, Debug)]
struct BoxRef {
    start: usize,
    header: usize,
    size: usize,
}

fn read_box(buf: &[u8], at: usize) -> io::Result<(BoxRef, [u8; 4])> {
    if at + 8 > buf.len() {
        return Err(bad("truncated box"));
    }
    let mut size = u32::from_be_bytes(buf[at..at + 4].try_into().unwrap()) as usize;
    let typ: [u8; 4] = buf[at + 4..at + 8].try_into().unwrap();
    let mut header = 8;
    if size == 1 {
        size = u64::from_be_bytes(buf[at + 8..at + 16].try_into().unwrap()) as usize;
        header = 16;
    } else if size == 0 {
        size = buf.len() - at;
    }
    if size < header || at + size > buf.len() {
        return Err(bad("bad box size"));
    }
    Ok((BoxRef { start: at, header, size }, typ))
}

/// Finds the first child of type `typ` inside `parent` (skipping `skip` payload bytes first, e.g. the
/// 4-byte version/flags of `meta`).
fn child(buf: &[u8], parent: BoxRef, typ: &[u8; 4], skip: usize) -> io::Result<Option<BoxRef>> {
    let mut at = parent.start + parent.header + skip;
    let end = parent.start + parent.size;
    while at + 8 <= end {
        let (b, t) = read_box(buf, at)?;
        if &t == typ {
            return Ok(Some(b));
        }
        at += b.size;
    }
    Ok(None)
}

fn set_size(buf: &mut [u8], b: BoxRef, new_size: usize) -> io::Result<()> {
    if b.header == 16 {
        buf[b.start + 8..b.start + 16].copy_from_slice(&(new_size as u64).to_be_bytes());
    } else {
        let s = u32::try_from(new_size).map_err(|_| bad("box too large"))?;
        buf[b.start..b.start + 4].copy_from_slice(&s.to_be_bytes());
    }
    Ok(())
}

fn mk_box(typ: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let mut v = Vec::with_capacity(8 + payload.len());
    v.extend_from_slice(&((8 + payload.len()) as u32).to_be_bytes());
    v.extend_from_slice(typ);
    v.extend_from_slice(payload);
    v
}

/// Reads the gapless range of the first track of an MP4/M4A: (priming, exact sample count) from the
/// last edit-list entry, converted to the media timescale. Read-only; moov may be anywhere.
pub fn read_gapless(path: &Path) -> io::Result<Option<(u64, u64)>> {
    let mut f = fs::File::open(path)?;
    let len = f.metadata()?.len();
    let mut at = 0u64;
    while at + 8 <= len {
        f.seek(SeekFrom::Start(at))?;
        let mut h = [0u8; 16];
        f.read_exact(&mut h[..8])?;
        let mut size = u32::from_be_bytes(h[..4].try_into().unwrap()) as u64;
        if size == 1 {
            f.read_exact(&mut h[8..16])?;
            size = u64::from_be_bytes(h[8..16].try_into().unwrap());
        } else if size == 0 {
            size = len - at;
        }
        if size < 8 {
            return Ok(None);
        }
        if &h[4..8] == b"moov" {
            if size > 64 << 20 {
                return Ok(None);
            }
            let mut buf = vec![0u8; size as usize];
            f.seek(SeekFrom::Start(at))?;
            f.read_exact(&mut buf)?;
            let (moov_b, _) = read_box(&buf, 0)?;
            let Some(mvhd) = child(&buf, moov_b, b"mvhd", 0)? else { return Ok(None) };
            let mv_ver = buf[mvhd.start + mvhd.header];
            let ts_off = mvhd.start + mvhd.header + 4 + if mv_ver == 1 { 16 } else { 8 };
            let movie_ts = u32::from_be_bytes(buf[ts_off..ts_off + 4].try_into().unwrap()) as u64;
            let Some(trak) = child(&buf, moov_b, b"trak", 0)? else { return Ok(None) };
            let Some(mdia) = child(&buf, trak, b"mdia", 0)? else { return Ok(None) };
            let Some(mdhd) = child(&buf, mdia, b"mdhd", 0)? else { return Ok(None) };
            let md_ver = buf[mdhd.start + mdhd.header];
            let mts_off = mdhd.start + mdhd.header + 4 + if md_ver == 1 { 16 } else { 8 };
            let media_ts = u32::from_be_bytes(buf[mts_off..mts_off + 4].try_into().unwrap()) as u64;
            let Some(edts) = child(&buf, trak, b"edts", 0)? else { return Ok(None) };
            let Some(elst) = child(&buf, edts, b"elst", 0)? else { return Ok(None) };
            let p = elst.start + elst.header;
            let el_ver = buf[p];
            let count = u32::from_be_bytes(buf[p + 4..p + 8].try_into().unwrap()) as usize;
            if count == 0 || movie_ts == 0 {
                return Ok(None);
            }
            let esz = if el_ver == 1 { 20 } else { 12 };
            let e = p + 8 + (count - 1) * esz;
            let (dur, mt) = if el_ver == 1 {
                (u64::from_be_bytes(buf[e..e + 8].try_into().unwrap()), i64::from_be_bytes(buf[e + 8..e + 16].try_into().unwrap()))
            } else {
                (u32::from_be_bytes(buf[e..e + 4].try_into().unwrap()) as u64, i32::from_be_bytes(buf[e + 4..e + 8].try_into().unwrap()) as i64)
            };
            if mt < 0 || dur == 0 {
                return Ok(None);
            }
            // exact only when the movie timescale is an integer multiple of the media timescale or equal
            let samples = (dur as u128 * media_ts as u128 / movie_ts as u128) as u64;
            return Ok(Some((mt as u64, samples)));
        }
        at += size;
    }
    Ok(None)
}

/// The standard iTunSMPB value: " 00000000 PPPPPPPP QQQQQQQQ NNNNNNNNNNNNNNNN" + 8 zero words.
pub fn itunsmpb_value(priming: u64, padding: u64, samples: u64) -> String {
    let mut s = format!(" 00000000 {priming:08X} {padding:08X} {samples:016X}");
    for _ in 0..8 {
        s.push_str(" 00000000");
    }
    s
}

fn freeform(name: &str, value: &str) -> Vec<u8> {
    let mut mean = vec![0u8; 4];
    mean.extend_from_slice(b"com.apple.iTunes");
    let mut nm = vec![0u8; 4];
    nm.extend_from_slice(name.as_bytes());
    let mut data = vec![0, 0, 0, 1, 0, 0, 0, 0]; // type 1 = UTF-8, locale 0
    data.extend_from_slice(value.as_bytes());
    let mut inner = mk_box(b"mean", &mean);
    inner.extend(mk_box(b"name", &nm));
    inner.extend(mk_box(b"data", &data));
    mk_box(b"----", &inner)
}

/// Adds iTunes freeform tags (`----:com.apple.iTunes:<name>`) to an FFmpeg-written M4A (ALAC or AAC).
pub fn add_freeforms(path: &Path, tags: &[(String, String)]) -> io::Result<()> {
    edit_moov(path, |buf, moov_b| {
        let mut atoms = Vec::new();
        for (k, v) in tags {
            atoms.extend(freeform(k, v));
        }
        insert_into_ilst(buf, moov_b, atoms)
    })
}

/// Loads the trailing moov box, lets `f` edit it in memory, writes it back (file grows/shrinks at the end).
fn edit_moov(path: &Path, f: impl FnOnce(&mut Vec<u8>, BoxRef) -> io::Result<()>) -> io::Result<()> {
    let mut file = OpenOptions::new().read(true).write(true).open(path)?;
    let len = file.metadata()?.len();
    let mut at = 0u64;
    let mut moov: Option<(u64, u64)> = None;
    let mut last_end = 0u64;
    while at + 8 <= len {
        file.seek(SeekFrom::Start(at))?;
        let mut h = [0u8; 16];
        file.read_exact(&mut h[..8])?;
        let mut size = u32::from_be_bytes(h[..4].try_into().unwrap()) as u64;
        if size == 1 {
            file.read_exact(&mut h[8..16])?;
            size = u64::from_be_bytes(h[8..16].try_into().unwrap());
        } else if size == 0 {
            size = len - at;
        }
        if size < 8 {
            return Err(bad("bad top-level box"));
        }
        if &h[4..8] == b"moov" {
            moov = Some((at, size));
        }
        at += size;
        last_end = at;
    }
    let (moov_at, moov_size) = moov.ok_or_else(|| bad("no moov box"))?;
    if moov_at + moov_size != last_end || last_end != len {
        return Err(bad("moov is not the last box; refusing to grow it"));
    }
    let mut buf = vec![0u8; moov_size as usize];
    file.seek(SeekFrom::Start(moov_at))?;
    file.read_exact(&mut buf)?;
    let (moov_b, _) = read_box(&buf, 0)?;
    f(&mut buf, moov_b)?;
    file.seek(SeekFrom::Start(moov_at))?;
    file.write_all(&buf)?;
    file.set_len(moov_at + buf.len() as u64)?;
    file.flush()
}

/// Appends `atoms` to moov/udta/meta/ilst, fixing every ancestor size.
fn insert_into_ilst(buf: &mut Vec<u8>, moov_b: BoxRef, atoms: Vec<u8>) -> io::Result<()> {
    let udta = child(buf, moov_b, b"udta", 0)?.ok_or_else(|| bad("no udta (expected FFmpeg's encoder tag)"))?;
    let meta = child(buf, udta, b"meta", 0)?.ok_or_else(|| bad("udta without meta"))?;
    let ilst = child(buf, meta, b"ilst", 4)?.ok_or_else(|| bad("meta without ilst"))?;
    let n = atoms.len();
    for b in [moov_b, udta, meta, ilst] {
        set_size(buf, b, b.size + n)?;
    }
    let at = ilst.start + ilst.size;
    buf.splice(at..at, atoms);
    Ok(())
}

/// Applies the gapless fix-up. `samples` = source frames, `frame_size` = codec frame length (1024 for
/// AAC-LC). The priming is taken from the edit list the muxer wrote (what decoders actually skip).
/// Returns (priming, padding).
pub fn fix_aac_gapless(path: &Path, samples: u64, frame_size: u64) -> io::Result<(u64, u64)> {
    let mut f = OpenOptions::new().read(true).write(true).open(path)?;
    let len = f.metadata()?.len();
    // locate top-level boxes from the file headers without reading mdat
    let mut at = 0u64;
    let mut moov: Option<(u64, u64)> = None;
    let mut last_end = 0u64;
    while at + 8 <= len {
        f.seek(SeekFrom::Start(at))?;
        let mut h = [0u8; 16];
        f.read_exact(&mut h[..8])?;
        let mut size = u32::from_be_bytes(h[..4].try_into().unwrap()) as u64;
        if size == 1 {
            f.read_exact(&mut h[8..16])?;
            size = u64::from_be_bytes(h[8..16].try_into().unwrap());
        } else if size == 0 {
            size = len - at;
        }
        if size < 8 {
            return Err(bad("bad top-level box"));
        }
        if &h[4..8] == b"moov" {
            moov = Some((at, size));
        }
        at += size;
        last_end = at;
    }
    let (moov_at, moov_size) = moov.ok_or_else(|| bad("no moov box"))?;
    if moov_at + moov_size != last_end || last_end != len {
        return Err(bad("moov is not the last box; refusing to grow it"));
    }
    let mut buf = vec![0u8; moov_size as usize];
    f.seek(SeekFrom::Start(moov_at))?;
    f.read_exact(&mut buf)?;

    let (moov_b, _) = read_box(&buf, 0)?;
    // movie timescale
    let mvhd = child(&buf, moov_b, b"mvhd", 0)?.ok_or_else(|| bad("no mvhd"))?;
    let mv_ver = buf[mvhd.start + mvhd.header];
    let ts_off = mvhd.start + mvhd.header + 4 + if mv_ver == 1 { 16 } else { 8 };
    let movie_ts = u32::from_be_bytes(buf[ts_off..ts_off + 4].try_into().unwrap()) as u64;
    // first audio track's edit list
    let trak = child(&buf, moov_b, b"trak", 0)?.ok_or_else(|| bad("no trak"))?;
    let mdia = child(&buf, trak, b"mdia", 0)?.ok_or_else(|| bad("no mdia"))?;
    let mdhd = child(&buf, mdia, b"mdhd", 0)?.ok_or_else(|| bad("no mdhd"))?;
    let md_ver = buf[mdhd.start + mdhd.header];
    let mts_off = mdhd.start + mdhd.header + 4 + if md_ver == 1 { 16 } else { 8 };
    let media_ts = u32::from_be_bytes(buf[mts_off..mts_off + 4].try_into().unwrap()) as u64;
    if movie_ts != media_ts {
        return Err(bad("movie timescale differs from the sample rate; edit list cannot be sample-exact"));
    }
    let edts = child(&buf, trak, b"edts", 0)?.ok_or_else(|| bad("no edts (muxer wrote no edit list)"))?;
    let elst = child(&buf, edts, b"elst", 0)?.ok_or_else(|| bad("no elst"))?;
    let p = elst.start + elst.header;
    let el_ver = buf[p];
    let count = u32::from_be_bytes(buf[p + 4..p + 8].try_into().unwrap());
    if count == 0 {
        return Err(bad("empty edit list"));
    }
    // the last entry is the media segment (an initial empty edit may precede it)
    let esz = if el_ver == 1 { 20 } else { 12 };
    let e = p + 8 + (count as usize - 1) * esz;
    let priming: u64;
    if el_ver == 1 {
        let media_time = i64::from_be_bytes(buf[e + 8..e + 16].try_into().unwrap());
        if media_time < 0 {
            return Err(bad("edit list media segment is empty"));
        }
        priming = media_time as u64;
        buf[e..e + 8].copy_from_slice(&samples.to_be_bytes());
    } else {
        let media_time = i32::from_be_bytes(buf[e + 4..e + 8].try_into().unwrap());
        if media_time < 0 {
            return Err(bad("edit list media segment is empty"));
        }
        priming = media_time as u64;
        let d = u32::try_from(samples).map_err(|_| bad("duration overflows a v0 edit list"))?;
        buf[e..e + 4].copy_from_slice(&d.to_be_bytes());
    }

    // iTunSMPB into moov/udta/meta/ilst (creating any missing level)
    let total = (priming + samples).div_ceil(frame_size) * frame_size;
    let padding = total - priming - samples;
    let atom = freeform("iTunSMPB", &itunsmpb_value(priming, padding, samples));
    let (insert_at, grow): (usize, Vec<BoxRef>) = match child(&buf, moov_b, b"udta", 0)? {
        Some(udta) => match child(&buf, udta, b"meta", 0)? {
            Some(meta) => match child(&buf, meta, b"ilst", 4)? {
                Some(ilst) => (ilst.start + ilst.size, vec![moov_b, udta, meta, ilst]),
                None => return Err(bad("meta without ilst")),
            },
            None => return Err(bad("udta without meta")),
        },
        None => return Err(bad("no udta (expected FFmpeg's encoder tag)")),
    };
    let n = atom.len();
    for b in &grow {
        set_size(&mut buf, *b, b.size + n)?;
    }
    buf.splice(insert_at..insert_at, atom);

    f.seek(SeekFrom::Start(moov_at))?;
    f.write_all(&buf)?;
    f.set_len(moov_at + buf.len() as u64)?;
    f.flush()?;
    drop(f);
    let _ = fs::metadata(path)?;
    Ok((priming, padding))
}

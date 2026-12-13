// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! Output formats: container + codec mapping, extensions, allowed sample formats and rates.

use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Format {
    Wav,
    W64,
    Aiff,
    Flac,
    Alac,
    WavPack,
    Ape,
    Mp3,
    Aac,
    Opus,
    Vorbis,
    Ac3,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Bits {
    I16,
    I24,
    I32,
    F32,
    F64,
}

impl Bits {
    pub fn parse(s: &str) -> Option<Bits> {
        Some(match s.to_ascii_lowercase().as_str() {
            "16" | "s16" | "i16" => Bits::I16,
            "24" | "s24" | "i24" => Bits::I24,
            "32" | "s32" | "i32" => Bits::I32,
            "f32" | "32f" | "float" | "float32" => Bits::F32,
            "f64" | "64f" | "double" | "float64" => Bits::F64,
            _ => return None,
        })
    }
    pub fn int_bits(self) -> Option<u32> {
        match self {
            Bits::I16 => Some(16),
            Bits::I24 => Some(24),
            Bits::I32 => Some(32),
            _ => None,
        }
    }
    pub fn is_float(self) -> bool {
        matches!(self, Bits::F32 | Bits::F64)
    }
    pub fn label(self) -> &'static str {
        match self {
            Bits::I16 => "16-bit",
            Bits::I24 => "24-bit",
            Bits::I32 => "32-bit int",
            Bits::F32 => "32-bit float",
            Bits::F64 => "64-bit float",
        }
    }
    /// Effective precision in bits (float32 = 24-bit mantissa, float64 = 53).
    pub fn precision(self) -> u32 {
        match self {
            Bits::I16 => 16,
            Bits::I24 => 24,
            Bits::I32 => 32,
            Bits::F32 => 24,
            Bits::F64 => 53,
        }
    }
}

impl Format {
    pub const ALL: [Format; 12] = [
        Format::Wav,
        Format::W64,
        Format::Aiff,
        Format::Flac,
        Format::Alac,
        Format::WavPack,
        Format::Ape,
        Format::Mp3,
        Format::Aac,
        Format::Opus,
        Format::Vorbis,
        Format::Ac3,
    ];

    pub fn parse(s: &str) -> Option<Format> {
        Some(match s.to_ascii_lowercase().as_str() {
            "wav" | "wave" | "bwf" | "rf64" => Format::Wav,
            "w64" => Format::W64,
            "aif" | "aiff" | "aifc" => Format::Aiff,
            "flac" => Format::Flac,
            "alac" => Format::Alac,
            "wv" | "wavpack" => Format::WavPack,
            "ape" | "monkey" => Format::Ape,
            "mp3" => Format::Mp3,
            "aac" | "m4a" => Format::Aac,
            "opus" => Format::Opus,
            "ogg" | "vorbis" | "oga" => Format::Vorbis,
            "ac3" => Format::Ac3,
            _ => return None,
        })
    }

    /// Guess from the output file extension (`.m4a` means AAC; use `--format alac` for ALAC).
    pub fn from_path(p: &Path) -> Option<Format> {
        Format::parse(p.extension()?.to_str()?)
    }

    pub fn name(self) -> &'static str {
        match self {
            Format::Wav => "wav",
            Format::W64 => "w64",
            Format::Aiff => "aiff",
            Format::Flac => "flac",
            Format::Alac => "alac",
            Format::WavPack => "wavpack",
            Format::Ape => "ape",
            Format::Mp3 => "mp3",
            Format::Aac => "aac",
            Format::Opus => "opus",
            Format::Vorbis => "vorbis",
            Format::Ac3 => "ac3",
        }
    }

    pub fn ext(self) -> &'static str {
        match self {
            Format::Wav => "wav",
            Format::W64 => "w64",
            Format::Aiff => "aiff",
            Format::Flac => "flac",
            Format::Alac | Format::Aac => "m4a",
            Format::WavPack => "wv",
            Format::Ape => "ape",
            Format::Mp3 => "mp3",
            Format::Opus => "opus",
            Format::Vorbis => "ogg",
            Format::Ac3 => "ac3",
        }
    }

    pub fn lossless(self) -> bool {
        matches!(self, Format::Wav | Format::W64 | Format::Aiff | Format::Flac | Format::Alac | Format::WavPack | Format::Ape)
    }

    /// FFmpeg muxer short name (None for APE, which is written by the Monkey's Audio SDK).
    pub fn muxer(self) -> Option<&'static str> {
        Some(match self {
            Format::Wav => "wav",
            Format::W64 => "w64",
            Format::Aiff => "aiff",
            Format::Flac => "flac",
            Format::Alac | Format::Aac => "ipod",
            Format::WavPack => "wv",
            Format::Ape => return None,
            Format::Mp3 => "mp3",
            Format::Opus => "opus",
            Format::Vorbis => "ogg",
            Format::Ac3 => "ac3",
        })
    }

    /// Encoder for this format at this sample format. Err = combination not supported.
    pub fn codec(self, bits: Option<Bits>, aac: AacEncoder) -> Result<&'static str, String> {
        let unsupported = |b: Bits| Err(format!("{} cannot store {}", self.name(), b.label()));
        Ok(match self {
            Format::Wav | Format::W64 => match bits.unwrap_or(Bits::I16) {
                Bits::I16 => "pcm_s16le",
                Bits::I24 => "pcm_s24le",
                Bits::I32 => "pcm_s32le",
                Bits::F32 => "pcm_f32le",
                Bits::F64 => "pcm_f64le",
            },
            Format::Aiff => match bits.unwrap_or(Bits::I16) {
                Bits::I16 => "pcm_s16be",
                Bits::I24 => "pcm_s24be",
                Bits::I32 => "pcm_s32be",
                Bits::F32 => "pcm_f32be",
                b => return unsupported(b),
            },
            Format::Flac => match bits.unwrap_or(Bits::I16) {
                Bits::I16 | Bits::I24 | Bits::I32 => "flac",
                b => return unsupported(b),
            },
            Format::Alac => match bits.unwrap_or(Bits::I16) {
                Bits::I16 | Bits::I24 => "alac",
                b => return unsupported(b),
            },
            Format::WavPack => match bits.unwrap_or(Bits::I16) {
                Bits::F64 => return unsupported(Bits::F64),
                _ => "wavpack",
            },
            Format::Ape => match bits.unwrap_or(Bits::I16) {
                Bits::I16 | Bits::I24 | Bits::I32 => "ape",
                b => return unsupported(b),
            },
            Format::Mp3 => "libmp3lame",
            Format::Aac => match aac {
                AacEncoder::Os => "aac_mf",
                AacEncoder::Native => {
                    if !bounce_codec::NATIVE_AAC {
                        return Err("this build is os-aac-only: FFmpeg's native aac encoder is not included".into());
                    }
                    "aac"
                }
                AacEncoder::Auto => {
                    if bounce_codec::NATIVE_AAC {
                        "aac"
                    } else {
                        "aac_mf"
                    }
                }
            },
            Format::Opus => "libopus",
            Format::Vorbis => "libvorbis",
            Format::Ac3 => "ac3",
        })
    }

    /// Sample rates the encoder accepts (None = any).
    pub fn allowed_rates(self, codec: &str) -> Option<&'static [u32]> {
        match (self, codec) {
            (Format::Opus, _) => Some(&[48000, 24000, 16000, 12000, 8000]),
            (Format::Mp3, _) => Some(&[48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000]),
            (Format::Ac3, _) => Some(&[48000, 44100, 32000]),
            (Format::Aac, "aac_mf") => Some(&[48000, 44100]),
            (Format::Aac, _) => Some(&[96000, 88200, 64000, 48000, 44100, 32000, 24000, 22050, 16000, 12000, 11025, 8000]),
            (Format::Vorbis, _) => None,
            _ => None,
        }
    }

    /// The best rate this encoder accepts for a source at `src`: same rate if allowed, else the
    /// smallest allowed rate >= src, else the largest allowed.
    pub fn pick_rate(self, codec: &str, src: u32) -> u32 {
        match self.allowed_rates(codec) {
            None => src,
            Some(r) if r.contains(&src) => src,
            Some(r) => {
                let mut sorted: Vec<u32> = r.to_vec();
                sorted.sort_unstable();
                sorted.iter().copied().find(|&x| x >= src).unwrap_or(*sorted.last().unwrap())
            }
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum AacEncoder {
    /// Native FFmpeg `aac` when built with `ffmpeg-aac` (default), otherwise the OS encoder.
    #[default]
    Auto,
    Native,
    /// Media Foundation (Windows) / MediaCodec (Android).
    Os,
}

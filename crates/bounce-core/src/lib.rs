// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! BOUNCE engine.

pub mod atomic;
pub mod diagnose;
pub mod engine;
pub mod format;
pub mod json;
pub mod loudness;
pub mod mp4;
pub mod preset;
pub mod queue;
pub mod w64;

pub use engine::{open_input, run, run_album, Job, JobControl, JobReport, OutputReport, OutputSpec, OutputStatus, Overwrite, Verify};
pub use diagnose::{diagnose, Diagnostics};
pub use loudness::{Loudness, LoudnessMode};
pub use bounce_codec::{probe_streams, StreamEntry};
pub use bounce_dsp::dither::DitherMode;
pub use bounce_dsp::resample::Phase;
pub use format::{AacEncoder, Bits, Format};

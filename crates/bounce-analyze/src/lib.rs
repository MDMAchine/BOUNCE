// This Source Code Form is subject to the terms of the Mozilla Public
// License, v. 2.0. If a copy of the MPL was not distributed with this
// file, You can obtain one at https://mozilla.org/MPL/2.0/.

//! BOUNCE analysis: BS.1770-4 loudness + true peak (own implementation, no third-party crates).

pub mod bandwidth;
pub mod clip;
pub mod fft;
pub mod loudness;

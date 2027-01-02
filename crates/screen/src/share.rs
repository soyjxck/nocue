// SPDX-License-Identifier: GPL-3.0-or-later
//! A design as one file, to be given to others.
//!
//! The file is a line that says what it is, the length of the JSON (u32, little-endian), the JSON, and then the picture as it is in the media
//! library, if the design has one. There is nothing in it that could be run, and nothing is unpacked that is larger than it looks.
mod strip;

use nocue_core::{
    limit::Stop,
    screen::{Design, MediaLoader},
    sensor::ids,
};
use serde::{Deserialize, Serialize};

use crate::load::{Loader, MAX_FILE};

/// Design files such as `Aurora.nocue-design` have their own extension. Backups use `.nocue`.
pub const EXTENSION: &str = "nocue-design";

const MAGIC: &[u8] = b"noCUE design\n";
const VERSION: u32 = 1;
/// Many times as long as the largest design within the limits.
const MAX_JSON: usize = 256 << 10;

const DAMAGED: &str = "This design is damaged or incomplete. Ask for the file again.";
const NOT_CLEAN: &str = "noCUE cannot take personal details out of this picture. Save it again with another program, then choose it again.";

#[derive(Serialize, Deserialize)]
struct Document {
    version: u32,
    #[serde(default)]
    design: Design,
}

/// `picture` is the one that `design.background` shows, as it is in the library. Whatever says something about the user stays here: the serial
/// numbers of their devices, and where and when a photo was taken. Errors are for the user.
pub fn pack(design: &Design, picture: Option<&[u8]>) -> Result<Vec<u8>, String> {
    let json = serde_json::to_vec(&Document { version: VERSION, design: neutral(design.clone()) });
    let json = json.map_err(|_| "This design cannot be saved as a file.")?;
    let length = u32::try_from(json.len()).map_err(|_| "This design is too large to be saved as a file.")?;
    let picture = match picture {
        // Rather nothing than something that the user does not know about.
        Some(file) => strip::strip(file).ok_or(NOT_CLEAN)?,
        None => Vec::new(),
    };
    Ok([MAGIC, &length.to_le_bytes(), &json, &picture].concat())
}

/// The design, and its picture if it has one, which belongs into the media library first: `background.media_id` is empty until then. Both are
/// safe to use, and all of the picture has been looked at. Errors are for the user.
pub fn unpack(file: &[u8], stop: &Stop) -> Result<(Design, Option<Vec<u8>>), String> {
    let Some(rest) = file.strip_prefix(MAGIC) else {
        return Err(format!("This is not a noCUE design. Choose a file that ends in .{EXTENSION}."));
    };
    if file.len() > MAX_JSON + MAX_FILE {
        return Err("This design is too large to be one. Choose another file.".into());
    }
    let (length, rest) = rest.split_at_checked(4).ok_or(DAMAGED)?;
    let length = length.iter().rev().fold(0, |sum, byte| sum << 8 | usize::from(*byte));
    let (json, picture) = rest.split_at_checked(length).filter(|_| length <= MAX_JSON).ok_or(DAMAGED)?;
    #[derive(Deserialize)]
    struct Version {
        version: u32,
    }
    // First only this, because a newer version may have things that this one cannot read.
    let Version { version } = serde_json::from_slice(json).map_err(|_| DAMAGED)?;
    if version > VERSION {
        return Err("This design was made with a newer version of noCUE. Update noCUE to use it.".into());
    }
    let Document { design, .. } = serde_json::from_slice(json).map_err(|_| DAMAGED)?;
    if !picture.is_empty() {
        Loader.inspect(picture, stop)?;
    }
    Ok((neutral(design), (!picture.is_empty()).then(|| picture.to_vec())))
}

/// Without anything that only means something on one PC. In both directions: nobody else's ids are of any use here.
fn neutral(design: Design) -> Design {
    let mut design = design.within_limits();
    design.background.media_id = None;
    for element in &mut design.elements {
        // "device/coolant", with the serial number of the device.
        if let Some((_, own)) = element.sensor_id.rsplit_once('/') {
            element.sensor_id = match own {
                "coolant" => ids::COOLANT.into(),
                "probe" => ids::COOLER_PROBE.into(),
                own => own.into(),
            };
        }
    }
    design
}

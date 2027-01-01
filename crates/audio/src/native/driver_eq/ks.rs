// SPDX-License-Identifier: GPL-3.0-or-later
//! Windows KS audio properties. All counts, frequencies and levels belong to
//! an explicit channel. In particular, do not assume channel -1 means stereo.
use std::mem::{size_of, size_of_val};

use windows::Win32::{
    Media::{
        Audio::IMMDeviceEnumerator,
        KernelStreaming::{
            IKsControl, KSIDENTIFIER, KSIDENTIFIER_0, KSIDENTIFIER_0_0, KSNODEPROPERTY, KSNODEPROPERTY_AUDIO_CHANNEL, KSPROPERTY_AUDIO,
            KSPROPERTY_AUDIO_EQ_BANDS as BANDS, KSPROPERTY_AUDIO_EQ_LEVEL as LEVEL, KSPROPERTY_AUDIO_NUM_EQ_BANDS as COUNT,
            KSPROPERTY_DESCRIPTION, KSPROPERTY_MEMBER_FLAG_BASICSUPPORT_MULTICHANNEL as MULTI,
            KSPROPERTY_MEMBER_FLAG_BASICSUPPORT_UNIFORM as UNIFORM, KSPROPERTY_MEMBER_STEPPEDRANGES, KSPROPERTY_MEMBERSHEADER,
            KSPROPERTY_STEPPING_LONG, KSPROPERTY_TYPE_BASICSUPPORT as SUPPORT, KSPROPERTY_TYPE_GET as GET, KSPROPERTY_TYPE_SET as SET,
            KSPROPERTY_TYPE_TOPOLOGY, KSPROPSETID_Audio, KSPROPTYPESETID_General,
        },
    },
    System::Variant::VT_I4,
};

use super::super::{enumerator, failed};
use super::{CHANGED, Driver, Range, State, StereoRange, UNSUPPORTED, display, path};

const MAX_BANDS: u32 = 64;
const BAD_DATA: &str = "The driver returned inconsistent EQ data. Check the playback device.";

// WDK "Exposing Multichannel Nodes": a description, one members header,
// then one stepping range per channel, packed consecutively. Only accept
// this exact layout for a pair of channels with signed 32-bit dB levels.
#[derive(Default)]
#[repr(C)]
struct StereoSupport {
    description: KSPROPERTY_DESCRIPTION,
    header: KSPROPERTY_MEMBERSHEADER,
    ranges: [KSPROPERTY_STEPPING_LONG; 2],
}

const _: () = assert!(
    size_of::<StereoSupport>()
        == size_of::<KSPROPERTY_DESCRIPTION>() + size_of::<KSPROPERTY_MEMBERSHEADER>() + 2 * size_of::<KSPROPERTY_STEPPING_LONG>()
);

fn validate_description(description: &KSPROPERTY_DESCRIPTION) -> Result<(), String> {
    // SAFETY: The initialized identifier union contains only integer fields
    // and a GUID. Inspect its property type view, not its alignment field.
    let ty = unsafe { description.PropTypeSet.Anonymous.Anonymous };
    if description.AccessFlags & (GET | SET | SUPPORT) != GET | SET | SUPPORT
        || description.DescriptionSize as usize != size_of::<StereoSupport>()
        || description.MembersListCount != 1
        || description.Reserved != 0
        || ty.Set != KSPROPTYPESETID_General
        || ty.Id != u32::from(VT_I4.0)
        || ty.Flags != 0
    {
        return Err(UNSUPPORTED.into());
    }
    Ok(())
}

impl StereoSupport {
    fn validate(&self) -> Result<(StereoRange, bool), String> {
        validate_description(&self.description)?;
        let header = self.header;
        if header.MembersFlags != KSPROPERTY_MEMBER_STEPPEDRANGES
            || header.MembersSize as usize != size_of::<KSPROPERTY_STEPPING_LONG>()
            || header.MembersCount != 2
            || (header.Flags != MULTI && header.Flags != MULTI | UNIFORM)
        {
            return Err(UNSUPPORTED.into());
        }
        let [left, right] = self.ranges.map(|r| {
            // SAFETY: The property has been checked as VT_I4, and both
            // signed and unsigned views contain two initialized 32-bit words.
            let bounds = unsafe { r.Bounds.Anonymous1 };
            Range { min: bounds.SignedMinimum, max: bounds.SignedMaximum, step: i32::try_from(r.SteppingDelta).unwrap_or(0) }
        });
        // WDK "Exposing Multichannel Nodes" permits distinct ranges only
        // for independent channels. Linked controls must agree exactly.
        let uniform = header.Flags & UNIFORM != 0;
        if self.ranges.iter().any(|r| r.Reserved != 0) || (uniform && left != right) {
            return Err(UNSUPPORTED.into());
        }
        Ok((StereoRange::new([left, right])?, uniform))
    }
}

enum Request<'a> {
    Access(KSPROPERTY_AUDIO, &'a mut u32),
    Description(&'a mut KSPROPERTY_DESCRIPTION),
    Ranges(&'a mut StereoSupport),
    Count(&'a mut u32),
    Bands(&'a mut [u32]),
    Levels(&'a mut [i32]),
    SetLevels(&'a mut [i32]),
}

fn descriptor(node: u32, channel: i32, property: KSPROPERTY_AUDIO, operation: u32) -> KSNODEPROPERTY_AUDIO_CHANNEL {
    let fields = KSIDENTIFIER_0_0 { Set: KSPROPSETID_Audio, Id: property.0 as u32, Flags: operation | KSPROPERTY_TYPE_TOPOLOGY };
    let property = KSIDENTIFIER { Anonymous: KSIDENTIFIER_0 { Anonymous: fields } };
    KSNODEPROPERTY_AUDIO_CHANNEL {
        NodeProperty: KSNODEPROPERTY { Property: property, NodeId: node, Reserved: 0 },
        Channel: channel,
        Reserved: 0,
    }
}

fn read_channel(mut get: impl FnMut(Request<'_>) -> Result<(), String>) -> Result<(Vec<u32>, Vec<i32>, bool), String> {
    let mut writable = false;
    for property in [COUNT, BANDS, LEVEL] {
        let mut flags = 0;
        get(Request::Access(property, &mut flags))?;
        if flags & GET == 0 {
            return Err("This driver EQ does not support reading all band settings.".into());
        }
        if property == LEVEL {
            writable = flags & (SET | SUPPORT) == SET | SUPPORT;
        }
    }
    let mut count = 0;
    get(Request::Count(&mut count))?;
    if !(2..=MAX_BANDS).contains(&count) {
        return Err("This driver EQ needs between 2 and 64 frequency bands.".into());
    }
    let mut hz = vec![0; count as usize];
    let mut levels = vec![i32::MIN; count as usize];
    get(Request::Bands(&mut hz))?;
    if !hz.iter().all(|f| (1..=24_000).contains(f)) || !hz.is_sorted_by(|a, b| a < b) {
        return Err(BAD_DATA.into());
    }
    get(Request::Levels(&mut levels))?;
    Ok((hz, levels, writable))
}

pub(super) struct Control<'a> {
    devices: IMMDeviceEnumerator,
    endpoint: &'a str,
    route: path::Path,
    ks: IKsControl,
    node: u32,
}

impl<'a> Control<'a> {
    pub(super) fn open(endpoint: &'a str) -> Result<Self, String> {
        let devices = enumerator()?;
        let route = path::resolve(&devices, endpoint)?;
        let (ks, node) = route.control(&devices)?;
        Ok(Self { devices, endpoint, route, ks, node })
    }

    fn property(&self, channel: i32, request: Request<'_>) -> Result<(), String> {
        fn buffer<T: ?Sized>(value: &mut T) -> (*mut std::ffi::c_void, usize) {
            (std::ptr::from_mut(value).cast(), size_of_val(value))
        }
        let (property, operation, (data, bytes)) = match request {
            Request::Access(property, flags) => (property, SUPPORT, buffer(flags)),
            Request::Description(description) => (LEVEL, SUPPORT, buffer(description)),
            Request::Ranges(ranges) => (LEVEL, SUPPORT, buffer(ranges)),
            Request::Count(count) => (COUNT, GET, buffer(count)),
            Request::Bands(bands) => (BANDS, GET, buffer(bands)),
            Request::Levels(levels) => (LEVEL, GET, buffer(levels)),
            Request::SetLevels(levels) => (LEVEL, SET, buffer(levels)),
        };
        let header = descriptor(self.node, channel, property, operation);
        let bytes = u32::try_from(bytes).map_err(|_| BAD_DATA)?;
        let mut returned = 0;
        // SAFETY: The SDK channel header starts with KSIDENTIFIER. The matched
        // property determines the exact, live, writable data buffer. All its
        // fields accept any bit pattern. KsProperty completes synchronously.
        unsafe { self.ks.KsProperty(std::ptr::from_ref(&header).cast(), size_of_val(&header) as u32, data, bytes, &mut returned) }
            .map_err(failed(if operation == SET { "set the driver EQ" } else { "read the driver EQ" }))?;
        if returned != if operation == SET { 0 } else { bytes } {
            return Err(BAD_DATA.into());
        }
        Ok(())
    }

    fn support(&self, channel: i32) -> Result<(StereoRange, bool), String> {
        let mut description = KSPROPERTY_DESCRIPTION::default();
        self.property(channel, Request::Description(&mut description))?;
        validate_description(&description)?;
        let mut ranges = StereoSupport::default();
        self.property(channel, Request::Ranges(&mut ranges))?;
        ranges.validate()
    }

    fn channel(&self, channel: i32) -> Result<(Vec<u32>, Vec<i32>, bool), String> {
        read_channel(|request| self.property(channel, request))
    }

    pub(super) fn status(&self) -> Result<String, String> {
        let (hz, levels, writable) = self.channel(0)?;
        let capability = if writable {
            match self.read(0) {
                Ok(state) if state.hz == hz && state.levels[0] == levels => {
                    let control = if state.uniform { "linked" } else { "independent" };
                    let support = match state.restorable() {
                        Ok(()) => format!("Driver reports writable stereo EQ with {control} channels. {}", state.range.limits()),
                        Err(reason) => format!("Stereo changes unavailable. {reason}"),
                    };
                    format!("{support}\nChannel 2\n{}", display(&hz, &state.levels[1]))
                }
                Ok(_) => return Err(CHANGED.into()),
                Err(reason) => format!("Stereo changes unavailable. {reason}"),
            }
        } else {
            "The driver does not advertise adjustable stereo levels.".into()
        };
        Ok(format!("Driver EQ, {} bands\nChannel 1\n{}\n{capability}", hz.len(), display(&hz, &levels)))
    }
}

impl Driver for Control<'_> {
    fn read(&self, last_channel: usize) -> Result<State, String> {
        // Retain the original control for the entire session. A reconnected
        // endpoint must never cause a write through a new adapter handle.
        if path::resolve(&self.devices, self.endpoint)? != self.route {
            return Err(CHANGED.into());
        }
        let (range, uniform) = self.support(0)?;
        if self.support(1)? != (range, uniform) {
            return Err(UNSUPPORTED.into());
        }
        let ((hz, left, left_write), (right_hz, right, right_write)) = if last_channel == 0 {
            let right = self.channel(1)?;
            (self.channel(0)?, right)
        } else {
            (self.channel(0)?, self.channel(1)?)
        };
        if hz != right_hz || !left_write || !right_write {
            return Err(UNSUPPORTED.into());
        }
        Ok(State { hz, levels: [left, right], range, uniform })
    }

    fn write(&self, channel: usize, levels: &[i32]) -> Result<(), String> {
        if channel > 1 || !(2..=MAX_BANDS as usize).contains(&levels.len()) || levels.iter().any(|&level| level > 0 || level == i32::MIN) {
            return Err(BAD_DATA.into());
        }
        // The Win32 buffer is in/out. Never hand it the snapshot we need to
        // restore or the vector used for independent read-back verification.
        self.property(channel as i32, Request::SetLevels(&mut levels.to_vec()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Media::KernelStreaming::{KSPROPERTY_BOUNDS_LONG, KSPROPERTY_BOUNDS_LONG_0};

    fn stereo() -> StereoSupport {
        let fields = KSIDENTIFIER_0_0 { Set: KSPROPTYPESETID_General, Id: u32::from(VT_I4.0), Flags: 0 };
        let bounds = KSPROPERTY_BOUNDS_LONG_0 { SignedMinimum: -12 * 65536, SignedMaximum: 12 * 65536 };
        StereoSupport {
            description: KSPROPERTY_DESCRIPTION {
                AccessFlags: SUPPORT | GET | SET,
                DescriptionSize: size_of::<StereoSupport>() as u32,
                PropTypeSet: KSIDENTIFIER { Anonymous: KSIDENTIFIER_0 { Anonymous: fields } },
                MembersListCount: 1,
                Reserved: 0,
            },
            header: KSPROPERTY_MEMBERSHEADER {
                MembersFlags: KSPROPERTY_MEMBER_STEPPEDRANGES,
                MembersSize: size_of::<KSPROPERTY_STEPPING_LONG>() as u32,
                MembersCount: 2,
                Flags: MULTI,
            },
            ranges: [KSPROPERTY_STEPPING_LONG { SteppingDelta: 65536, Reserved: 0, Bounds: KSPROPERTY_BOUNDS_LONG { Anonymous1: bounds } };
                2],
        }
    }

    #[test]
    fn only_explicit_signed_stereo_stepping_ranges_allow_changes() {
        let mut valid = stereo();
        let range = Range { min: -12 * 65536, max: 12 * 65536, step: 65536 };
        assert_eq!(valid.validate().unwrap(), (StereoRange::new([range; 2]).unwrap(), false));
        valid.header.Flags |= UNIFORM;
        assert!(valid.validate().unwrap().1);
        let corrupt: [fn(&mut StereoSupport); 13] = [
            |s| s.description.AccessFlags &= !SET,
            |s| s.description.AccessFlags &= !GET,
            |s| s.description.DescriptionSize -= 1,
            |s| s.description.MembersListCount = 2,
            |s| s.description.PropTypeSet = KSIDENTIFIER::default(),
            |s| s.header.MembersSize = 0,
            |s| s.header.MembersCount = u32::MAX,
            |s| s.header.Flags = UNIFORM,
            |s| s.header.MembersFlags = 0,
            |s| s.ranges[0].SteppingDelta = 0,
            |s| s.ranges[1].SteppingDelta *= 5,
            |s| s.ranges[0].Reserved = 1,
            |s| s.ranges.fill(KSPROPERTY_STEPPING_LONG::default()),
        ];
        for alter in corrupt {
            let mut support = stereo();
            alter(&mut support);
            assert!(support.validate().is_err());
        }
    }

    #[test]
    fn only_independent_channels_can_report_different_ranges() {
        let mut support = stereo();
        support.ranges[1].SteppingDelta *= 2;
        support.ranges[1].Bounds.Anonymous1 = KSPROPERTY_BOUNDS_LONG_0 { SignedMinimum: -8 * 65536, SignedMaximum: 12 * 65536 };
        let (range, linked) = support.validate().unwrap();
        assert!(!linked);
        assert_eq!(range.step, 2 * 65536);
        assert!(range.accepts(-8 * 65536));
        assert!(!range.accepts(-10 * 65536));
        assert!(!range.accepts(-65536));
        support.header.Flags |= UNIFORM;
        assert!(support.validate().is_err());
    }

    #[test]
    fn reject_bad_counts_before_allocating_or_requesting_bands() {
        for count in [0, 1, MAX_BANDS + 1, u32::MAX] {
            let result = read_channel(|request| {
                match request {
                    Request::Access(_, flags) => *flags = GET,
                    Request::Count(value) => *value = count,
                    _ => panic!("Invalid count reached the driver"),
                }
                Ok(())
            });
            assert!(result.is_err());
        }
    }

    #[test]
    fn validate_band_order_and_restrict_read_only_access() {
        let probe = |centres: [u32; 2], access| {
            read_channel(|request| {
                match request {
                    Request::Access(property, flags) => *flags = if property == LEVEL { access } else { GET },
                    Request::Count(value) => *value = 2,
                    Request::Bands(hz) => hz.copy_from_slice(&centres),
                    Request::Levels(levels) => levels.copy_from_slice(&[0, -65536]),
                    _ => panic!("Unexpected request"),
                }
                Ok(())
            })
        };
        for invalid in [[0, 32], [50, 50], [60, 50], [50, u32::MAX]] {
            assert!(probe(invalid, GET).is_err());
        }
        assert!(probe([32, 125], SET).is_err());
        assert!(!probe([32, 125], GET).unwrap().2);
        assert!(probe([32, 125], GET | SET | SUPPORT).unwrap().2);
    }

    #[test]
    fn sdk_header_targets_only_the_supplied_node_and_channel() {
        let header = descriptor(7, 1, LEVEL, SET);
        assert_eq!((header.NodeProperty.NodeId, header.Channel), (7, 1));
        assert_eq!((header.NodeProperty.Reserved, header.Reserved), (0, 0));
        // SAFETY: descriptor constructs this exact KSIDENTIFIER union field.
        let property = unsafe { header.NodeProperty.Property.Anonymous.Anonymous };
        assert_eq!(property.Set, KSPROPSETID_Audio);
        assert_eq!(property.Id, LEVEL.0 as u32);
        assert_eq!(property.Flags, KSPROPERTY_TYPE_TOPOLOGY | SET);
    }
}

// SPDX-License-Identifier: GPL-3.0-or-later
//! Walk upstream from the selected render jack to a single software input.
//! Never search the adapter for an arbitrary matching subunit.
use windows::{
    Win32::{
        Media::{
            Audio::{
                Connector as CONNECTOR, ConnectorType, IConnector, IDeviceTopology, IMMDeviceEnumerator, IPart, IPartsList, In as IN,
                Out as OUT, Subunit as SUBUNIT,
            },
            KernelStreaming::{IKsControl, KSNODETYPE_DEMUX, KSNODETYPE_EQUALIZER, KSNODETYPE_MUX},
        },
        System::Com::{CLSCTX_ALL, CoTaskMemFree},
    },
    core::{GUID, HSTRING, Interface},
};

use super::super::{active_outputs, failed, id};

const AMBIGUOUS: &str = "Could not isolate one driver EQ on this playback path. Try another output.";
const NO_EQ: &str = "This playback path does not expose a standard driver EQ. Try another output.";
const MAX_PARTS: usize = 64;

#[derive(Clone, Debug, PartialEq, Eq)]
enum Kind {
    Output(ConnectorType),
    Unit(GUID),
    Input(ConnectorType),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Part {
    adapter: String,
    local: u32,
    kind: Kind,
}

#[derive(PartialEq, Eq)]
pub(super) struct Path {
    parts: Vec<Part>,
    eq: Part,
}

impl Path {
    pub(super) fn control(&self, devices: &IMMDeviceEnumerator) -> Result<(IKsControl, u32), String> {
        // Microsoft, "Using the IKsControl Interface to Access Audio Properties":
        // activate the adapter containing this subunit and take the low 16 bits
        // of its topology-local ID for the KS node.
        let adapter = HSTRING::from(&self.eq.adapter);
        // SAFETY: The device string was obtained from this subunit's topology
        // and lives for the call. Both interfaces stay in the caller's apartment.
        let control = unsafe {
            let device = devices.GetDevice(&adapter).map_err(failed("find the audio adapter"))?;
            if id(&device)? != self.eq.adapter {
                return Err(AMBIGUOUS.into());
            }
            device.Activate(CLSCTX_ALL, None).map_err(failed("open the driver EQ"))?
        };
        Ok((control, self.eq.local & 0xffff))
    }
}

fn identity(part: &IPart) -> Result<(String, u32), String> {
    // SAFETY: A successful topology query allocates one terminated COM string.
    // Free it before propagating a conversion error or querying the local ID.
    unsafe {
        let value = part.GetTopologyObject().and_then(|topology| topology.GetDeviceId()).map_err(failed("identify the audio adapter"))?;
        if value.is_null() {
            return Err(AMBIGUOUS.into());
        }
        let name = value.to_string();
        CoTaskMemFree(Some(value.0.cast()));
        let adapter = name.ok().filter(|name| !name.is_empty()).ok_or(AMBIGUOUS)?;
        let local = part.GetLocalId().map_err(failed("identify an audio control"))?;
        Ok((adapter, local))
    }
}

fn single(list: IPartsList) -> Result<IPart, String> {
    // SAFETY: Only ask for the first entry after checking the list size.
    unsafe {
        if list.GetCount().map_err(failed("count audio links"))? != 1 {
            return Err(AMBIGUOUS.into());
        }
        list.GetPart(0).map_err(failed("read an audio link"))
    }
}

// Each hop must be unique in both directions. An EQ before a splitter
// could also change another output, even if there's only one path into ours.
fn previous(part: &IPart) -> Result<IPart, String> {
    // SAFETY: Enumerate immediate links from live IPart references.
    unsafe {
        let incoming = single(part.EnumPartsIncoming().map_err(failed("trace the playback path"))?)?;
        let outgoing = single(incoming.EnumPartsOutgoing().map_err(failed("check the playback path"))?)?;
        if identity(&outgoing)? != identity(part)? {
            return Err(AMBIGUOUS.into());
        }
        Ok(incoming)
    }
}

fn connected(input: &IConnector) -> Result<IPart, String> {
    let error = |e| failed("follow a playback connection")(e);
    // SAFETY: These connector interfaces belong to the active endpoint's
    // topology or a fixed connection reached from it. No routing is changed.
    unsafe {
        let output = input.GetConnectedTo().map_err(error)?;
        if input.GetDataFlow().map_err(error)? != IN
            || output.GetDataFlow().map_err(error)? != OUT
            || output.GetType().map_err(error)? != input.GetType().map_err(error)?
            || identity(&output.GetConnectedTo().and_then(|c| c.cast()).map_err(error)?)? != identity(&input.cast().map_err(error)?)?
        {
            return Err(AMBIGUOUS.into());
        }
        output.cast().map_err(error)
    }
}

fn inspect(part: &IPart) -> Result<(Part, Option<IPart>), String> {
    let (adapter, local) = identity(part)?;
    let error = |e| failed("inspect the playback path")(e);
    // SAFETY: All part-specific queries follow a successful type check or QI.
    // Only fixed, internal topology connections may lead to another filter.
    let (kind, next) = unsafe {
        match part.GetPartType().map_err(error)? {
            SUBUNIT => (Kind::Unit(part.GetSubType().map_err(error)?), Some(previous(part)?)),
            CONNECTOR => {
                let pin: IConnector = part.cast().map_err(error)?;
                let conn = pin.GetType().map_err(error)?;
                match (pin.GetDataFlow().map_err(error)?, conn) {
                    (OUT, _) => (Kind::Output(conn), Some(previous(part)?)),
                    (IN, ConnectorType::Software_IO) => (Kind::Input(conn), None),
                    (IN, ConnectorType::Software_Fixed) => (Kind::Input(conn), Some(connected(&pin)?)),
                    _ => return Err(AMBIGUOUS.into()),
                }
            }
            _ => return Err(AMBIGUOUS.into()),
        }
    };
    Ok((Part { adapter, local, kind }, next))
}

fn trace<T>(mut current: T, mut inspect: impl FnMut(&T) -> Result<(Part, Option<T>), String>) -> Result<Path, String> {
    let mut parts: Vec<Part> = Vec::new();
    let mut eq = None;
    for _ in 0..MAX_PARTS {
        let (part, next) = inspect(&current)?;
        if parts.iter().any(|p| p.adapter == part.adapter && p.local == part.local) {
            return Err(AMBIGUOUS.into());
        }
        match (parts.last(), &part.kind) {
            (None, Kind::Output(ConnectorType::Physical_External | ConnectorType::Physical_Internal)) => {}
            (Some(previous), Kind::Output(ConnectorType::Software_Fixed))
                if previous.kind == Kind::Input(ConnectorType::Software_Fixed) && previous.adapter != part.adapter => {}
            (Some(previous), Kind::Unit(_) | Kind::Input(_))
                if previous.adapter == part.adapter && !matches!(previous.kind, Kind::Input(_)) => {}
            _ => return Err(AMBIGUOUS.into()),
        }
        if let Kind::Unit(subtype) = part.kind
            && (subtype == KSNODETYPE_MUX
                || subtype == KSNODETYPE_DEMUX
                || (subtype == KSNODETYPE_EQUALIZER && eq.replace(part.clone()).is_some()))
        {
            return Err(AMBIGUOUS.into());
        }
        parts.push(part);
        match next {
            Some(upstream) => current = upstream,
            None => {
                if !parts.last().is_some_and(|p| p.kind == Kind::Input(ConnectorType::Software_IO)) {
                    return Err(AMBIGUOUS.into());
                }
                return Ok(Path { parts, eq: eq.ok_or(NO_EQ)? });
            }
        }
    }
    Err(AMBIGUOUS.into())
}

pub(super) fn resolve(devices: &IMMDeviceEnumerator, endpoint_id: &str) -> Result<Path, String> {
    let outputs = active_outputs(devices)?;
    let mut matching = outputs.iter().filter(|(key, _)| key == endpoint_id);
    let Some((_, device)) = matching.next() else { return Err("Select an active playback device again.".into()) };
    if matching.next().is_some() {
        return Err(AMBIGUOUS.into());
    }
    let error = |e| failed("open the selected playback path")(e);
    // SAFETY: Activate the topology on precisely the active render endpoint.
    // Its sole connector points upstream to the adapter's output.
    let start = unsafe {
        let topology: IDeviceTopology = device.Activate(CLSCTX_ALL, None).map_err(error)?;
        if topology.GetConnectorCount().map_err(error)? != 1 {
            return Err(AMBIGUOUS.into());
        }
        connected(&topology.GetConnector(0).map_err(error)?)?
    };
    trace(start, inspect)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn route(kinds: &[Kind]) -> Result<Path, String> {
        trace(0, |&index| {
            let part = Part { local: index as u32, adapter: "jack".into(), kind: kinds[index].clone() };
            Ok((part, (index + 1 < kinds.len()).then_some(index + 1)))
        })
    }

    const JACK: Kind = Kind::Output(ConnectorType::Physical_External);
    const SOURCE: Kind = Kind::Input(ConnectorType::Software_IO);
    const EQ: Kind = Kind::Unit(KSNODETYPE_EQUALIZER);

    #[test]
    fn only_one_explicit_eq_on_a_complete_render_path() {
        assert_eq!(route(&[JACK, EQ, SOURCE]).unwrap().eq.local, 1);
        assert!(route(&[JACK, SOURCE]).is_err());
        assert!(route(&[JACK, EQ, EQ, SOURCE]).is_err());
        assert!(route(&[SOURCE, EQ, JACK]).is_err());
        assert!(route(&[JACK, EQ]).is_err());
        assert!(route(&[JACK, Kind::Unit(KSNODETYPE_MUX), EQ, SOURCE]).is_err());
        assert!(route(&[JACK, EQ, Kind::Unit(KSNODETYPE_DEMUX), SOURCE]).is_err());
    }

    #[test]
    fn fixed_filter_crossing_retains_the_correct_adapter_even_with_reused_local_ids() {
        let parts = [JACK, Kind::Input(ConnectorType::Software_Fixed), Kind::Output(ConnectorType::Software_Fixed), EQ, SOURCE];
        let path = trace(0, |&i| {
            let (adapter, local) = if i < 2 { ("jack", i) } else { ("wave", i - 2) };
            let part = Part { local: local as u32, adapter: adapter.into(), kind: parts[i].clone() };
            Ok((part, (i + 1 < parts.len()).then_some(i + 1)))
        })
        .unwrap();
        assert_eq!(path.eq.adapter, "wave");
        assert_eq!(path.eq.local, 1);
        assert!(route(&parts).is_err());
    }

    #[test]
    fn cycles_and_oversized_routes_stop() {
        assert!(
            trace(0, |&index| {
                let part = Part { adapter: "a".into(), local: index, kind: if index == 0 { JACK } else { EQ } };
                Ok((part, Some(1)))
            })
            .is_err()
        );
        let mut long = vec![Kind::Unit(GUID::zeroed()); MAX_PARTS];
        long.insert(0, JACK);
        long.extend([EQ, SOURCE]);
        assert!(route(&long).is_err());
    }
}

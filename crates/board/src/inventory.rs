// SPDX-License-Identifier: GPL-3.0-or-later
// OpenLinkHub database/external/memory.json and src/devices/memory/memory.go, getDevices (GPL-3.0-or-later).
//! DMTF DSP0134, Memory Device (type 17). Windows returns its cached SMBIOS table.
//! Never select a page in SPD to get a part number, or assume a socket label gives a bus address.
use std::sync::OnceLock;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Generation {
    Ddr4,
    Ddr5,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Inventory {
    pub(crate) generation: Option<Generation>,
    pub(crate) rt_only: bool,
    pub(crate) tested_kit: bool,
}

pub(crate) fn inventory() -> Inventory {
    static MEMORY: OnceLock<Inventory> = OnceLock::new();
    *MEMORY.get_or_init(|| crate::pawn::firmware().and_then(|table| parse(&table)).unwrap_or_default())
}

fn rt_part(part: &[u8]) -> bool {
    let Some(sku) = part.strip_prefix(b"CMN") else { return false };
    let capacity = sku.iter().take_while(|c| c.is_ascii_digit()).count();
    part.len() > 15 && (1..=3).contains(&capacity) && sku[capacity..].starts_with(b"GX4M") && sku.iter().all(u8::is_ascii_alphanumeric)
}

fn parse(raw: &[u8]) -> Option<Inventory> {
    let len = u32::from_le_bytes(raw.get(4..8)?.try_into().ok()?) as usize;
    let mut rest = raw.get(8..)?.get(..len)?;
    let mut generation = None;
    let mut rt_only = true;
    let mut tested_kit = true;
    while !rest.is_empty() {
        let [ty, size, ..] = rest else { return None };
        if *size < 4 {
            return None;
        }
        let (data, strings) = rest.split_at_checked(usize::from(*size))?;
        let end = strings.windows(2).position(|pair| pair == [0, 0])?;
        rest = strings.get(end + 2..)?;
        if *ty == 127 {
            break;
        }
        if *ty != 17 || data.get(12..14)? == [0, 0] {
            continue;
        }
        let kind = match *data.get(18)? {
            0x1A => Generation::Ddr4,
            0x22 => Generation::Ddr5,
            _ => return None,
        };
        if generation.is_some_and(|prev| prev != kind) {
            return None;
        }
        generation = Some(kind);
        let number = data.get(26).and_then(|i| i.checked_sub(1));
        let part = number.and_then(|i| strings.get(..end)?.split(|b| *b == 0).nth(usize::from(i))).unwrap_or_default().trim_ascii();
        // On a mixed machine a firmware string cannot be tied to a bus address.
        rt_only &= kind == Generation::Ddr4 && rt_part(part);
        tested_kit &= kind == Generation::Ddr5 && part == b"CMH32GX5M2B6200C36";
    }
    Some(Inventory { generation: Some(generation?), rt_only, tested_kit })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table(parts: &[(u8, &str)]) -> Vec<u8> {
        let mut raw = vec![0; 8];
        for &(kind, part) in parts {
            let mut item = [0; 27];
            item[0] = 17;
            item[1] = 27;
            item[12] = u8::from(!part.is_empty());
            item[18] = kind;
            item[26] = 2;
            raw.extend(item);
            raw.extend(b"socket\0");
            raw.extend(part.as_bytes());
            raw.extend(if part.is_empty() { &b"\0"[..] } else { &b"\0\0"[..] });
        }
        let length = raw.len() - 8;
        raw[4..8].copy_from_slice(&(length as u32).to_le_bytes());
        raw
    }

    #[test]
    fn memory_type_and_part_are_checked_for_every_occupied_socket() {
        let rt = (0x1A, "CMN32GX4M2Z3600C16  ");
        let pro = (0x1A, "CMW16GX4M2C3200C16");
        let tested = (0x22, "CMH32GX5M2B6200C36");
        assert!(parse(&table(&[rt, (0, ""), rt])).unwrap().rt_only);
        assert!(!parse(&table(&[rt, pro])).unwrap().rt_only);
        assert!(!parse(&table(&[(0x1A, "CMN32GX4")])).unwrap().rt_only);
        assert!(!parse(&table(&[(0x1A, "CMNnot-a-kit-GX4M")])).unwrap().rt_only);
        assert!(parse(&table(&[tested, tested])).unwrap().tested_kit);
        assert!(!parse(&table(&[tested, (0x22, "CMH32GX5M2B6400C36")])).unwrap().tested_kit);
        assert!(parse(&table(&[rt, tested])).is_none());
        assert!(parse(&table(&[(0x20, "unknown")])).is_none());
    }

    #[test]
    fn malformed_firmware_never_enables_rt() {
        let mut raw = table(&[(0x1A, "CMN32GX4M2Z3600C16")]);
        for n in 0..raw.len() {
            assert_eq!(parse(&raw[..n]), None);
        }
        raw[34] = 0;
        assert!(!parse(&raw).unwrap().rt_only);
        raw[9] = 0;
        assert_eq!(parse(&raw), None);
    }
}

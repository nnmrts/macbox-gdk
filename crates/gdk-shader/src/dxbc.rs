//! The DXBC container: a header, then a table of FourCC-tagged parts.
//!
//! ```text
//! 0x00  "DXBC"
//! 0x04  digest[16]
//! 0x14  version major u16, minor u16
//! 0x18  total size u32
//! 0x1C  part count u32
//! 0x20  part offsets u32[count]
//! part: fourcc[4], size u32, data[size]
//! ```

use crate::ShaderError;

#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub struct FourCC(pub [u8; 4]);

impl FourCC {
    pub const DXIL: FourCC = FourCC(*b"DXIL");
    /// Native code from another compiler, in place of `DXIL`
    /// ([`crate::native::fspx_program`]).
    pub const ACCC: FourCC = FourCC(*b"ACCC");
    pub const PSV0: FourCC = FourCC(*b"PSV0");
    pub const ISG1: FourCC = FourCC(*b"ISG1");
    pub const OSG1: FourCC = FourCC(*b"OSG1");
    /// Per-primitive outputs of a mesh shader.
    pub const PSG1: FourCC = FourCC(*b"PSG1");
    pub const SFI0: FourCC = FourCC(*b"SFI0");
    pub const HASH: FourCC = FourCC(*b"HASH");
}

impl std::fmt::Debug for FourCC {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "{}", self)
    }
}

impl std::fmt::Display for FourCC {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        for &b in &self.0 {
            let c = if b.is_ascii_graphic() { b as char } else { '.' };
            write!(f, "{c}")?;
        }
        Ok(())
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Part<'a> {
    pub fourcc: FourCC,
    pub data: &'a [u8],
}

#[derive(Debug, Clone)]
pub struct Container<'a> {
    pub parts: Vec<Part<'a>>,
}

const HEADER_SIZE: usize = 0x20;
const MAX_PARTS: usize = 256;

impl<'a> Container<'a> {
    pub fn parse(data: &'a [u8]) -> Result<Self, ShaderError> {
        if data.len() < HEADER_SIZE || &data[0..4] != b"DXBC" {
            return Err(ShaderError::NotDxbc);
        }
        let total = u32_at(data, 0x18)? as usize;
        if total > data.len() || total < HEADER_SIZE {
            return Err(ShaderError::Malformed("container size disagrees with data"));
        }
        let data = &data[..total];
        let count = u32_at(data, 0x1C)? as usize;
        if count > MAX_PARTS {
            return Err(ShaderError::Malformed("implausible part count"));
        }
        let mut parts = Vec::with_capacity(count);
        for i in 0..count {
            let offset = u32_at(data, HEADER_SIZE + 4 * i)? as usize;
            let fourcc = FourCC(
                data.get(offset..offset + 4)
                    .ok_or(ShaderError::Malformed("part header out of bounds"))?
                    .try_into()
                    .expect("4 bytes"),
            );
            let size = u32_at(data, offset + 4)? as usize;
            let body = data
                .get(offset + 8..offset + 8 + size)
                .ok_or(ShaderError::Malformed("part data out of bounds"))?;
            parts.push(Part { fourcc, data: body });
        }
        Ok(Container { parts })
    }

    pub fn part(&self, fourcc: FourCC) -> Option<&Part<'a>> {
        self.parts.iter().find(|p| p.fourcc == fourcc)
    }

    /// The shader's entry-point name, as its `PSV0` part records it
    /// ([`psv0_entry_name`]).
    pub fn entry_name(&self) -> Option<&'a str> {
        psv0_entry_name(self.part(FourCC::PSV0)?.data)
    }
}

/// The entry-point name in a `PSV0` (pipeline state validation) part, if it
/// has one: from version 3 of its runtime info on, that points into the
/// part's string table. `None` for an older, truncated or odd part, and for a
/// name that is not printable ASCII.
///
/// ```text
/// u32 runtime info size, runtime info[size]  (entry name offset at 48, from size 52)
/// u32 resource count, then if any: u32 stride, resources[count * stride]
/// u32 string table size, string table[size]  (from runtime info size 36)
/// ```
pub fn psv0_entry_name(part: &[u8]) -> Option<&str> {
    const NAME_AT: usize = 48;
    let info = u32_at(part, 0).ok()? as usize;
    if info < NAME_AT + 4 {
        return None;
    }
    let name_offset = u32_at(part, 4 + NAME_AT).ok()? as usize;
    let mut at = 4usize.checked_add(info)?;
    let resources = u32_at(part, at).ok()? as usize;
    at += 4;
    if resources > 0 {
        let stride = u32_at(part, at).ok()? as usize;
        at = at.checked_add(4)?.checked_add(resources.checked_mul(stride)?)?;
    }
    let size = u32_at(part, at).ok()? as usize;
    let start = at.checked_add(4)?;
    let table = part.get(start..start.checked_add(size)?)?;
    let rest = table.get(name_offset..)?;
    let name = &rest[..rest.iter().position(|&b| b == 0)?];
    if name.is_empty() || name.len() > 256 || !name.iter().all(u8::is_ascii_graphic) {
        return None;
    }
    std::str::from_utf8(name).ok()
}

pub(crate) fn u16_at(data: &[u8], at: usize) -> Result<u16, ShaderError> {
    data.get(at..at + 2)
        .map(|b| u16::from_le_bytes(b.try_into().expect("2 bytes")))
        .ok_or(ShaderError::Malformed("truncated"))
}

pub(crate) fn u32_at(data: &[u8], at: usize) -> Result<u32, ShaderError> {
    data.get(at..at + 4)
        .map(|b| u32::from_le_bytes(b.try_into().expect("4 bytes")))
        .ok_or(ShaderError::Malformed("truncated"))
}

pub(crate) fn u64_at(data: &[u8], at: usize) -> Result<u64, ShaderError> {
    data.get(at..at + 8)
        .map(|b| u64::from_le_bytes(b.try_into().expect("8 bytes")))
        .ok_or(ShaderError::Malformed("truncated"))
}

/// Builds a container from parts (test helper).
#[cfg(test)]
pub fn build(parts: &[(FourCC, &[u8])]) -> Vec<u8> {
    let table = HEADER_SIZE + 4 * parts.len();
    let total = table + parts.iter().map(|(_, d)| 8 + d.len()).sum::<usize>();
    let mut out = Vec::with_capacity(total);
    out.extend_from_slice(b"DXBC");
    out.extend_from_slice(&[0; 16]);
    out.extend_from_slice(&1u16.to_le_bytes());
    out.extend_from_slice(&0u16.to_le_bytes());
    out.extend_from_slice(&(total as u32).to_le_bytes());
    out.extend_from_slice(&(parts.len() as u32).to_le_bytes());
    let mut offset = table;
    for (_, d) in parts {
        out.extend_from_slice(&(offset as u32).to_le_bytes());
        offset += 8 + d.len();
    }
    for (fourcc, d) in parts {
        out.extend_from_slice(&fourcc.0);
        out.extend_from_slice(&(d.len() as u32).to_le_bytes());
        out.extend_from_slice(d);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn round_trips_parts() {
        let bytes = build(&[(FourCC::SFI0, &[1, 2, 3, 4]), (FourCC::HASH, &[9; 20])]);
        let c = Container::parse(&bytes).unwrap();
        assert_eq!(c.parts.len(), 2);
        assert_eq!(c.part(FourCC::SFI0).unwrap().data, &[1, 2, 3, 4]);
        assert_eq!(c.part(FourCC::HASH).unwrap().data.len(), 20);
        assert!(c.part(FourCC::DXIL).is_none());
    }

    /// A `PSV0` part with runtime info of `info` bytes (the entry name offset
    /// `name_at` where it fits), `resources` resources of 24 bytes each, and
    /// the string table `strings`.
    fn psv0(info: usize, name_at: u32, resources: u32, strings: &[u8]) -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&(info as u32).to_le_bytes());
        let mut runtime = vec![0xAB; info];
        if info >= 52 {
            runtime[48..52].copy_from_slice(&name_at.to_le_bytes());
        }
        p.extend_from_slice(&runtime);
        p.extend_from_slice(&resources.to_le_bytes());
        if resources > 0 {
            p.extend_from_slice(&24u32.to_le_bytes());
            p.resize(p.len() + 24 * resources as usize, 0x11);
        }
        p.extend_from_slice(&(strings.len() as u32).to_le_bytes());
        p.extend_from_slice(strings);
        p.extend_from_slice(&0u32.to_le_bytes()); // semantic index count
        p
    }

    const STRINGS: &[u8] = b"\0SV_Target\0main_entry_1\0\0\0";

    #[test]
    fn reads_the_entry_name_from_psv0() {
        for resources in [0, 3] {
            let part = psv0(52, 11, resources, STRINGS);
            let bytes = build(&[(FourCC::SFI0, &[0; 8]), (FourCC::PSV0, &part)]);
            let c = Container::parse(&bytes).unwrap();
            assert_eq!(c.entry_name(), Some("main_entry_1"), "{resources} resources");
        }
        // A later runtime info, larger than version 3's.
        assert_eq!(psv0_entry_name(&psv0(64, 11, 1, STRINGS)), Some("main_entry_1"));
    }

    #[test]
    fn odd_psv0_has_no_entry_name() {
        let bytes = build(&[(FourCC::SFI0, &[0; 8])]);
        assert_eq!(Container::parse(&bytes).unwrap().entry_name(), None, "no PSV0");
        assert_eq!(psv0_entry_name(&[]), None);
        assert_eq!(psv0_entry_name(&psv0(48, 11, 0, STRINGS)), None, "runtime info before version 3");
        assert_eq!(psv0_entry_name(&psv0(52, 400, 0, STRINGS)), None, "offset past the table");
        assert_eq!(psv0_entry_name(&psv0(52, 0, 0, STRINGS)), None, "empty name");
        let whole = psv0(52, 11, 0, STRINGS);
        assert_eq!(psv0_entry_name(&whole[..whole.len() - 12]), None, "table cut short");
        assert_eq!(psv0_entry_name(&psv0(52, 11, 0, b"\0SV_Target\0main")), None, "name without its end");
        assert_eq!(psv0_entry_name(&psv0(52, 1, 0, b"\0odd name\0")), None, "not printable");
        let mut many = whole.clone();
        many[56..60].copy_from_slice(&u32::MAX.to_le_bytes());
        assert_eq!(psv0_entry_name(&many), None, "implausible resource count");
    }

    #[test]
    fn rejects_bad_input() {
        assert_eq!(Container::parse(b"nope").unwrap_err(), ShaderError::NotDxbc);
        let mut bytes = build(&[(FourCC::SFI0, &[0; 8])]);
        let last = bytes.len() - 1;
        bytes[0x20] = 0xFF; // corrupt the first part offset
        assert!(Container::parse(&bytes).is_err());
        bytes.truncate(last);
        assert!(Container::parse(&bytes).is_err());
    }
}

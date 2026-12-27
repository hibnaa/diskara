//! Sequential reader for the NTFS master file table.
//!
//! Works on any source of sectors, so images can be tested on every platform.
//! On-disk values are untrusted: offsets are checked before every access and
//! damaged records are skipped.
use crate::{Entry, flags};
use std::{
    collections::HashMap,
    io::{self, Read, Write},
};

pub trait ReadAt {
    /// Offsets and lengths are multiples of 4 KiB, except for the boot sector
    /// probe, which reads the first 4 KiB.
    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> io::Result<()>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Node {
    pub parent: u64,
    pub entry: Entry,
}
/// File reference of the root directory, without its sequence number.
pub const ROOT: u64 = 5;
/// Records below this number hold file system metadata.
const RESERVED: u64 = 24;
pub const RECORD_MASK: u64 = (1 << 48) - 1;

fn bad(message: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, message)
}
fn u16_at(b: &[u8], i: usize) -> Option<u16> {
    Some(u16::from_le_bytes(b.get(i..i + 2)?.try_into().ok()?))
}
fn u32_at(b: &[u8], i: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(i..i + 4)?.try_into().ok()?))
}
fn u64_at(b: &[u8], i: usize) -> Option<u64> {
    Some(u64::from_le_bytes(b.get(i..i + 8)?.try_into().ok()?))
}

/// Restore the last two bytes of each sector from the update sequence array.
fn fixup(record: &mut [u8]) -> Option<()> {
    let at = u16_at(record, 4)? as usize;
    let count = u16_at(record, 6)? as usize;
    let tag = u16_at(record, at)?;
    if count == 0 || (count - 1) * 512 > record.len() {
        return None;
    }
    for i in 1..count {
        let value = u16_at(record, at + i * 2)?;
        let end = i * 512 - 2;
        if u16_at(record, end)? != tag {
            return None;
        }
        record[end..end + 2].copy_from_slice(&value.to_le_bytes());
    }
    Some(())
}

/// Visit `(type, attribute bytes)` pairs.
fn attributes(record: &[u8]) -> impl Iterator<Item = (u32, &[u8])> {
    let mut at = u16_at(record, 20).map_or(usize::MAX, usize::from);
    std::iter::from_fn(move || {
        let kind = u32_at(record, at)?;
        if kind == u32::MAX {
            return None;
        }
        let length = u32_at(record, at + 4)? as usize;
        if length < 24 {
            return None;
        }
        let body = record.get(at..at.checked_add(length)?)?;
        at += length;
        Some((kind, body))
    })
}
fn resident(attribute: &[u8]) -> Option<&[u8]> {
    if attribute[8] != 0 {
        return None;
    }
    let length = u32_at(attribute, 16)? as usize;
    let at = u16_at(attribute, 20)? as usize;
    attribute.get(at..at.checked_add(length)?)
}
/// Cluster runs `(first cluster, length)` of a nonresident attribute.
fn runs(attribute: &[u8]) -> Option<Vec<(Option<u64>, u64)>> {
    let mut at = u16_at(attribute, 32)? as usize;
    let (mut out, mut cluster) = (Vec::new(), 0i64);
    loop {
        let head = *attribute.get(at)?;
        if head == 0 {
            return Some(out);
        }
        let (n, m) = ((head & 15) as usize, (head >> 4) as usize);
        if n == 0 || n > 8 || m > 8 {
            return None;
        }
        let number = |bytes: &[u8]| bytes.iter().rev().fold(0u64, |v, &b| v << 8 | u64::from(b));
        let length = number(attribute.get(at + 1..at + 1 + n)?);
        let offset = attribute.get(at + 1 + n..at + 1 + n + m)?;
        at += 1 + n + m;
        if m == 0 {
            out.push((None, length));
            continue;
        }
        let shift = 64 - 8 * m as u32;
        cluster = cluster.checked_add((number(offset) << shift) as i64 >> shift)?;
        out.push((Some(u64::try_from(cluster).ok()?), length));
    }
}

#[derive(Default)]
struct Parts {
    names: Vec<(u64, u8, String)>,
    size: Option<(u64, u64, u16)>,
    /// Creation, modification and DOS attributes.
    times: Option<(u32, u32, u32)>,
}
fn unix_time(ticks: u64) -> u32 {
    (ticks as i64 / 10_000_000 - 11_644_473_600).clamp(0, u32::MAX.into()) as u32
}
impl Parts {
    fn add(&mut self, record: &[u8]) {
        for (kind, attribute) in attributes(record) {
            // Damaged attributes contribute nothing.
            let _ = self.attribute(kind, attribute);
        }
    }
    fn attribute(&mut self, kind: u32, a: &[u8]) -> Option<()> {
        match kind {
            0x10 => {
                let v = resident(a)?;
                self.times = Some((
                    unix_time(u64_at(v, 0)?),
                    unix_time(u64_at(v, 8)?),
                    u32_at(v, 32)?,
                ));
            }
            0x30 => {
                let v = resident(a)?;
                let n = *v.get(64)? as usize;
                let space = *v.get(65)?;
                let units: Vec<u16> = v
                    .get(66..66 + n * 2)?
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|c| u16::from_le_bytes([c[0], c[1]]))
                    .collect();
                self.names
                    .push((u64_at(v, 0)?, space, String::from_utf16_lossy(&units)));
            }
            // Only the unnamed stream, and only its first extent.
            0x80 if a[9] == 0 => {
                let bits = u16_at(a, 12)?;
                let mut f = 0;
                if bits & 0x00ff != 0 {
                    f |= flags::COMPRESSED
                }
                if bits & 0x8000 != 0 {
                    f |= flags::SPARSE
                }
                self.size = Some(if a[8] == 0 {
                    (u32_at(a, 16)?.into(), 0, f)
                } else if u64_at(a, 16)? == 0 {
                    // Sparse and compressed streams store the space in use
                    // separately from the reserved range.
                    let used = if f != 0 && u16_at(a, 34)? != 0 {
                        64
                    } else {
                        40
                    };
                    (u64_at(a, 48)?, u64_at(a, used)?, f)
                } else {
                    return None;
                });
            }
            _ => {}
        }
        Some(())
    }
    fn merge(&mut self, other: Self) {
        self.names.extend(other.names);
        self.size = self.size.or(other.size);
        self.times = self.times.or(other.times);
    }
    fn emit(
        self,
        id: u64,
        dir: bool,
        sink: &mut dyn FnMut(&Node) -> io::Result<()>,
    ) -> io::Result<()> {
        let (created, modified, dos) = self.times.unwrap_or_default();
        let (size, allocated, extra) = self.size.unwrap_or_default();
        let mut f = extra;
        for (bit, flag) in [
            (0x2, flags::HIDDEN),
            (0x4, flags::SYSTEM),
            (0x1000 | 0x40_0000 | 0x4_0000, flags::OFFLINE),
        ] {
            if dos & bit != 0 {
                f |= flag
            }
        }
        if dir {
            f |= flags::DIR
        }
        for (parent, space, name) in self.names {
            // Namespace 2 is the generated 8.3 alias of another entry.
            if space == 2 || name.is_empty() {
                continue;
            }
            // Internal files below $Extend are not reachable by path.
            let above = parent & RECORD_MASK;
            if above < RESERVED && above != ROOT {
                continue;
            }
            sink(&Node {
                parent,
                entry: Entry {
                    name,
                    id,
                    size: if dir { 0 } else { size },
                    allocated: if dir { 0 } else { allocated },
                    created,
                    modified,
                    flags: f,
                },
            })?;
        }
        Ok(())
    }
}

/// Reparse points store their tag in attribute 0xC0.
fn is_link(record: &[u8]) -> bool {
    attributes(record).any(|(kind, a)| {
        kind == 0xc0
            && resident(a)
                .and_then(|v| u32_at(v, 0))
                .is_some_and(|tag| tag & 0x2000_0000 != 0)
    })
}

/// Stream every user-visible name. Order follows the table, so parents may
/// come after their children. Reads are sequential in 1 MiB blocks.
pub fn read(
    source: &mut dyn ReadAt,
    sink: &mut dyn FnMut(&Node) -> io::Result<()>,
) -> io::Result<()> {
    let mut boot = vec![0u8; 4096];
    source.read_at(0, &mut boot)?;
    if &boot[3..11] != b"NTFS    " {
        return Err(bad("not an NTFS volume"));
    }
    let sector = u64::from(u16_at(&boot, 11).unwrap_or(0));
    let cluster = match boot[13] {
        n @ 1..=128 => u64::from(n) * sector,
        n @ 244..=255 => sector << (256 - u32::from(n)),
        _ => 0,
    };
    let record_size = match boot[64] as i8 {
        n @ 1.. => n as u64 * cluster,
        n @ -16..=-9 => 1u64 << -i32::from(n),
        _ => 0,
    } as usize;
    if !(512..=4096).contains(&sector)
        || !(512..=2 << 20).contains(&cluster)
        || !matches!(record_size, 1024 | 2048 | 4096)
    {
        return Err(bad("unsupported NTFS geometry"));
    }
    let start = u64_at(&boot, 48)
        .and_then(|c| c.checked_mul(cluster))
        .ok_or(bad("invalid table offset"))?;
    let mut first = vec![0; 4096];
    let aligned = start & !4095;
    source.read_at(aligned, &mut first)?;
    let skip = (start - aligned) as usize;
    let mut first = first
        .get(skip..skip + record_size)
        .ok_or(bad("invalid table offset"))?
        .to_vec();
    if !first.starts_with(b"FILE") || fixup(&mut first).is_none() {
        return Err(bad("damaged file table"));
    }
    let data = attributes(&first)
        .find(|(kind, a)| *kind == 0x80 && a[8] != 0 && a[9] == 0)
        .ok_or(bad("file table has no data"))?
        .1;
    // A very fragmented table continues in extension records.
    if attributes(&first).any(|(kind, _)| kind == 0x20) {
        let last = u64_at(data, 24).unwrap_or(0);
        if (last + 1) * cluster < u64_at(data, 48).unwrap_or(0) {
            return Err(bad("fragmented file table is not supported"));
        }
    }
    let total = u64_at(data, 56).ok_or(bad("file table has no size"))? / record_size as u64;
    let extents = runs(data).ok_or(bad("invalid file table runs"))?;

    let mut waiting: HashMap<u64, (u64, bool, bool, Parts)> = HashMap::new();
    let mut extra: HashMap<u64, Parts> = HashMap::new();
    let mut buffer = Vec::new();
    // Clusters can be smaller than a record, so records may span runs.
    let mut carry: Vec<u8> = Vec::new();
    let mut number = 0u64;
    'table: for (cluster_start, length) in extents {
        let mut offset = cluster_start
            .and_then(|c| c.checked_mul(cluster))
            .ok_or(bad("sparse file table"))?;
        let mut left = length
            .checked_mul(cluster)
            .ok_or(bad("invalid file table runs"))?;
        while left > 0 {
            let n = left.min(1 << 20) as usize;
            // Keep device alignment for volumes with sub-4K clusters.
            let shift = (offset & 4095) as usize;
            buffer.resize((shift + n).next_multiple_of(4096), 0);
            source.read_at(offset - shift as u64, &mut buffer)?;
            carry.extend_from_slice(&buffer[shift..shift + n]);
            offset += n as u64;
            left -= n as u64;
            let whole = carry.len() / record_size * record_size;
            for record in carry[..whole].chunks_exact_mut(record_size) {
                if number >= total {
                    break 'table;
                }
                let index = number;
                number += 1;
                // Reserved metadata files, except for the root itself.
                if index < RESERVED || !record.starts_with(b"FILE") || fixup(record).is_none() {
                    continue;
                }
                let bits = u16_at(record, 22).unwrap_or(0);
                if bits & 1 == 0 {
                    continue;
                }
                let id = index | u64::from(u16_at(record, 16).unwrap_or(0)) << 48;
                let base = u64_at(record, 32).unwrap_or(0);
                let mut parts = Parts::default();
                parts.add(record);
                if base != 0 {
                    extra.entry(base).or_default().merge(parts);
                } else {
                    let (dir, link) = (bits & 2 != 0, is_link(record));
                    if attributes(record).any(|(kind, _)| kind == 0x20) {
                        waiting.insert(id, (id, dir, link, parts));
                    } else {
                        emit(parts, id, dir, link, sink)?;
                    }
                }
            }
            carry.drain(..whole);
        }
    }
    for (_, (id, dir, link, mut parts)) in waiting {
        if let Some(more) = extra.remove(&id) {
            parts.merge(more);
        }
        emit(parts, id, dir, link, sink)?;
    }
    Ok(())
}
fn emit(
    mut parts: Parts,
    id: u64,
    dir: bool,
    link: bool,
    sink: &mut dyn FnMut(&Node) -> io::Result<()>,
) -> io::Result<()> {
    if link {
        let (size, allocated, f) = parts.size.unwrap_or_default();
        parts.size = Some((size, allocated, f | flags::LINK));
    }
    parts.emit(id, dir, sink)
}

const LIMIT: usize = 4096;
/// Append one record to a helper stream.
pub fn encode(out: &mut dyn Write, node: &Node) -> io::Result<()> {
    let e = &node.entry;
    let name = e.name.as_bytes();
    if name.len() > LIMIT {
        return Ok(());
    }
    let mut head = [0u8; 45];
    head[0] = 1;
    head[1..9].copy_from_slice(&node.parent.to_le_bytes());
    head[9..17].copy_from_slice(&e.id.to_le_bytes());
    head[17..25].copy_from_slice(&e.size.to_le_bytes());
    head[25..33].copy_from_slice(&e.allocated.to_le_bytes());
    head[33..37].copy_from_slice(&e.created.to_le_bytes());
    head[37..41].copy_from_slice(&e.modified.to_le_bytes());
    head[41..43].copy_from_slice(&e.flags.to_le_bytes());
    head[43..45].copy_from_slice(&(name.len() as u16).to_le_bytes());
    out.write_all(&head)?;
    out.write_all(name)
}
/// Terminate a stream. Its absence tells the receiver about a crash.
pub fn finish(out: &mut dyn Write) -> io::Result<()> {
    out.write_all(&[0])?;
    out.flush()
}
pub fn decode(
    input: &mut dyn Read,
    sink: &mut dyn FnMut(&Node) -> io::Result<()>,
) -> io::Result<()> {
    let mut node = Node::default();
    let mut name = Vec::new();
    loop {
        let mut head = [0u8; 45];
        input.read_exact(&mut head[..1])?;
        match head[0] {
            0 => return Ok(()),
            1 => {}
            _ => return Err(bad("invalid helper record")),
        }
        input.read_exact(&mut head[1..])?;
        let e = &mut node.entry;
        node.parent = u64_at(&head, 1).unwrap();
        e.id = u64_at(&head, 9).unwrap();
        e.size = u64_at(&head, 17).unwrap();
        e.allocated = u64_at(&head, 25).unwrap();
        e.created = u32_at(&head, 33).unwrap();
        e.modified = u32_at(&head, 37).unwrap();
        e.flags = u16_at(&head, 41).unwrap();
        let n = u16_at(&head, 43).unwrap() as usize;
        if n > LIMIT {
            return Err(bad("oversized helper record"));
        }
        name.resize(n, 0);
        input.read_exact(&mut name)?;
        e.name.clear();
        e.name
            .push_str(std::str::from_utf8(&name).map_err(|_| bad("invalid helper name"))?);
        sink(&node)?;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    impl ReadAt for io::Cursor<Vec<u8>> {
        fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
            assert!(offset.is_multiple_of(4096) && buffer.len().is_multiple_of(4096));
            self.set_position(offset);
            self.read_exact(buffer)
        }
    }

    #[test]
    fn stream_roundtrip_and_truncation() {
        let node = Node {
            parent: 5 | 5 << 48,
            entry: Entry {
                name: "Çalışma 東京.txt".into(),
                id: 77,
                size: 1 << 40,
                allocated: 4096,
                created: 1,
                modified: u32::MAX,
                flags: flags::SPARSE,
            },
        };
        let mut bytes = Vec::new();
        encode(&mut bytes, &node).unwrap();
        encode(&mut bytes, &Node::default()).unwrap();
        finish(&mut bytes).unwrap();
        let mut seen = Vec::new();
        decode(&mut &bytes[..], &mut |n| {
            seen.push(n.clone());
            Ok(())
        })
        .unwrap();
        assert_eq!(seen, [node, Node::default()]);
        for cut in 0..bytes.len() {
            assert!(decode(&mut &bytes[..cut], &mut |_| Ok(())).is_err());
        }
    }

    #[test]
    fn run_lists() {
        let mut a = vec![0u8; 34];
        a[32] = 34;
        a.extend([0x21, 0x18, 0x34, 0x56, 0x11, 0x02, 0xf0, 0x01, 0x03, 0x00]);
        assert_eq!(
            runs(&a).unwrap(),
            [(Some(0x5634), 0x18), (Some(0x5624), 2), (None, 3)]
        );
        a.pop();
        assert_eq!(runs(&a), None);
    }

    #[test]
    fn rejects_garbage_without_panicking() {
        let mut image = vec![0u8; 1 << 16];
        let run = |image: &[u8]| {
            let mut c = io::Cursor::new(image.to_vec());
            read(&mut c, &mut |_| Ok(()))
        };
        assert!(run(&image).is_err());
        image[3..11].copy_from_slice(b"NTFS    ");
        let mut seed = 1u64;
        for _ in 0..500 {
            for b in &mut image[11..80] {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                *b = (seed >> 56) as u8;
            }
            let _ = run(&image);
        }
        assert!(run(&image).is_err());
    }
}

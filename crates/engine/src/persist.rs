//! Snapshot files. A snapshot is written next to the old one, flushed and
//! renamed over it, so a crash leaves either the old or the new version.
//! Changes made after a snapshot are replayed from the volume's journal.
//!
//! Layout, little endian: magic, header, columns, side tables, checksum.
use crate::index::{DEAD, Id, Index};
use diskara_platform::{Position, flags, replace};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, BufReader, BufWriter, Read, Write},
    path::Path,
};

const MAGIC: [u8; 8] = *b"DISKARA\x01";
const BLOCK: usize = 64 * 1024;

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Header {
    /// Resume point. `None` for volumes without a persistent journal.
    pub position: Option<Position>,
    /// Unix time of the last full scan.
    pub scanned: u64,
    /// Fingerprint of the exclusion rules in effect.
    pub rules: u64,
}

/// Word-wise multiplicative hash. Detects damage, not manipulation.
struct Checksum(u64);
impl Checksum {
    fn update(&mut self, bytes: &[u8]) {
        let mut words = bytes.chunks_exact(8);
        let mut h = self.0;
        for w in &mut words {
            h = (h.rotate_left(23) ^ u64::from_le_bytes(w.try_into().unwrap()))
                .wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        for &b in words.remainder() {
            h = (h.rotate_left(23) ^ u64::from(b) ^ 0x100).wrapping_mul(0x9e37_79b9_7f4a_7c15);
        }
        self.0 = h;
    }
}
struct Sink<W> {
    inner: W,
    sum: Checksum,
    block: Vec<u8>,
}
impl<W: Write> Sink<W> {
    fn bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        for part in bytes.chunks(BLOCK) {
            self.sum.update(part);
            self.inner.write_all(part)?;
        }
        Ok(())
    }
    fn u64(&mut self, v: u64) -> io::Result<()> {
        self.bytes(&v.to_le_bytes())
    }
    fn column<T: Copy, const N: usize>(
        &mut self,
        values: &[T],
        encode: impl Fn(T) -> [u8; N],
    ) -> io::Result<()> {
        for part in values.chunks(BLOCK / N) {
            let mut block = std::mem::take(&mut self.block);
            block.clear();
            for &v in part {
                block.extend_from_slice(&encode(v));
            }
            self.bytes(&block)?;
            self.block = block;
        }
        Ok(())
    }
    fn text(&mut self, s: &str) -> io::Result<()> {
        self.u64(s.len() as u64)?;
        self.bytes(s.as_bytes())
    }
}
struct Source<R> {
    inner: R,
    sum: Checksum,
    /// Bytes left in the file bound every allocation.
    left: u64,
}
fn damaged() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, "damaged index file")
}
impl<R: Read> Source<R> {
    fn fill(&mut self, buffer: &mut [u8]) -> io::Result<()> {
        self.left = self
            .left
            .checked_sub(buffer.len() as u64)
            .ok_or_else(damaged)?;
        self.inner.read_exact(buffer)?;
        self.sum.update(buffer);
        Ok(())
    }
    fn u64(&mut self) -> io::Result<u64> {
        let mut b = [0; 8];
        self.fill(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }
    fn count(&mut self, width: u64) -> io::Result<usize> {
        let n = self.u64()?;
        if n.checked_mul(width).is_none_or(|b| b > self.left) {
            return Err(damaged());
        }
        Ok(n as usize)
    }
    fn raw(&mut self, n: usize) -> io::Result<Vec<u8>> {
        if n as u64 > self.left {
            return Err(damaged());
        }
        let mut out = vec![0; n];
        for part in out.chunks_mut(BLOCK) {
            self.fill(part)?;
        }
        Ok(out)
    }
    fn column<T, const N: usize>(
        &mut self,
        n: usize,
        decode: impl Fn([u8; N]) -> T,
    ) -> io::Result<Vec<T>> {
        if (n * N) as u64 > self.left {
            return Err(damaged());
        }
        let mut out = Vec::with_capacity(n);
        let mut block = vec![0; BLOCK.min(n * N)];
        while out.len() < n {
            let bytes = (n - out.len()).min(BLOCK / N) * N;
            self.fill(&mut block[..bytes])?;
            out.extend(
                block[..bytes]
                    .chunks_exact(N)
                    .map(|c| decode(c.try_into().unwrap())),
            );
        }
        Ok(out)
    }
    fn text(&mut self) -> io::Result<String> {
        let n = self.count(1)?;
        String::from_utf8(self.raw(n)?).map_err(|_| damaged())
    }
}

pub fn save(index: &Index, header: &Header, path: &Path) -> io::Result<u64> {
    let temporary = path.with_extension("dkx.tmp");
    let result = write_to(index, header, &temporary).and_then(|n| {
        replace(&temporary, path)?;
        Ok(n)
    });
    if result.is_err() {
        // Free the space of a partial file, for example on a full disk.
        let _ = fs::remove_file(&temporary);
    }
    result
}
fn write_to(x: &Index, header: &Header, path: &Path) -> io::Result<u64> {
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)?;
    }
    let mut out = Sink {
        inner: BufWriter::with_capacity(4 * BLOCK, File::create(path)?),
        sum: Checksum(0),
        block: Vec::new(),
    };
    out.bytes(&MAGIC)?;
    let position = header.position.unwrap_or_default();
    out.u64(header.position.is_some().into())?;
    out.u64(position.journal)?;
    out.u64(position.next as u64)?;
    out.u64(header.scanned)?;
    out.u64(header.rules)?;
    out.text(&x.root)?;
    out.u64(x.unit.into())?;
    out.u64(x.slots() as u64)?;
    out.u64(x.names.len() as u64)?;
    out.bytes(&x.names)?;
    out.bytes(&x.upper)?;
    out.column(&x.offsets, u32::to_le_bytes)?;
    for c in [&x.parents, &x.sizes, &x.allocated, &x.modified, &x.created] {
        out.column(c, u32::to_le_bytes)?;
    }
    out.column(&x.flags, u16::to_le_bytes)?;
    out.column(&x.files, u64::to_le_bytes)?;
    for map in [&x.large, &x.large_allocated] {
        out.u64(map.len() as u64)?;
        for (&id, &v) in map {
            out.u64(id.into())?;
            out.u64(v)?;
        }
    }
    for map in [&x.exact, &x.renamed] {
        out.u64(map.len() as u64)?;
        for (&id, name) in map {
            out.u64(id.into())?;
            out.text(name)?;
        }
    }
    let sum = out.sum.0;
    out.u64(sum)?;
    let file = out.inner.into_inner().map_err(|e| e.into_error())?;
    Ok(file.metadata()?.len())
}

pub fn load(path: &Path) -> io::Result<(Index, Header)> {
    let file = File::open(path)?;
    let mut s = Source {
        left: file.metadata()?.len(),
        inner: BufReader::with_capacity(4 * BLOCK, file),
        sum: Checksum(0),
    };
    if s.raw(8)? != MAGIC {
        return Err(damaged());
    }
    let journaled = s.u64()? == 1;
    let position = Position {
        journal: s.u64()?,
        next: s.u64()? as i64,
    };
    let header = Header {
        position: journaled.then_some(position),
        scanned: s.u64()?,
        rules: s.u64()?,
    };
    let root = s.text()?;
    let unit = u32::try_from(s.u64()?).map_err(|_| damaged())?;
    let n = s.count(38)?;
    let bytes = s.count(1)?;
    if n == 0 || n >= u32::MAX as usize || unit == 0 {
        return Err(damaged());
    }
    let mut x = Index::empty(root, unit);
    x.names = s.raw(bytes)?;
    x.upper = s.raw(bytes.div_ceil(8))?;
    x.offsets = s.column(n + 1, u32::from_le_bytes)?;
    x.parents = s.column(n, u32::from_le_bytes)?;
    x.sizes = s.column(n, u32::from_le_bytes)?;
    x.allocated = s.column(n, u32::from_le_bytes)?;
    x.modified = s.column(n, u32::from_le_bytes)?;
    x.created = s.column(n, u32::from_le_bytes)?;
    x.flags = s.column(n, u16::from_le_bytes)?;
    x.files = s.column(n, u64::from_le_bytes)?;
    let id = |v: u64| (v < n as u64).then_some(v as Id).ok_or_else(damaged);
    for map in [&mut x.large, &mut x.large_allocated] {
        let count = s.count(16)?;
        *map = HashMap::with_capacity(count);
        for _ in 0..count {
            map.insert(id(s.u64()?)?, s.u64()?);
        }
    }
    for map in [&mut x.exact, &mut x.renamed] {
        let count = s.count(16)?;
        *map = HashMap::with_capacity(count);
        for _ in 0..count {
            map.insert(id(s.u64()?)?, s.text()?.into());
        }
    }
    let expected = s.sum.0;
    if s.u64()? != expected || s.left != 0 {
        return Err(damaged());
    }
    // The checksum covers accidents. These invariants keep a manipulated file
    // from causing out-of-bounds access.
    let ordered = x.offsets[0] == 0
        && x.offsets.is_sorted()
        && x.offsets.last().map(|&v| v as usize) == Some(bytes);
    let linked = x.parents.iter().all(|&p| (p as usize) < n)
        && x.parents[0] == 0
        && x.flags[0] & (flags::DIR | DEAD) == flags::DIR;
    if !ordered || !linked {
        return Err(damaged());
    }
    x.dead = x.flags.iter().filter(|&&f| f & DEAD != 0).count();
    x.finish_loading();
    Ok((x, header))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::{ROOT, tests::sample};

    fn dir(name: &str) -> std::path::PathBuf {
        let d = std::env::temp_dir().join(format!("diskara-persist-{name}-{}", std::process::id()));
        fs::create_dir_all(&d).unwrap();
        d
    }
    #[test]
    fn roundtrip_with_side_tables() {
        let d = dir("roundtrip");
        let path = d.join("c.dkx");
        let mut x = sample();
        x.relocate(2, ROOT, "Taşındı");
        x.remove(5);
        let header = Header {
            position: Some(Position {
                journal: 9,
                next: -1,
            }),
            scanned: 123,
            rules: 7,
        };
        let n = save(&x, &header, &path).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().len(), n);
        let (y, h) = load(&path).unwrap();
        assert_eq!(h, header);
        assert_eq!((y.len(), y.removed()), (x.len(), 1));
        for i in 0..5 {
            assert_eq!(x.path(i), y.path(i));
            assert_eq!((x.size(i), x.allocated(i)), (y.size(i), y.allocated(i)));
        }
        assert_eq!(y.directory_by_file(3), Some(2));
        fs::remove_dir_all(d).unwrap();
    }
    #[test]
    fn damage_and_interrupted_writes_are_detected() {
        let d = dir("damage");
        let path = d.join("c.dkx");
        save(&sample(), &Header::default(), &path).unwrap();
        let good = fs::read(&path).unwrap();
        for i in 0..good.len() {
            let mut b = good.clone();
            b[i] ^= 0x10;
            fs::write(&path, &b).unwrap();
            assert!(load(&path).is_err(), "byte {i}");
            fs::write(&path, &good[..i]).unwrap();
            assert!(load(&path).is_err(), "length {i}");
        }
        // A crash while writing leaves a temporary file and the old snapshot.
        fs::write(&path, &good).unwrap();
        fs::write(path.with_extension("dkx.tmp"), &good[..40]).unwrap();
        assert!(load(&path).is_ok());
        // Failure to replace the target keeps no partial file behind.
        let blocked = d.join("blocked.dkx");
        fs::create_dir(&blocked).unwrap();
        assert!(save(&sample(), &Header::default(), &blocked).is_err());
        assert!(!d.join("blocked.dkx.tmp").exists());
        fs::remove_dir_all(d).unwrap();
    }
}

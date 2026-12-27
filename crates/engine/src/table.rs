//! Builds an index from NTFS file table records, whose order is unrelated to
//! the directory tree.
use crate::{
    governor::Job,
    index::{Id, Index, ROOT},
    scan::Exclusions,
};
use diskara_platform::{
    flags,
    mft::{self, RECORD_MASK},
};
use std::{
    collections::HashMap,
    io::{self, Read},
};

/// Records are streamed into the index with the parent's file reference on
/// the side, and linked once all directories are known.
pub fn build(
    mut x: Index,
    input: &mut dyn Read,
    exclusions: &Exclusions,
    job: &Job,
    memory: u64,
) -> io::Result<Index> {
    let mut parents: Vec<u64> = vec![mft::ROOT];
    let mut dirs: HashMap<u64, Id> = HashMap::from([(mft::ROOT, ROOT)]);
    mft::decode(input, &mut |node| {
        if x.slots().is_multiple_of(4096) {
            if !job.proceed() {
                return Err(io::ErrorKind::Interrupted.into());
            }
            if x.memory() > memory {
                return Err(io::Error::other("the memory budget is too small"));
            }
            job.advance(4096, 0);
        }
        let id = x
            .push(ROOT, &node.entry)
            .map_err(|_| io::Error::other("too many files"))?;
        parents.push(node.parent);
        if node.entry.is_dir() {
            dirs.insert(node.entry.id & RECORD_MASK, id);
        }
        Ok(())
    })?;
    for (id, parent) in parents.iter().enumerate().skip(1) {
        let id = id as Id;
        match dirs.get(&(parent & RECORD_MASK)) {
            // The sequence number tells reused records apart.
            Some(&p) if p != id && (p == ROOT || x.file_id(p) == *parent) => x.set_parent(id, p),
            _ => x.remove(id),
        }
    }
    drop((parents, dirs));
    if *exclusions != Exclusions::default() {
        for id in 1..x.slots() as Id {
            if x.alive(id)
                && x.is_dir(id)
                && let Some(dir) = x.path(x.parent(id))
                && exclusions.matches(&dir, &x.name(id))
            {
                x.mark(id, flags::EXCLUDED);
            }
        }
        for id in 1..x.slots() as Id {
            let mut at = x.parent(id);
            let mut depth = 0;
            while at != ROOT && depth < 4096 {
                if x.flags(at) & flags::EXCLUDED != 0 {
                    x.remove(id);
                    break;
                }
                at = x.parent(at);
                depth += 1;
            }
        }
    }
    x.remove_orphans();
    // Orphans and exclusions leave gaps.
    if x.removed() > 0 {
        x = x.compacted();
    } else {
        x.seal();
    }
    Ok(x)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::index::tests::entry;
    use std::path::Path;

    #[test]
    fn links_out_of_order_records_and_drops_orphans() {
        let root = if cfg!(windows) { r"C:\" } else { "/" };
        let seq = |n: u64| n | 1 << 48;
        let mut bytes = Vec::new();
        for (parent, name, id, dir) in [
            (seq(40), "file.txt", seq(30), false),
            (seq(41), "inner", seq(40), true),
            (5 | 5 << 48, "Outer", seq(41), true),
            (99, "orphan", seq(31), false),
            // Same record number, older sequence.
            (40, "stale", seq(32), false),
            (seq(33), "loop", seq(33), true),
            (seq(41), "secret", seq(42), true),
            (seq(42), "hidden.txt", seq(34), false),
        ] {
            let node = mft::Node {
                parent,
                entry: entry(name, id, 3, dir),
            };
            mft::encode(&mut bytes, &node).unwrap();
        }
        mft::finish(&mut bytes).unwrap();
        let build = |e: &Exclusions, memory| {
            let x = Index::new(Path::new(root), 1);
            super::build(x, &mut &bytes[..], e, &Job::new(), memory)
        };
        let x = build(&Exclusions::new(["secret"]), u64::MAX).unwrap();
        let mut all: Vec<_> = (1..x.slots() as Id).map(|i| x.path(i).unwrap()).collect();
        all.sort();
        let base = Path::new(root).join("Outer");
        let expected = [
            base.clone(),
            base.join("inner"),
            base.join("inner").join("file.txt"),
            base.join("secret"),
        ];
        assert_eq!(all, expected);
        assert_eq!(build(&Exclusions::default(), u64::MAX).unwrap().len(), 5);
        assert!(
            super::build(
                Index::new(Path::new(root), 1),
                &mut &bytes[..40],
                &Exclusions::default(),
                &Job::new(),
                u64::MAX
            )
            .is_err()
        );
    }
}

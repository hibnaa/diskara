//! The table reader against a volume written by ntfs-3g.
//! Regenerate the image with tools/make_ntfs_fixture.sh.
use diskara_platform::{flags, mft};
use std::{collections::HashMap, io};

struct Image(HashMap<u64, &'static [u8]>);
impl Image {
    fn load() -> Self {
        let data = include_bytes!("fixtures/ntfs.bin");
        Self(
            data.as_chunks::<4100>()
                .0
                .iter()
                .map(|c| {
                    (
                        u32::from_le_bytes(c[..4].try_into().unwrap()).into(),
                        &c[4..],
                    )
                })
                .collect(),
        )
    }
}
impl mft::ReadAt for Image {
    fn read_at(&mut self, offset: u64, buffer: &mut [u8]) -> io::Result<()> {
        for (i, block) in buffer.as_chunks_mut::<4096>().0.iter_mut().enumerate() {
            match self.0.get(&(offset / 4096 + i as u64)) {
                Some(b) => block.copy_from_slice(b),
                None => block.fill(0),
            }
        }
        Ok(())
    }
}

#[test]
fn reads_every_name_with_sizes_links_and_parents() {
    let mut nodes = Vec::new();
    mft::read(&mut Image::load(), &mut |n| {
        nodes.push(n.clone());
        Ok(())
    })
    .unwrap();
    let dirs: HashMap<u64, _> = nodes
        .iter()
        .filter(|n| n.entry.is_dir())
        .map(|n| (n.entry.id, n))
        .collect();
    let path = |n: &mft::Node| {
        let mut parts = vec![n.entry.name.as_str()];
        let mut at = n.parent;
        while at & mft::RECORD_MASK != mft::ROOT {
            let parent = dirs[&at];
            parts.push(&parent.entry.name);
            at = parent.parent;
        }
        parts.reverse();
        parts.join("/")
    };
    let all: HashMap<String, _> = nodes.iter().map(|n| (path(n), &n.entry)).collect();
    assert_eq!(all.len(), nodes.len());
    let get = |p: &str| {
        *all.get(p)
            .unwrap_or_else(|| panic!("{p} in {:?}", all.keys()))
    };

    let small = get("Türkçe klasör/moved/c/resident.txt");
    assert_eq!((small.size, small.allocated), (5, 0));
    let big = get("Türkçe klasör/Işıklı İÇERİK.bin");
    assert_eq!((big.size, big.allocated), (100_000, 102_400));
    assert!(big.modified > 1_700_000_000);
    // A named stream does not change the size of its file.
    assert_eq!(get("deep/plain.txt").size, 6);
    let sparse = get("sparse.img");
    assert_eq!(sparse.size, (5 << 20) + 3);
    assert!(sparse.allocated <= 65536 && sparse.flags & flags::SPARSE != 0);
    // Forty names overflow the base record into an attribute list.
    let id = get("links.txt").id;
    for i in 0..40 {
        let e = get(&format!("deep/hard link with a long name number {i}.txt"));
        assert_eq!((e.id, e.size), (id, 1));
    }
    assert!(!all.contains_key("removed.txt") && !all.contains_key("deep/a/b"));
    assert!(all.contains_key("symlink"));
    // Five directories, six other names and the forty extra links.
    assert_eq!(nodes.len(), 5 + 6 + 40);
}

#[test]
fn damaged_records_never_panic() {
    let mut image = Image::load();
    let mut seed = 7u64;
    let original = image.0.clone();
    for round in 0..300 {
        for (key, block) in &original {
            let mut b = block.to_vec();
            for _ in 0..4 {
                seed = seed
                    .wrapping_mul(6364136223846793005)
                    .wrapping_add(1442695040888963407);
                b[(seed >> 33) as usize % 4096] = (seed >> 56) as u8;
            }
            if *key != 0 || round % 8 == 0 {
                image.0.insert(*key, b.leak());
            }
        }
        let _ = mft::read(&mut image, &mut |_| Ok(()));
    }
}

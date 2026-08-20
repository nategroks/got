//! Proptest: permuted insert orders produce the identical root hash.

use got_model::{AssetTree, MemoryChunkStore, ProllyAssetTree};
use proptest::prelude::*;

proptest! {
    #![proptest_config(ProptestConfig::with_cases(32))]

    #[test]
    fn permuted_inserts_same_root(
        pairs in prop::collection::btree_map(
            prop::collection::vec(any::<u8>(), 1..16),
            prop::collection::vec(any::<u8>(), 0..24),
            1..48,
        ),
        seed: u64,
    ) {
        let entries: Vec<(Vec<u8>, Vec<u8>)> = pairs.into_iter().collect();
        let mut order_a: Vec<usize> = (0..entries.len()).collect();
        let mut order_b = order_a.clone();
        // Two independent shuffles from the same seed family.
        shuffle(&mut order_a, seed);
        shuffle(&mut order_b, seed.wrapping_mul(0x9E37_79B9_7F4A_7C15));

        let mut t1 = ProllyAssetTree::new(MemoryChunkStore::new());
        for i in order_a {
            t1.insert(&entries[i].0, &entries[i].1).unwrap();
        }
        let mut t2 = ProllyAssetTree::new(MemoryChunkStore::new());
        for i in order_b {
            t2.insert(&entries[i].0, &entries[i].1).unwrap();
        }
        prop_assert_eq!(t1.seal().unwrap(), t2.seal().unwrap());
    }
}

fn shuffle(order: &mut [usize], mut seed: u64) {
    for i in (1..order.len()).rev() {
        seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1);
        let j = (seed as usize) % (i + 1);
        order.swap(i, j);
    }
}

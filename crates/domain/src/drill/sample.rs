//! Which files a drill of a files version extracts (SDD §10.11): 5 % of them, at least 50,
//! all of them when there are few; at random, but always with the largest ones.

/// Percentage of the files of a version a drill extracts.
pub const SAMPLE_PERCENT: usize = 5;
/// The fewest files a drill extracts (all of them when the version has fewer).
pub const SAMPLE_MIN: usize = 50;

/// How many of `total` files a drill extracts.
#[must_use]
pub fn sample_size(total: usize) -> usize {
    if total <= SAMPLE_MIN {
        total
    } else {
        (total * SAMPLE_PERCENT).div_ceil(100).max(SAMPLE_MIN)
    }
}

/// The indices (sorted) of the files to extract, given their sizes: [`sample_size`] of them,
/// a fifth (at least one) being the largest files and the rest chosen at random with
/// `seed` (the same seed gives the same sample).
#[must_use]
pub fn choose_sample(sizes: &[u64], seed: u64) -> Vec<usize> {
    let total = sizes.len();
    let k = sample_size(total);
    if k >= total {
        return (0..total).collect();
    }
    let largest = (k / 5).max(1);
    let mut by_size: Vec<usize> = (0..total).collect();
    // Largest first; ties by position, so the choice is stable.
    by_size.sort_by(|a, b| sizes[*b].cmp(&sizes[*a]).then(a.cmp(b)));
    let mut chosen: Vec<usize> = by_size[..largest].to_vec();
    let mut pool: Vec<usize> = by_size[largest..].to_vec();
    let mut rng = SplitMix64(seed);
    for i in 0..(k - largest) {
        let remaining = pool.len() - i;
        let pick = i + usize::try_from(rng.next() % remaining as u64).unwrap_or(0);
        pool.swap(i, pick);
        chosen.push(pool[i]);
    }
    chosen.sort_unstable();
    chosen
}

/// A small deterministic generator (SplitMix64): enough to pick a sample.
struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_follow_the_rule() {
        assert_eq!(sample_size(0), 0);
        assert_eq!(sample_size(10), 10);
        assert_eq!(sample_size(50), 50);
        assert_eq!(sample_size(51), 50);
        assert_eq!(sample_size(999), 50);
        assert_eq!(sample_size(1_000), 50);
        assert_eq!(sample_size(1_001), 51);
        assert_eq!(sample_size(20_000), 1_000);
    }

    #[test]
    fn few_files_are_all_checked() {
        assert_eq!(choose_sample(&[3, 1, 2], 7), vec![0, 1, 2]);
    }

    #[test]
    fn the_largest_files_are_always_in_the_sample() {
        let mut sizes: Vec<u64> = (0..2_000).map(|i| i % 97).collect();
        sizes[1_234] = 10_000_000;
        sizes[17] = 9_000_000;
        for seed in 0..20 {
            let sample = choose_sample(&sizes, seed);
            assert_eq!(sample.len(), 100);
            assert!(sample.contains(&1_234));
            assert!(sample.contains(&17));
            let mut unique = sample.clone();
            unique.dedup();
            assert_eq!(unique.len(), sample.len(), "no duplicates");
            assert!(sample.windows(2).all(|w| w[0] < w[1]), "sorted");
        }
    }

    #[test]
    fn the_seed_decides_the_random_part() {
        let sizes = vec![1u64; 5_000];
        assert_eq!(choose_sample(&sizes, 1), choose_sample(&sizes, 1));
        assert_ne!(choose_sample(&sizes, 1), choose_sample(&sizes, 2));
    }
}

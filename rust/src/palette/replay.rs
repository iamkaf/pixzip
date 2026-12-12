//! Exact stream lengths for mirrored literal trees.
use super::{Choice, Map, Random};
use crate::{decisions, Coder, Count};

// A branch mirror just complements its answers and their probabilities.
// It cannot change the neighbour decisions or mix two literal histories.
// Save the coder before each branch first occurs, then replay only the
// affected suffix. The integer range splits still need exact rounding.
struct Replay {
    bits: Vec<(u16, u8, bool)>,
    first: Vec<(usize, usize, Coder<Count>)>,
    len: usize,
}

impl Replay {
    fn new(scan: &[u8], w: usize, k: usize) -> Self {
        let mut bits = Vec::with_capacity(scan.len());
        let mut first = Vec::new();
        let mut seen = [false; 256];
        let mut coder = Coder::<Count>::new();
        decisions(scan, w, k, |q, one, node| {
            if !seen[node] {
                first.push((node, bits.len(), coder));
                seen[node] = true;
            }
            bits.push((q, node as u8, one));
            coder.bit(q, one);
        });
        Self {
            bits,
            first,
            len: coder.finish(true).len,
        }
    }

    fn size(&self, inverted: &[bool; 256]) -> usize {
        let Some(&(_, start, mut coder)) = self.first.iter().find(|&&(node, _, _)| inverted[node])
        else {
            return self.len;
        };
        for &(q, node, one) in &self.bits[start..] {
            let flip = inverted[node as usize];
            coder.bit(if flip { 2048 - q } else { q }, one ^ flip);
        }
        coder.finish(true).len
    }
}

// Mirror complete branches away from index zero. This preserves the
// estimated literal price but rounding can change the final range and
// the number of bytes needed to name a point in it.
fn flip(mut map: Map, k: usize, rng: &mut Random) -> Map {
    let mut width = 1;
    while 4 * width <= k {
        for start in (2 * width..=k - 2 * width).step_by(2 * width) {
            if rng.next() & 1 != 0 {
                for v in &mut map[..k] {
                    if (*v as usize) & !(2 * width - 1) == start {
                        *v ^= width as u8;
                    }
                }
            }
        }
        width *= 2;
    }
    map
}

fn inversions(original: &Map, map: &Map, k: usize) -> [bool; 256] {
    let mut inverted = [false; 256];
    for i in 0..k {
        let mut node = k.next_power_of_two() + original[i] as usize;
        let mut changed = map[i] ^ original[i];
        while node > 1 {
            node /= 2;
            inverted[node] = changed & 1 != 0;
            changed >>= 1;
        }
    }
    inverted
}

pub(super) fn mirrors(px: &[u8], w: usize, palette: &[[u8; 4]], best: &mut Choice) {
    let k = palette.len();
    // Limit stored decisions as well as the work per picture.
    if k < 4 || px.len() > 1_000_000 {
        return;
    }
    let original = best.map;
    let mapped: Vec<_> = px.iter().map(|&v| original[v as usize]).collect();
    let replay = Replay::new(&mapped, w, k);
    let trials = 192.min(32_000_000 / px.len());
    let mut rng = Random::new();
    let mut seen = vec![original];
    for _ in 0..trials {
        let map = flip(best.map, k, &mut rng);
        if seen.contains(&map) {
            continue;
        }
        seen.push(map);
        let inverted = inversions(&original, &map, k);
        best.consider(palette, map, best.reversed, replay.size(&inverted));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::stream;

    #[test]
    fn mirrored_suffix_matches_full_stream() {
        let mut rng = Random::new();
        for k in [4, 7, 8, 17, 32, 129, 256] {
            let px: Vec<_> = (0..1024).map(|_| rng.pick(k) as u8).collect();
            let replay = Replay::new(&px, 32, k);
            let original = std::array::from_fn(|i| i as u8);
            let mut map = original;
            for _ in 0..16 {
                map = flip(map, k, &mut rng);
                let mapped: Vec<_> = px.iter().map(|&v| map[v as usize]).collect();
                let full: Vec<u8> = stream(&mapped, 32, k, true);
                assert_eq!(replay.size(&inversions(&original, &map, k)), full.len());
                assert_eq!(
                    stream::<Count>(&mapped, 32, k, false).len,
                    stream::<Vec<u8>>(&mapped, 32, k, false).len()
                );
            }
        }
    }
}

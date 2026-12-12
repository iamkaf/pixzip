//! The C tool's palette search. One unit of cost is 1/4096 bit.

const SAMPLE: usize = 16384;
const BIT: u32 = 4096;
type Map = [u8; 256];

mod cost;
use cost::Tree;

fn literals(px: &[u8], w: usize) -> Vec<(u8, u8)> {
    // Only the first pixel's neighbours depend on which colour gets zero.
    let mut lit = Vec::new();
    for (i, &v) in px.iter().enumerate().skip(1) {
        let (west, north, ne) = super::neighbours(px, i, w, i % w);
        if v != west && v != north && v != ne {
            lit.push((north, v));
            if lit.len() == SAMPLE {
                break;
            }
        }
    }
    lit
}

fn exchange<T>(order: &mut [T], i: usize, j: usize, width: usize) {
    let (a, b) = order.split_at_mut(j);
    a[i..i + width].swap_with_slice(&mut b[..width]);
}

// Pair colours, then pairs, etc. A link joins literals at most 16 apart
// in the same tree. Divide by both groups' degrees so rare colours count.
fn cluster(lit: &[(u8, u8)], order: &mut [u8]) {
    let k = order.len();
    let mut weight = vec![[0u32; 256]; k];
    let mut degree = [0u32; 256];
    let mut recent = [[0u8; 16]; 256];
    let mut seen = [0usize; 256];
    for &(north, v) in lit {
        let c = north as usize;
        for &u in &recent[c][..seen[c].min(16)] {
            if u != v {
                let (a, b) = (u as usize, v as usize);
                weight[a][b] += 1;
                weight[b][a] += 1;
                degree[a] += 1;
                degree[b] += 1;
            }
        }
        recent[c][seen[c] % 16] = v;
        seen[c] += 1;
    }
    let mut width = 1;
    while 2 * width <= k {
        for at in (0..=k - 2 * width).step_by(2 * width) {
            let (mut left, mut right) = (at, at + width);
            let (mut best, mut scale) = (0, 1);
            for i in (at..=k - 2 * width).step_by(width) {
                for j in (i + width..=k - width).step_by(width) {
                    let (a, b) = (order[i] as usize, order[j] as usize);
                    let total = u64::from(degree[a] + degree[b] + 2);
                    let score = u64::from(weight[a][b]);
                    if score * scale > best * total {
                        (left, right, best, scale) = (i, j, score, total);
                    }
                }
            }
            if at != left {
                exchange(order, at, left, width);
            }
            if at + width != right {
                exchange(order, at + width, right, width);
            }
            let (a, b) = (order[at] as usize, order[at + width] as usize);
            degree[a] = degree[a] + degree[b] - 2 * weight[a][b];
            for j in 0..k {
                weight[a][j] += weight[b][j];
                weight[j][a] = weight[a][j];
            }
        }
        width *= 2;
    }
}

#[derive(Clone, Copy, Default)]
struct Set([u64; 4]);

impl Set {
    fn add(&mut self, v: u8) {
        self.0[(v / 64) as usize] |= 1u64 << (v % 64);
    }
    fn union(self, other: Self) -> Self {
        Self(std::array::from_fn(|i| self.0[i] | other.0[i]))
    }

    fn visit(self, mut visit: impl FnMut(usize)) {
        for (block, mut word) in self.0.into_iter().enumerate() {
            while word != 0 {
                visit(block * 64 + word.trailing_zeros() as usize);
                word &= word - 1;
            }
        }
    }
}

struct Search {
    trees: Vec<Tree>,
    order: Vec<u8>,
    map: Map,
    alpha: Vec<u8>,
    total: i64,
    uniform: Vec<u32>,
    base: usize,
    affected: Vec<Set>,
}

impl Search {
    fn new(lit: &[(u8, u8)], palette: &[[u8; 4]], map: Map) -> Self {
        let k = palette.len();
        let base = k.next_power_of_two();
        let mut uniform = vec![0; lit.len() + 1];
        let mut q = 1024;
        for i in 1..uniform.len() {
            let (cost, next) = cost::STEPS[2 * q];
            uniform[i] = uniform[i - 1] + cost as u32;
            q = next as usize;
        }
        let mut len = vec![0; k];
        for &(c, _) in lit {
            len[c as usize] += 1;
        }
        let mut trees: Vec<_> = len.into_iter().map(|n| Tree::new(n, base)).collect();
        let mut affected = vec![Set::default(); base * 2];
        let mut used = [0usize; 256];
        for &(north, v) in lit {
            let tree = &mut trees[north as usize];
            let i = used[north as usize];
            used[north as usize] += 1;
            let leaf = base + map[v as usize] as usize;
            tree.insert(leaf, i);
            affected[leaf].add(north);
        }
        let mut order = vec![0; k];
        let mut alpha = Vec::new();
        for i in 0..k {
            order[map[i] as usize] = i as u8;
            if palette[i][3] != 255 {
                alpha.push(i as u8);
            }
        }
        let mut s = Self {
            trees,
            order,
            map,
            alpha,
            total: 0,
            uniform,
            base,
            affected,
        };
        s.total = s.alpha_cost();
        for i in (1..base).rev() {
            s.affected[i] = s.affected[2 * i].union(s.affected[2 * i + 1]);
        }
        for tree in &mut s.trees {
            s.total += tree.init(&s.uniform);
        }
        s
    }

    fn alpha_cost(&self) -> i64 {
        self.alpha
            .iter()
            .map(|&c| 1 + i64::from(self.map[c as usize]))
            .max()
            .unwrap_or(0)
            * 8
            * BIT as i64
    }

    fn swap_map(&mut self, i: usize, j: usize, width: usize) {
        for t in 0..width {
            self.map
                .swap(self.order[i + t] as usize, self.order[j + t] as usize);
        }
    }

    fn try_swap(&mut self, i: usize, j: usize, width: usize, slack: u32) {
        let (a, b) = ((self.base + i) / width, (self.base + j) / width);
        let affected = self.affected[a].union(self.affected[b]);
        let before = self.alpha_cost();
        self.swap_map(i, j, width);
        let mut delta = self.alpha_cost() - before;
        affected.visit(|c| delta += self.trees[c].delta(a, b, &self.uniform, false));
        if delta >= i64::from(slack) {
            self.swap_map(i, j, width);
            return;
        }
        self.total += delta;
        exchange(&mut self.order, i, j, width);
        affected.visit(|c| {
            self.trees[c].delta(a, b, &self.uniform, true);
        });
        let mut span = 1;
        while span <= width {
            exchange(&mut self.affected, a * span, b * span, span);
            span *= 2;
        }
        for mut v in [a / 2, b / 2] {
            while v > 0 {
                self.affected[v] = self.affected[v * 2].union(self.affected[v * 2 + 1]);
                v /= 2;
            }
        }
    }

    fn refine(&mut self) -> Map {
        let k = self.order.len();
        let (mut best, mut map) = (self.total, self.map);
        for slack in [4 * BIT, BIT, 0, 0] {
            let before = self.total;
            let mut width = 1;
            while 2 * width <= k {
                for i in (0..=k - 2 * width).step_by(width) {
                    for j in (i + width..=k - width).step_by(width) {
                        // Swapping siblings just inverts a bit.
                        if i ^ j != width {
                            self.try_swap(i, j, width, slack);
                        }
                    }
                }
                width *= 2;
            }
            if self.total < best {
                (best, map) = (self.total, self.map);
            }
            if slack == 0 && before == self.total {
                break;
            }
        }
        map
    }
}

pub(super) fn order(scan: &[u8], px: &[u8], w: usize, palette: &[[u8; 4]]) -> Option<Map> {
    let lit = literals(scan, w);
    let k = palette.len();
    let mut order = Vec::with_capacity(k);
    let mut seen = [false; 256];
    // Break ties by first literal, then first pixel in the original scan.
    for v in lit.iter().map(|&(_, v)| v).chain(px.iter().copied()) {
        if !seen[v as usize] {
            order.push(v);
            seen[v as usize] = true;
            if order.len() == k {
                break;
            }
        }
    }
    // Keep sparse palettes intact.
    if order.len() < k {
        return None;
    }
    cluster(&lit, &mut order);
    let alpha = order.iter().position(|&v| palette[v as usize][3] != 255);
    let mask = alpha.unwrap_or(0);
    let mut map = [0; 256];
    for (i, &v) in order.iter().enumerate() {
        map[v as usize] = if i ^ mask < k { i ^ mask } else { i } as u8;
    }
    map = Search::new(&lit, palette, map).refine();
    if alpha.is_none() {
        // Mirror complete branches to make the first pixel a west hit.
        let mask = map[scan[0] as usize];
        let width = (mask as usize + 1).next_power_of_two();
        if width <= k {
            for v in &mut map[..k] {
                if (*v as usize) < width {
                    *v ^= mask;
                }
            }
        }
    }
    Some(map)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Slow independent replay, including unused slots and short last groups.
    fn replay(s: &Search, lit: &[(u8, u8)]) -> i64 {
        let mut prob = vec![1024usize; s.base * s.order.len()];
        let mut total = s.alpha_cost();
        for &(c, v) in lit {
            let mut node = s.base + s.map[v as usize] as usize;
            while node > 1 {
                let q = &mut prob[c as usize * s.base + node / 2];
                let (price, next) = cost::STEPS[2 * *q + (node & 1)];
                total += price as i64;
                *q = next as usize;
                node /= 2;
            }
        }
        total
    }

    #[test]
    fn incremental_costs_match_replay() {
        let mut seed = 17u32;
        let mut random = |n: usize| {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            (seed as usize >> 8) % n
        };
        for k in [3, 8, 17, 33, 65, 129, 256] {
            let mut palette = vec![[255; 4]; k];
            palette[k - 1][3] = 0;
            palette[k / 2][3] = 128;
            let lit: Vec<_> = (0..512)
                .map(|i| {
                    let c = if i % 2 == 0 { 0 } else { random(k) };
                    (c as u8, ((c + 1 + random(k - 1)) % k) as u8)
                })
                .collect();
            let mut s = Search::new(&lit, &palette, std::array::from_fn(|i| i as u8));
            assert_eq!(s.total, replay(&s, &lit));
            for _ in 0..500 {
                let width = 1 << random(k.ilog2() as usize);
                let blocks = k / width;
                let x = random(blocks);
                let y = (x + 1 + random(blocks - 1)) % blocks;
                let (i, j) = (x.min(y) * width, x.max(y) * width);
                let slack = [0, BIT, 4 * BIT, u32::MAX][random(4)];
                let before = s.total;
                s.swap_map(i, j, width);
                let expected = replay(&s, &lit);
                s.swap_map(i, j, width);
                s.try_swap(i, j, width, slack);
                assert_eq!(
                    s.total,
                    if expected < before + i64::from(slack) {
                        expected
                    } else {
                        before
                    }
                );
                assert_eq!(s.total, replay(&s, &lit));
            }
        }
    }
}

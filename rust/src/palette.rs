//! Palette search for both optimized modes. One unit of cost is 1/4096 bit.

const SAMPLE: usize = 16384;
const BIT: u32 = 4096;
pub(super) type Map = [u8; 256];

mod cost;
mod replay;
use super::{stream, Count, Mode};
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

    // Half the proposals stay in a nearby subtree. Occasionally move
    // a whole group so that useful pairings can travel together.
    fn anneal(&mut self) -> Map {
        let k = self.order.len();
        let rounds = 192 * k;
        let mut rng = Random::new();
        let (mut best, mut map) = (self.total, self.map);
        for t in 0..rounds {
            let width = if rng.pick(4) == 0 {
                1 << rng.pick(k.ilog2() as usize)
            } else {
                1
            };
            let blocks = k / width;
            let i = rng.pick(blocks);
            let mut j = rng.pick(blocks);
            if rng.pick(2) == 0 {
                let levels = (blocks.ilog2() as usize - 1).max(1);
                let span = 1 << (2 + rng.pick(levels));
                j = (i & !(span - 1)) + rng.pick(span);
            }
            if i == j || j >= blocks {
                continue;
            }

            // Accept an uphill move of d bits with probability 2^(-d/T).
            // Cool linearly from three bits. Integer logs and a fixed seed
            // make every choice independent of floating point and timing.
            let temperature = 3 * BIT * (rounds - t) as u32 / rounds as u32;
            let log = u32::from(cost::price(1 + rng.pick(2047) as u32));
            let slack = 1 + log * temperature / BIT;
            self.try_swap(i.min(j) * width, i.max(j) * width, width, slack);
            if self.total < best {
                (best, map) = (self.total, self.map);
            }
        }
        // Settle into a local minimum after cooling.
        for _ in 0..2 {
            let before = self.total;
            self.pass(0, true);
            if self.total == before {
                break;
            }
        }
        if self.total < best {
            self.map
        } else {
            map
        }
    }

    fn pass(&mut self, slack: u32, siblings: bool) {
        let k = self.order.len();
        let mut width = 1;
        while 2 * width <= k {
            for i in (0..=k - 2 * width).step_by(width) {
                for j in (i + width..=k - width).step_by(width) {
                    // Siblings only invert one bit, but can move alpha bytes.
                    if siblings || i ^ j != width {
                        self.try_swap(i, j, width, slack);
                    }
                }
            }
            width *= 2;
        }
    }

    fn refine(&mut self) -> Map {
        let (mut best, mut map) = (self.total, self.map);
        for slack in [4 * BIT, BIT, 0, 0] {
            let before = self.total;
            self.pass(slack, false);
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

// Xorshift32 with a fixed, nonzero seed.
struct Random(u32);

impl Random {
    fn new() -> Self {
        Self(4127)
    }

    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 17;
        self.0 ^= self.0 << 5;
        self.0
    }

    fn pick(&mut self, n: usize) -> usize {
        ((u64::from(self.next()) * n as u64) >> 32) as usize
    }
}

fn deeper(scan: &[u8], w: usize, palette: &[[u8; 4]], map: Map) -> Map {
    let lit = literals(scan, w);
    let map = Search::new(&lit, palette, map).anneal();
    mirror(scan, palette, map)
}

fn order(scan: &[u8], px: &[u8], w: usize, palette: &[[u8; 4]]) -> Option<Map> {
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
    Some(mirror(scan, palette, map))
}

fn mirror(scan: &[u8], palette: &[[u8; 4]], mut map: Map) -> Map {
    let k = palette.len();
    if palette.iter().all(|p| p[3] == 255) {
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
    map
}

pub(super) struct Choice {
    pub(super) size: usize,
    pub(super) map: Map,
    pub(super) reversed: bool,
}

impl Choice {
    fn consider(&mut self, palette: &[[u8; 4]], map: Map, reversed: bool, len: usize) {
        let alpha = palette
            .iter()
            .enumerate()
            .filter(|(_, p)| p[3] != 255)
            .map(|(i, _)| usize::from(map[i]) + 1)
            .max()
            .unwrap_or(0);
        let size = 16 + 3 * palette.len() + alpha + len;
        if size < self.size || (size == self.size && self.reversed && !reversed && self.map == map)
        {
            self.size = size;
            self.reversed = reversed;
            self.map = map;
        }
    }
}

fn choose(px: &[u8], w: usize, palette: &[[u8; 4]], mode: Mode) -> Choice {
    let k = palette.len();
    let compact = mode == Mode::Best;
    let identity = std::array::from_fn(|i| i as u8);
    let mut best = Choice {
        size: usize::MAX,
        map: identity,
        reversed: false,
    };
    let mut mapped = vec![0; px.len()];
    let mut measure = |best: &mut Choice, map: Map| {
        for (out, &v) in mapped.iter_mut().zip(px) {
            *out = map[v as usize];
        }
        let a = stream::<Count>(&mapped, w, k, compact).len;
        mapped.reverse();
        let b = stream::<Count>(&mapped, w, k, compact).len;
        best.consider(palette, map, b < a, a.min(b));
    };
    measure(&mut best, identity);
    if k == 1 {
        return best;
    }
    let reverse: Vec<_> = px.iter().rev().copied().collect();
    let scans = [px, &reverse];
    let Some(forward) = order(px, px, w, palette) else {
        return best;
    };
    measure(&mut best, forward);
    let backward = order(&reverse, px, w, palette).expect("both scans use the same colours");
    measure(&mut best, backward);
    if compact {
        let direction = usize::from(best.reversed);
        let start = [forward, backward][direction];
        measure(&mut best, deeper(scans[direction], w, palette, start));
        let old = best.map;
        replay::mirrors(scans[best.reversed as usize], w, palette, &mut best);
        if best.map != old {
            // The opposite scan can still win, including a forward tie.
            let reversed = !best.reversed;
            for (out, &v) in mapped.iter_mut().zip(scans[reversed as usize]) {
                *out = best.map[v as usize];
            }
            let len = stream::<Count>(&mapped, w, k, true).len;
            best.consider(palette, best.map, reversed, len);
        }
    }
    best
}

// Give every distinct RGBA value in use one slot. Keep the original
// order so the reduced palette is also a useful search seed.
fn reduce(px: &[u8], palette: &[[u8; 4]]) -> (Map, Vec<[u8; 4]>) {
    let mut used = [false; 256];
    for &v in px {
        used[v as usize] = true;
    }
    let mut map = [0; 256];
    let mut colours = Vec::new();
    for (i, &colour) in palette.iter().enumerate() {
        if used[i] {
            let index = colours
                .iter()
                .position(|&p| p == colour)
                .unwrap_or_else(|| {
                    colours.push(colour);
                    colours.len() - 1
                });
            map[i] = index as u8;
        }
    }
    (map, colours)
}

pub(super) fn search(
    px: &[u8],
    w: usize,
    palette: &[[u8; 4]],
    mode: Mode,
) -> (Choice, Vec<[u8; 4]>) {
    let mut choice = choose(px, w, palette, mode);
    let mut colours = palette.to_vec();
    let mut winner = choice.map;
    if mode == Mode::Best {
        // Merging repeated colours can change the neighbour predictions.
        // Compare complete sizes before giving up the original indices.
        let (map, reduced) = reduce(px, palette);
        if reduced.len() < palette.len() {
            let dense: Vec<_> = px.iter().map(|&v| map[v as usize]).collect();
            let other = choose(&dense, w, &reduced, mode);
            if other.size < choice.size {
                choice = other;
                winner = map.map(|i| choice.map[i as usize]);
                colours = reduced;
            }
        }
    }
    let mut ordered = vec![[0; 4]; colours.len()];
    for (i, colour) in colours.into_iter().enumerate() {
        ordered[choice.map[i] as usize] = colour;
    }
    choice.map = winner;
    (choice, ordered)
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

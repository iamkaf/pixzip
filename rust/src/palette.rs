//! The C tool's palette search. One unit of cost is 1/4096 bit.

const SAMPLE: usize = 16384;
const BIT: u32 = 4096;
type Map = [u8; 256];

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

fn exchange(order: &mut [u8], i: usize, j: usize, width: usize) {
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

// Integer -log2(q/2048), including palette.h's rounding at each square.
const fn price(mut q: u32) -> u16 {
    let mut cost = 0;
    while q < 2048 {
        q *= 2;
        cost += BIT;
    }
    q <<= 4;
    let mut bit = BIT / 2;
    while bit > 0 {
        q = (q * q) >> 15;
        if q >= 65536 {
            q >>= 1;
            cost -= bit;
        }
        bit >>= 1;
    }
    cost as u16
}

static STEPS: [(u16, u16); 4096] = {
    let mut table = [(0, 0); 4096];
    let mut q = 1;
    while q < 2048 {
        table[2 * q] = (price(q as u32), (q + ((2048 - q) >> 4)) as u16);
        table[2 * q + 1] = (price(2048 - q as u32), (q - (q >> 4)) as u16);
        q += 1;
    }
    table
};

struct Tree {
    values: Vec<u8>,
    used: [bool; 256],
    cost: u32,
}

impl Tree {
    fn score(&self, map: &Map, base: usize) -> u32 {
        let mut prob = [1024u16; 256];
        let mut sum = 0;
        for &v in &self.values {
            let mut node = base + map[v as usize] as usize;
            while node > 1 {
                let q = &mut prob[node >> 1];
                let (cost, next) = STEPS[2 * *q as usize + (node & 1)];
                *q = next;
                sum += u32::from(cost);
                node >>= 1;
            }
        }
        sum
    }
}

struct Search {
    trees: Vec<Tree>,
    order: Vec<u8>,
    map: Map,
    alpha: Vec<u8>,
    total: u32,
}

impl Search {
    fn new(lit: &[(u8, u8)], palette: &[[u8; 4]], map: Map) -> Self {
        let k = palette.len();
        let mut trees: Vec<_> = (0..k)
            .map(|_| Tree {
                values: Vec::new(),
                used: [false; 256],
                cost: 0,
            })
            .collect();
        for &(north, v) in lit {
            let tree = &mut trees[north as usize];
            tree.values.push(v);
            tree.used[v as usize] = true;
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
        };
        s.total = s.alpha_cost();
        for tree in &mut s.trees {
            tree.cost = tree.score(&map, k.next_power_of_two());
            s.total += tree.cost;
        }
        s
    }

    fn alpha_cost(&self) -> u32 {
        self.alpha
            .iter()
            .map(|&c| 1 + u32::from(self.map[c as usize]))
            .max()
            .unwrap_or(0)
            * 8
            * BIT
    }

    fn swap(&mut self, i: usize, j: usize, width: usize) {
        exchange(&mut self.order, i, j, width);
        for a in [i, j] {
            for t in a..a + width {
                self.map[self.order[t] as usize] = t as u8;
            }
        }
    }

    fn try_swap(&mut self, i: usize, j: usize, width: usize, slack: u32) {
        self.swap(i, j, width);
        let mut sum = self.alpha_cost();
        let mut trial = [0; 256];
        for (index, tree) in self.trees.iter().enumerate() {
            trial[index] = if (0..width).any(|t| {
                tree.used[self.order[i + t] as usize] || tree.used[self.order[j + t] as usize]
            }) {
                tree.score(&self.map, self.order.len().next_power_of_two())
            } else {
                tree.cost
            };
            sum += trial[index];
        }
        if sum < self.total + slack {
            self.total = sum;
            for (tree, cost) in self.trees.iter_mut().zip(trial) {
                tree.cost = cost;
            }
        } else {
            self.swap(i, j, width);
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
    if order.len() < k {
        return None;
    } // Keep sparse palettes intact.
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

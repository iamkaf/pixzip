//! Incremental price of a swap in one north colour's literal tree.
use super::{exchange, BIT};

// Integer -log2(q/2048), including palette.h's rounding at each square.
pub(super) const fn price(mut q: u32) -> u16 {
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

pub(super) static STEPS: [(u16, u16); 4096] = {
    let mut table = [(0, 0); 4096];
    let mut q = 1;
    while q < 2048 {
        table[2 * q] = (price(q as u32), (q + ((2048 - q) >> 4)) as u16);
        table[2 * q + 1] = (price(2048 - q as u32), (q - (q >> 4)) as u16);
        q += 1;
    }
    table
};

// Four exact probability transitions per lookup. The low 11 bits
// store the next probability, the remaining bits the combined price.
#[cfg(target_arch = "x86_64")]
const CHUNK: usize = 4;
#[cfg(target_arch = "x86_64")]
static TABLE: [u32; 2048 << CHUNK] = {
    let mut table = [0; 2048 << CHUNK];
    let mut i = 1 << CHUNK;
    while i < table.len() {
        let mut q = i >> CHUNK;
        let mut cost = 0;
        let mut b = 0;
        while b < CHUNK {
            let (c, n) = STEPS[2 * q + ((i >> b) & 1)];
            cost += c as u32;
            q = n as usize;
            b += 1;
        }
        table[i] = (cost << 11) | q as u32;
        i += 1;
    }
    table
};

pub(super) struct Tree {
    // One bit for each occurrence in this north context. A node's mask
    // selects the literals whose paths pass through the node.
    masks: Vec<u64>,
    words: usize,
    count: Vec<u16>,
    cost: Vec<u32>,
    memo: Vec<(u32, u32, i64)>,
    version: u32,
}

impl Tree {
    pub(super) fn new(len: usize, base: usize) -> Self {
        let words = len.div_ceil(64);
        Self {
            words,
            masks: vec![0; words * 2 * base],
            count: vec![0; 2 * base],
            cost: vec![0; 2 * base],
            memo: vec![(0, 0, 0); 1024],
            version: 1,
        }
    }

    pub(super) fn insert(&mut self, leaf: usize, i: usize) {
        self.masks[leaf * self.words + i / 64] |= 1 << (i % 64);
        self.count[leaf] += 1;
    }

    pub(super) fn init(&mut self, uniform: &[u32]) -> i64 {
        let mut total = 0;
        for i in (1..self.count.len() / 2).rev() {
            self.merge(i);
            self.cost[i] = self.score(i * 2, 0, 0, false, uniform);
            total += i64::from(self.cost[i]);
        }
        total
    }

    // Replace a by b under child. At the lowest common ancestor, the
    // opposite child also changes. Reversing all answers has the same
    // price, so either child can stand for zero.
    fn score(&self, child: usize, a: usize, b: usize, both: bool, uniform: &[u32]) -> u32 {
        let other = child ^ 1;
        let n = self.count[child] + self.count[b] - self.count[a];
        let m = if both {
            self.count[other] + self.count[a] - self.count[b]
        } else {
            self.count[other]
        };
        if n == 0 || m == 0 {
            return uniform[(n + m) as usize];
        }
        let (mut q, mut sum) = (1024, 0);
        let w = self.words;
        let mask = |node: usize| &self.masks[node * w..(node + 1) * w];
        let (left, right, from, to) = (mask(child), mask(other), mask(a), mask(b));
        for i in 0..w {
            let change = from[i] ^ to[i];
            let x = left[i] ^ change;
            let y = if both { right[i] ^ change } else { right[i] };
            let mut bits = x | y;
            #[cfg(target_arch = "x86_64")]
            if std::is_x86_feature_detected!("bmi2") {
                // SAFETY: the runtime feature check guards PEXT. Pack only
                // the answers at this node, in original literal order.
                let mut packed = unsafe { std::arch::x86_64::_pext_u64(y, bits) };
                let mut n = bits.count_ones() as usize;
                while n >= CHUNK {
                    let entry = TABLE[q << CHUNK | packed as usize & ((1 << CHUNK) - 1)];
                    q = (entry & 2047) as usize;
                    sum += entry >> 11;
                    packed >>= CHUNK;
                    n -= CHUNK;
                }
                while n != 0 {
                    let (cost, next) = STEPS[2 * q + (packed & 1) as usize];
                    sum += cost as u32;
                    q = next as usize;
                    packed >>= 1;
                    n -= 1;
                }
                continue;
            }
            while bits != 0 {
                let one = (y >> bits.trailing_zeros() & 1 != 0) as usize;
                let (cost, next) = STEPS[2 * q + one];
                sum += cost as u32;
                q = next as usize;
                bits &= bits - 1;
            }
        }
        sum
    }

    // The paths from the swapped blocks to their common ancestor are
    // the only places where answers change. Update masks only on commit.
    pub(super) fn delta(&mut self, a: usize, b: usize, uniform: &[u32], apply: bool) -> i64 {
        // A move through a chain of empty siblings only inverts constant
        // bits. All slots in that chain have the same cost difference.
        // Cache by the highest such nodes until this tree changes.
        let canonical = |mut i: usize| {
            while i > 1 && self.count[i / 2] == self.count[i] {
                i /= 2;
            }
            i
        };
        let x = canonical(a);
        let y = canonical(b);
        let key = (x.min(y) * 512 + x.max(y)) as u32;
        let hash = (key.wrapping_mul(0x9e3779b9) >> 22) as usize;
        if !apply && self.memo[hash].0 == self.version && self.memo[hash].1 == key {
            return self.memo[hash].2;
        }
        let (mut i, mut j) = (a, b);
        let mut delta = 0;
        while i ^ j != 1 {
            let l = self.score(i, a, b, false, uniform);
            let r = self.score(j, b, a, false, uniform);
            i /= 2;
            j /= 2;
            delta += l as i64 + r as i64 - self.cost[i] as i64 - self.cost[j] as i64;
            if apply {
                self.cost[i] = l;
                self.cost[j] = r;
            }
        }
        let m = self.score(i, a, b, true, uniform);
        delta += m as i64 - self.cost[i / 2] as i64;
        if apply {
            self.cost[i / 2] = m;
            self.version += 1;
            let w = self.words;
            let mut span = 1;
            while a * span < self.count.len() {
                exchange(&mut self.count, a * span, b * span, span);
                exchange(&mut self.cost, a * span, b * span, span);
                exchange(&mut self.masks, a * span * w, b * span * w, span * w);
                span *= 2;
            }
            let mut i = a;
            let mut j = b;
            while i ^ j != 1 {
                i /= 2;
                j /= 2;
                self.merge(i);
                self.merge(j);
            }
        } else {
            self.memo[hash] = (self.version, key, delta);
        }
        delta
    }

    fn merge(&mut self, i: usize) {
        self.count[i] = self.count[2 * i] + self.count[2 * i + 1];
        let w = self.words;
        for t in 0..w {
            self.masks[i * w + t] = self.masks[2 * i * w + t] | self.masks[(2 * i + 1) * w + t];
        }
    }
}

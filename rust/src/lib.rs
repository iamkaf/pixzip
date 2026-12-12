//! Pixzip version 1 encoder for indexed pictures. See FORMAT.md.
//!
//! [encode] writes a raw stream, [pack] a whole file checked by the C
//! decoder. Build with a C compiler and `cargo build --release` in `rust/`.
//! The CLI reads PNGs with the same vendored LodePNG as the C tool.
//!
//! ```text
//! pixzip pack INPUT.png OUTPUT.pxz                   # keep the palette
//! pixzip pack --best INPUT.png OUTPUT.pxz            # search for a smaller file
//! pixzip pack --best --match-c INPUT.png OUTPUT.pxz  # match the C tool's --best
//! ```

mod palette;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// Preserve the supplied colours and indices, including unused entries.
    KeepPalette,
    /// Reproduce the palette search in the C tool.
    MatchC,
    /// Try compact and reordered palettes and shorter zero-padded endings.
    Best,
}

// Counting and writing share the same arithmetic and delayed carries.
// A compact stream ends at the last nonzero byte, or the initial zero.
trait Output: Default {
    fn run(&mut self, byte: u8, fill: u8, count: usize);
    fn trim(&mut self);
}

impl Output for Vec<u8> {
    fn run(&mut self, byte: u8, fill: u8, count: usize) {
        self.push(byte);
        self.resize(self.len() + count - 1, fill);
    }

    fn trim(&mut self) {
        while self.len() > 1 && self.last() == Some(&0) {
            self.pop();
        }
    }
}

#[derive(Clone, Copy, Default)]
struct Count {
    len: usize,
    last: usize,
}

impl Output for Count {
    fn run(&mut self, byte: u8, fill: u8, count: usize) {
        if byte != 0 {
            self.last = self.len + 1;
        }
        self.len += count;
        if count > 1 && fill != 0 {
            self.last = self.len;
        }
    }

    fn trim(&mut self) {
        self.len = self.last.max(1);
    }
}

#[derive(Clone, Copy)]
struct Coder<B> {
    low: u64,
    range: u32,
    cache: u8,
    pending: usize,
    bytes: B,
}

impl<B: Output> Coder<B> {
    fn new() -> Self {
        Self {
            low: 0,
            range: u32::MAX,
            cache: 0,
            pending: 1,
            bytes: B::default(),
        }
    }

    // Delay runs of 0xff until the carry into them is known.
    fn shift(&mut self) {
        let carry = (self.low >> 32) as u8;
        if self.low < 0xff000000 || carry != 0 {
            self.bytes.run(
                self.cache.wrapping_add(carry),
                255u8.wrapping_add(carry),
                self.pending,
            );
            self.cache = (self.low >> 24) as u8;
            self.pending = 0;
        }
        self.pending += 1;
        self.low = (self.low & 0xffffff) << 8;
    }

    #[inline]
    fn bit(&mut self, q: u16, one: bool) {
        let bound = (self.range >> 11) * u32::from(q);
        if one {
            self.low += u64::from(bound);
            self.range -= bound;
        } else {
            self.range = bound;
        }
        if self.range < 1 << 24 {
            self.range <<= 8;
            self.shift();
        }
    }

    fn finish(mut self, compact: bool) -> B {
        if compact {
            // Any integer in [low, low + range) decodes to the same answers.
            // range >= 2^24, so at least three low bytes can be made zero.
            // Try four first. Do this before shifting so carries propagate.
            let aligned = self.low.next_multiple_of(1 << 32);
            self.low = if aligned < self.low + u64::from(self.range) {
                aligned
            } else {
                self.low.next_multiple_of(1 << 24)
            };
        }
        for _ in 0..5 {
            self.shift();
        }
        if compact {
            // Version 1 reads zeros past the end. Keep the mandatory first byte.
            self.bytes.trim();
        }
        self.bytes
    }
}

#[inline]
fn neighbours(px: &[u8], i: usize, w: usize, x: usize) -> (u8, u8, u8) {
    let west = if x > 0 {
        px[i - 1]
    } else if i >= w {
        px[i - w]
    } else {
        0
    };
    let north = if i >= w { px[i - w] } else { west };
    let ne = if i >= w && x + 1 < w {
        px[i - w + 1]
    } else {
        north
    };
    (west, north, ne)
}

// The node identifies a branch in the literal tree. Neighbour answers
// use node zero, which never changes under branch mirrors.
fn decisions(px: &[u8], w: usize, k: usize, mut emit: impl FnMut(u16, bool, usize)) {
    let mut bit = |q: &mut u16, one: bool, node: usize| {
        emit(*q, one, node);
        if one {
            *q -= *q >> 4;
        } else {
            *q += (2048 - *q) >> 4;
        }
        one
    };
    let bits = k.next_power_of_two().trailing_zeros();
    let mut prob = vec![1024; 128 + k + (k << bits)];
    prob[128..128 + k].fill(1536);
    for (y, row) in px.chunks_exact(w).enumerate() {
        for (x, &v) in row.iter().enumerate() {
            let i = y * w + x;
            let (west, north, ne) = neighbours(px, i, w, x);
            let nw = if x != 0 && y != 0 {
                px[i - w - 1]
            } else {
                north
            };
            let pattern = (west == north) as usize
                | ((west == nw) as usize) << 1
                | ((north == ne) as usize) << 2
                | ((north == nw) as usize) << 3
                | ((west == ne) as usize) << 4
                | (x & 1) << 5;
            if bit(&mut prob[pattern], v == west, 0)
                || (north != west && bit(&mut prob[64 + pattern], v == north, 0))
                || (ne != west && ne != north && bit(&mut prob[128 + north as usize], v == ne, 0))
            {
                continue;
            }
            let tree = 128 + k + ((north as usize) << bits);
            let mut node = 1;
            for shift in (0..bits).rev() {
                let one = (v >> shift) & 1;
                bit(&mut prob[tree + node], one != 0, node);
                node = 2 * node + one as usize;
            }
        }
    }
}

fn stream<B: Output>(px: &[u8], w: usize, k: usize, compact: bool) -> B {
    let mut coder = Coder::new();
    decisions(px, w, k, |q, one, _| coder.bit(q, one));
    coder.finish(compact)
}

fn validate(px: &[u8], w: u16, h: u16, k: usize) -> Result<(), &'static str> {
    if w == 0
        || h == 0
        || px.len() != usize::from(w) * usize::from(h)
        || !(1..=256).contains(&k)
        || px.iter().any(|&v| v as usize >= k)
    {
        return Err("invalid dimensions, palette or pixels");
    }
    Ok(())
}

/// Encode a raw stream, without a header, palette or palette search.
pub fn encode(
    px: &[u8],
    w: u16,
    h: u16,
    colours: usize,
    reversed: bool,
) -> Result<Vec<u8>, &'static str> {
    validate(px, w, h, colours)?;
    let mut reverse;
    let scan = if reversed {
        reverse = px.to_vec();
        reverse.reverse();
        &reverse
    } else {
        px
    };
    let bytes: Vec<u8> = stream(scan, w as usize, colours, false);
    u32::try_from(bytes.len()).map_err(|_| "stream too large")?;
    Ok(bytes)
}

fn file(w: u16, h: u16, palette: &[[u8; 4]], reversed: bool, bytes: Vec<u8>) -> Vec<u8> {
    let k = palette.len();
    let n = palette
        .iter()
        .rposition(|p| p[3] != 255)
        .map_or(0, |i| i + 1);
    let mut out = Vec::with_capacity(16 + 3 * k + n + bytes.len());
    out.extend(b"PXZ\x01");
    out.extend(w.to_le_bytes());
    out.extend(h.to_le_bytes());
    out.push((k - 1) as u8);
    out.push(reversed as u8);
    out.extend((n as u16).to_le_bytes());
    out.extend((bytes.len() as u32).to_le_bytes());
    for colour in palette {
        out.extend(&colour[..3]);
    }
    out.extend(palette[..n].iter().map(|p| p[3]));
    out.extend(bytes);
    out
}

extern "C" {
    fn pixzip_scratch(colours: u32) -> u32;
    fn pixzip_decode(
        src: *const u8,
        bytes: u32,
        px: *mut u8,
        capacity: u32,
        scratch: *mut u16,
        count: u32,
    ) -> i32;
}

/// Pack one picture with a palette of RGBA entries. Try both scan orders
/// and check the winning file with the shipping C decoder.
pub fn pack(
    px: &[u8],
    w: u16,
    h: u16,
    palette: &[[u8; 4]],
    mode: Mode,
) -> Result<Vec<u8>, &'static str> {
    let k = palette.len();
    validate(px, w, h, k)?;
    let compact = mode == Mode::Best;
    let mut trial = Vec::new();
    let (best, winner) = if mode == Mode::KeepPalette || k == 1 {
        let forward: Vec<u8> = stream(px, w as usize, k, compact);
        trial.extend(px.iter().rev().copied());
        let backward: Vec<u8> = stream(&trial, w as usize, k, compact);
        let reversed = backward.len() < forward.len();
        let bytes = if reversed { backward } else { forward };
        (
            file(w, h, palette, reversed, bytes),
            std::array::from_fn(|i| i as u8),
        )
    } else {
        let (choice, colours) = palette::search(px, w as usize, palette, mode);
        trial.extend(px.iter().map(|&v| choice.map[v as usize]));
        if choice.reversed {
            trial.reverse();
        }
        let bytes = stream(&trial, w as usize, colours.len(), compact);
        let data = file(w, h, &colours, choice.reversed, bytes);
        debug_assert_eq!(data.len(), choice.size);
        (data, choice.map)
    };
    let bytes = u32::try_from(best.len()).map_err(|_| "file too large")?;
    let count = unsafe { pixzip_scratch(k as u32) };
    let mut scratch = vec![0u16; count as usize];
    // SAFETY: validate checked the pixel count fits in u32. All three
    // buffers are distinct and the lengths passed are their real sizes.
    let bad = unsafe {
        pixzip_decode(
            best.as_ptr(),
            bytes,
            trial.as_mut_ptr(),
            trial.len() as u32,
            scratch.as_mut_ptr(),
            count,
        )
    };
    if bad != 0
        || trial
            .iter()
            .zip(px)
            .any(|(&v, &orig)| v != winner[orig as usize])
    {
        return Err("failed to pack");
    }
    Ok(best)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn format_example() {
        let px = [0, 0, 1, 1, 0, 2, 2, 1, 0, 0, 2, 1];
        let colours = [[0, 0, 0, 0], [255; 4], [200, 40, 40, 255]];
        let data = pack(&px, 4, 3, &colours, Mode::KeepPalette).unwrap();
        let example = b"PXZ\x01\x04\0\x03\0\x02\0\x01\0\x07\0\0\0\
                        \0\0\0\xff\xff\xff\xc8\x28\x28\0\
                        \0\xcd\x89\xb3\x89\xd0\0";
        assert_eq!(data, example);
        assert_eq!(encode(&px, 4, 3, 3, false).unwrap(), &data[26..]);
    }

    #[test]
    fn short_streams_decode_with_implicit_zeros() {
        // Include carries, constant runs and streams shorter than the
        // decoder's five-byte initialization. Pack checks every index.
        let mut seed = 4127u32;
        for k in [1, 2, 3, 7, 16, 33, 128, 255, 256] {
            let palette: Vec<_> = (0..k).map(|v| [v as u8, 0, 0, 255]).collect();
            for n in [1, 2, 3, 5, 8, 13, 32, 67, 256] {
                let px: Vec<_> = (0..n)
                    .map(|_| {
                        seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
                        ((seed >> 8) % k) as u8
                    })
                    .collect();
                let file = pack(&px, n, 1, &palette, Mode::Best).unwrap();
                let stream = &file[16 + 3 * (usize::from(file[8]) + 1)..];
                assert_eq!(stream[0], 0);
                assert!(stream.len() == 1 || stream.last() != Some(&0));
            }
        }
    }

    #[test]
    fn best_keeps_distinct_rgba_values() {
        let palette = [
            [4, 5, 6, 0],
            [4, 5, 6, 255],
            [4, 5, 6, 0],
            [1, 2, 3, 255], // unused
            [4, 5, 7, 0],
        ];
        let px = [0, 1, 2, 4];
        let best = pack(&px, 4, 1, &palette, Mode::Best).unwrap();
        assert_eq!(best[8] + 1, 3);
        let original = pack(&px, 4, 1, &palette, Mode::MatchC).unwrap();
        assert_eq!(original[8] + 1, 5);
        let one = pack(&[0, 2], 2, 1, &palette, Mode::Best).unwrap();
        assert_eq!(one[8], 0);
        assert_eq!(&one[16..20], &palette[0]);
    }

    #[test]
    fn invalid_inputs() {
        for (pixels, w, h, k) in [
            (&[][..], 0, 1, 1),
            (&[1][..], 1, 1, 1),
            (&[0], 2, 1, 2),
            (&[0], 1, 1, 0),
            (&[0], 1, 1, 257),
        ] {
            assert!(encode(pixels, w, h, k, false).is_err());
            assert!(pack(pixels, w, h, &vec![[0; 4]; k], Mode::MatchC).is_err());
        }
    }
}

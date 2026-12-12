use pixzip::{pack, Mode};
use std::collections::HashMap;
use std::ffi::{c_char, CStr, OsStr};
use std::{env, fs, io::Read, process, ptr, slice};

extern "C" {
    fn read_png(
        data: *const u8,
        len: usize,
        raw: *mut *mut u8,
        w: *mut u32,
        h: *mut u32,
        bits: *mut u32,
        palette: *mut [u8; 4],
        colours: *mut usize,
    ) -> *const c_char;
    fn free_png(raw: *mut u8);
}

fn die(path: &OsStr, why: &str) -> ! {
    eprintln!("pixzip: {}: {why}", path.to_string_lossy());
    process::exit(1)
}

fn encode_png(data: &[u8], mode: Mode) -> Result<Vec<u8>, &'static str> {
    let (mut w, mut h, mut bits, mut colours) = (0, 0, 0, 0);
    let mut palette = [[0u8; 4]; 256];
    let mut raw = ptr::null_mut();
    // SAFETY: all out parameters point to writable storage. LodePNG limits
    // its palette to 256 entries and returns a static error string on failure.
    let error = unsafe {
        read_png(
            data.as_ptr(),
            data.len(),
            &mut raw,
            &mut w,
            &mut h,
            &mut bits,
            palette.as_mut_ptr(),
            &mut colours,
        )
    };
    if !error.is_null() {
        return Err(unsafe { CStr::from_ptr(error) }
            .to_str()
            .unwrap_or("invalid PNG"));
    }
    let n = w as usize * h as usize;
    let depth = bits as usize;
    let size = if colours != 0 {
        n.div_ceil(8 / depth)
    } else {
        let stride = 4 * (depth / 8);
        if n > isize::MAX as usize / stride {
            unsafe { free_png(raw) };
            return Err("out of memory");
        }
        n * stride
    };
    // SAFETY: on success read_png returns exactly this many bytes, with
    // no padding between rows. Copy the indices before releasing the buffer.
    let pixels = unsafe { slice::from_raw_parts(raw, size) };
    let indices = if colours != 0 {
        let per_byte = 8 / depth;
        let mut px = Vec::with_capacity(n);
        for &byte in pixels {
            for i in (0..per_byte).rev() {
                px.push((byte >> (i * depth)) & (255 >> (8 - depth)));
            }
        }
        px.truncate(n);
        let used = usize::from(*px.iter().max().unwrap()) + 1;
        if used > colours {
            Err("uses an index past its palette")
        } else {
            colours = used;
            Ok(px)
        }
    } else {
        index(pixels, depth, &mut palette, &mut colours)
    };
    unsafe { free_png(raw) };
    pack(&indices?, w as u16, h as u16, &palette[..colours], mode)
}

// Non-indexed PNGs get indices in order of first appearance, including
// the RGB channels of fully transparent pixels.
fn index(
    raw: &[u8],
    depth: usize,
    palette: &mut [[u8; 4]; 256],
    colours: &mut usize,
) -> Result<Vec<u8>, &'static str> {
    let stride = depth / 8;
    if stride == 2 && raw.as_chunks::<2>().0.iter().any(|pair| pair[0] != pair[1]) {
        return Err("has colours that need 16 bits a channel");
    }
    let mut seen = HashMap::new();
    let mut px = Vec::with_capacity(raw.len() / (4 * stride));
    for p in raw.chunks_exact(4 * stride) {
        let rgba = [p[0], p[stride], p[2 * stride], p[3 * stride]];
        if let Some(&v) = seen.get(&rgba) {
            px.push(v);
        } else {
            if *colours == 256 {
                return Err("has more than 256 colours");
            }
            palette[*colours] = rgba;
            seen.insert(rgba, *colours as u8);
            px.push(*colours as u8);
            *colours += 1;
        }
    }
    Ok(px)
}

fn main() {
    let args: Vec<_> = env::args_os().skip(1).collect();
    let (mode, input, output) = match args.as_slice() {
        [cmd, input, output] if cmd == "pack" && input != "--best" => {
            (Mode::KeepPalette, input, output)
        }
        [cmd, flag, input, output] if cmd == "pack" && flag == "--best" => {
            (Mode::Best, input, output)
        }
        [cmd, flag, opt, input, output]
            if cmd == "pack" && flag == "--best" && opt == "--match-c" =>
        {
            (Mode::MatchC, input, output)
        }
        _ => {
            eprintln!("usage: pixzip pack [--best [--match-c]] INPUT.png OUTPUT.pxz");
            process::exit(2)
        }
    };
    let mut data = Vec::new();
    fs::File::open(input)
        .unwrap_or_else(|_| die(input, "cannot open"))
        .read_to_end(&mut data)
        .unwrap_or_else(|_| die(input, "cannot read"));
    let packed = encode_png(&data, mode).unwrap_or_else(|why| die(input, why));
    fs::write(output, packed).unwrap_or_else(|_| die(output, "cannot write"));
}

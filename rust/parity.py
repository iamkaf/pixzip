"""Run after building the C tool and cargo build --release.

Usage: python3 rust/parity.py [C_BINARY [RUST_BINARY]]
"""
import random
import subprocess
import sys
import tempfile
from pathlib import Path

root = Path(__file__).resolve().parents[1]
sys.path.insert(0, str(root / "tests"))
import png

c = Path(sys.argv[1]).resolve() if len(sys.argv) > 1 else root / "pixzip"
rust = Path(sys.argv[2]).resolve() if len(sys.argv) > 2 else root / "rust/target/release/pixzip"


def edges(work):
    rng = random.Random(4127)
    for k in (1, 2, 3, 4, 5, 7, 8, 9, 15, 16, 17, 31, 32, 33, 63, 64, 65, 127, 128, 129, 255, 256):
        colours = [(i, 2, 3, rng.choice((0, 128, 255))) for i in range(k)]
        px = list(range(k)) + [rng.randrange(k) for _ in range(k * 2)]
        rng.shuffle(px)
        png.write_indexed(work / f"k{k}.png", 3, k, px, colours)
    for depth in (1, 2, 4):
        colours = [(i, 10, i, 255) for i in range(1 << depth)]
        rows = [rng.randbytes((13 * depth + 7) // 8) for _ in range(17)]
        png.write(work / f"bits{depth}.png", 13, 17, rows, 3, depth, colours)
    colours = [(5, 6, 7, 0), (5, 6, 7, 0), (8, 9, 10, 128), (1, 2, 3, 255)]
    png.write_indexed(work / "sparse.png", 3, 1, [2, 0, 2], colours)
    png.write_indexed(work / "duplicates.png", 3, 1, [2, 0, 1], colours)
    png.write_rgba(work / "one.png", 1, 1, [colours[0]])
    png.write_rgba(work / "rgba.png", 64, 2, [(i % 32, 7, 8, i % 4) for i in range(128)])
    png.write_indexed(work / "row.png", 65535, 1, [0] * 65535, colours)
    # More literals than the search sample limit, in one column.
    png.write_indexed(work / "column.png", 1, 65535, [i % 4 for i in range(65535)], colours)


def run(*command):
    result = subprocess.run(command, check=True, capture_output=True)
    assert not result.stdout and not result.stderr, command


def check(work, path, expected):
    out, back = work / "out.pxz", work / "back.png"
    sizes = []
    for flags in ([], ["--best"]):
        run(c, "pack", *flags, path, out)
        reference = out.read_bytes()
        out.unlink()
        options = flags + ["--match-c"] if flags else []
        run(rust, "pack", *options, path, out)
        assert out.read_bytes() == reference, (path, flags)
        run(c, "unpack", out, back)
        assert png.read(back)[:3] == expected, (path, flags)
        sizes.append(len(reference))
    run(rust, "pack", "--best", path, out)
    data = out.read_bytes()
    assert len(data) <= min(sizes), path
    run(c, "unpack", out, back)
    assert png.read(back)[:3] == expected, (path, "deeper search")
    run(rust, "pack", "--best", path, out)
    assert out.read_bytes() == data, (path, "nondeterministic search")
    return sizes + [len(data)]


with tempfile.TemporaryDirectory() as directory:
    work = Path(directory)
    totals = [0, 0, 0]
    print("picture, C/Rust default, C --best (Rust --best --match-c), Rust --best")
    for path in sorted((root / "corpus").glob("*.png")):
        sizes = check(work, path, png.read(path)[:3])
        print(path.stem, *sizes, flush=True)
        totals = [a + b for a, b in zip(totals, sizes)]
    assert totals == [70362, 68994, 68957], totals
    print("total", *totals, flush=True)

    inputs = work / "inputs"
    inputs.mkdir()
    edges(inputs)
    paths = sorted(inputs.glob("*.png"))
    for path in paths:
        check(work, path, png.read(path)[:3])
    wide = work / "wide.png"
    rgba = [(1, 2, 3, 255), (9, 9, 7, 0)]
    png.write(wide, 2, 1, [bytes(v for p in rgba for v in p for _ in range(2))], 6, 16)
    check(work, wide, (2, 1, rgba))
    print(f"{len(paths) + 1} edge cases passed")

    png.write(work / "deep.png", 1, 1, [bytes(range(8))], 6, 16)
    png.write_rgba(work / "many.png", 257, 1, [(i % 256, i >> 8, 0, 255) for i in range(257)])
    png.write_indexed(work / "bad.png", 1, 1, [2], [(1, 2, 3, 255)])
    for name in ("missing.png", "deep.png", "many.png", "bad.png", __file__):
        args = ["pack", work / name, work / "out.pxz"]
        a, b = [subprocess.run([exe, *args], capture_output=True) for exe in (c, rust)]
        assert a.returncode == b.returncode == 1 and a.stderr == b.stderr, (a, b)

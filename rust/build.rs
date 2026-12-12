fn main() {
    for file in [
        "../pixzip.c",
        "../pixzip.h",
        "../lodepng/lodepng.c",
        "../lodepng/lodepng.h",
        "png.c",
    ] {
        println!("cargo:rerun-if-changed={file}");
    }
    cc::Build::new()
        .define("LODEPNG_NO_COMPILE_ENCODER", None)
        .files(["../pixzip.c", "../lodepng/lodepng.c", "png.c"])
        .compile("pixzip_decode");
}

//! Packs a folder into a .7z, for the end-to-end tests' disc images (tests/e2e/images.py):
//!
//!   cargo run --example make_7z -- <folder> <out.7z>
fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [src, out] = &args[..] else {
        eprintln!("usage: make_7z <folder> <out.7z>");
        std::process::exit(2);
    };
    if let Err(e) = sevenz_rust2::compress_to_path(src, out) {
        eprintln!("make_7z: {e}");
        std::process::exit(1);
    }
}

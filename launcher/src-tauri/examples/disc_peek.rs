//! Reads a disc image until the files the installer checks for are out, then stops:
//! `cargo run --example disc_peek -- <image> <folder>`.
use std::path::PathBuf;
use std::sync::atomic::Ordering;

fn main() {
    let mut args = std::env::args().skip(1);
    let image = PathBuf::from(args.next().expect("image"));
    let dest = PathBuf::from(args.next().expect("folder"));
    let watch = dest.clone();
    std::thread::spawn(move || loop {
        let setup = watch.join("ffxivsetup.exe").is_file();
        let hdr = watch.join("data").join("data1.hdr").is_file();
        if setup && hdr {
            xiv_launcher_lib::disc::CANCEL.store(true, Ordering::SeqCst);
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(200));
    });
    let r = xiv_launcher_lib::disc::extract(&image, &dest, &mut |f| eprintln!("{:.1}%", f * 100.0));
    println!("{r:?}");
    for e in std::fs::read_dir(&dest).unwrap().flatten() {
        println!("{}", e.file_name().to_string_lossy());
    }
}

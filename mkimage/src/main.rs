use std::env;
use std::path::PathBuf;

fn main() {
    let mut args = env::args().skip(1);
    let kernel = PathBuf::from(args.next().expect("usage: mkimage <kernel-elf> <out.img>"));
    let out = PathBuf::from(args.next().expect("usage: mkimage <kernel-elf> <out.img>"));

    bootloader::BiosBoot::new(&kernel)
        .create_disk_image(&out)
        .expect("failed to create disk image");

    println!("wrote {}", out.display());
}

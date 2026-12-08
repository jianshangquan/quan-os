use std::collections::HashMap;
use std::env;
use std::fs;
use std::path::PathBuf;

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_else(|_| "x86_64".into());
    let linker = manifest_dir.join(format!("linker-{arch}.ld"));
    if linker.exists() {
        println!("cargo:rustc-link-arg=-T{}", linker.display());
        println!("cargo:rerun-if-changed={}", linker.display());
    }
    // Higher-half / Limine expects a non-PIC static executable.
    println!("cargo:rustc-link-arg=-z");
    println!("cargo:rustc-link-arg=max-page-size=0x1000");

    let env_path = manifest_dir
        .parent()
        .expect("kernel crate parent")
        .join(".env");

    println!("cargo:rerun-if-changed={}", env_path.display());
    println!("cargo:rerun-if-changed=build.rs");

    let mut values = default_env();
    if env_path.exists() {
        let text = fs::read_to_string(&env_path).expect("read .env");
        for (k, v) in parse_env(&text) {
            values.insert(k, v);
        }
    }

    // Validate page size early (must be 4096 for Size4KiB path).
    let page_size = parse_u64(values.get("PAGE_SIZE").unwrap());
    assert!(
        page_size == 4096,
        "PAGE_SIZE must be 4096 for the current x86_64 4KiB mapper (got {page_size})"
    );

    for (key, value) in &values {
        println!("cargo:rustc-env=QUANOS_{key}={value}");
    }
}

fn default_env() -> HashMap<String, String> {
    HashMap::from([
        ("PAGE_SIZE".into(), "4096".into()),
        ("HEAP_START".into(), "0x444444440000".into()),
        ("HEAP_SIZE_MIB".into(), "16".into()),
        ("DF_STACK_PAGES".into(), "5".into()),
        ("KERNEL_STACK_SIZE_KIB".into(), "100".into()),
        ("SEGMENTATION_USER".into(), "0".into()),
        ("FS_LBA_START".into(), "16384".into()),
    ])
}

fn parse_env(text: &str) -> HashMap<String, String> {
    let mut map = HashMap::new();
    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((k, v)) = line.split_once('=') else {
            continue;
        };
        map.insert(k.trim().to_string(), v.trim().to_string());
    }
    map
}

fn parse_u64(s: &str) -> u64 {
    let s = s.trim();
    if let Some(hex) = s.strip_prefix("0x").or_else(|| s.strip_prefix("0X")) {
        u64::from_str_radix(hex, 16).expect("hex u64")
    } else {
        s.parse().expect("u64")
    }
}

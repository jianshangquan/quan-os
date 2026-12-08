//! Minimal ELF64 PT_LOAD parser.

use alloc::vec::Vec;

#[derive(Clone, Copy)]
pub struct LoadSegment<'a> {
    pub vaddr: u64,
    pub mem_size: usize,
    pub writable: bool,
    pub file_data: &'a [u8],
}

pub struct LoadedElf<'a> {
    pub entry: u64,
    pub segments: Vec<LoadSegment<'a>>,
}

pub fn parse_loadable(image: &[u8]) -> Result<LoadedElf<'_>, &'static str> {
    if image.len() < 64 {
        return Err("elf: too small");
    }
    if image[0..4] != *b"\x7fELF" {
        return Err("elf: bad magic");
    }
    if image[4] != 2 {
        return Err("elf: not ELF64");
    }
    if image[5] != 1 {
        return Err("elf: not little-endian");
    }

    let entry = u64::from_le_bytes(image[24..32].try_into().unwrap());
    let phoff = u64::from_le_bytes(image[32..40].try_into().unwrap()) as usize;
    let phentsize = u16::from_le_bytes(image[54..56].try_into().unwrap()) as usize;
    let phnum = u16::from_le_bytes(image[56..58].try_into().unwrap()) as usize;

    if phentsize < 56 {
        return Err("elf: bad phentsize");
    }

    let mut segments = Vec::new();
    for i in 0..phnum {
        let off = phoff + i * phentsize;
        if off + 56 > image.len() {
            return Err("elf: truncated phdr");
        }
        let ph = &image[off..off + 56];
        let p_type = u32::from_le_bytes(ph[0..4].try_into().unwrap());
        if p_type != 1 {
            continue;
        }
        let p_flags = u32::from_le_bytes(ph[4..8].try_into().unwrap());
        let p_offset = u64::from_le_bytes(ph[8..16].try_into().unwrap()) as usize;
        let p_vaddr = u64::from_le_bytes(ph[16..24].try_into().unwrap());
        let p_filesz = u64::from_le_bytes(ph[32..40].try_into().unwrap()) as usize;
        let p_memsz = u64::from_le_bytes(ph[40..48].try_into().unwrap()) as usize;
        if p_offset + p_filesz > image.len() {
            return Err("elf: truncated segment");
        }
        if p_vaddr >= 0x0000_8000_0000_0000 {
            return Err("elf: segment not in user space");
        }
        let file_data = &image[p_offset..p_offset + p_filesz];
        segments.push(LoadSegment {
            vaddr: p_vaddr,
            mem_size: p_memsz,
            writable: p_flags & 2 != 0,
            file_data,
        });
    }

    if segments.is_empty() {
        return Err("elf: no load segments");
    }

    Ok(LoadedElf { entry, segments })
}

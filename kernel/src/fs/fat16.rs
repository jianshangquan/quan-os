//! Minimal FAT16 read/write for QuanOS data partition.

use alloc::string::String;
use alloc::vec;
use alloc::vec::Vec;

use crate::block::{self as ata, SECTOR_SIZE};
use crate::config;

const ATTR_READ_ONLY: u8 = 0x01;
const ATTR_HIDDEN: u8 = 0x02;
const ATTR_SYSTEM: u8 = 0x04;
const ATTR_VOLUME_ID: u8 = 0x08;
const ATTR_DIRECTORY: u8 = 0x10;
const ATTR_ARCHIVE: u8 = 0x20;
const ATTR_LONG_NAME: u8 = ATTR_READ_ONLY | ATTR_HIDDEN | ATTR_SYSTEM | ATTR_VOLUME_ID;

const FAT_FREE: u16 = 0x0000;
const FAT_EOC: u16 = 0xFFF8;

#[derive(Clone, Copy)]
pub struct Fat16 {
    pub lba_start: u32,
    pub bytes_per_sector: u16,
    pub sectors_per_cluster: u8,
    pub reserved_sectors: u16,
    pub fat_count: u8,
    pub root_entry_count: u16,
    pub sectors_per_fat: u16,
    pub total_sectors: u32,
    pub fat_start: u32,
    pub root_start: u32,
    pub data_start: u32,
    pub root_sectors: u32,
    pub cluster_count: u32,
}

#[derive(Clone)]
pub struct DirEntry {
    pub name: String,
    pub short_name: [u8; 11],
    pub attr: u8,
    pub first_cluster: u16,
    pub size: u32,
    pub dir_lba: u32,
    pub dir_offset: usize,
}

impl DirEntry {
    pub fn is_dir(&self) -> bool {
        self.attr & ATTR_DIRECTORY != 0
    }

    pub fn is_file(&self) -> bool {
        !self.is_dir() && self.attr & ATTR_VOLUME_ID == 0
    }
}

fn read_u16(buf: &[u8], off: usize) -> u16 {
    u16::from_le_bytes([buf[off], buf[off + 1]])
}

fn read_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_le_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn write_u16(buf: &mut [u8], off: usize, v: u16) {
    buf[off..off + 2].copy_from_slice(&v.to_le_bytes());
}

fn write_u32(buf: &mut [u8], off: usize, v: u32) {
    buf[off..off + 4].copy_from_slice(&v.to_le_bytes());
}

pub fn mount() -> Result<Fat16, &'static str> {
    let lba_start = config::FS_LBA_START as u32;
    let mut boot = [0u8; SECTOR_SIZE];
    ata::read_sector(lba_start, &mut boot)?;

    if boot[510] != 0x55 || boot[511] != 0xAA {
        // Some FAT volumes omit 55AA in partition boot — still check BPB.
    }

    let bytes_per_sector = read_u16(&boot, 11);
    if bytes_per_sector != 512 {
        return Err("fat16: unsupported sector size");
    }
    let sectors_per_cluster = boot[13];
    if sectors_per_cluster == 0 {
        return Err("fat16: bad sectors/cluster");
    }
    let reserved_sectors = read_u16(&boot, 14);
    let fat_count = boot[16];
    let root_entry_count = read_u16(&boot, 17);
    let mut total_sectors_16 = read_u16(&boot, 19) as u32;
    let sectors_per_fat = read_u16(&boot, 22);
    let total_sectors_32 = read_u32(&boot, 32);
    if total_sectors_16 == 0 {
        total_sectors_16 = total_sectors_32;
    }
    if sectors_per_fat == 0 || fat_count == 0 {
        return Err("fat16: not a FAT volume");
    }

    let fat_start = lba_start + reserved_sectors as u32;
    let root_sectors =
        ((root_entry_count as u32 * 32) + (bytes_per_sector as u32 - 1)) / bytes_per_sector as u32;
    let root_start = fat_start + fat_count as u32 * sectors_per_fat as u32;
    let data_start = root_start + root_sectors;
    let data_sectors = total_sectors_16.saturating_sub(data_start - lba_start);
    let cluster_count = data_sectors / sectors_per_cluster as u32;

    // FAT16 typically 4085..=65524 clusters.
    if cluster_count < 4085 || cluster_count >= 65525 {
        // Still accept if BPB looks like FAT16 (sectors_per_fat fits).
        if sectors_per_fat < 1 {
            return Err("fat16: cluster count out of range");
        }
    }

    Ok(Fat16 {
        lba_start,
        bytes_per_sector,
        sectors_per_cluster,
        reserved_sectors,
        fat_count,
        root_entry_count,
        sectors_per_fat,
        total_sectors: total_sectors_16,
        fat_start,
        root_start,
        data_start,
        root_sectors,
        cluster_count,
    })
}

impl Fat16 {
    fn cluster_to_lba(&self, cluster: u16) -> u32 {
        self.data_start + (cluster as u32 - 2) * self.sectors_per_cluster as u32
    }

    fn read_fat_entry(&self, cluster: u16) -> Result<u16, &'static str> {
        let offset = cluster as u32 * 2;
        let sector = self.fat_start + offset / SECTOR_SIZE as u32;
        let within = (offset % SECTOR_SIZE as u32) as usize;
        let mut buf = [0u8; SECTOR_SIZE];
        ata::read_sector(sector, &mut buf)?;
        Ok(read_u16(&buf, within))
    }

    fn write_fat_entry(&self, cluster: u16, value: u16) -> Result<(), &'static str> {
        let offset = cluster as u32 * 2;
        for fat_i in 0..self.fat_count as u32 {
            let sector = self.fat_start + fat_i * self.sectors_per_fat as u32
                + offset / SECTOR_SIZE as u32;
            let within = (offset % SECTOR_SIZE as u32) as usize;
            let mut buf = [0u8; SECTOR_SIZE];
            ata::read_sector(sector, &mut buf)?;
            write_u16(&mut buf, within, value);
            ata::write_sector(sector, &buf)?;
        }
        Ok(())
    }

    fn alloc_cluster(&self) -> Result<u16, &'static str> {
        for c in 2..(self.cluster_count as u16 + 2) {
            if self.read_fat_entry(c)? == FAT_FREE {
                self.write_fat_entry(c, FAT_EOC)?;
                // Zero the cluster.
                let zero = [0u8; SECTOR_SIZE];
                let lba = self.cluster_to_lba(c);
                for s in 0..self.sectors_per_cluster as u32 {
                    ata::write_sector(lba + s, &zero)?;
                }
                return Ok(c);
            }
        }
        Err("fat16: disk full")
    }

    fn free_chain(&self, mut cluster: u16) -> Result<(), &'static str> {
        while cluster >= 2 && cluster < 0xFFF8 {
            let next = self.read_fat_entry(cluster)?;
            self.write_fat_entry(cluster, FAT_FREE)?;
            cluster = next;
        }
        Ok(())
    }

    pub fn cluster_chain(&self, first: u16) -> Result<Vec<u16>, &'static str> {
        let mut out = Vec::new();
        let mut c = first;
        while c >= 2 && c < 0xFFF8 {
            out.push(c);
            c = self.read_fat_entry(c)?;
            if out.len() > 65_536 {
                return Err("fat16: FAT loop");
            }
        }
        Ok(out)
    }

    fn read_cluster(&self, cluster: u16, out: &mut [u8]) -> Result<(), &'static str> {
        let need = self.sectors_per_cluster as usize * SECTOR_SIZE;
        if out.len() < need {
            return Err("fat16: buffer too small");
        }
        ata::read_sectors(self.cluster_to_lba(cluster), &mut out[..need])
    }

    fn write_cluster(&self, cluster: u16, data: &[u8]) -> Result<(), &'static str> {
        let need = self.sectors_per_cluster as usize * SECTOR_SIZE;
        let mut buf = vec![0u8; need];
        let n = data.len().min(need);
        buf[..n].copy_from_slice(&data[..n]);
        ata::write_sectors(self.cluster_to_lba(cluster), &buf)
    }

    fn parse_short_name(raw: &[u8; 11]) -> String {
        let mut name = String::new();
        let base = &raw[..8];
        let ext = &raw[8..];
        for &b in base {
            if b == b' ' {
                break;
            }
            name.push((b as char).to_ascii_lowercase());
        }
        let mut has_ext = false;
        for &b in ext {
            if b != b' ' {
                has_ext = true;
                break;
            }
        }
        if has_ext {
            name.push('.');
            for &b in ext {
                if b == b' ' {
                    break;
                }
                name.push((b as char).to_ascii_lowercase());
            }
        }
        name
    }

    fn encode_short_name(name: &str) -> Result<[u8; 11], &'static str> {
        let name = name.trim();
        if name.is_empty() || name == "." || name == ".." {
            return Err("fat16: bad name");
        }
        let upper = name.to_ascii_uppercase();
        let (base, ext) = match upper.rsplit_once('.') {
            Some((b, e)) if !b.is_empty() => (b, e),
            _ => (upper.as_str(), ""),
        };
        if base.len() > 8 || ext.len() > 3 || base.is_empty() {
            return Err("fat16: name too long (8.3 only)");
        }
        for c in base.chars().chain(ext.chars()) {
            if !(c.is_ascii_alphanumeric() || c == '_' || c == '-' || c == '~') {
                return Err("fat16: invalid name chars");
            }
        }
        let mut out = [b' '; 11];
        for (i, b) in base.bytes().enumerate() {
            out[i] = b;
        }
        for (i, b) in ext.bytes().enumerate() {
            out[8 + i] = b;
        }
        Ok(out)
    }

    fn read_dir_sector_entries(
        &self,
        lba: u32,
        out: &mut Vec<DirEntry>,
    ) -> Result<(), &'static str> {
        let mut buf = [0u8; SECTOR_SIZE];
        ata::read_sector(lba, &mut buf)?;
        for i in 0..(SECTOR_SIZE / 32) {
            let off = i * 32;
            let ent = &buf[off..off + 32];
            let first = ent[0];
            if first == 0x00 {
                break;
            }
            if first == 0xE5 {
                continue;
            }
            let attr = ent[11];
            if attr & ATTR_LONG_NAME == ATTR_LONG_NAME {
                continue;
            }
            if attr & ATTR_VOLUME_ID != 0 {
                continue;
            }
            let mut short = [0u8; 11];
            short.copy_from_slice(&ent[0..11]);
            let cluster = read_u16(ent, 26);
            let size = read_u32(ent, 28);
            out.push(DirEntry {
                name: Self::parse_short_name(&short),
                short_name: short,
                attr,
                first_cluster: cluster,
                size,
                dir_lba: lba,
                dir_offset: off,
            });
        }
        Ok(())
    }

    pub fn list_root(&self) -> Result<Vec<DirEntry>, &'static str> {
        let mut out = Vec::new();
        for s in 0..self.root_sectors {
            self.read_dir_sector_entries(self.root_start + s, &mut out)?;
        }
        Ok(out)
    }

    pub fn list_dir(&self, first_cluster: u16) -> Result<Vec<DirEntry>, &'static str> {
        if first_cluster == 0 {
            return self.list_root();
        }
        let mut out = Vec::new();
        let chain = self.cluster_chain(first_cluster)?;
        for c in chain {
            let lba0 = self.cluster_to_lba(c);
            for s in 0..self.sectors_per_cluster as u32 {
                self.read_dir_sector_entries(lba0 + s, &mut out)?;
            }
        }
        Ok(out)
    }

    pub fn find_in_dir(
        &self,
        dir_cluster: u16,
        name: &str,
    ) -> Result<Option<DirEntry>, &'static str> {
        let want = name.to_ascii_lowercase();
        let entries = self.list_dir(dir_cluster)?;
        Ok(entries.into_iter().find(|e| e.name == want))
    }

    pub fn read_file(&self, entry: &DirEntry) -> Result<Vec<u8>, &'static str> {
        if !entry.is_file() {
            return Err("fat16: not a file");
        }
        let mut data = Vec::new();
        if entry.first_cluster < 2 || entry.size == 0 {
            return Ok(data);
        }
        let chain = self.cluster_chain(entry.first_cluster)?;
        let cluster_bytes = self.sectors_per_cluster as usize * SECTOR_SIZE;
        let mut remaining = entry.size as usize;
        for c in chain {
            let mut buf = vec![0u8; cluster_bytes];
            self.read_cluster(c, &mut buf)?;
            let take = remaining.min(cluster_bytes);
            data.extend_from_slice(&buf[..take]);
            remaining -= take;
            if remaining == 0 {
                break;
            }
        }
        Ok(data)
    }

    fn find_free_root_slot(&self) -> Result<(u32, usize), &'static str> {
        for s in 0..self.root_sectors {
            let lba = self.root_start + s;
            let mut buf = [0u8; SECTOR_SIZE];
            ata::read_sector(lba, &mut buf)?;
            for i in 0..(SECTOR_SIZE / 32) {
                let off = i * 32;
                if buf[off] == 0x00 || buf[off] == 0xE5 {
                    return Ok((lba, off));
                }
            }
        }
        Err("fat16: root directory full")
    }

    fn find_free_dir_slot(&self, dir_cluster: u16) -> Result<(u32, usize), &'static str> {
        if dir_cluster == 0 {
            return self.find_free_root_slot();
        }
        let chain = self.cluster_chain(dir_cluster)?;
        for c in &chain {
            let lba0 = self.cluster_to_lba(*c);
            for s in 0..self.sectors_per_cluster as u32 {
                let lba = lba0 + s;
                let mut buf = [0u8; SECTOR_SIZE];
                ata::read_sector(lba, &mut buf)?;
                for i in 0..(SECTOR_SIZE / 32) {
                    let off = i * 32;
                    if buf[off] == 0x00 || buf[off] == 0xE5 {
                        return Ok((lba, off));
                    }
                }
            }
        }
        // Extend directory by one cluster.
        let new_c = self.alloc_cluster()?;
        let last = *chain.last().ok_or("fat16: empty dir chain")?;
        self.write_fat_entry(last, new_c)?;
        self.write_fat_entry(new_c, FAT_EOC)?;
        Ok((self.cluster_to_lba(new_c), 0))
    }

    fn write_dir_entry(
        &self,
        lba: u32,
        offset: usize,
        short: &[u8; 11],
        attr: u8,
        cluster: u16,
        size: u32,
    ) -> Result<(), &'static str> {
        let mut buf = [0u8; SECTOR_SIZE];
        ata::read_sector(lba, &mut buf)?;
        let ent = &mut buf[offset..offset + 32];
        ent.fill(0);
        ent[0..11].copy_from_slice(short);
        ent[11] = attr;
        write_u16(ent, 26, cluster);
        write_u32(ent, 28, size);
        ata::write_sector(lba, &buf)
    }

    pub fn create_file(
        &self,
        dir_cluster: u16,
        name: &str,
        data: &[u8],
    ) -> Result<(), &'static str> {
        if self.find_in_dir(dir_cluster, name)?.is_some() {
            // Overwrite: delete then recreate.
            self.unlink(dir_cluster, name)?;
        }
        let short = Self::encode_short_name(name)?;
        let (lba, off) = self.find_free_dir_slot(dir_cluster)?;

        let mut first = 0u16;
        if !data.is_empty() {
            let cluster_bytes = self.sectors_per_cluster as usize * SECTOR_SIZE;
            let mut remaining = data;
            let mut prev = 0u16;
            while !remaining.is_empty() {
                let c = self.alloc_cluster()?;
                if first == 0 {
                    first = c;
                } else {
                    self.write_fat_entry(prev, c)?;
                }
                self.write_fat_entry(c, FAT_EOC)?;
                let take = remaining.len().min(cluster_bytes);
                self.write_cluster(c, &remaining[..take])?;
                remaining = &remaining[take..];
                prev = c;
            }
        }

        self.write_dir_entry(lba, off, &short, ATTR_ARCHIVE, first, data.len() as u32)
    }

    pub fn mkdir(&self, dir_cluster: u16, name: &str) -> Result<(), &'static str> {
        if self.find_in_dir(dir_cluster, name)?.is_some() {
            return Err("fat16: exists");
        }
        let short = Self::encode_short_name(name)?;
        let cluster = self.alloc_cluster()?;
        let (lba, off) = self.find_free_dir_slot(dir_cluster)?;

        // '.' and '..'
        let mut dot = [b' '; 11];
        dot[0] = b'.';
        let mut dotdot = [b' '; 11];
        dotdot[0] = b'.';
        dotdot[1] = b'.';
        self.write_dir_entry(
            self.cluster_to_lba(cluster),
            0,
            &dot,
            ATTR_DIRECTORY,
            cluster,
            0,
        )?;
        self.write_dir_entry(
            self.cluster_to_lba(cluster),
            32,
            &dotdot,
            ATTR_DIRECTORY,
            dir_cluster,
            0,
        )?;

        self.write_dir_entry(lba, off, &short, ATTR_DIRECTORY, cluster, 0)
    }

    pub fn unlink(&self, dir_cluster: u16, name: &str) -> Result<(), &'static str> {
        let entry = self
            .find_in_dir(dir_cluster, name)?
            .ok_or("fat16: not found")?;
        if entry.name == "." || entry.name == ".." {
            return Err("fat16: cannot remove . or ..");
        }
        if entry.is_dir() {
            let kids = self.list_dir(entry.first_cluster)?;
            let only_dots = kids.iter().all(|e| e.name == "." || e.name == "..");
            if !only_dots {
                return Err("fat16: directory not empty");
            }
        }
        if entry.first_cluster >= 2 {
            self.free_chain(entry.first_cluster)?;
        }
        let mut buf = [0u8; SECTOR_SIZE];
        ata::read_sector(entry.dir_lba, &mut buf)?;
        buf[entry.dir_offset] = 0xE5;
        ata::write_sector(entry.dir_lba, &buf)
    }

    pub fn free_bytes_estimate(&self) -> Result<u64, &'static str> {
        let mut free_clusters = 0u32;
        for c in 2..(self.cluster_count as u16 + 2) {
            if self.read_fat_entry(c)? == FAT_FREE {
                free_clusters += 1;
            }
        }
        Ok(free_clusters as u64
            * self.sectors_per_cluster as u64
            * SECTOR_SIZE as u64)
    }
}

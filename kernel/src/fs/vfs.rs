//! Tiny path-based VFS over a single FAT16 mount.

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;
use spin::Mutex;

use super::fat16::{DirEntry, Fat16};
use super::fat16;

static FS: Mutex<Option<Fat16>> = Mutex::new(None);
static CWD: Mutex<String> = Mutex::new(String::new());

pub fn init() -> Result<(), &'static str> {
    let vol = fat16::mount()?;
    *FS.lock() = Some(vol);
    *CWD.lock() = String::from("/");
    Ok(())
}

pub fn mounted() -> bool {
    FS.lock().is_some()
}

pub fn free_kib() -> u64 {
    FS.lock()
        .as_ref()
        .and_then(|v| v.free_bytes_estimate().ok())
        .unwrap_or(0)
        / 1024
}

pub fn cwd() -> String {
    CWD.lock().clone()
}

fn normalize_join(base: &str, path: &str) -> String {
    let abs_path = if path.starts_with('/') {
        String::from(path)
    } else if base == "/" {
        format!("/{path}")
    } else {
        format!("{}/{}", base.trim_end_matches('/'), path)
    };

    let mut stack: Vec<String> = Vec::new();
    for p in abs_path.split('/') {
        if p.is_empty() || p == "." {
            continue;
        }
        if p == ".." {
            stack.pop();
        } else {
            stack.push(String::from(p));
        }
    }
    if stack.is_empty() {
        String::from("/")
    } else {
        let mut out = String::new();
        for p in stack {
            out.push('/');
            out.push_str(&p);
        }
        out
    }
}

fn parent_and_name(abs: &str) -> Result<(&str, &str), &'static str> {
    if abs == "/" {
        return Err("vfs: invalid path");
    }
    let name = abs.rsplit('/').next().filter(|s| !s.is_empty()).ok_or("vfs: bad path")?;
    let parent = match abs.rfind('/') {
        Some(0) => "/",
        Some(i) => &abs[..i],
        None => "/",
    };
    Ok((parent, name))
}

fn walk_cluster(abs_path: &str) -> Result<u16, &'static str> {
    let fs = FS.lock();
    let vol = fs.as_ref().ok_or("vfs: not mounted")?;
    if abs_path == "/" {
        return Ok(0);
    }
    let mut cluster = 0u16;
    for part in abs_path.split('/').filter(|s| !s.is_empty()) {
        let ent = vol
            .find_in_dir(cluster, part)?
            .ok_or("vfs: path not found")?;
        if !ent.is_dir() {
            return Err("vfs: not a directory");
        }
        cluster = ent.first_cluster;
    }
    Ok(cluster)
}

fn lookup_file(abs_path: &str) -> Result<DirEntry, &'static str> {
    let (parent, name) = parent_and_name(abs_path)?;
    let cluster = walk_cluster(parent)?;
    let fs = FS.lock();
    let vol = fs.as_ref().ok_or("vfs: not mounted")?;
    let ent = vol.find_in_dir(cluster, name)?.ok_or("vfs: not found")?;
    Ok(ent)
}

pub fn pwd() -> String {
    cwd()
}

pub fn cd(path: &str) -> Result<(), &'static str> {
    let abs = normalize_join(&cwd(), path);
    let _cluster = walk_cluster(&abs)?;
    *CWD.lock() = abs;
    Ok(())
}

pub fn ls(path: Option<&str>) -> Result<Vec<DirEntry>, &'static str> {
    let abs = match path {
        Some(p) => normalize_join(&cwd(), p),
        None => cwd(),
    };
    let cluster = walk_cluster(&abs)?;
    let fs = FS.lock();
    let vol = fs.as_ref().ok_or("vfs: not mounted")?;
    vol.list_dir(cluster)
}

pub fn cat(path: &str) -> Result<Vec<u8>, &'static str> {
    let abs = normalize_join(&cwd(), path);
    let entry = lookup_file(&abs)?;
    if !entry.is_file() {
        return Err("vfs: not a file");
    }
    let fs = FS.lock();
    let vol = fs.as_ref().ok_or("vfs: not mounted")?;
    vol.read_file(&entry)
}

pub fn write_file(path: &str, data: &[u8]) -> Result<(), &'static str> {
    let abs = normalize_join(&cwd(), path);
    let (parent, name) = parent_and_name(&abs)?;
    let parent_cluster = walk_cluster(parent)?;
    let fs = FS.lock();
    let vol = fs.as_ref().ok_or("vfs: not mounted")?;
    vol.create_file(parent_cluster, name, data)
}

pub fn touch(path: &str) -> Result<(), &'static str> {
    write_file(path, &[])
}

pub fn mkdir(path: &str) -> Result<(), &'static str> {
    let abs = normalize_join(&cwd(), path);
    let (parent, name) = parent_and_name(&abs)?;
    let parent_cluster = walk_cluster(parent)?;
    let fs = FS.lock();
    let vol = fs.as_ref().ok_or("vfs: not mounted")?;
    vol.mkdir(parent_cluster, name)
}

pub fn rm(path: &str) -> Result<(), &'static str> {
    let abs = normalize_join(&cwd(), path);
    let (parent, name) = parent_and_name(&abs)?;
    let parent_cluster = walk_cluster(parent)?;
    let fs = FS.lock();
    let vol = fs.as_ref().ok_or("vfs: not mounted")?;
    vol.unlink(parent_cluster, name)
}

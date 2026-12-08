#!/usr/bin/env python3
"""Add a file to the root directory of a FAT16 disk image (no LFN)."""
import struct
import sys


def read_bpb(img: bytearray):
    bps = struct.unpack_from("<H", img, 11)[0]
    spc = img[13]
    reserved = struct.unpack_from("<H", img, 14)[0]
    fats = img[16]
    root_ents = struct.unpack_from("<H", img, 17)[0]
    spf = struct.unpack_from("<H", img, 22)[0]
    root_sectors = (root_ents * 32 + bps - 1) // bps
    fat_start = reserved
    root_start = reserved + fats * spf
    data_start = root_start + root_sectors
    return {
        "bps": bps,
        "spc": spc,
        "fats": fats,
        "spf": spf,
        "root_ents": root_ents,
        "root_start": root_start,
        "data_start": data_start,
        "reserved": reserved,
    }


def fat16_get(img, bpb, cluster):
    fat_off = bpb["reserved"] * bpb["bps"] + cluster * 2
    return struct.unpack_from("<H", img, fat_off)[0]


def fat16_set(img, bpb, cluster, value):
    for f in range(bpb["fats"]):
        fat_off = (bpb["reserved"] + f * bpb["spf"]) * bpb["bps"] + cluster * 2
        struct.pack_into("<H", img, fat_off, value)


def alloc_cluster(img, bpb):
    # Scan FAT for free cluster (2..)
    max_clusters = (bpb["spf"] * bpb["bps"]) // 2
    for c in range(2, max_clusters):
        if fat16_get(img, bpb, c) == 0:
            fat16_set(img, bpb, c, 0xFFFF)
            # zero cluster
            off = (bpb["data_start"] + (c - 2) * bpb["spc"]) * bpb["bps"]
            size = bpb["spc"] * bpb["bps"]
            img[off : off + size] = b"\x00" * size
            return c
    raise SystemExit("FAT16: out of clusters")


def to_83(name: str) -> bytes:
    name = name.upper()
    if "." in name:
        stem, ext = name.rsplit(".", 1)
    else:
        stem, ext = name, ""
    stem = stem.replace(" ", "")[:8].ljust(8)
    ext = ext.replace(" ", "")[:3].ljust(3)
    return (stem + ext).encode("ascii")


def add_file(img_path: str, host_path: str, dest_name: str):
    with open(img_path, "rb") as f:
        img = bytearray(f.read())
    with open(host_path, "rb") as f:
        data = f.read()

    bpb = read_bpb(img)
    dest83 = to_83(dest_name)

    root_off = bpb["root_start"] * bpb["bps"]
    root_bytes = bpb["root_ents"] * 32

    # Find free root entry / existing same name
    slot = None
    for i in range(bpb["root_ents"]):
        ent = root_off + i * 32
        first = img[ent]
        if first == 0x00 or first == 0xE5:
            if slot is None:
                slot = ent
            if first == 0x00:
                break
            continue
        if img[ent : ent + 11] == dest83:
            slot = ent
            break
    if slot is None:
        raise SystemExit("FAT16: root directory full")

    # Allocate cluster chain
    remaining = len(data)
    first_cluster = 0
    prev = 0
    pos = 0
    cluster_size = bpb["spc"] * bpb["bps"]
    while remaining > 0 or first_cluster == 0:
        c = alloc_cluster(img, bpb)
        if first_cluster == 0:
            first_cluster = c
        else:
            fat16_set(img, bpb, prev, c)
        fat16_set(img, bpb, c, 0xFFFF)
        take = min(remaining, cluster_size) if remaining else 0
        off = (bpb["data_start"] + (c - 2) * bpb["spc"]) * bpb["bps"]
        if take:
            img[off : off + take] = data[pos : pos + take]
            pos += take
            remaining -= take
        prev = c
        if take == 0:
            break

    # Directory entry
    entry = bytearray(32)
    entry[0:11] = dest83
    entry[11] = 0x20  # archive
    struct.pack_into("<H", entry, 26, first_cluster)
    struct.pack_into("<I", entry, 28, len(data))
    img[slot : slot + 32] = entry

    with open(img_path, "wb") as f:
        f.write(img)
    print(f"added {dest_name} ({len(data)} bytes) -> {img_path}")


if __name__ == "__main__":
    if len(sys.argv) != 4:
        print("usage: fat16_add.py <fat-image> <host-file> <DESTNAME.EXT>", file=sys.stderr)
        sys.exit(1)
    add_file(sys.argv[1], sys.argv[2], sys.argv[3])

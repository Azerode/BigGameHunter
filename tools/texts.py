#!/usr/bin/env python3
"""Makes `src/features/libraries.bin`, which tells libraries by their texts.

Usage: tools/texts.py WORK_DIRECTORY

Downloads the libraries of `src/features/libraries.txt` from the public Ubuntu
archives. Needs dpkg-deb. Only hashes of their texts end up in the file, and
only of texts that no other library has.
"""

import collections
import io
import json
import os
import re
import struct
import subprocess
import sys
import tarfile

from signatures import MAIN, RELEASES, fetch, packages

HERE = os.path.join(os.path.dirname(os.path.abspath(__file__)), "../src/features")

# Everybody has the texts of these.
ORDINARY = [r"libc6-dev", r"libc6", r"libstdc\+\+6", r"libstdc\+\+-\d+-dev", r"coreutils", r"util-linux",
            r"findutils", r"grep", r"sed", r"tar", r"gawk", r"make", r"less", r"procps", r"mingw-w64-x86-64-dev"]

# Libraries that contain others.
INSIDE = {
    "assimp": ["zlib", "pugixml"], "python": ["expat", "zlib"], "rdkafka": ["lz4"], "rocksdb": ["leveldb"],
    "grpc": ["abseil", "re2", "protobuf", "zlib", "c-ares"], "libgit2": ["pcre", "zlib"], "zstd": ["lz4"], "mupdf": ["freetype", "harfbuzz"],
    "luajit": ["lua"], "libarchive": ["zlib"], "harfbuzz": ["freetype"], "x265": ["x264"], "libzip": ["zlib"],
}

SHORTEST, MOST = 12, 1000


def parts(data):
    """The data of an ELF file that can have texts."""
    if data[:4] != b"\x7fELF" or data[4] != 2:
        return
    start, count, names = struct.unpack_from("<Q", data, 0x28)[0], *struct.unpack_from("<HH", data, 0x3C)
    sections = [struct.unpack_from("<IIQQQQIIQQ", data, start + 64 * i) for i in range(count)]
    text = data[sections[names][4]:][:sections[names][5]] if count else b""
    for s in sections:
        name = text[s[0]:text.index(b"\0", s[0])]
        # It is in memory, is not code, and comes from the source.
        if s[1] == 1 and s[2] & 6 == 2 and name.startswith((b".rodata", b".data", b".lrodata", b".rdata")):
            yield data[s[4]:s[4] + s[5]]


def objects(data):
    """The files of a library."""
    if not data.startswith(b"!<arch>\n"):
        yield data
        return
    at = 8
    while at + 60 <= len(data):
        size = int(data[at + 48:at + 58])
        yield data[at + 60:at + 60 + size]
        at += 60 + size + size % 2


def texts(data):
    """Texts cut like the application does, those that say something."""
    for run in re.findall(rb"[ -~\t\n\r\x80-\xff]{%d,}" % SHORTEST, data):
        try:
            text = run.decode()
        except UnicodeDecodeError:
            continue
        if len(re.findall("[A-Za-z]", text)) * 2 >= len(text) and not text.startswith(("_Z", "N1", "St")) and len(text) < 2000:
            yield text


def package_texts(work, url, sha):
    """The texts of each object of a package. Only they are kept."""
    path = os.path.join(work, os.path.basename(url) + ".json")
    if not os.path.exists(path):
        package = fetch(url, path + ".deb", sha)
        files = subprocess.run(["dpkg-deb", "--fsys-tarfile", package], check=True, capture_output=True).stdout
        archive = tarfile.open(fileobj=io.BytesIO(files))
        found = []
        for member in archive:
            if not member.isfile() or "-pic.a" in member.name or "_g.a" in member.name:
                continue
            data = archive.extractfile(member).read()
            if data[:4] == b"\x7fELF" or data.startswith(b"!<arch>\n"):
                for o in objects(data):
                    found.append(sorted({t for p in parts(o) for t in texts(p)}))
        with open(path, "w") as f:
            json.dump([o for o in found if o], f)
        os.remove(package)
    return json.load(open(path))


def hashed(text):
    value = 0xCBF29CE484222325
    for b in text.encode():
        value = (value ^ b) * 0x100000001B3 & (1 << 64) - 1
    return (value ^ value >> 40) & (1 << 40) - 1


def main():
    work = os.path.abspath(sys.argv[1])
    os.makedirs(work, exist_ok=True)
    known = [packages(work, MAIN, r + pocket, "amd64") for r in RELEASES for pocket in ["", "-updates"]]

    def versions(pattern):
        """Each package of this name, from the oldest system to the newest."""
        found = {all[n] for all in known for n in all if re.fullmatch(pattern, n)}
        for url, sha in sorted(found):
            yield package_texts(work, url, sha)

    ordinary = {t for p in ORDINARY for v in versions(p) for o in v for t in o}
    libraries = []
    for line in open(os.path.join(HERE, "libraries.txt"), encoding="utf-8"):
        if line.strip() and not line.startswith("#"):
            names, pattern = line.strip().split(" | ")
            libraries.append((names.split(" ")[0], pattern))
    # For each library, its texts with the number of versions that have them,
    # and its objects.
    counts, pieces = {}, {}
    for name, pattern in libraries:
        counts[name], pieces[name] = collections.Counter(), []
        for v in versions(pattern):
            counts[name].update({t for o in v for t in o})
            pieces[name] += v
        if not counts[name]:
            print(f"nothing for {name}")
    owners = collections.defaultdict(set)
    for name, found in counts.items():
        for t in found:
            owners[t].add(name)
    out = b""
    for name, _ in libraries:
        own = lambda t: t not in ordinary and all(o == name or name in INSIDE.get(o, []) for o in owners[t])
        # Some of each object, first those that stay from one version to the next.
        queues = [sorted(filter(own, o), key=lambda t: (-counts[name][t], t)) for o in pieces[name]]
        chosen = {}
        for i in range(max(map(len, queues), default=0)):
            for q in queues:
                if i < len(q) and len(chosen) < MOST:
                    chosen[q[i]] = True
        print(f"{name}: {len(chosen)} texts of {len(counts[name])}")
        hashes = sorted({hashed(t) for t in chosen})
        out += struct.pack("<H", len(hashes)) + b"".join(h.to_bytes(5, "little") for h in hashes)
    with open(os.path.join(HERE, "libraries.bin"), "wb") as f:
        f.write(out)
    print(f"{len(out)} bytes")


main()

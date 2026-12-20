"""The ZIP archive appended to a UniFi OS Server installer, read in ranges.

An installer is a program with a ZIP archive appended. Archive reads the
archive's end record and central directory from the end of the file, and an
entry's data when it is read, each through read_range(start, end), which
returns the file's bytes from start to end, both included. So a small entry of
an installer on a download server, such as its Debian package status, is read
without downloading the installer.
"""

import struct
import zlib

END_RECORD = b"PK\x05\x06"
CENTRAL = b"PK\x01\x02"
LOCAL = b"PK\x03\x04"
# The end record is 22 bytes and may end with a comment of up to 65535 bytes.
TAIL = 22 + 65535 + 1


class Archive:
    def __init__(self, read_range, size, where="the installer"):
        self.read_range = read_range
        self.where = where
        tail_start = max(0, size - TAIL)
        tail = read_range(tail_start, size - 1)
        end = tail.rfind(END_RECORD)
        if end < 0 or end + 22 > len(tail):
            raise ValueError(f"{where} has no ZIP end record in its last {len(tail)} bytes")
        cd_size, cd_offset = struct.unpack_from("<II", tail, end + 12)
        cd_start = tail_start + end - cd_size
        if cd_size == 0xFFFFFFFF or cd_offset == 0xFFFFFFFF or cd_start < 0:
            raise ValueError(f"{where} has a ZIP64 or damaged central directory")
        self.prefix = cd_start - cd_offset
        if self.prefix < 0:
            raise ValueError(f"{where}'s central directory lies before its recorded offset")
        directory = read_range(cd_start, cd_start + cd_size - 1) if cd_size else b""
        self.entries = {}
        pos = 0
        while pos < len(directory):
            if directory[pos:pos + 4] != CENTRAL or pos + 46 > len(directory):
                raise ValueError(f"{where} has a damaged central directory entry at {pos}")
            method = struct.unpack_from("<H", directory, pos + 10)[0]
            crc, compressed, size_out = struct.unpack_from("<III", directory, pos + 16)
            name_len, extra_len, comment_len = struct.unpack_from("<HHH", directory, pos + 28)
            local = struct.unpack_from("<I", directory, pos + 42)[0]
            name = directory[pos + 46:pos + 46 + name_len].decode("utf-8", "replace")
            self.entries[name] = (method, crc, compressed, size_out, local)
            pos += 46 + name_len + extra_len + comment_len

    def find(self, suffix):
        """The name of the one entry ending in suffix, or None."""
        names = [name for name in self.entries if name.endswith(suffix)]
        if len(names) > 1:
            raise ValueError(f"{self.where} has {len(names)} entries ending in {suffix}: {', '.join(names)}")
        return names[0] if names else None

    def read(self, name):
        """The uncompressed bytes of the entry called name."""
        if name not in self.entries:
            raise ValueError(f"{self.where} has no entry {name}")
        method, crc, compressed, size_out, local = self.entries[name]
        header = self.read_range(self.prefix + local, self.prefix + local + 29)
        if header[:4] != LOCAL:
            raise ValueError(f"{self.where}: the local header of {name} is damaged")
        name_len, extra_len = struct.unpack_from("<HH", header, 26)
        start = self.prefix + local + 30 + name_len + extra_len
        data = self.read_range(start, start + compressed - 1) if compressed else b""
        if method == 8:
            data = zlib.decompress(data, -15)
        elif method != 0:
            raise ValueError(f"{self.where}: {name} uses ZIP method {method}")
        if len(data) != size_out or zlib.crc32(data) != crc:
            raise ValueError(f"{self.where}: {name} does not match the size and CRC-32 its entry gives")
        return data

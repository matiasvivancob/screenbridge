#!/usr/bin/env python3
"""Independent implementation of the FEC parity packet (docs/PROTOCOL.md "Loss recovery") that prints the shared
test vector checked by windows/src/loss.rs (test_vector) and by the Mac's FEC.selfTest() in Screen.swift.
Frame byte i = (i*31+7) & 0xff, 5000 bytes, chunk 1400, one parity per 2 chunks, flags 0x03."""


def parity(frame, chunk, per_group, flags):
    count = -(-len(frame) // chunk)
    groups = min(max(1, -(-count // per_group)), count)
    out = []
    for g in range(groups):
        n = chunk if g + 1 < count else len(frame) - (count - 1) * chunk
        data = bytearray(n)
        for i in range(g, count, groups):
            for j, b in enumerate(frame[i * chunk:(i + 1) * chunk]):
                data[j] ^= b
        head = bytes([0x04, flags]) + count.to_bytes(2, "big") + groups.to_bytes(2, "big") + g.to_bytes(2, "big")
        out.append(head + chunk.to_bytes(2, "big") + len(frame).to_bytes(4, "big") + bytes(data))
    return out


def fnv(b):
    h = 2166136261
    for x in b:
        h = ((h ^ x) * 16777619) & 0xFFFFFFFF
    return h


if __name__ == "__main__":
    frame = bytes((i * 31 + 7) & 0xFF for i in range(5000))
    for p in parity(frame, 1400, 2, 0x03):
        print(len(p), p[:14].hex(), hex(fnv(p)))

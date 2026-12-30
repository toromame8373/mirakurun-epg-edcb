#!/usr/bin/env python3
"""生成された *_epg.dat をEDCB(EpgDataCap3)の読み取り手順に沿って検証する。

- 188バイトTS、PIDごとのセクション再構成、CRC32(MPEG)確認
- PAT/NIT/SDT/EIT[p/f]/EIT[schedule 基本・拡張]/TOT の存在と主要フィールド
- EITイベントのevent_id/開始時刻/番組名(ARIB 8単位符号の復号)抽出
使い方: verify_epg_dat.py file_epg.dat [...]
"""
import sys

def crc32_mpeg(data: bytes) -> int:
    crc = 0xFFFFFFFF
    for b in data:
        crc ^= b << 24
        for _ in range(8):
            crc = ((crc << 1) ^ 0x04C11DB7) & 0xFFFFFFFF if crc & 0x80000000 else (crc << 1) & 0xFFFFFFFF
    return crc

def sections(path):
    data = open(path, 'rb').read()
    assert len(data) % 188 == 0, f"size {len(data)} not multiple of 188"
    bufs = {}
    result = []  # (pid, section bytes)
    for i in range(0, len(data), 188):
        pkt = data[i:i + 188]
        assert pkt[0] == 0x47, f"sync byte missing at {i}"
        pusi = bool(pkt[1] & 0x40)
        pid = ((pkt[1] & 0x1F) << 8) | pkt[2]
        assert pkt[3] & 0x10, "adaptation field not expected"
        payload = pkt[4:]
        if pusi:
            pointer = payload[0]
            if pointer and pid in bufs and bufs[pid]:
                bufs[pid] += payload[1:1 + pointer]
                emit(bufs, pid, result)
            payload = payload[1 + pointer:]
            bufs[pid] = bytearray()
        if pid not in bufs:
            continue
        bufs[pid] += payload
        emit(bufs, pid, result)
    return result

def emit(bufs, pid, result):
    buf = bufs[pid]
    while len(buf) >= 3:
        if buf[0] == 0xFF:
            bufs[pid] = bytearray()
            return
        length = ((buf[1] & 0x0F) << 8) | buf[2]
        total = 3 + length
        if len(buf) < total:
            return
        result.append((pid, bytes(buf[:total])))
        del buf[:total]

def arib_decode(data: bytes) -> str:
    out = []
    i = 0
    ascii_mode = False
    while i < len(data):
        b = data[i]
        if b == 0x0E:
            ascii_mode = True; i += 1
        elif b == 0x0F:
            ascii_mode = False; i += 1
        elif b in (0x89, 0x8A):
            i += 1
        elif b == 0x0D:
            out.append('\n'); i += 1
        elif b == 0x20:
            out.append(' ' if ascii_mode else '　'); i += 1
        elif ascii_mode:
            out.append(chr(b)); i += 1
        else:
            assert i + 1 < len(data), "kanji pair truncated"
            pair = bytes([0x1B, 0x24, 0x42, data[i], data[i + 1], 0x1B, 0x28, 0x42])
            out.append(pair.decode('iso2022_jp', errors='replace'))
            i += 2
    return ''.join(out)

def parse_descriptors(data: bytes):
    descs = []
    i = 0
    while i + 2 <= len(data):
        tag, length = data[i], data[i + 1]
        descs.append((tag, data[i + 2:i + 2 + length]))
        i += 2 + length
    assert i == len(data), "descriptor loop overrun"
    return descs

def main():
    for path in sys.argv[1:]:
        secs = sections(path)
        tables = {}
        events = {}
        for pid, sec in secs:
            table_id = sec[0]
            tables.setdefault(table_id, 0)
            tables[table_id] += 1
            if table_id != 0x70:  # TDT以外はCRCあり
                assert crc32_mpeg(sec) == 0, f"CRC error table={table_id:#04x} pid={pid:#x}"
            if 0x4E <= table_id <= 0x6F:
                sid = int.from_bytes(sec[3:5], 'big')
                tsid = int.from_bytes(sec[8:10], 'big')
                onid = int.from_bytes(sec[10:12], 'big')
                pos = 14
                while pos + 12 <= len(sec) - 4:
                    event_id = int.from_bytes(sec[pos:pos + 2], 'big')
                    mjd = int.from_bytes(sec[pos + 2:pos + 4], 'big')
                    bcd = sec[pos + 4:pos + 7]
                    dur = sec[pos + 7:pos + 10]
                    desc_len = ((sec[pos + 10] & 0x0F) << 8) | sec[pos + 11]
                    descs = parse_descriptors(sec[pos + 12:pos + 12 + desc_len])
                    name = None
                    for tag, body in descs:
                        if tag == 0x4D:
                            name_len = body[3]
                            name = arib_decode(body[4:4 + name_len])
                    key = (onid, tsid, sid, event_id)
                    if name:
                        events[key] = (mjd, bcd.hex(), dur.hex(), name, table_id)
                    pos += 12 + desc_len
                assert pos == len(sec) - 4, f"EIT event loop mismatch pos={pos} len={len(sec)}"
        print(path)
        print("  tables:", {hex(k): v for k, v in sorted(tables.items())})
        print(f"  events with name: {len(events)}")
        for key in sorted(events)[:3]:
            print("   ", key, events[key])
        assert 0x00 in tables, "PAT missing"
        assert 0x73 in tables, "TOT missing"
        assert 0x42 in tables, "SDT missing"
        assert any(0x50 <= t <= 0x57 for t in tables), "EIT schedule basic missing"
        assert events, "no events decoded"
    print("OK")

if __name__ == '__main__':
    main()

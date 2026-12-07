#!/usr/bin/env python3
"""Objective equalizer check: play a multi-tone in the G933 and record it with the
headset's own microphone (acoustic leak from the ear cups), for several EQ settings.

    sudo python3 eqmeasure.py [card]        (default card: the G933 USB-Audio card)
"""
import ctypes as C, math, struct, sys, threading, time, glob, os, select

RATE = 48000
TONES = [64, 125, 250, 500, 1000, 2000, 4000, 8000]
SECS = 2.5

# ── ALSA through ctypes ──────────────────────────────────────────────
A = C.CDLL("libasound.so.2")
SND_PCM_STREAM_PLAYBACK, SND_PCM_STREAM_CAPTURE = 0, 1
SND_PCM_FORMAT_S16_LE, SND_PCM_ACCESS_RW_INTERLEAVED = 2, 3
A.snd_pcm_writei.restype = C.c_long
A.snd_pcm_readi.restype = C.c_long
A.snd_strerror.restype = C.c_char_p

def pcm(dev, stream, ch):
    h = C.c_void_p()
    r = A.snd_pcm_open(C.byref(h), dev.encode(), stream, 0)
    if r < 0:
        sys.exit(f"{dev}: {A.snd_strerror(r).decode()}")
    r = A.snd_pcm_set_params(h, SND_PCM_FORMAT_S16_LE, SND_PCM_ACCESS_RW_INTERLEAVED, ch, RATE, 1, 200000)
    if r < 0:
        sys.exit(f"{dev} params: {A.snd_strerror(r).decode()}")
    return h

def card():
    for c in glob.glob("/proc/asound/card*/id"):
        if "G933" in open(os.path.dirname(c) + "/stream0").read() if os.path.exists(os.path.dirname(c) + "/stream0") else False:
            return os.path.dirname(c)[len("/proc/asound/card"):]
    sys.exit("carte son G933 introuvable")

CARD = sys.argv[1] if len(sys.argv) > 1 else card()

def signal():
    n = int(RATE * SECS)
    amp = 0.9 / len(TONES)
    out = bytearray()
    for i in range(n):
        t = i / RATE
        v = sum(math.sin(2 * math.pi * f * t + k) for k, f in enumerate(TONES)) * amp
        s = int(max(-1, min(1, v)) * 32767)
        out += struct.pack("<hh", s, s)
    return bytes(out)

SIG = signal()

def play_and_record():
    p = pcm(f"hw:{CARD},0", SND_PCM_STREAM_PLAYBACK, 2)
    c = pcm(f"hw:{CARD},0", SND_PCM_STREAM_CAPTURE, 1)
    frames = len(SIG) // 4
    rec = C.create_string_buffer(frames * 2)
    def capture():
        got = 0
        while got < frames:
            r = A.snd_pcm_readi(c, C.byref(rec, got * 2), frames - got)
            if r < 0:
                A.snd_pcm_recover(c, int(r), 1)
                continue
            got += r
    th = threading.Thread(target=capture)
    th.start()
    buf = C.create_string_buffer(SIG, len(SIG))
    done = 0
    while done < frames:
        r = A.snd_pcm_writei(p, C.byref(buf, done * 4), frames - done)
        if r < 0:
            A.snd_pcm_recover(p, int(r), 1)
            continue
        done += r
    A.snd_pcm_drain(p)
    th.join()
    A.snd_pcm_close(p)
    A.snd_pcm_close(c)
    return struct.unpack(f"<{frames}h", rec.raw)

def goertzel(x, f):
    w = 2 * math.pi * f / RATE
    cw = 2 * math.cos(w)
    s1 = s2 = 0.0
    for v in x:
        s0 = v + cw * s1 - s2
        s2, s1 = s1, s0
    p = s1 * s1 + s2 * s2 - cw * s1 * s2
    return 10 * math.log10(max(p, 1e-9) / len(x) ** 2)

def levels(x):
    x = x[int(RATE * 0.5):]  # skip start-up
    rms = math.sqrt(sum(v * v for v in x) / len(x))
    return [goertzel(x, f) for f in TONES], rms

# ── HID++ ─────────────────────────────────────────────────────────────
def hid():
    for d in sorted(glob.glob("/sys/class/hidraw/hidraw*")):
        ue = open(d + "/device/uevent").read().upper()
        if "046D:00000A5B" in ue and b"\x06\x43\xff" in open(d + "/device/report_descriptor", "rb").read():
            return os.open("/dev/" + os.path.basename(d), os.O_RDWR)
    sys.exit("dongle introuvable")

fd = hid()

def tx(feat, fn, params=b""):
    pkt = bytes([0x11, 0xFF, feat, (fn << 4) | 0x0D]) + bytes(params)
    os.write(fd, pkt + bytes(20 - len(pkt)))
    end = time.time() + 1
    while time.time() < end:
        if not select.select([fd], [], [], 0.2)[0]:
            continue
        d = os.read(fd, 64)
        if d[2] == 0xFF and (d[3] == (fn << 4) | 0x0D or d[4] == (fn << 4) | 0x0D):
            return None
        if d[2] == feat and d[3] == (fn << 4) | 0x0D:
            return d[4:20]
    return None

EQ = tx(0, 0, b"\x83\x10")[0]
ST = tx(0, 0, b"\x83\x00")[0]

def setq(flag, g):
    return tx(EQ, 3, bytes([flag]) + bytes(v & 0xFF for v in g))

FLAT = [0] * 10
BASS = [12, 12, 12, 10, 0, -6, -12, -12, -12, -12]
TREB = [-12, -12, -12, -10, 0, 6, 12, 12, 12, 12]

if __name__ == "__main__":
    orig = tx(EQ, 2, b"\x00")[:10]
    side = tx(ST, 0)[0]
    tx(ST, 1, b"\x00")  # no sidetone during measurement
    print("Hz      " + "".join(f"{f:>7}" for f in TONES) + "    RMS")
    runs = [("plat 0x02", 2, FLAT), ("graves 0x02", 2, BASS), ("aigus 0x02", 2, TREB)]
    for flag in [x for x in sys.argv[2:]] or []:
        f = int(flag, 0)
        runs += [(f"graves 0x{f:02x}", f, BASS), (f"aigus 0x{f:02x}", f, TREB)]
    ref = None
    for name, flag, g in runs:
        r = setq(flag, g)
        time.sleep(0.3)
        lv, rms = levels(play_and_record())
        ref = ref or lv
        print(f"{name:12}" + "".join(f"{v:7.1f}" for v in lv) + f"  {rms:6.0f}   ack={'ok' if r is not None else 'ERR'}")
    tx(EQ, 3, b"\x02" + bytes(orig))
    tx(ST, 1, bytes([side]))

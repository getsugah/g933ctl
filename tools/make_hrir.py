#!/usr/bin/env python3
"""Build data/hrir-kemar-7.1.wav from the MIT KEMAR "compact" HRTF set.

    curl -LO https://sound.media.mit.edu/resources/KEMAR/compact.tar.Z
    gzip -dc compact.tar.Z | tar x
    python3 tools/make_hrir.py compact data/hrir-kemar-7.1.wav

KEMAR data: Bill Gardner and Keith Martin, MIT Media Lab (1994), "HRTF Measurements of a
KEMAR Dummy-Head Microphone". Provided free with no restrictions on use, provided the
authors are cited.

The raw responses carry the dummy head's own colouration (ear canal, pinna resonances),
which sounds muffled on headphones. They are diffuse-field equalized here: divided by the
average spectrum over every measured direction (smoothed, boost-limited, minimum phase),
so only the direction-dependent part is left.

Output: 44.1 kHz float WAV, 16 channels = 8 speakers x 2 ears, in the order
FL FR FC LFE RL RR SL SR, each as (left ear, right ear). PipeWire's convolver resamples it.
Compact files: 128 big-endian int16 stereo frames, channel 0 = left ear, azimuth clockwise
(90 = right). Sources on the left use the mirrored file with ears swapped.
"""
import glob, struct, sys
import numpy as np

SPEAKERS = [("FL", -30), ("FR", 30), ("FC", 0), ("LFE", None), ("RL", -150), ("RR", 150), ("SL", -90), ("SR", 90)]
RATE = 44100
NFFT = 1024
OUT_LEN = 384


def read(path):
    return np.fromfile(path, ">i2").astype(np.float64).reshape(-1, 2)


def load(root, az):
    d = read(f"{root}/elev0/H0e{abs(az):03d}a.dat")
    left, right = d[:, 0], d[:, 1]
    return (right, left) if az < 0 else (left, right)


def smooth(mag, freqs, frac=3):
    """Fractional-octave smoothing of a magnitude spectrum (power average)."""
    out = np.empty_like(mag)
    p = mag ** 2
    for i, f in enumerate(freqs):
        if f <= 0:
            out[i] = mag[i]
            continue
        lo, hi = f * 2 ** (-1 / (2 * frac)), f * 2 ** (1 / (2 * frac))
        sel = (freqs >= lo) & (freqs <= hi)
        out[i] = np.sqrt(p[sel].mean())
    return out


def min_phase(mag):
    """Minimum-phase impulse response with the given magnitude (real cepstrum method)."""
    n = (len(mag) - 1) * 2
    logm = np.log(np.maximum(mag, 1e-8))
    cep = np.fft.irfft(logm, n)
    w = np.zeros(n)
    w[0] = 1
    w[1:n // 2] = 2
    w[n // 2] = 1
    return np.fft.irfft(np.exp(np.fft.rfft(cep * w, n)), n)


def diffuse_field_inverse(root):
    freqs = np.fft.rfftfreq(NFFT, 1 / RATE)
    acc = np.zeros(len(freqs))
    count = 0
    for f in glob.glob(f"{root}/elev*/*.dat"):
        d = read(f)
        for ch in (0, 1):
            acc += np.abs(np.fft.rfft(d[:, ch], NFFT)) ** 2
            count += 1
    df = smooth(np.sqrt(acc / count), freqs)
    # below 150 Hz the measurement speaker had little output: keep the correction flat there
    df[freqs < 150] = df[np.argmin(np.abs(freqs - 150))]
    inv = 1 / df
    inv /= np.median(inv[(freqs > 300) & (freqs < 3000)])
    inv = np.minimum(inv, 10 ** (15 / 20))  # at most +15 dB of boost
    return min_phase(inv), count


def main(root, out):
    inv, count = diffuse_field_inverse(root)

    def eq(h):
        return np.convolve(h, inv)[:OUT_LEN]

    ref = eq(load(root, 0)[0])
    freqs = np.fft.rfftfreq(NFFT, 1 / RATE)
    band = (freqs > 200) & (freqs < 4000)
    scale = 1 / np.sqrt((np.abs(np.fft.rfft(ref, NFFT))[band] ** 2).mean())  # front centre ~0 dB
    chans = []
    for name, az in SPEAKERS:
        if az is None:  # LFE: no direction, same impulse in both ears
            h = np.zeros(OUT_LEN)
            h[np.argmax(np.abs(ref))] = 0.7
            chans += [h, h]
        else:
            l, r = load(root, az)
            chans += [eq(l) * scale, eq(r) * scale]
    data = np.stack(chans, axis=1).astype("<f4")
    nch = data.shape[1]
    # WAVE_FORMAT_EXTENSIBLE, IEEE float
    fmt = struct.pack("<HHIIHHHHI16s", 0xFFFE, nch, RATE, RATE * nch * 4, nch * 4, 32, 22, 32, 0,
                      bytes.fromhex("0300000000001000800000aa00389b71"))
    body = data.tobytes()
    riff = b"WAVE" + b"fmt " + struct.pack("<I", len(fmt)) + fmt + b"data" + struct.pack("<I", len(body)) + body
    with open(out, "wb") as f:
        f.write(b"RIFF" + struct.pack("<I", len(riff)) + riff)
    spec = 20 * np.log10(np.abs(np.fft.rfft(data[:, 4], NFFT)) + 1e-9)  # FC, left ear
    pts = [100, 500, 1000, 2000, 4000, 8000, 12000, 16000]
    resp = " ".join(f"{p}:{spec[np.argmin(np.abs(freqs - p))]:+.0f}" for p in pts)
    print(f"{out}: {nch} canaux, {OUT_LEN} échantillons, champ diffus sur {count} réponses")
    print(f"centre, oreille gauche (dB) : {resp}")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])

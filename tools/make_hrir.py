#!/usr/bin/env python3
"""Build data/hrir-kemar-7.1.wav from the MIT KEMAR "compact" HRTF set.

    curl -LO https://sound.media.mit.edu/resources/KEMAR/compact.tar.Z
    gzip -dc compact.tar.Z | tar x
    python3 tools/make_hrir.py compact data/hrir-kemar-7.1.wav

KEMAR data: Bill Gardner and Keith Martin, MIT Media Lab (1994), "HRTF Measurements of a
KEMAR Dummy-Head Microphone". Provided free with no restrictions on use, provided the
authors are cited.

Output: 44.1 kHz float WAV, 16 channels = 8 speakers x 2 ears, in the order
FL FR FC LFE RL RR SL SR, each as (left ear, right ear). PipeWire's convolver resamples it.
Compact files: 128 big-endian int16 stereo frames, channel 0 = left ear, azimuth clockwise
(90 = right). Sources on the left use the mirrored file with ears swapped.
"""
import struct, sys
import numpy as np

SPEAKERS = [("FL", -30), ("FR", 30), ("FC", 0), ("LFE", None), ("RL", -150), ("RR", 150), ("SL", -90), ("SR", 90)]
RATE = 44100


def load(root, az):
    d = np.fromfile(f"{root}/elev0/H0e{abs(az):03d}a.dat", ">i2").astype(np.float64).reshape(-1, 2)
    left, right = d[:, 0], d[:, 1]
    return (right, left) if az < 0 else (left, right)


def main(root, out):
    ref = load(root, 0)[0]
    scale = 1.0 / np.sqrt((ref ** 2).sum())  # front centre: unit energy per ear
    n = len(ref)
    chans = []
    for name, az in SPEAKERS:
        if az is None:  # LFE: no direction, same low-passed impulse in both ears
            h = np.zeros(n)
            h[np.argmax(np.abs(ref))] = 1.0
            chans += [h * 0.7, h * 0.7]
        else:
            l, r = load(root, az)
            chans += [l * scale, r * scale]
    data = np.stack(chans, axis=1).astype("<f4")
    nch = data.shape[1]
    # WAVE_FORMAT_EXTENSIBLE, IEEE float
    fmt = struct.pack("<HHIIHHHHI16s", 0xFFFE, nch, RATE, RATE * nch * 4, nch * 4, 32, 22, 32, 0,
                      bytes.fromhex("0300000000001000800000aa00389b71"))
    body = data.tobytes()
    riff = b"WAVE" + b"fmt " + struct.pack("<I", len(fmt)) + fmt + b"data" + struct.pack("<I", len(body)) + body
    with open(out, "wb") as f:
        f.write(b"RIFF" + struct.pack("<I", len(riff)) + riff)
    peak = np.abs(np.fft.rfft(data, axis=0)).max()
    print(f"{out}: {nch} canaux, {n} échantillons, gain max {20 * np.log10(peak):.1f} dB")


if __name__ == "__main__":
    main(sys.argv[1], sys.argv[2])

#!/usr/bin/env python3
"""Acoustic non-regression test of the running surround filter.

Plays one impulse per input channel into « G933 Surround 7.1 », records the filter output
(monitor of the sink it plays into) and compares, per channel and ear, the 1/3-octave band
levels, the energy and the interaural time difference with a reference file.

    python3 tools/dsp_regress.py save  tests/golden/acoustic-music.json
    python3 tools/dsp_regress.py check tests/golden/acoustic-music.json

The surround must be on, in the mode to test, with nothing else playing. The output sink is
the filter's target (read from ~/.config/pipewire/filter-chain.conf.d/g933ctl-surround.conf).
Needs numpy, pw-play and pw-record.
"""
import json, os, re, struct, subprocess, sys, tempfile, time
import numpy as np

RATE = 48000
CH = ["FL", "FR", "FC", "LFE", "RL", "RR", "SL", "SR"]
SPACING = 0.25  # s between impulses
WIN = 2048      # samples analysed per impulse
BANDS = [100 * 2 ** (k / 3) for k in range(0, 21)]  # 100 Hz .. 10 kHz
TOL_DB = 0.5
TOL_ITD = 1     # samples
SILENT = -80.0


def target_sink():
    conf = os.path.expanduser("~/.config/pipewire/filter-chain.conf.d/g933ctl-surround.conf")
    m = re.search(r'target.object = "([^"]+)"', open(conf).read())
    if not m:
        sys.exit("pas de target.object dans " + conf)
    return m.group(1)


def wav(path, data):
    pcm = data.astype("<f4").tobytes()
    ch = data.shape[1]
    hdr = struct.pack("<4sI4s4sIHHIIHH4sI", b"RIFF", 36 + len(pcm), b"WAVE", b"fmt ", 16, 3, ch, RATE,
                      RATE * ch * 4, ch * 4, 32, b"data", len(pcm))
    open(path, "wb").write(hdr + pcm)


def measure():
    sink = target_sink()
    n = int(RATE * (SPACING * (len(CH) + 1) + 0.5))
    x = np.zeros((n, 8))
    for k in range(len(CH)):
        x[int(RATE * (0.2 + SPACING * k)), k] = 0.5
    with tempfile.TemporaryDirectory() as d:
        wav(f"{d}/in.wav", x)
        rec = subprocess.Popen(["pw-record", "--target", sink, "-P", "{ stream.capture.sink = true }",
                                "--rate", str(RATE), "--channels", "2", "--format", "f32", f"{d}/out.wav"],
                               stdout=subprocess.DEVNULL, stderr=subprocess.DEVNULL)
        time.sleep(0.5)
        subprocess.run(["pw-play", "--target", "g933ctl_surround", "--channels", "8", f"{d}/in.wav"],
                       check=True, stderr=subprocess.DEVNULL)
        time.sleep(0.3)
        rec.terminate()
        rec.wait()
        raw = open(f"{d}/out.wav", "rb").read()
    raw = raw[raw.index(b"data") + 8:]
    y = np.frombuffer(raw[:len(raw) // 8 * 8], "<f4").reshape(-1, 2).astype(float)
    # align on the first impulse that comes out (FL), then cut fixed windows
    env = np.abs(y).max(axis=1)
    if env.max() < 1e-4:
        sys.exit("rien en sortie du filtre : le surround est-il actif ?")
    t0 = int(np.argmax(env > 1e-4)) - 64
    f = np.fft.rfftfreq(WIN, 1 / RATE)
    out = {}
    for k, c in enumerate(CH):
        s = t0 + int(RATE * SPACING * k)
        seg = y[s:s + WIN]
        if len(seg) < WIN:
            sys.exit("enregistrement trop court")
        res = {}
        for e, ear in enumerate("GD"):
            h = seg[:, e]
            X = np.abs(np.fft.rfft(h)) ** 2
            bands = [10 * np.log10(X[(f >= b * 2 ** (-1 / 6)) & (f < b * 2 ** (1 / 6))].sum() + 1e-20) for b in BANDS]
            res[ear] = {"bands": [round(v, 2) for v in bands],
                        "energy_db": round(10 * np.log10((h ** 2).sum() + 1e-20), 2),
                        "peak": int(np.argmax(np.abs(h)))}
        res["itd"] = res["G"]["peak"] - res["D"]["peak"]
        out[c] = res
    return out


def compare(ref, cur):
    worst, fails = 0.0, []
    for c in CH:
        audible = False
        for ear in "GD":
            r, k = ref[c][ear], cur[c][ear]
            if r["energy_db"] < SILENT and k["energy_db"] < SILENT:
                continue  # silent path in both
            audible = True
            pairs = [(a, b) for a, b in zip(r["bands"], k["bands"]) if a > SILENT or b > SILENT]
            d = max([abs(a - b) for a, b in pairs] + [abs(r["energy_db"] - k["energy_db"])])
            worst = max(worst, d)
            if d > TOL_DB:
                fails.append(f"{c}→{ear} : écart {d:.2f} dB")
        if audible and min(ref[c]["G"]["energy_db"], ref[c]["D"]["energy_db"]) > SILENT \
                and abs(ref[c]["itd"] - cur[c]["itd"]) > TOL_ITD:
            fails.append(f"{c} : écart interaural {ref[c]['itd']} → {cur[c]['itd']} échantillons")
    return worst, fails


if __name__ == "__main__":
    if len(sys.argv) != 3 or sys.argv[1] not in ("save", "check"):
        sys.exit(__doc__)
    cur = measure()
    if sys.argv[1] == "save":
        json.dump(cur, open(sys.argv[2], "w"), indent=1)
        print(f"référence enregistrée : {sys.argv[2]}")
        for c in CH:
            print(f"  {c:4} G {cur[c]['G']['energy_db']:8.2f} dB  D {cur[c]['D']['energy_db']:8.2f} dB  ITD {cur[c]['itd']:+d}")
    else:
        worst, fails = compare(json.load(open(sys.argv[2])), cur)
        print(f"écart maximal : {worst:.3f} dB")
        if fails:
            print("ÉCHEC :\n  " + "\n  ".join(fails))
            sys.exit(1)
        print("OK : rendu identique à la référence")

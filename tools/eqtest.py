#!/usr/bin/env python3
"""Test interactif de l'égaliseur du G933 (feature HID++ 0x8310).

Mettez de la musique avec des graves et des aigus dans le casque, puis lancez :
    python3 eqtest.py
Le script fait alterner « graves à fond » / « aigus à fond » pour chaque variante
de commande et vous demande si vous avez entendu la bascule. L'égaliseur est remis
sur le préréglage « Musique » à la fin.
"""
import glob, os, select, sys, time

def find():
    for d in sorted(glob.glob("/sys/class/hidraw/hidraw*")):
        try:
            ue = open(d + "/device/uevent").read()
            desc = open(d + "/device/report_descriptor", "rb").read()
        except OSError:
            continue
        if ("046D:00000A5B" in ue.upper() or "046D:00000A87" in ue.upper()) and b"\x06\x43\xff" in desc:
            return "/dev/" + os.path.basename(d)
    sys.exit("dongle G933 introuvable")

path = find()
fd = os.open(path, os.O_RDWR)

def tx(feat, fn, params=b""):
    pkt = bytes([0x11, 0xFF, feat, (fn << 4) | 0x0C]) + bytes(params)
    os.write(fd, pkt + bytes(20 - len(pkt)))
    end = time.time() + 1.0
    while time.time() < end:
        r, _, _ = select.select([fd], [], [], 0.2)
        if not r:
            continue
        d = os.read(fd, 64)
        if d[2] == 0xFF and (d[3] == (fn << 4) | 0x0C or (d[3] == feat and d[4] == (fn << 4) | 0x0C)):
            return "ERR", d[3:7].hex()
        if d[2] == feat and d[3] == (fn << 4) | 0x0C:
            return "OK", d[4:20].hex()
    return "TIMEOUT", ""

st, r = tx(0, 0, b"\x83\x10")
if st != "OK":
    sys.exit(f"le casque ne répond pas ({st} {r}) : est-il allumé ?")
EQ = int(r[:2], 16)
print(f"dongle {path}, égaliseur = fonction n°{EQ}")
print("info      :", tx(EQ, 0))
print("gains     :", tx(EQ, 2, b"\x00"))
for fn in range(4, 8):
    print(f"fonction {fn}:", tx(EQ, fn, b"\x00"))

def s8(v):
    return bytes([x & 0xFF for x in v])

BASS = [12, 12, 12, 10, 0, -6, -12, -12, -12, -12]
TREBLE = [-12, -12, -12, -10, 0, 6, 12, 12, 12, 12]
MUSIC = [4, 3, 2, 1, 1, 2, 1, 0, 0, 0]

VARIANTS = [
    ("drapeau 0x02 (version actuelle)", lambda g: tx(EQ, 3, b"\x02" + s8(g))),
    ("drapeau 0x00", lambda g: tx(EQ, 3, b"\x00" + s8(g))),
    ("drapeau 0x01", lambda g: tx(EQ, 3, b"\x01" + s8(g))),
    ("drapeau 0x03", lambda g: tx(EQ, 3, b"\x03" + s8(g))),
]

results = []
input("\nLancez de la musique dans le casque, puis appuyez sur Entrée…")
for name, send in VARIANTS:
    print(f"\n=== {name} : bascule graves/aigus toutes les 2 s pendant 10 s")
    for i in range(5):
        g = BASS if i % 2 == 0 else TREBLE
        st, r = send(g)
        back = tx(EQ, 2, b"\x00")[1][:20]
        label = "GRAVES" if g is BASS else "AIGUS "
        print(f"  {label} → {st} {r}   relu : {back}")
        time.sleep(2)
    a = input("Avez-vous entendu le son changer ? (o/n) ").strip().lower()
    results.append((name, a.startswith("o")))

tx(EQ, 3, b"\x02" + s8(MUSIC))
print("\nRésumé (copiez-le à Claude) :")
for name, ok in results:
    print(f"  {name:35} {'ENTENDU' if ok else 'rien'}")

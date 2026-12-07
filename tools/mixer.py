#!/usr/bin/env python3
"""Show (and with --max, unmute + max) the ALSA simple mixer controls of a card.
    python3 mixer.py CARD [--max]"""
import ctypes as C, sys
A = C.CDLL("libasound.so.2")
A.snd_mixer_selem_get_name.restype = C.c_char_p
A.snd_mixer_first_elem.restype = C.c_void_p
A.snd_mixer_elem_next.restype = C.c_void_p
m = C.c_void_p()
assert A.snd_mixer_open(C.byref(m), 0) == 0
assert A.snd_mixer_attach(m, f"hw:{sys.argv[1]}".encode()) == 0
assert A.snd_mixer_selem_register(m, None, None) == 0
assert A.snd_mixer_load(m) == 0
e = A.snd_mixer_first_elem(m)
while e:
    e = C.c_void_p(e)
    name = A.snd_mixer_selem_get_name(e).decode()
    lo, hi, v, sw = C.c_long(), C.c_long(), C.c_long(), C.c_int()
    if A.snd_mixer_selem_has_playback_volume(e):
        A.snd_mixer_selem_get_playback_volume_range(e, C.byref(lo), C.byref(hi))
        if "--max" in sys.argv:
            A.snd_mixer_selem_set_playback_volume_all(e, hi)
            A.snd_mixer_selem_set_playback_switch_all(e, 1)
        A.snd_mixer_selem_get_playback_volume(e, 0, C.byref(v))
        A.snd_mixer_selem_get_playback_switch(e, 0, C.byref(sw))
        print(f"{name} playback vol {v.value} [{lo.value}..{hi.value}] switch {sw.value}")
    if A.snd_mixer_selem_has_capture_volume(e):
        A.snd_mixer_selem_get_capture_volume_range(e, C.byref(lo), C.byref(hi))
        if "--max" in sys.argv:
            A.snd_mixer_selem_set_capture_volume_all(e, hi)
            A.snd_mixer_selem_set_capture_switch_all(e, 1)
        A.snd_mixer_selem_get_capture_volume(e, 0, C.byref(v))
        A.snd_mixer_selem_get_capture_switch(e, 0, C.byref(sw))
        print(f"{name} capture vol {v.value} [{lo.value}..{hi.value}] switch {sw.value}")
    e = A.snd_mixer_elem_next(e)

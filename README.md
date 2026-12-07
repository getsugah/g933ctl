# g933ctl

Une seule application pour le casque sans fil **Logitech G933** (dongle USB `046d:0a5b`),
et probablement le G935 (`046d:0a87`, non testé) : interface GTK4 / libadwaita + commande en ligne.

![Interface](docs/interface.png)

| Fonction | Ce que fait g933ctl |
|---|---|
| Batterie | pourcentage, tension, état de charge, notification de batterie faible |
| Retour micro (sidetone) | 0 – 100 % |
| Égaliseur matériel | 10 bandes (32 Hz – 16 kHz), ±12 dB, préréglages Plat / Basses+ / FPS / Musique / Films / Voix |
| Éclairage | logo G et bandes latérales séparément : éteint, fixe, respiration, arc-en-ciel ; couleur, durée du cycle, luminosité |
| Touches G1-G3 | lancer une commande au choix (ex. `playerctl play-pause`) — *à confirmer sur le matériel* |
| Arrière-plan | réglages réappliqués à chaque allumage du casque, démarrage à l'ouverture de session |

Les réglages sont enregistrés dans `~/.config/g933ctl/config.json`.

## Installation (Fedora)

```sh
sudo dnf install ./g933ctl-0.1.1-1.x86_64.rpm
```

Le paquet installe une règle udev (`uaccess`) qui donne l'accès au dongle à l'utilisateur
connecté : pas besoin de `sudo`. Si l'application dit « accès refusé », débranchez puis
rebranchez le dongle.

## Commande en ligne

```
g933ctl                       ouvre l'application
g933ctl status                état complet
g933ctl battery               batterie seule (barre d'état)
g933ctl sidetone 30
g933ctl eq FPS                ou : g933ctl eq 4 3 2 1 1 2 1 0 0 0
g933ctl light logo static '#ff6a2b'
g933ctl light strips breathe '#19d6d0' 4000 100
g933ctl light all cycle 10000
g933ctl light all off
g933ctl gkeys                 affiche les appuis sur G1-G3
```

## Compilation

```sh
cargo build --release                 # dépend de gtk4-devel et libadwaita-devel
packaging/build-fedora.sh 44          # binaire compilé dans un conteneur Fedora + .rpm
```

## Protocole (HID++ 2.0, report 0x11, index d'appareil 0xFF)

Relevé sur un G933 (firmware « U  » 98.01.0024). Les index de fonction sont résolus
à l'exécution via la feature Root.

| Feature | Index G933 | Utilisation |
|---|---|---|
| 0x1F20 ADC | 8 | fn0 → tension mV (BE), drapeaux (bit1 = en charge) ; envoyée aussi spontanément toutes les ~9 s |
| 0x8300 Sidetone | 7 | fn0 lire, fn1 `[niveau 0-100]` |
| 0x8310 Égaliseur | 6 | fn0 info (10 bandes, ±12), fn1 fréquences, fn2 gains **enregistrés**, fn3 `[mode, 10 gains signés]` — mode 0x00 = appliquer, 0x01 = appliquer + enregistrer, 0x02 = enregistrer seulement (inaudible) |
| 0x8070 LED | 4 | 2 zones (2 = logo, 1 = bandes) ; fn1/fn2 description, fn3 `[zone, effet, 10 paramètres, 0]`, fn14 lecture |
| 0x8010 Touches G | 5 | fn0 nombre (3), fn2 `[1]` détourner vers le logiciel |

Casque éteint : le dongle répond encore (nom, firmware) mais les features du casque
renvoient l'erreur HID++ 0x05.

Pourcentage de batterie : courbe Li-ion de HeadsetControl pour les G633/G933 ; il est
surestimé pendant la charge.

Licence : GPL-3.0-or-later.

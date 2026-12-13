# g933ctl

Une seule application pour le casque sans fil **Logitech G933** (dongle USB `046d:0a5b`),
et probablement le G935 (`046d:0a87`, non testé) : interface GTK4 / libadwaita + commande en ligne.

![Interface](docs/interface.png)

| Fonction | Ce que fait g933ctl |
|---|---|
| Batterie | pourcentage, tension, état de charge, notification de batterie faible |
| Retour micro (sidetone) | 0 – 100 % |
| Égaliseur matériel | 10 bandes (32 Hz – 16 kHz), ±12 dB, préréglages Plat / Basses+ / FPS / Musique / Films / Voix **et vos propres préréglages** ; enregistré dans le casque |
| Surround virtuel 7.1 | sortie PipeWire « G933 Surround 7.1 » (HRIR MIT KEMAR), niveau par enceinte, mode Jeux / films ou Musique (avant en direct, arrière et côtés spatialisés) — l'équivalent du DTS Headphone:X de G HUB |
| Préamplification, compensation | gain de sortie du surround (−12 à +12 dB) ; compensation facultative de l'écart de volume entre les modes et la stéréo directe |
| Niveaux | vumètres des 8 entrées du surround et des 2 canaux envoyés au casque : RMS, crête, crête maintenue, saturations, silence numérique, marge disponible |
| Micro | volume, réduction de bruit et gain automatique (WebRTC, PipeWire) |
| Éclairage | logo G et bandes latérales séparément : éteint, fixe, respiration, arc-en-ciel ; couleur, durée du cycle, luminosité |
| Éclairage audio | façon LIGHTSYNC : les LED suivent le son joué (Pulsation, ou Spectre : graves rouges, voix vertes, aigus bleus), couleur et sensibilité réglables |
| Profils | réglages nommés (sidetone, EQ, éclairage, surround), bascule automatique quand un jeu tourne |
| Touches G1-G3 | actions prêtes (lecture/pause, pistes, volume, couper le micro, surround, profil suivant, EQ suivant, éclairage on/off) ou commande libre — *événements à confirmer sur le matériel* |
| Arrière-plan | réglages réappliqués à chaque allumage du casque, démarrage à l'ouverture de session ; icône dans la zone de notification (batterie, surround, profil, **Quitter**) ; redémarrage automatique après une mise à jour du paquet |

Non repris de G HUB : la mise à jour du firmware (format propriétaire, risque de rendre le
casque inutilisable) et le délai d'extinction automatique (absent du firmware du G933).

Les réglages sont enregistrés dans `~/.config/g933ctl/config.json`. Le surround et le filtre
micro sont des configurations PipeWire (`~/.config/pipewire/filter-chain.conf.d/g933ctl-*.conf`)
lancées par `filter-chain.service` : ils restent actifs même application fermée. Activer / désactiver ne fait que changer la sortie (ou l'entrée) par défaut : la lecture en cours suit sans coupure. `g933ctl surround remove` retire complètement le filtre.

L'interface s'adapte à la largeur de la fenêtre : une, deux ou trois colonnes.

## Installation

Paquets dans les [releases](../../releases) :

```sh
sudo dnf install ./g933ctl-0.4.7-1.x86_64.rpm      # Fedora 44+
sudo apt install ./g933ctl_0.4.7-1_amd64.deb       # Ubuntu 24.04+, Debian 13+, Mint 22…
```

Les paquets installent une règle udev (`uaccess`) qui donne l'accès au dongle à l'utilisateur
connecté : pas besoin de `sudo`. Si l'application dit « accès refusé », débranchez puis
rebranchez le dongle. Sous GNOME, l'icône de la zone de notification demande l'extension
AppIndicator.

Ils installent aussi une règle WirePlumber qui fait cadencer le son par la sortie du casque
plutôt que par son micro. Sans elle, quand le micro reste ouvert (réduction de bruit,
indicateur de niveau), la sortie se resynchronise régulièrement sur l'horloge du micro et le son
grésille. La règle s'applique à la prochaine session, ou tout de suite avec
`systemctl --user restart wireplumber`.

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
g933ctl surround on|off       surround virtuel 7.1
g933ctl surround levels 50 50 60 40 50 50 50 50     FL FR FC LFE RL RR SL SR (%)
g933ctl mic volume 80
g933ctl mic denoise on|off    réduction de bruit
g933ctl mic agc on|off        gain automatique
g933ctl surround mode jeux|musique
g933ctl surround preamp -3    préamplification (dB)
g933ctl surround compensation on|off
g933ctl surround status       mode, réglages et compensation calculée
```

## Données HRTF

Le surround utilise les mesures du mannequin KEMAR du MIT : Bill Gardner et Keith Martin,
*HRTF Measurements of a KEMAR Dummy-Head Microphone*, MIT Media Lab, 1994.
`data/hrir-kemar-7.1.wav` est produit par `tools/make_hrir.py` à partir du jeu « compact »
(enceintes à ±30°, 0°, ±90°, ±150°).

## Compilation

```sh
cargo build --release                 # dépend de gtk4-devel et libadwaita-devel
packaging/build-fedora.sh 44          # binaire compilé dans un conteneur Fedora + .rpm
packaging/build-deb.sh                # binaire compilé dans un conteneur Ubuntu 24.04 + .deb
```

## Tests de non-régression

Le rendu du mode Musique est figé (voir [DSP_MUSIC.md](DSP_MUSIC.md)).

```sh
cargo test --lib     # configs générées = tests/golden, gains, empreinte du fichier HRIR
# surround actif dans le mode testé, rien d'autre en lecture :
python3 tools/dsp_regress.py check tests/golden/acoustic-music.json
```

`dsp_regress.py` envoie une impulsion par canal dans le filtre et compare, par oreille,
les niveaux par tiers d'octave, l'énergie et l'écart interaural à la référence.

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

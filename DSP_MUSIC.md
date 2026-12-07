# Traitement audio du mode « 7.1 Musique »

Documentation de l'implémentation **telle qu'elle existe** dans g933ctl 0.3.0 (commit `b16c94f`),
sur Fedora 44 (PipeWire 1.6.12 pour les sources consultées ; 1.6.11 installé sur le poste testé).
Aucune recommandation, aucune modification.

**Depuis 0.4.0** : ce rendu est verrouillé par des tests (`cargo test --lib`, références dans
`tests/golden/`, et `tools/dsp_regress.py`). La préamplification et la compensation de volume
ajoutées en 0.4.0 agissent sur les mixeurs `outL`/`outR`. Elles sont à 0 dB et désactivées par
défaut, et la configuration générée reste alors identique octet pour octet à celle du §9.

Mesure faite sur le poste de l'utilisateur, pendant une lecture YouTube (Firefox, stéréo) : les
entrées FL et FR du filtre sont entre −14 et −17 dBFS RMS, et FC, LFE, RL, RR, SL et SR sont en
silence numérique (−240 dBFS). Cela confirme le §2.2.

Sources des valeurs :

- code Rust : `src/audio.rs`, `src/service.rs`, `src/config.rs` ;
- fichier de réponses impulsionnelles `data/hrir-kemar-7.1.wav`, mesuré directement ;
- générateur hors ligne de ce fichier : `tools/make_hrir.py` ;
- configuration PipeWire générée par `g933ctl debug-surround-conf` avec les réglages par défaut et `music = true` ;
- source de PipeWire 1.6.12 : `spa/plugins/audioconvert/audioconvert.c`, `channelmix-ops.c`,
  `spa/plugins/filter-graph/plugin_builtin.c` ;
- fichiers de configuration livrés par Fedora 44 (`/usr/share/pipewire/*.conf`).

---

## 1. Architecture de la chaîne

```
Application (stéréo, 5.1 ou 7.1)
   │
   │  [A] PipeWire audioconvert du flux de l'application
   │      conversion de son agencement de canaux vers 8 canaux FL FR FC LFE RL RR SL SR
   ▼
Nœud « G933 Surround 7.1 »  (g933ctl_surround, Audio/Sink, 8 canaux, flottant 32 bits)
   │
   │  [B] Graphe filter-chain de g933ctl (flottant 32 bits, fréquence du graphe)
   │
   │   FL ─ copyFL ─┬─ convFL_L ─(×0)─────────┐
   │                ├─ convFL_R ─(×0)─────────┼─────┐
   │                └──────────── dirL In1 (×0,700)  │
   │   FR ─ copyFR ─┬─ convFR_L ─(×0)         │     │
   │                ├─ convFR_R ─(×0)         │     │
   │                └──────────── dirR In1 (×0,700)  │
   │   FC ─ copyFC ─┬─ convFC_L ─(×0)         │     │
   │                ├─ convFC_R ─(×0)         │     │
   │                ├──────────── dirL In2 (×0,495)  │
   │                └──────────── dirR In2 (×0,495)  │
   │   LFE, RL, RR, SL, SR ─ copyXX ─┬─ convXX_L ─(×0,700)─ mixL
   │                                 └─ convXX_R ─(×0,700)─ mixR
   │
   │   outL = mixL + dirL      outR = mixR + dirR     (gains 1,0)
   ▼
Flux « g933ctl_surround.out » (2 canaux FL FR, stream.dont-remix = true)
   │
   ▼
Sortie ALSA du casque « …G933_Gaming_Wireless_Headset-00.analog-stereo » (USB, S16LE, 2 canaux)
   │
   │  [C] DSP du casque : égaliseur matériel 10 bandes (feature HID++ 0x8310)
   ▼
Haut-parleurs du G933
```

- **[A]** n'est pas du code g933ctl : c'est le convertisseur de PipeWire, appliqué au flux de chaque application
  (voir §2).
- **[B]** est le graphe généré par g933ctl. Il s'exécute dans le processus de `filter-chain.service`
  (service utilisateur), configuré par `~/.config/pipewire/filter-chain.conf.d/g933ctl-surround.conf`.
- **[C]** est dans le casque, indépendant du surround (voir §6).

En mode Musique, le graphe est **identique** à celui du mode Jeux / films. Seuls les gains des mixeurs changent.
Les 16 convolveurs sont toujours instanciés et exécutés.

---

## 2. Conversion stéréo → 7.1 (étape [A], PipeWire)

### 2.1 Réglages effectivement actifs sur Fedora 44

Dans les fichiers livrés par Fedora (`client.conf`, `pipewire-pulse.conf`, `pipewire.conf`…), toutes les
options `channelmix.*` sont **commentées**. Le bloc est le même dans chacun de ces fichiers :

```
#channelmix.upmix      = true
#channelmix.upmix-method = psd  # none, simple
#channelmix.lfe-cutoff = 150
#channelmix.fc-cutoff  = 12000
#channelmix.rear-delay = 12.0
#channelmix.stereo-widen = 0.0
#channelmix.hilbert-taps = 0
```

Les valeurs `fc-cutoff = 6000`, `lfe-cutoff = 120` et `stereo-widen = 0.1` n'apparaissent que dans
`*.conf.avail/20-upmix.conf`. Ce répertoire contient des exemples qui ne sont pas chargés tant qu'ils ne sont
pas liés dans un répertoire `*.conf.d`.

Ce sont donc les valeurs initialisées par le code qui s'appliquent (`audioconvert.c`, PipeWire 1.6.12) :

```c
this->mix.options = CHANNELMIX_OPTION_UPMIX | CHANNELMIX_OPTION_MIX_LFE;
this->mix.upmix = CHANNELMIX_UPMIX_NONE;
this->mix.lfe_cutoff = 0.0f;
this->mix.fc_cutoff = 0.0f;
this->mix.rear_delay = 0.0f;
this->mix.widen = 0.0f;
```

Dans `channelmix-ops.c`, la liste des canaux à fabriquer (« keep ») est vidée par ces valeurs :

```c
if (mix->upmix == CHANNELMIX_UPMIX_NONE)
        keep = 0;
if (mix->fc_cutoff > 0.0f) keep |= FRONT;  else keep &= ~FRONT;
if (mix->lfe_cutoff > 0.0f) keep |= _MASK(LFE); else keep &= ~_MASK(LFE);
```

Ensuite, `unassigned = dst_mask & ~src_mask & keep` vaut 0. **Aucun canal n'est donc fabriqué** à partir
de la stéréo : ni centre, ni LFE, ni latéraux, ni arrières.

### 2.2 Matrice appliquée à une source stéréo (configuration par défaut)

| Sortie ↓ / Entrée → | L | R |
|---|---|---|
| FL  | 1 | 0 |
| FR  | 0 | 1 |
| FC  | 0 | 0 |
| LFE | 0 | 0 |
| RL  | 0 | 0 |
| RR  | 0 | 0 |
| SL  | 0 | 0 |
| SR  | 0 | 0 |

Aucun filtre, aucun retard, aucun élargissement stéréo n'est appliqué à cette étape.

Une source déjà en 5.1 ou 7.1 voit ses canaux affectés par nom (FL→FL, FC→FC, etc.).

### 2.3 Vérifier la configuration d'une machine

Une configuration personnelle peut activer la conversion : un fichier dans `~/.config/pipewire/`, un fichier
dans `/etc/pipewire/`, ou un outil comme EasyEffects. Le tableau ci-dessus ne vaut que sans un tel réglage.
Pour vérifier :

```sh
grep -rn "channelmix" ~/.config/pipewire /etc/pipewire 2>/dev/null
pw-dump | grep -n '"channelmix\.'
```

Si une application produit elle-même un signal multicanal (son propre upmix interne), ses canaux arrivent
tels quels.

---

## 3. Traitement par canal dans le mode Musique (étape [B])

Valeurs par défaut (`Surround::default()` : tous les niveaux à `0.7`).

| Canal | Chemin | Gain vers oreille G | Gain vers oreille D | Filtrage |
|---|---|---|---|---|
| FL  | direct (`dirL` entrée 1) | 0,700 (−3,10 dB) | 0 | aucun |
| FR  | direct (`dirR` entrée 1) | 0 | 0,700 (−3,10 dB) | aucun |
| FC  | direct (`dirL`/`dirR` entrée 2) | 0,495 (−6,11 dB) | 0,495 (−6,11 dB) | aucun |
| LFE | convolution (`mixL`/`mixR` entrée 4) | 0,700 × 0,7 = 0,490 (−6,20 dB) | idem | impulsion unique (§4.4) |
| RL  | convolution (`mixL`/`mixR` entrée 5) | 0,700 × HRIR RL→G | 0,700 × HRIR RL→D | HRIR ±150° |
| RR  | convolution (entrée 6) | 0,700 × HRIR RR→G | 0,700 × HRIR RR→D | HRIR ±150° |
| SL  | convolution (entrée 7) | 0,700 × HRIR SL→G | 0,700 × HRIR SL→D | HRIR ±90° |
| SR  | convolution (entrée 8) | 0,700 × HRIR SR→G | 0,700 × HRIR SR→D | HRIR ±90° |

Formules (gains de `mixer_gains`, `src/audio.rs`) :

```
oreille G = 0,700·FL + 0,700·(1/√2)·FC
          + 0,700·[ LFE∗h_LFE + RL∗h_RL,G + RR∗h_RR,G + SL∗h_SL,G + SR∗h_SR,G ]
oreille D = 0,700·FR + 0,700·(1/√2)·FC
          + 0,700·[ LFE∗h_LFE + RL∗h_RL,D + RR∗h_RR,D + SL∗h_SL,D + SR∗h_SR,D ]
```

(`∗` : convolution ; `h` : réponse du fichier HRIR, canaux du §4.3.)

Les gains suivent les curseurs de niveau. Les entrées directes reprennent le niveau de leur enceinte : FL pour
`dirL`, FR pour `dirR`, et FC × 1/√2 pour le centre.

Cas d'une source stéréo avec la configuration PipeWire par défaut (§2.2). FC, LFE, RL, RR, SL et SR sont nuls :

```
oreille G = 0,700 · L        oreille D = 0,700 · R
```

C'est un gain pur de −3,10 dB, sans filtrage, sans retard et sans diaphonie entre les oreilles.

### Mixeur PipeWire `mixer` (référence)

`plugin_builtin.c`, `mixer_run` : la sortie est `Σ gain_i · In_i` sur 8 entrées au plus. **Une entrée dont le
gain vaut 0 est ignorée** (`if (in == NULL || gain == 0.0f) continue;`). Les sorties de `convFL_*`, `convFR_*`
et `convFC_*` ne sont donc pas additionnées en mode Musique, même si ces convolveurs tournent. `copy` recopie
l'entrée sans la modifier.

---

## 4. Filtres HRTF

### 4.1 Origine

Mesures **MIT KEMAR**, jeu « compact » : Bill Gardner et Keith Martin, MIT Media Lab, 1994. Chaque mesure
fait 128 échantillons à 44,1 kHz, en entiers 16 bits big-endian stéréo (canal 0 = oreille gauche). Seule
l'élévation 0° est utilisée.

| Enceinte | Azimut | Fichier source |
|---|---|---|
| FL / FR | −30° / +30° | `elev0/H0e030a.dat` (oreilles permutées pour la gauche) |
| FC | 0° | `elev0/H0e000a.dat` |
| RL / RR | −150° / +150° | `elev0/H0e150a.dat` |
| SL / SR | −90° / +90° | `elev0/H0e090a.dat` |
| LFE | — | impulsion unique (§4.4) |

### 4.2 Correction fréquentielle (égalisation en champ diffus)

Le calcul est fait une seule fois, hors ligne, par `tools/make_hrir.py` :

1. moyenne de puissance `|H(f)|²` sur **736 réponses**, c'est-à-dire tous les fichiers `elev*/*.dat`, les
   deux oreilles, avec une FFT de 1024 points ;
2. lissage en puissance par **tiers d'octave** ;
3. en dessous de **150 Hz**, valeur maintenue égale à celle de 150 Hz ;
4. inverse `1/DF`, normalisé par sa **médiane entre 300 et 3 000 Hz** ;
5. gain plafonné à **+15 dB** ;
6. filtre inverse rendu **à phase minimale** (méthode du cepstre réel, FFT de 1024) ;
7. chaque réponse KEMAR est convoluée par ce filtre, puis tronquée à **384 échantillons** ;
8. un gain global ramène la réponse FC→oreille gauche à 0 dB en moyenne de puissance entre 200 et 4 000 Hz.

En mode Musique, cette correction ne concerne que les canaux convolués : LFE, RL, RR, SL, SR. FL, FR et FC
passent en direct et ne la reçoivent pas.

### 4.3 Fichier `hrir-kemar-7.1.wav`, mesuré

Format : WAVE_FORMAT_EXTENSIBLE, flottant 32 bits, **44 100 Hz**, **16 canaux × 384 échantillons**.
Installé dans `/usr/share/g933ctl/hrir-kemar-7.1.wav`.

Les canaux en gras sont ceux qui contribuent au son en mode Musique. Gains relevés sur la FFT de 4096 points
de chaque réponse.

| Canal | Réponse | Pic (échantillon / ms) | Amplitude du pic | Gain max | 100 Hz | 1 kHz | 4 kHz | 8 kHz | 12 kHz |
|---|---|---|---|---|---|---|---|---|---|
| 0 | FL→G | 16 / 0,36 | 0,591 | +6,4 dB | −0,6 | +1,2 | +6,2 | −8,6 | +3,7 |
| 1 | FL→D | 27 / 0,61 | 0,194 | −1,0 dB | −2,7 | −7,0 | −5,3 | −32,8 | −9,6 |
| 2 | FR→G | 27 / 0,61 | 0,194 | −1,0 dB | −2,7 | −7,0 | −5,3 | −32,8 | −9,6 |
| 3 | FR→D | 16 / 0,36 | 0,591 | +6,4 dB | −0,6 | +1,2 | +6,2 | −8,6 | +3,7 |
| 4 | FC→G | 18 / 0,41 | 0,395 | +6,3 dB | −1,6 | −1,9 | +1,9 | −16,8 | −1,3 |
| 5 | FC→D | 18 / 0,41 | 0,395 | +6,3 dB | −1,6 | −1,9 | +1,9 | −16,8 | −1,3 |
| **6** | **LFE→G** | 18 / 0,41 | 0,700 | −3,1 dB | −3,1 | −3,1 | −3,1 | −3,1 | −3,1 |
| **7** | **LFE→D** | 18 / 0,41 | 0,700 | −3,1 dB | −3,1 | −3,1 | −3,1 | −3,1 | −3,1 |
| **8** | **RL→G** | 16 / 0,36 | 0,414 | +5,5 dB | −0,9 | +2,2 | −1,4 | −11,3 | +1,4 |
| **9** | **RL→D** | 28 / 0,63 | 0,231 | −1,5 dB | −3,2 | −6,0 | −7,0 | −14,5 | −6,9 |
| **10** | **RR→G** | 28 / 0,63 | 0,231 | −1,5 dB | −3,2 | −6,0 | −7,0 | −14,5 | −6,9 |
| **11** | **RR→D** | 16 / 0,36 | 0,414 | +5,5 dB | −0,9 | +2,2 | −1,4 | −11,3 | +1,4 |
| **12** | **SL→G** | 5 / 0,11 | 1,013 | +11,7 dB | +0,6 | +3,2 | −2,1 | +5,0 | +8,4 |
| **13** | **SL→D** | 42 / 0,95 | 0,162 | −1,1 dB | −4,1 | −3,2 | −9,0 | −15,1 | −20,8 |
| **14** | **SR→G** | 42 / 0,95 | 0,162 | −1,1 dB | −4,1 | −3,2 | −9,0 | −15,1 | −20,8 |
| **15** | **SR→D** | 5 / 0,11 | 1,013 | +11,7 dB | +0,6 | +3,2 | −2,1 | +5,0 | +8,4 |

Différences interaurales des canaux spatialisés, en temps d'arrivée du pic :

- RL/RR : 12 échantillons, soit 0,27 ms ;
- SL/SR : 37 échantillons, soit 0,84 ms.

### 4.4 Canal LFE

Ce n'est pas une mesure. Il s'agit d'une impulsion unique d'amplitude **0,7**, placée à l'échantillon **18**
(position du pic de la réponse FC→G corrigée), identique pour les deux oreilles. Résultat : un gain plat de
−3,1 dB et un retard de 18 échantillons (0,41 ms). g933ctl n'applique **aucun filtre passe-bas** au LFE.

### 4.5 Convolveur PipeWire (`builtin convolver`)

Source : `plugin_builtin.c` et `convolver.c` (algorithme adapté de FFTConvolver, HiFi-LoFi).

- Le fichier est lu avec libsndfile, canal par canal selon le paramètre `channel`.
- Si la fréquence du fichier (44 100 Hz) diffère de celle du graphe, la réponse est **rééchantillonnée** à
  l'instanciation (`resample_buffer`, qualité `RESAMPLE_DEFAULT_QUALITY` : g933ctl ne passe pas
  `resample_quality`). À 48 kHz, 384 échantillons deviennent environ 418.
- g933ctl ne passe ni `blocksize` ni `tailsize`, donc :
  - `blocksize = clamp(n_samples, 64, 256)`, soit 256 ;
  - `tailsize = clamp(4096, blocksize, 32768)`, soit 4096.
- Ni `gain`, ni `delay`, ni `offset`, ni `latency` ne sont passés. La latence déclarée pour un fichier WAV
  est 0 (`info->latency = 0.0f`).

---

## 5. Gains, délais, filtres, phase

| Élément | Valeur dans le mode Musique |
|---|---|
| Gains par enceinte | 0,700 chacun (−3,10 dB) par défaut, réglables de 0 à 150 % |
| Centre en direct | gain FC × 1/√2, soit 0,495 (−6,11 dB) dans chaque oreille |
| Sommation finale `outL` / `outR` | gains 1,0 et 1,0 |
| Délais ajoutés par g933ctl | aucun nœud `delay`. Chemin direct (FL, FR, FC) : 0 échantillon. Canaux convolués : délai propre aux réponses (§4.3), de 0,11 à 0,95 ms selon le canal et l'oreille |
| Filtres | aucun sur FL, FR, FC. Réponses HRIR corrigées sur RL, RR, SL, SR. Impulsion plate sur LFE |
| Inversions de phase | aucune dans le graphe de g933ctl (tous les gains sont positifs) |
| Correction fréquentielle | uniquement celle incluse dans les réponses HRIR (§4.2) |
| Retard arrière de PipeWire (`rear-delay`) | 0 (valeur du code, §2.1) |

---

## 6. Égalisation

Le mode surround Musique **n'applique aucun égaliseur** dans le graphe PipeWire.

L'égaliseur matériel du casque est indépendant : DSP du G933, feature HID++ `0x8310`, 10 bandes de 32 Hz à
16 kHz, ±12 dB. Il s'applique après le graphe, que le surround soit actif ou non, quel que soit son mode. Il
est écrit avec `fn3 [0x01, 10 gains signés]` (appliquer et enregistrer).

Le préréglage matériel qui porte aussi le nom « Musique » (`src/config.rs`) n'a aucun lien avec le mode
surround Musique :

| Bande | 32 | 64 | 125 | 250 | 500 | 1k | 2k | 4k | 8k | 16k |
|---|---|---|---|---|---|---|---|---|---|---|
| Gain (dB) | +4 | +3 | +2 | +1 | +1 | +2 | +1 | 0 | 0 | 0 |

---

## 7. Marge dynamique et saturation

- Tout le graphe calcule en flottant 32 bits : pas d'écrêtage interne.
- Le graphe ne contient **aucun limiteur, compresseur ni normalisation**.
- Le signal quitte le graphe en flottant vers la sortie ALSA du casque (S16LE). Une valeur au-delà de ±1,0
  (0 dBFS) est saturée par la conversion de PipeWire vers le format du périphérique.
- Gains maximaux dans le mode Musique, valeurs par défaut :
  - chemin direct d'une oreille : 0,700 + 0,495 = 1,195 (+1,55 dB) si FL et FC sont pleins et en phase ;
  - canaux convolués : jusqu'à +11,7 dB − 3,1 dB = +8,6 dB pour SL→G et SR→D autour de leur résonance ;
  - la somme de plusieurs canaux pleins dans la même oreille peut donc dépasser 0 dBFS.
- Source stéréo, configuration PipeWire par défaut : gain −3,10 dB, donc au moins 3,1 dB de marge par rapport
  à la stéréo directe.
- Le volume du nœud « G933 Surround 7.1 » (WirePlumber) et celui de la sortie du casque s'appliquent en plus.

---

## 8. Différences entre le mode Jeux / films et le mode Musique

Même graphe, même fichier HRIR, mêmes 16 convolveurs. Seuls changent les gains de `mixL`, `mixR`, `dirL`
et `dirR` (`mixer_gains`) :

| Mixeur / entrée | Jeux / films | Musique |
|---|---|---|
| `mixL`/`mixR` entrée 1 (FL convolué) | 0,700 | 0 |
| `mixL`/`mixR` entrée 2 (FR convolué) | 0,700 | 0 |
| `mixL`/`mixR` entrée 3 (FC convolué) | 0,700 | 0 |
| `mixL`/`mixR` entrées 4 à 8 (LFE, RL, RR, SL, SR) | 0,700 | 0,700 |
| `dirL` entrée 1 (FL direct) | 0 | 0,700 |
| `dirR` entrée 1 (FR direct) | 0 | 0,700 |
| `dirL`/`dirR` entrée 2 (FC direct) | 0 | 0,495 |

Conséquences pour FL, FR et FC :

- **Jeux / films** : HRIR à ±30° et 0°, correction en champ diffus, diaphonie vers l'oreille opposée
  (FL→D : pic 0,194 contre 0,591, 0,25 ms plus tard), délais de 0,36 à 0,61 ms.
- **Musique** : chemin direct, aucun filtrage, aucune diaphonie, aucun délai. Mesuré (bruit rose, sortie du
  filtre enregistrée) : FL seul arrive à l'oreille gauche uniquement, avec ±0,2 dB de coloration, contre
  ±1,3 dB et 5 dB de séparation seulement en mode Jeux.

Le passage d'un mode à l'autre se fait **à chaud** : `set_surround_gains` envoie les nouveaux gains par
`pw-cli set-param <id> Props { params = [ "mixL:Gain 1" 0.000 … ] }`, sans redémarrer `filter-chain.service`.
La comparaison des configurations (`strip_gains`) ignore les lignes des mixeurs : seul un changement de
fichier HRIR provoque un redémarrage.

---

## 9. Configuration filter-chain générée (mode Musique, réglages par défaut)

Fichier `~/.config/pipewire/filter-chain.conf.d/g933ctl-surround.conf`, tel que produit pour le KEMAR
installé et la sortie USB du casque :

```
# Généré par g933ctl — surround virtuel 7.1 (HRIR MIT KEMAR). Ne pas modifier à la main.
context.modules = [
{ name = libpipewire-module-filter-chain
  flags = [ nofail ]
  args = {
    node.description = "G933 Surround 7.1"
    media.name = "G933 Surround 7.1"
    filter.graph = {
        nodes = [
            { type = builtin label = copy name = copyFL }
            { type = builtin label = convolver name = convFL_L config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 0 } }
            { type = builtin label = convolver name = convFL_R config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 1 } }
            { type = builtin label = copy name = copyFR }
            { type = builtin label = convolver name = convFR_L config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 2 } }
            { type = builtin label = convolver name = convFR_R config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 3 } }
            { type = builtin label = copy name = copyFC }
            { type = builtin label = convolver name = convFC_L config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 4 } }
            { type = builtin label = convolver name = convFC_R config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 5 } }
            { type = builtin label = copy name = copyLFE }
            { type = builtin label = convolver name = convLFE_L config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 6 } }
            { type = builtin label = convolver name = convLFE_R config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 7 } }
            { type = builtin label = copy name = copyRL }
            { type = builtin label = convolver name = convRL_L config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 8 } }
            { type = builtin label = convolver name = convRL_R config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 9 } }
            { type = builtin label = copy name = copyRR }
            { type = builtin label = convolver name = convRR_L config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 10 } }
            { type = builtin label = convolver name = convRR_R config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 11 } }
            { type = builtin label = copy name = copySL }
            { type = builtin label = convolver name = convSL_L config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 12 } }
            { type = builtin label = convolver name = convSL_R config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 13 } }
            { type = builtin label = copy name = copySR }
            { type = builtin label = convolver name = convSR_L config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 14 } }
            { type = builtin label = convolver name = convSR_R config = { filename = "/usr/share/g933ctl/hrir-kemar-7.1.wav" channel = 15 } }
            { type = builtin label = mixer name = mixL control = { "Gain 1" = 0.000 "Gain 2" = 0.000 "Gain 3" = 0.000 "Gain 4" = 0.700 "Gain 5" = 0.700 "Gain 6" = 0.700 "Gain 7" = 0.700 "Gain 8" = 0.700 } }
            { type = builtin label = mixer name = mixR control = { "Gain 1" = 0.000 "Gain 2" = 0.000 "Gain 3" = 0.000 "Gain 4" = 0.700 "Gain 5" = 0.700 "Gain 6" = 0.700 "Gain 7" = 0.700 "Gain 8" = 0.700 } }
            { type = builtin label = mixer name = dirL control = { "Gain 1" = 0.700 "Gain 2" = 0.495 } }
            { type = builtin label = mixer name = dirR control = { "Gain 1" = 0.700 "Gain 2" = 0.495 } }
            { type = builtin label = mixer name = outL control = { "Gain 1" = 1.0 "Gain 2" = 1.0 } }
            { type = builtin label = mixer name = outR control = { "Gain 1" = 1.0 "Gain 2" = 1.0 } }
        ]
        links = [
            { output = "copyFL:Out" input = "convFL_L:In" }
            { output = "convFL_L:Out" input = "mixL:In 1" }
            { output = "copyFL:Out" input = "convFL_R:In" }
            { output = "convFL_R:Out" input = "mixR:In 1" }
            { output = "copyFR:Out" input = "convFR_L:In" }
            { output = "convFR_L:Out" input = "mixL:In 2" }
            { output = "copyFR:Out" input = "convFR_R:In" }
            { output = "convFR_R:Out" input = "mixR:In 2" }
            { output = "copyFC:Out" input = "convFC_L:In" }
            { output = "convFC_L:Out" input = "mixL:In 3" }
            { output = "copyFC:Out" input = "convFC_R:In" }
            { output = "convFC_R:Out" input = "mixR:In 3" }
            { output = "copyLFE:Out" input = "convLFE_L:In" }
            { output = "convLFE_L:Out" input = "mixL:In 4" }
            { output = "copyLFE:Out" input = "convLFE_R:In" }
            { output = "convLFE_R:Out" input = "mixR:In 4" }
            { output = "copyRL:Out" input = "convRL_L:In" }
            { output = "convRL_L:Out" input = "mixL:In 5" }
            { output = "copyRL:Out" input = "convRL_R:In" }
            { output = "convRL_R:Out" input = "mixR:In 5" }
            { output = "copyRR:Out" input = "convRR_L:In" }
            { output = "convRR_L:Out" input = "mixL:In 6" }
            { output = "copyRR:Out" input = "convRR_R:In" }
            { output = "convRR_R:Out" input = "mixR:In 6" }
            { output = "copySL:Out" input = "convSL_L:In" }
            { output = "convSL_L:Out" input = "mixL:In 7" }
            { output = "copySL:Out" input = "convSL_R:In" }
            { output = "convSL_R:Out" input = "mixR:In 7" }
            { output = "copySR:Out" input = "convSR_L:In" }
            { output = "convSR_L:Out" input = "mixL:In 8" }
            { output = "copySR:Out" input = "convSR_R:In" }
            { output = "convSR_R:Out" input = "mixR:In 8" }
            { output = "copyFL:Out" input = "dirL:In 1" }
            { output = "copyFC:Out" input = "dirL:In 2" }
            { output = "mixL:Out" input = "outL:In 1" }
            { output = "dirL:Out" input = "outL:In 2" }
            { output = "copyFR:Out" input = "dirR:In 1" }
            { output = "copyFC:Out" input = "dirR:In 2" }
            { output = "mixR:Out" input = "outR:In 1" }
            { output = "dirR:Out" input = "outR:In 2" }
        ]
        inputs = [ "copyFL:In" "copyFR:In" "copyFC:In" "copyLFE:In" "copyRL:In" "copyRR:In" "copySL:In" "copySR:In" ]
        outputs = [ "outL:Out" "outR:Out" ]
    }
    capture.props = {
        node.name = "g933ctl_surround"
        media.class = Audio/Sink
        audio.channels = 8
        audio.position = [ FL FR FC LFE RL RR SL SR ]
        device.icon-name = "audio-headset"
    }
    playback.props = {
        node.name = "g933ctl_surround.out"
        node.passive = true
        audio.channels = 2
        audio.position = [ FL FR ]
        stream.dont-remix = true
            target.object = "alsa_output.usb-Logitech_Logitech_G933_Gaming_Wireless_Headset-00.analog-stereo"
    }
  }
}
]
```

---

## 10. Code Rust responsable

### 10.1 Réglages (`src/audio.rs`, l. 24-43)

```rust
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Surround {
    pub enabled: bool,
    /// Linear gain per speaker, in SPEAKERS order.
    pub gains: [f32; 8],
    /// User HRIR file (HeSuVi 14-channel WAV, e.g. a DTS Headphone:X capture), copied into
    /// the config directory. None = the bundled KEMAR set.
    pub hrir: Option<String>,
    /// Music mode: front L/R/centre go straight to the ears, only the rear / side / LFE
    /// channels are spatialized.
    pub music: bool,
}

impl Default for Surround {
    fn default() -> Self {
        // 0.7: stereo through the virtual front speakers is about as loud as plain stereo
        Self { enabled: false, gains: [0.7; 8], hrir: None, music: false }
    }
}
```

`SPEAKERS` fixe l'ordre `FL FR FC LFE RL RR SL SR`.

### 10.2 Canal du fichier HRIR (`src/audio.rs`, l. 62-71)

```rust
fn hrir_channel(channels: u16, speaker: usize, ear: usize) -> usize {
    if channels == 14 {
        // HeSuVi layout (see PipeWire's sink-virtual-surround-7.1-hesuvi.conf); LFE uses FC.
        const T: [[usize; 2]; 8] = [[0, 1], [8, 7], [6, 13], [6, 13], [4, 5], [12, 11], [2, 3], [10, 9]];
        T[speaker][ear]
    } else {
        2 * speaker + ear
    }
}
```

Avec le KEMAR inclus (16 canaux), c'est la branche `2 * speaker + ear` qui s'applique.

### 10.3 Gains des mixeurs : le mode Musique est ici (`src/audio.rs`, l. 236-251)

```rust
fn mixer_gains(s: &Surround) -> Vec<(String, usize, f32)> {
    let mut v = Vec::new();
    for ear in ["L", "R"] {
        for (i, g) in s.gains.iter().enumerate() {
            let front = i <= 2; // FL FR FC
            v.push((format!("mix{ear}"), i + 1, if s.music && front { 0.0 } else { *g }));
        }
        let side = if ear == "L" { s.gains[0] } else { s.gains[1] };
        v.push((format!("dir{ear}"), 1, if s.music { side } else { 0.0 }));
        v.push((format!("dir{ear}"), 2, if s.music { s.gains[2] * std::f32::consts::FRAC_1_SQRT_2 } else { 0.0 }));
    }
    v
}
```

### 10.4 Génération du graphe (`src/audio.rs`, l. 253-283, extrait)

```rust
for (i, (sp, _)) in SPEAKERS.iter().enumerate() {
    nodes += &format!("            {{ type = builtin label = copy name = copy{sp} }}\n");
    for (e, ear) in ["L", "R"].iter().enumerate() {
        nodes += &format!(
            "            {{ type = builtin label = convolver name = conv{sp}_{ear} config = {{ filename = \"{hrir}\" channel = {} }} }}\n",
            hrir_channel(channels, i, e)
        );
        links += &format!("            {{ output = \"copy{sp}:Out\" input = \"conv{sp}_{ear}:In\" }}\n");
        links += &format!("            {{ output = \"conv{sp}_{ear}:Out\" input = \"mix{ear}:In {}\" }}\n", i + 1);
    }
    inputs.push(format!("\"copy{sp}:In\""));
}
// direct path (music mode) and final per-ear sum
for (ear, front) in [("L", "FL"), ("R", "FR")] {
    links += &format!("            {{ output = \"copy{front}:Out\" input = \"dir{ear}:In 1\" }}\n");
    links += &format!("            {{ output = \"copyFC:Out\" input = \"dir{ear}:In 2\" }}\n");
    links += &format!("            {{ output = \"mix{ear}:Out\" input = \"out{ear}:In 1\" }}\n");
    links += &format!("            {{ output = \"dir{ear}:Out\" input = \"out{ear}:In 2\" }}\n");
}
let gains = mixer_gains(s);
for m in ["mixL", "mixR", "dirL", "dirR"] {
    let c: String = gains.iter().filter(|(n, _, _)| n == m).map(|(_, i, g)| format!(" \"Gain {i}\" = {g:.3}")).collect();
    nodes += &format!("            {{ type = builtin label = mixer name = {m} control = {{{c} }} }}\n");
}
for ear in ["L", "R"] {
    nodes += &format!("            {{ type = builtin label = mixer name = out{ear} control = {{ \"Gain 1\" = 1.0 \"Gain 2\" = 1.0 }} }}\n");
}
```

### 10.5 Changement de mode à chaud (`src/audio.rs`, l. 374-387)

```rust
pub fn set_surround_gains(s: &Surround) -> Result<(), String> {
    let Some(n) = node_by_name(SURROUND_NODE) else { return apply_surround(s) };
    let params: String = mixer_gains(s).iter().map(|(m, i, g)| format!(" \"{m}:Gain {i}\" {g:.3}")).collect();
    let o = Command::new("pw-cli")
        .args(["set-param", &n.id.to_string(), "Props", &format!("{{ params = [{params} ] }}")])
        .output()
        .map_err(|e| format!("pw-cli : {e}"))?;
    if !o.status.success() {
        return Err(String::from_utf8_lossy(&o.stderr).trim().to_string());
    }
    let target = headset_node("Audio/Sink").map(|n| n.name);
    let (hrir, ch) = hrir_in_use(s)?;
    write(&surround_conf(), &surround_config(s, &hrir, ch, target.as_deref()))
}
```

### 10.6 Activation et choix « à chaud ou redémarrage » (`src/audio.rs`, l. 327-350 ; `src/service.rs`)

```rust
pub fn apply_surround(s: &Surround) -> Result<(), String> {
    if !s.enabled {
        if node_by_name(SURROUND_NODE).is_some() {
            set_default_headset("Audio/Sink");
        }
        return Ok(());
    }
    // Without the headset's sink the filter could end up playing into itself.
    let target = headset_node("Audio/Sink").map(|n| n.name).ok_or("sortie audio du casque introuvable : branchez le dongle")?;
    let (hrir, ch) = hrir_in_use(s)?;
    let text = surround_config(s, &hrir, ch, Some(&target));
    let installed = std::fs::read_to_string(surround_conf()).ok();
    // gains are changed live, so compare the configs without them
    let same = installed.as_deref().map(strip_gains) == Some(strip_gains(&text));
    if !same || node_by_name(SURROUND_NODE).is_none() {
        write(&surround_conf(), &text)?;
        reload_service()?;
    }
    set_default_when_ready(SURROUND_NODE)
}

fn strip_gains(conf: &str) -> String {
    conf.lines().filter(|l| !l.contains("label = mixer")).collect::<Vec<_>>().join("\n")
}
```

```rust
// src/service.rs — commande envoyée par l'interface (tuiles « Jeux / films » / « Musique »)
Cmd::Surround(s) => {
    let gains_only = s.enabled == self.cfg.surround.enabled && s.enabled;
    self.cfg.surround = s.clone();
    let _ = self.audio.send(AudioJob::Surround(s, gains_only));
}
// thread audio
AudioJob::Surround(s, gains_only) => {
    if gains_only {
        audio::set_surround_gains(&s)
    } else {
        audio::apply_surround(&s)
    }
}
```

### 10.7 Génération du fichier HRIR (`tools/make_hrir.py`, Python, hors ligne)

```python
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
```

Constantes : `RATE = 44100`, `NFFT = 1024`, `OUT_LEN = 384`, enceintes
`[("FL", -30), ("FR", 30), ("FC", 0), ("LFE", None), ("RL", -150), ("RR", 150), ("SL", -90), ("SR", 90)]`.

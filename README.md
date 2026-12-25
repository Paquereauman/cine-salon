# Ciné Salon

**Lightweight couch-friendly movie library in Rust for Windows and Linux (Nobara / Fedora).** Playback by [mpv](https://mpv.io), full control with an Xbox 360 gamepad, a keyboard, or your phone via a QR code. The interface is in French.

- Recognises movies from messy file names, fetches posters, summaries and director photos, no account needed
- Browse A–Z, by saga or by director; recommendations, resume and watched list
- Suggests clean names and folders for new files, never touching anything without your approval, with undo
- Subtitles: size, offset, track choice, and automatic online search when none are found
- Phone remote on the local network, protected by a code in the QR link
- Finds your movie folders on its own, optional start with the computer
- One-click updates from the GitHub releases

Install on Nobara / Fedora: download `installer-nobara.sh` from the [latest release](https://github.com/Paquereauman/cine-salon/releases/latest) and run `bash installer-nobara.sh`. On Windows: get `cine-salon.exe` from the same page (needs [mpv](https://mpv.io)), or build it with `installer-windows.ps1`. Details below, in French.

---

Bibliothèque de films en Rust pour le salon : mpv lit les vidéos, et la manette, le clavier ou le téléphone pilotent l'ensemble.

## Installer

### Linux (Nobara / Fedora)

```bash
curl -fLO https://github.com/Paquereauman/cine-salon/releases/latest/download/installer-nobara.sh
bash installer-nobara.sh
```

À lancer en utilisateur normal (le script refuse root). Le script installe mpv s'il manque et télécharge la dernière version publiée ; un programme nommé `cine-salon-linux` placé à côté du script est utilisé à la place. Le programme est copié dans `~/.local/bin/cine-salon` et « Ciné Salon » apparaît dans le menu des applications. Si firewalld est actif, le script propose d'ouvrir `8790/tcp` pour le téléphone. Relançable sans danger.

Le script lance aussi `cine-salon --codecs` : il met à jour mpv, FFmpeg et les pilotes vidéo, puis ajoute ce qui manque (sur Fedora, depuis RPM Fusion). La même chose se fait dans **Réglages > Codecs vidéo**. Si une vidéo refuse de s'ouvrir, le lecteur réessaie sans la carte graphique, puis avec mpv en Flatpak s'il est installé. Les traces sont dans `~/.cine-salon/lecteur-*.log` et `codecs.log`. **Réglages > Tester la fluidité** joue des extraits avec plusieurs réglages et ajoute les mesures à `~/.cine-salon/mesures.txt` (aucun titre de film n'y figure).

### Windows

Prérequis : PowerShell 5.1 et Rust avec la toolchain stable MSVC (`cargo`). Sans droits administrateur :

```powershell
powershell -ExecutionPolicy Bypass -File .\installer-windows.ps1
```

Le script vérifie mpv (installation par Scoop ou winget si besoin), compile avec `cargo +stable-x86_64-pc-windows-msvc build --release` dans `%USERPROFILE%\.cine-salon\build`, copie l'exécutable dans `%USERPROFILE%\.cine-salon\app\cine-salon.exe` et crée les raccourcis « Ciné Salon » sur le Bureau et dans le menu Démarrer. Le pare-feu n'est pas modifié.

## Premier lancement

Lancez « Ciné Salon » depuis le menu (ou `cine-salon` en ligne de commande). L'application s'ouvre en plein écran (F11 pour en sortir) et cherche elle-même les dossiers de films (« Films », « Movies »…) sur les disques branchés et dans le dossier personnel. **Réglages** permet d'en ajouter ou d'en retirer.

## Mettre à jour

**Réglages > Mise à jour** : Ciné Salon regarde sur GitHub, télécharge la nouvelle version, vérifie son empreinte puis redémarre. Il prévient aussi tout seul quand une version est disponible. En ligne de commande : `cine-salon --update`.

Pour qu'il s'ouvre tout seul à l'ouverture de votre session : **Réglages > Démarrer avec l'ordinateur**.

## Ajouter des films

- **Dossiers surveillés** : dans **Réglages**, ajoutez un ou plusieurs dossiers. Leur contenu est analysé et tout nouveau film déposé dans ces dossiers est détecté automatiquement ; F5 relance une analyse complète.
- **Proposition de rangement** : l'onglet **À ranger** propose pour chaque film reconnu un nom propre et un dossier de destination. Rien n'est modifié sans validation ; validez pour appliquer le rangement. Par défaut un lien est créé et l'original reste en place (l'option « déplacer » déplace réellement le fichier).
- **Annulation** : un rangement validé peut être annulé pour remettre le fichier et son nom d'origine.

- **Photo d'un réalisateur** : pour en ajouter ou en remplacer une, déposez l'image à son nom (`Louis Clichy.jpg`) dans `.cine-salon/photos-realisateurs` de votre dossier personnel, puis F5. Sans photo, l'affiche d'un de ses films est affichée.

## Manette

Une manette Xbox 360 ou compatible XInput est détectée automatiquement. Croix ou stick pour naviguer, A pour valider, B pour revenir en arrière. En lecture : A met en pause, X ouvre les sous-titres, Y l'audio, LB/RB changent de chapitre et Start ouvre le menu.

## Téléphone

Dans **Réglages**, affichez le QR code (ou l'adresse) de la télécommande, puis scannez-le avec un téléphone connecté au même réseau local. La page web permet de naviguer, lancer un film, régler la lecture, le volume, les sous-titres (taille et décalage), l'audio et les chapitres. Le port par défaut est `8790` : sous Linux l'installateur peut l'ouvrir dans firewalld ; sous Windows, autorisez Ciné Salon dans le pare-feu si le téléphone ne se connecte pas.

## Clé TMDB (facultative)

Dans **Réglages > Clé TMDB**, collez une clé API TMDB gratuite. Elle permet d'obtenir les résumés en français, les photos (affiches et portrait du réalisateur) et des fiches enrichies. Sans clé, la bibliothèque fonctionne quand même.

## Raccourcis clavier

| Touche | Action |
| --- | --- |
| Flèches | Se déplacer dans les menus |
| Entrée | Valider / lire |
| Échap | Retour ; dans le lecteur, quitter |
| Tab / Maj+Tab | Élément ou onglet suivant / précédent |
| F5 | Relancer la recherche des films |
| F11 | Basculer en plein écran |

## Ce qui part sur Internet

- **Fiches et affiches** : le titre et l'année du film (Cinemeta, et TMDB si tu mets une clé).
- **Photos des réalisateurs** : leur nom (DuckDuckGo, puis IMDb et Wikimedia).
- **Sous-titres en ligne** (français, anglais, chinois) : l'identifiant IMDb, l'empreinte et la taille du fichier (OpenSubtitles via Stremio). Un sous-titre n'est annoncé « synchronisé » que si ses répliques tombent en même temps que celles d'une piste intégrée au film, ou d'un sous-titre fait pour ce fichier exact. À défaut, Ciné Salon écoute 12 extraits d'une minute du film (20 s'il hésite) et compare les moments où l'on parle à ceux où un texte s'affiche. Décalage et vitesse (24 ou 25 images par seconde) sont corrigés ; en cas de doute, rien n'est chargé tout seul. La recherche automatique en français se coupe dans Réglages, « Chercher les sous-titres manquants ».
- **Sons** : ceux de la navigation et l'ambiance des menus se coupent dans Réglages.

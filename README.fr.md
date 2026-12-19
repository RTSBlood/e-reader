[English version](README.md)

# e-reader

Une liseuse légère pour les livres PDF, EPUB, CBZ et CBR et les dossiers
d’images, pour Android, Windows et Linux. Écrite en Rust.

[![Made with Slint](https://raw.githubusercontent.com/slint-ui/slint/master/logo/MadeWithSlint-logo-light.svg)](https://slint.dev)

| Bibliothèque | EPUB, thème sépia | Recherche dans un PDF, thème sombre |
|---|---|---|
| ![La bibliothèque et sa carte « Reprendre »](docs/screenshots/library.png) | ![Une page d’un livre EPUB](docs/screenshots/reader-epub.png) | ![Résultats de recherche dans un document PDF](docs/screenshots/reader-pdf-search.png) |

Les captures montrent les documents synthétiques que génère `cargo xtask demo-files`.

## Fonctions

- **Formats** : PDF, EPUB, CBZ, CBR et dossiers d’images (JPEG, PNG, WebP, GIF, BMP).
- **Deux modes de lecture** : défilement vertical continu, comme pour les
  webtoons, ou page par page, comme pour les romans. Chaque livre garde son mode.
- **Transitions de page** : page qui se courbe comme du papier, glissement, ou aucune.
- **Bibliothèque** : couvertures, carte « Reprendre », tri et filtre, dossiers
  surveillés reparcourus au démarrage.
- **Explorateur de fichiers intégré**, le même sur toutes les plateformes.
- **Outils de lecture** : sommaire, marque-pages, « Aller à la page », recherche
  (PDF et EPUB, avec surlignage des occurrences dans les PDF), PDF protégés par
  mot de passe.
- **Affichage** : thèmes clair, sépia et sombre, assombrissement, lecture de
  gauche à droite ou de droite à gauche (mangas), ajustement à la largeur, à la
  hauteur ou à la page, zoom.
- **Typographie EPUB** : police, taille, interligne, marges et justification ;
  la position de lecture est conservée quand elles changent.
- **Langues** : anglais et français.
- La position est enregistrée au fil de la lecture et restaurée exactement.

## Téléchargement

La [page des releases](https://github.com/RTSBlood/e-reader/releases) propose :

| Plateforme | Fichier | Remarques |
|---|---|---|
| Windows 10 et 11, x64 | `e-reader-<version>-windows-x64.zip` | décompresser puis lancer `e-reader.exe` |
| Linux, x64 | `e-reader-<version>-linux-x64.tar.gz` | voir ci-dessous |
| Android 8.0 et plus, arm64 | `e-reader-<version>-android-arm64-v8a.apk` | installer l’APK en autorisant cette source |

`SHA256SUMS.txt` donne les sommes de contrôle de ces fichiers. Tous sont
compilés par GitHub Actions à partir du code source étiqueté.

Sous Linux, extrayez l’archive et lancez `./e-reader`. Pour l’ajouter au menu
des applications, copiez `e-reader` et `libpdfium.so` ensemble dans un dossier
de votre choix (par exemple `~/.local/opt/e-reader/`), placez un lien vers
`e-reader` dans un dossier de votre `PATH`, puis copiez `e-reader.desktop` dans
`~/.local/share/applications/` et `e-reader.svg` dans
`~/.local/share/icons/hicolor/scalable/apps/`.

### Remarques sur Android

- e-reader lit vos livres là où ils se trouvent : il demande donc l’**accès à
  tous les fichiers** (« Gérer tous les fichiers » ; sous Android 8 à 10,
  l’autorisation de stockage). Google Play n’accepte pas cette autorisation pour
  une liseuse : e-reader est distribué uniquement par les releases GitHub.
- « Ouvrir avec » depuis une autre application fonctionne quand e-reader n’est
  pas déjà lancé. S’il l’est, fermez-le d’abord. Les fichiers ouverts ainsi sont
  copiés dans le stockage de l’application et ajoutés à la bibliothèque.
- Les appareils 32 bits (`armeabi-v7a`) ne sont pas pris en charge : le moteur
  de rendu de Slint utilisé sous Android n’en a pas de version précompilée.

## Raccourcis clavier (PC)

| Touche | Action |
|---|---|
| Flèches droite et gauche | page suivante ou précédente selon le sens de lecture (de droite à gauche, la flèche gauche avance) |
| Page suivante, Espace | avancer d’une page, ou de 90 % de la fenêtre en défilement |
| Page précédente, Maj+Espace | reculer |
| Flèches haut et bas | défiler de 120 px en mode défilement |
| Début, Fin | première et dernière page |
| Ctrl + `+`, `-`, `0` ; Ctrl + molette | zoom avant, arrière, réinitialisation |
| Entrée ou clic droit | afficher ou masquer le menu du lecteur |
| Ctrl+F, Ctrl+B, T, M | recherche, marque-page, sommaire, changement de mode |
| F11 | plein écran |
| Échap | fermer le panneau, quitter le plein écran, revenir à la bibliothèque |
| Ctrl+O, Ctrl+`,` (bibliothèque) | explorateur, réglages |

Les raccourcis d’une seule lettre sont inactifs pendant la saisie dans un champ
de texte. En ligne de commande, `e-reader <fichier>` ouvre directement un livre
et l’ajoute à la bibliothèque.

## Vie privée

e-reader ne se connecte jamais au réseau : ni compte, ni télémétrie, ni
recherche de mises à jour. L’application Android n’a même pas l’autorisation
`INTERNET`. Les réglages, la bibliothèque et les positions de lecture restent
sur votre appareil : sous Android, ils sont exclus de la sauvegarde du système
et des transferts vers un nouveau téléphone. Les journaux ne contiennent
jamais le texte de vos documents, et les chemins de fichiers n’y figurent
qu’au niveau de débogage.

## Compiler depuis les sources

### PC (Windows, Linux)

1. Installez Rust avec [rustup](https://rustup.rs). La version de la chaîne
   d’outils est fixée dans `rust-toolchain.toml` et s’installe toute seule.
2. Sous Linux, installez les paquets de développement dont Slint a besoin.
   Sous Debian et Ubuntu :
   ```sh
   sudo apt install libfontconfig1-dev libxkbcommon-dev libwayland-dev libssl-dev pkg-config
   ```
3. Téléchargez PDFium (version fixée, vérifiée par son SHA-256), puis lancez :
   ```sh
   cargo xtask fetch-pdfium
   cargo run --release -p e-reader
   ```

`cargo xtask dist --target windows` ou `--target linux` construit l’archive de
publication dans `dist/` (il faut [cargo-about](https://github.com/EmbarkStudios/cargo-about)
pour les notices tierces : `cargo install cargo-about --locked --features cli`).

### Android

1. Installez le SDK Android (avec Android Studio ou les outils en ligne de
   commande), puis avec `sdkmanager` : `platforms;android-35`,
   `build-tools;35.0.0` et `ndk;30.0.16248370` (NDK r30 ou plus récent).
   Installez un JDK (17 ou plus récent).
2. Faites pointer `ANDROID_HOME` vers le dossier du SDK (`cargo xtask apk`
   cherche aussi à l’emplacement par défaut d’Android Studio).
3. Ajoutez la cible Rust et l’outil d’empaquetage :
   ```sh
   rustup target add aarch64-linux-android
   cargo install cargo-apk2 --version 1.6.0 --locked
   ```
4. Construisez l’APK de débogage dans `dist/`, puis installez-le sur un
   appareil où le débogage USB est activé :
   ```sh
   cargo xtask fetch-pdfium --target android
   cargo xtask apk
   adb install dist/e-reader-0.1.1-android-arm64-v8a-debug.apk
   ```

`cargo xtask apk --release` construit un APK signé ; voir
[docs/RELEASING.md](docs/RELEASING.md) (en anglais).

### Développement

| Commande | Rôle |
|---|---|
| `cargo xtask ci` | vérification du formatage, Clippy, tests, puis contrôle de confidentialité |
| `cargo xtask privacy` | échoue si les fichiers suivis ou les commits contiennent des données personnelles |
| `cargo xtask demo-files` | écrit les documents de test synthétiques dans `target/demo/` |
| `cargo xtask icons` | régénère l’icône Windows à partir de sa source SVG |
| `cargo xtask licenses` | écrit les notices tierces dans `target/licenses/` |
| `cargo run -p e-reader --features devtools -- --snapshot capture.png` | captures et vérifications scriptées (options dans `crates/app/src/devtools.rs`) |
| `cargo run -p e-reader-core --example render -- <fichier> --page 3` | rend une page en PNG, sans interface |

## Licence

e-reader est distribué sous la [licence Apache, version 2.0](LICENSE-APACHE)
ou la [licence MIT](LICENSE-MIT), au choix.

Sauf mention contraire explicite de votre part, toute contribution soumise
intentionnellement pour être incluse dans e-reader, au sens de la licence
Apache-2.0, est placée sous cette double licence, sans condition supplémentaire.

## Composants tiers

| Composant | Rôle | Licence |
|---|---|---|
| [Slint](https://slint.dev) | interface | Slint Royalty-free License 2.0 |
| [PDFium](https://pdfium.googlesource.com/pdfium/), compilé par [pdfium-binaries](https://github.com/bblanchon/pdfium-binaries) | rendu des PDF | BSD-3-Clause, et les licences de ses composants |
| [Literata](https://github.com/googlefonts/literata) | police de lecture des EPUB | SIL Open Font License 1.1 |
| [Lucide](https://lucide.dev) | icônes | ISC |
| [cosmic-text](https://github.com/pop-os/cosmic-text) | mise en page du texte EPUB | MIT ou Apache-2.0 |
| [rars](https://crates.io/crates/rars) | archives CBR (RAR) | MIT ou Apache-2.0 |
| Autres crates Rust | voir `THIRD-PARTY-NOTICES.html` dans chaque paquet | licences permissives uniquement |

Les notices complètes accompagnent chaque paquet, et l’écran À propos de
l’application liste les principaux composants.

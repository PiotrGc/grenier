# grenier

Une sauvegarde **chiffrée** et **dédupliquée**, écrite à la main en Rust pour comprendre ce que cachent restic et BorgBackup. Projet d'apprentissage, à côté de [coffre](https://github.com/PiotrGc/coffre), mon coffre de secrets.

**État : V0.0.** Il sait découper un fichier en blocs. Il ne sauvegarde encore rien.

## Essayer
Rust ne tourne que dans un conteneur, rien n'est installé sur le PC.
```sh
scripts/conteneur.sh cargo run --release --quiet -- decouper Cargo.lock
```

## La découpe selon le contenu
Avec des blocs de taille fixe, un octet ajouté au début d'un fichier décale tout : plus aucun bloc n'est déjà connu. grenier regarde les octets eux-mêmes pour décider où finit un bloc (empreinte roulante « Gear »). Après une modification, la découpe retombe vite sur les mêmes blocs qu'avant.

Un bloc fait au moins 64 Kio, au plus 1 Mio, et environ 300 Kio en moyenne.

## Tests
```sh
scripts/verifier.sh                                   # format, clippy, tests
scripts/conteneur.sh python3 -I scripts/mutations.py  # casse le code exprès : les tests doivent le voir
scripts/securite.sh                                   # Gitleaks et Semgrep
```
Les tests n'utilisent que des données inventées, dans un conteneur qui ne voit que ce dépôt.

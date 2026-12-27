# grenier

Une sauvegarde **chiffrée** et **dédupliquée**, écrite à la main en Rust pour comprendre ce que cachent restic et BorgBackup. Projet d'apprentissage, à côté de [coffre](https://github.com/PiotrGc/coffre), mon coffre de secrets.

**État : V0.2.** Il sait créer un dépôt chiffré et y ranger des blocs. Il n'y a pas encore de commande pour sauvegarder un dossier.

## Essayer
Rust ne tourne que dans un conteneur, rien n'est installé sur le PC.
```sh
scripts/conteneur.sh cargo run --release --quiet -- decouper Cargo.lock
```

## La découpe selon le contenu
Avec des blocs de taille fixe, un octet ajouté au début d'un fichier décale tout : plus aucun bloc n'est déjà connu. grenier regarde les octets eux-mêmes pour décider où finit un bloc (empreinte roulante « Gear »). Après une modification, la découpe retombe vite sur les mêmes blocs qu'avant.

Un bloc fait au moins 64 Kio, au plus 1 Mio, et environ 300 Kio en moyenne.

## Le dépôt de blocs
Chaque bloc est un fichier rangé sous son empreinte BLAKE2b (`blocs/ab/ab34…`). Le même contenu donne le même nom : il n'est donc gardé qu'une fois.

- **Écriture sûre** : fichier temporaire, `fsync`, `rename`, puis `fsync` du dossier. Après une coupure, un bloc est entier ou absent.
- **Chiffré et authentifié** : XChaCha20-Poly1305, un nonce neuf au hasard à chaque écriture. Un seul bit modifié, un bloc tronqué ou échangé avec un autre : grenier le voit et le dit.
- **Le nom d'un bloc ne trahit rien** : l'empreinte utilise une clé secrète. Un voleur ne peut pas vérifier si un fichier connu est dans le dépôt.
- **Le mot de passe** passe par Argon2id (2 Gio, environ 2 secondes par essai). Il ne protège que les clés du dépôt, tirées au hasard. Il n'est jamais accepté en argument.
- **Un bloc déjà là est relu avant d'être cru.** S'il est abîmé, il est réécrit, puisqu'on tient le bon contenu.

## Tests
```sh
scripts/verifier.sh                                   # format, clippy, tests
scripts/conteneur.sh python3 -I scripts/mutations.py  # casse le code exprès : les tests doivent le voir
scripts/securite.sh                                   # Gitleaks et Semgrep
```
Les tests n'utilisent que des données inventées, dans un conteneur qui ne voit que ce dépôt.

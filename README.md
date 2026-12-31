# grenier

[![ci](https://github.com/PiotrGc/grenier/actions/workflows/ci.yml/badge.svg)](https://github.com/PiotrGc/grenier/actions/workflows/ci.yml)

Un outil de sauvegarde **chiffrée** et **dédupliquée** en ligne de commande, écrit en Rust. Je l'ai fait pour comprendre ce que cachent [restic](https://restic.net) et [BorgBackup](https://www.borgbackup.org), à côté de [coffre](https://github.com/PiotrGc/coffre), mon coffre de secrets.

**État : V1.0.** Le format est figé. C'est un projet d'apprentissage, relu par personne d'autre : **ne lui confie pas la seule copie de quelque chose.**

## En bref
| Question | Réponse |
|---|---|
| Un gros fichier change un peu ? | Un octet ajouté au début d'un fichier de 3 Gio : **un seul bloc** réécrit, au lieu de 3 Gio |
| Le programme est tué en pleine écriture ? | La sauvegarde d'avant se restaure à l'identique, la nouvelle est complète ou absente. Essayé à **chaque étape** |
| Un octet du dépôt s'abîme ? | C'est détecté et dit. Un mauvais contenu n'est jamais restauré |
| Le dépôt est volé ? | Rien n'est lisible sans le mot de passe : XChaCha20-Poly1305 et Argon2id (2 Gio par essai), par des bibliothèques reconnues |
| Les tests servent-ils à quelque chose ? | Le code est cassé exprès de **94 façons** à chaque push : les tests voient les 94 |
| Un vieux dépôt s'ouvrira-t-il encore ? | [FORMAT.md](FORMAT.md) décrit chaque octet, et la CI relit un dépôt témoin écrit par les V0.3 et V0.8 |

**Mesuré sur mon PC** (disque NVMe, ext4), avec 5,2 Go de fausses données dans 61 001 fichiers, le cache du disque vidé avant chaque commande :

| Commande | Temps |
|---|---|
| première sauvegarde | 70 s |
| sauvegarde suivante, presque rien de changé | 47 à 111 s : grenier relit tout, voir les limites |
| `verifier` | 27 s |
| restaurer | 35 s |
| `menage` | 36 s |

S'ajoutent environ 2 secondes par commande, et 2 Gio de mémoire, pour le mot de passe. Le reste du temps, moins de 100 Mio suffisent.

## Essayer
Rust ne tourne que dans un conteneur, rien n'est installé sur le PC. Il faut Docker.
```sh
scripts/conteneur.sh cargo build --release --locked   # donne target/release/grenier

grenier creer depot                        # un dépôt vide ; le mot de passe est demandé deux fois
grenier sauvegarder depot mes-documents    # ajoute une sauvegarde
grenier lister depot
grenier verifier depot                     # relit tout et dit ce qui est abîmé
grenier restaurer depot derniere retour    # refait le dossier dans « retour », qui ne doit pas exister
grenier mot-de-passe depot                 # change le mot de passe, sans réécrire les blocs

grenier menage depot 7                     # montre les sauvegardes en trop, sans rien effacer
grenier menage depot 7 --effacer           # garde les 7 dernières de chaque nom ou dossier, efface le reste
grenier sauvegarder depot sauvegardes/2026-12-30 --nom serveur   # un nom pour grouper des dossiers datés
```
Code de sortie : 0 tout va bien, 1 commande mal écrite, 2 un problème. Le mot de passe est demandé au terminal. Un script peut l'envoyer sur l'entrée standard (`--mot-de-passe-stdin`), jamais en argument : les arguments sont visibles par tous les comptes du PC.

**Mot de passe perdu, ou fichier `config` perdu : tout est perdu.** Il n'y a pas de porte de secours. Garde une copie de `config` ailleurs : sans le mot de passe, elle ne s'ouvre pas.

## Comment ça marche
```
depot/
  config              les clés du dépôt, chiffrées par le mot de passe
  blocs/ab/ab34…      un bloc chiffré par fichier, rangé sous son empreinte
  sauvegardes/<date>  la liste chiffrée des fichiers d'une sauvegarde (date UTC)
  tmp/                les écritures en cours
```
1. **Découper.** Avec des blocs de taille fixe, un octet ajouté au début d'un fichier décale tout. grenier choisit la fin d'un bloc en regardant les octets (empreinte roulante « Gear ») : après une modification, la découpe retombe vite sur les mêmes blocs. Un bloc fait 64 Kio à 1 Mio.
2. **Ranger une seule fois.** Le nom d'un bloc est l'empreinte de son contenu. Même contenu, même nom : il n'est gardé qu'une fois, même entre deux sauvegardes.
3. **Écrire la liste en dernier.** Tous les blocs sont d'abord sur le disque (`fsync`). Avant la liste, la sauvegarde n'existe pas ; après, elle est complète. Une coupure ne laisse au pire que des blocs en trop.
4. **Faire le ménage.** Un bloc sert souvent à plusieurs sauvegardes : on n'efface que ceux qu'aucune sauvegarde gardée n'utilise. Avant d'effacer, il relit tout le dépôt : une liste illisible, un bloc absent ou abîmé, et rien n'est effacé. Les listes partent d'abord, les blocs ensuite. Un verrou empêche le ménage de croiser une sauvegarde en cours.

Le code se lit dans cet ordre : [`decoupe.rs`](src/decoupe.rs), [`disque.rs`](src/disque.rs), [`crypto.rs`](src/crypto.rs), [`depot.rs`](src/depot.rs), [`manifeste.rs`](src/manifeste.rs), [`sauvegarde.rs`](src/sauvegarde.rs).

## Sécurité
- **Aucune cryptographie inventée** : XChaCha20-Poly1305, Argon2id et BLAKE2b, par les bibliothèques RustCrypto.
- **Tout est authentifié** : un bit modifié, un bloc tronqué, échangé avec un autre, ou une sauvegarde renommée sont détectés et dits.
- **Un nonce neuf au hasard à chaque écriture** (24 octets).
- **Trois clés tirées au hasard**, une par usage : chiffrer, nommer, découper. Le mot de passe passe par Argon2id et ne protège que ces clés.
- **Le nom d'un bloc ne trahit rien** : son empreinte utilise une clé secrète. Un voleur ne peut pas vérifier si un fichier connu est dans le dépôt en calculant son nom.
- **Une restauration ne sort pas du dossier choisi** : `..`, chemins absolus et passages par un lien symbolique sont refusés avant la première écriture, et rien n'est jamais écrasé.
- **Un bloc déjà là est relu avant d'être cru.** S'il est abîmé, la sauvegarde suivante du même contenu le répare.

## Limites
**Ce qu'un voleur du dépôt voit quand même :**
- le nombre de sauvegardes, leurs dates et le volume de données ;
- **la taille de chaque bloc.** Un fichier de moins de 64 Kio tient dans un seul bloc : sa taille se lit à l'octet près. Pour un gros fichier connu, la suite des tailles peut servir de signature. La clé de découpe gêne cette attaque, sans l'empêcher : deux articles de 2025 ([Alexeev, Percival et Zhang](https://eprint.iacr.org/2025/532), [Truong et autres](https://eprint.iacr.org/2025/558)) retrouvent ce genre de clé chez Borg, Restic et Tarsnap quand l'attaquant connaît une partie des fichiers sauvegardés. Seul un remplissage des blocs cacherait vraiment les tailles, et grenier n'en fait pas.

**Ce que grenier ne peut pas empêcher :**
- celui qui peut écrire dans le dépôt peut **effacer** une sauvegarde, ou remettre une ancienne copie du dépôt. `verifier` ne voit pas une sauvegarde effacée en entier. Il faut une copie ailleurs ;
- un programme qui tourne avec mon compte pendant une sauvegarde peut lire les clés en mémoire ;
- **changer le mot de passe ne change pas les clés du dépôt.** Une ancienne copie de `config` s'ouvre toujours avec l'ancien mot de passe : remplace tes copies, et celles que gardent un instantané du disque ou une autre sauvegarde. Si un voleur a déjà une copie du dépôt et l'ancien mot de passe, il faut un dépôt neuf.

**Ce qui n'est pas gardé :** propriétaire, ACL, attributs étendus, liens physiques (deux copies à la restauration), bits spéciaux (setuid…), date des liens, trous des fichiers creux. Tubes, sockets et périphériques sont signalés, pas sauvegardés.

**Taille et vitesse :**
- **chaque sauvegarde relit tout**, les fichiers et les blocs déjà rangés, même si rien n'a changé. restic et Borg sautent les fichiers dont la date n'a pas bougé ;
- la liste d'une sauvegarde est limitée à 64 Mio : 400 000 à 600 000 fichiers selon la longueur de leurs chemins, ou environ 600 Go. C'est un calcul, pas un essai. Au-delà, la sauvegarde est refusée, mais seulement après avoir tout lu ;
- cette liste est réécrite en entier à chaque fois : 6,3 Mo pour 61 001 fichiers ;
- pas de compression, pas de réseau. Deux archives `.tar.gz` presque pareilles n'ont presque aucun bloc commun, la compression mélange tout. Mieux vaut sauvegarder les fichiers eux-mêmes.

**Où mettre le dépôt :**
- sur un disque Linux ordinaire (ext4), c'est là que tout est testé ;
- NTFS et FAT32 ont marché dans un essai, avec des pilotes FUSE et pas ceux du noyau. Avec celui de FAT32, changer le mot de passe est refusé, et l'ancien reste valable. exFAT, btrfs et XFS n'ont pas été essayés ;
- le verrou (`flock`) protège les commandes lancées sur le même PC. Un dépôt sur un partage réseau, utilisé par deux machines à la fois, n'est pas prévu.

**À l'usage :**
- un fichier illisible, ou qui change pendant la lecture, arrête tout : pas de sauvegarde, plutôt qu'une sauvegarde incomplète. Il faut donc arrêter une base de données avant de la sauvegarder ;
- **le ménage est définitif**, et se fie à la date dans le nom des sauvegardes : regarde ce qu'il montre avant d'ajouter `--effacer`, surtout si l'horloge du PC a été déréglée ;
- **il compte par nom** (`--nom`) et, pour les sauvegardes sans nom, par dossier d'origine. Des dossiers datés sauvegardés sans nom sont donc autant de dossiers différents, et aucun n'est jamais en trop. On ne peut pas nommer une sauvegarde après coup ;
- **ne donne pas le même nom à deux choses différentes** : le ménage effacerait la plus ancienne ;
- **une sauvegarde abîmée bloque le ménage.** Sauvegarder de nouveau le même contenu répare souvent le bloc. Sinon, il faut effacer à la main son fichier dans `sauvegardes/` ;
- une version d'avant la V0.8 ne lit pas les sauvegardes nommées : elle les dit abîmées, et son ménage refuse alors de travailler ;
- la restauration n'attend pas que tout soit sur le disque (`fsync`) : après une coupure, recommence-la.

## Ce qu'il manque pour remplacer une vraie sauvegarde
Je l'essaie **à côté** de ma sauvegarde habituelle, pas à sa place. Avant de lui faire confiance, il faudrait :
1. **le temps** : plusieurs semaines côte à côte, avec des restaurations comparées régulièrement ;
2. **une deuxième copie du dépôt**, sur un autre disque ou ailleurs, et une copie de `config` à part ;
3. **une vraie coupure de courant** pendant une sauvegarde et pendant un ménage. Jusqu'ici, seul le programme a été tué ;
4. **un lancement automatique** qui prévient en cas d'échec, sans laisser traîner le mot de passe ;
5. **la relecture de quelqu'un d'autre**, surtout pour le chiffrement.

D'ici là, prends restic ou BorgBackup.

## Tests
```sh
scripts/verifier.sh                                   # format, clippy, tests
scripts/conteneur.sh python3 -I scripts/mutations.py  # casse le code exprès : les tests doivent le voir
scripts/securite.sh                                   # Gitleaks et Semgrep
```
- **Aller-retour** sur des arborescences au hasard : noms qui ne sont pas de l'UTF-8, liens cassés, droits et dates variés.
- **Coupure simulée** : le programme est tué à chaque étape d'une sauvegarde, d'un ménage et d'un changement de mot de passe.
- **Ordre des `fsync`** : tuer un programme ne vide pas la mémoire du noyau, donc l'ordre des gestes est vérifié à part.
- **Dépôt témoin** : écrit par les V0.3 et V0.8, il doit se relire à l'identique, et une nouvelle sauvegarde doit retrouver tous ses blocs.
- **Dépôt abîmé octet par octet** : chaque dégât est signalé.
- **Listes piégées**, chiffrées avec la bonne clé : elles ne sortent pas du dossier choisi.
- **À la main, avec le vrai programme** : `kill -9` à des instants au hasard, sauvegardes et ménages lancés en même temps, 5,2 Go de données. Un lecteur Python, écrit d'après `FORMAT.md` seulement, a relu tout le dépôt témoin.

Les tests n'utilisent que des données inventées, dans un conteneur qui ne voit que ce dépôt.

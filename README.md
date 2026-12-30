# grenier

Une sauvegarde **chiffrée** et **dédupliquée**, écrite à la main en Rust pour comprendre ce que cachent restic et BorgBackup. Projet d'apprentissage, à côté de [coffre](https://github.com/PiotrGc/coffre), mon coffre de secrets.

**État : V0.8.** Il sauvegarde un dossier, le restaure, vérifie son dépôt, efface les vieilles sauvegardes et change de mot de passe. C'est un outil jeune : **ne lui confie pas la seule copie de quelque chose**. Pour de vraies sauvegardes, prends [restic](https://restic.net) ou [BorgBackup](https://www.borgbackup.org).

## Utilisation
Rust ne tourne que dans un conteneur, rien n'est installé sur le PC.
```sh
scripts/conteneur.sh cargo build --release --locked   # donne target/release/grenier

grenier creer depot                        # un dépôt vide ; le mot de passe est demandé deux fois
grenier sauvegarder depot mes-documents    # ajoute une sauvegarde
grenier sauvegarder depot sauvegardes/2026-12-30 --nom serveur   # un nom pour grouper des dossiers datés
grenier lister depot
grenier verifier depot                     # relit tout et dit ce qui est abîmé
grenier restaurer depot derniere retour    # refait le dossier dans « retour », qui ne doit pas exister
grenier menage depot 7                     # montre les sauvegardes en trop, sans rien effacer
grenier menage depot 7 --effacer           # garde les 7 dernières de chaque nom ou dossier, efface le reste
grenier mot-de-passe depot                 # change le mot de passe, sans réécrire les blocs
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
4. **Faire le ménage.** Un bloc sert souvent à plusieurs sauvegardes : on n'efface que ceux qu'aucune sauvegarde gardée n'utilise. Les listes partent d'abord, les blocs ensuite, donc une coupure ne laisse là aussi que des blocs en trop. Avant d'effacer, il relit tout le dépôt : une liste illisible, un bloc absent ou abîmé, et rien n'est effacé. Un verrou empêche le ménage de croiser une sauvegarde en cours.

## Sécurité
- **Aucune cryptographie inventée** : XChaCha20-Poly1305, Argon2id et BLAKE2b, par les bibliothèques RustCrypto.
- **Tout est authentifié** : un bit modifié, un bloc tronqué, échangé avec un autre, ou une sauvegarde renommée sont détectés et dits. Un mauvais contenu n'est jamais restauré.
- **Un nonce neuf au hasard à chaque écriture** (24 octets).
- **Trois clés tirées au hasard**, une par usage : chiffrer, nommer, découper. Le mot de passe passe par Argon2id (2 Gio, environ 2 secondes par essai) et ne protège que ces clés.
- **Le nom d'un bloc ne trahit rien** : son empreinte utilise une clé secrète. Un voleur ne peut pas vérifier si un fichier connu est dans le dépôt en calculant son nom.
- **Une restauration ne sort pas du dossier choisi** : `..`, chemins absolus et passages par un lien symbolique sont refusés avant la première écriture, et rien n'est jamais écrasé.
- **Un bloc déjà là est relu avant d'être cru.** S'il est abîmé, la sauvegarde suivante du même contenu le répare.

## Limites
**Ce qu'un voleur du dépôt voit quand même :**
- le nombre de sauvegardes, leurs dates et le volume de données ;
- **la taille de chaque bloc.** Un fichier de moins de 64 Kio tient dans un seul bloc : sa taille se lit à l'octet près. Pour un gros fichier connu, la suite des tailles peut servir de signature. La clé de découpe gêne cette attaque, sans l'empêcher : deux articles de 2025 ([Alexeev, Percival et Zhang](https://eprint.iacr.org/2025/532), [Truong et autres](https://eprint.iacr.org/2025/558)) retrouvent ce genre de clé chez Borg, Restic et Tarsnap quand l'attaquant connaît une partie des fichiers sauvegardés. Seul un remplissage des blocs cacherait vraiment les tailles, et grenier n'en fait pas.

**Ce que grenier ne peut pas empêcher :**
- celui qui peut écrire dans le dépôt peut **effacer** une sauvegarde, ou remettre une ancienne copie du dépôt. `verifier` ne voit pas une sauvegarde effacée en entier. Il faut une copie ailleurs ;
- un programme qui tourne avec mon compte pendant une sauvegarde peut lire les clés en mémoire.

**Ce qui n'est pas gardé :** propriétaire, ACL, attributs étendus, liens physiques (deux copies à la restauration), bits spéciaux (setuid…), date des liens, trous des fichiers creux. Tubes, sockets et périphériques sont signalés, pas sauvegardés.

**Et aussi :**
- un fichier illisible, ou qui change pendant la lecture, arrête tout : pas de sauvegarde, plutôt qu'une sauvegarde incomplète. Il faut donc arrêter une base de données avant de la sauvegarder ;
- **le ménage est définitif**, et se fie à la date dans le nom des sauvegardes : regarde ce qu'il montre avant d'ajouter `--effacer`, surtout si l'horloge du PC a été déréglée ;
- **une sauvegarde abîmée bloque le ménage.** Sauvegarder de nouveau le même contenu répare souvent le bloc. Sinon, il faut effacer à la main son fichier dans `sauvegardes/` ;
- **le ménage compte par nom** (`--nom`) et, pour les sauvegardes sans nom, par dossier d'origine. Des dossiers datés sauvegardés sans nom sont donc autant de dossiers différents, et aucun n'est jamais en trop. On ne peut pas nommer une sauvegarde après coup ;
- **ne donne pas le même nom à deux choses différentes** : le ménage effacerait la plus ancienne. Il montre le nom et le dossier de chaque sauvegarde avant d'effacer ;
- une sauvegarde nommée n'est pas lisible par une version d'avant la V0.8, qui la dit abîmée, et dont le ménage refuse alors de travailler. Les sauvegardes sans nom ne changent pas ;
- le verrou (`flock`) protège les commandes lancées sur le même PC. Un dépôt sur un partage réseau, utilisé par deux machines à la fois, n'est pas prévu ;
- vitesse, sur mon PC avec 300 Mo de fausses données (environ 1 900 blocs) : 2 à 3 secondes, plus 2 pour Argon2id. Les blocs sont écrits 32 à la fois ; un par un, il fallait 11 à 49 secondes ;
- **changer le mot de passe ne change pas les clés du dépôt.** Une ancienne copie de `config` s'ouvre toujours avec l'ancien mot de passe : remplace tes copies, et celles que gardent un instantané du disque ou une autre sauvegarde. Si un voleur a déjà une copie du dépôt et l'ancien mot de passe, il faut un dépôt neuf ;
- pas de compression, pas de réseau ;
- deux archives `.tar.gz` presque pareilles n'ont presque aucun bloc commun, la compression mélange tout. Mieux vaut sauvegarder les fichiers eux-mêmes ;
- la restauration n'attend pas que tout soit sur le disque (`fsync`) : après une coupure, recommence-la.

## Tests
```sh
scripts/verifier.sh                                   # format, clippy, tests
scripts/conteneur.sh python3 -I scripts/mutations.py  # casse le code exprès : les tests doivent le voir
scripts/securite.sh                                   # Gitleaks et Semgrep
```
- **Aller-retour** sur des arborescences au hasard : noms qui ne sont pas de l'UTF-8, liens cassés, droits et dates variés.
- **Coupure simulée** : le programme est tué à chaque étape d'une sauvegarde. La précédente se restaure toujours à l'identique, la nouvelle est complète ou absente.
- **Ordre des `fsync`** : tuer un programme ne vide pas la mémoire du noyau, donc l'ordre des gestes est vérifié à part. Aucune vraie coupure de courant n'a été essayée.
- **Ménage coupé à chaque étape** : les sauvegardes gardées se restaurent à l'identique, et recommencer finit le travail.
- **Changement de mot de passe coupé à chaque étape** : un des deux mots de passe ouvre toujours le dépôt, jamais aucun.
- **À la main, avec le vrai programme** : `kill -9` à des instants au hasard, sauvegardes et ménages lancés en même temps, dépôt créé par la V0.3. Après chaque essai, `verifier`, puis une restauration comparée à l'original.
- **Dépôt abîmé octet par octet** : chaque dégât est signalé.
- **Listes piégées**, chiffrées avec la bonne clé : elles ne sortent pas du dossier choisi.

Les tests n'utilisent que des données inventées, dans un conteneur qui ne voit que ce dépôt.

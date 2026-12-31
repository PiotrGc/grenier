# Le format d'un dépôt grenier

**Format figé depuis la V1.0.** Ce qui est décrit ici ne changera plus : une version future pourra ajouter une version du format, jamais cesser de lire celles-ci. La preuve est dans [`tests/temoin`](tests/temoin) : un petit dépôt écrit par les vraies V0.3 et V0.8, que la CI relit à chaque changement ([`tests/format.rs`](tests/format.rs)).

Ce document suffit pour écrire un autre lecteur. Les entiers sont en petit-boutiste. `|` veut dire « suivi de ».

## Les fichiers
| Chemin | Contenu |
|---|---|
| `config` | les trois clés du dépôt, protégées par le mot de passe |
| `blocs/ab/ab34…` | un bloc scellé. Le nom : son empreinte, 64 caractères hexadécimaux en minuscules. Le dossier : les deux premiers |
| `sauvegardes/<nom>` | la liste scellée des fichiers d'une sauvegarde |
| `tmp/` | les écritures en cours. À ignorer en lecture |

Le nom d'une sauvegarde est `AAAA-MM-JJ_HHMMSS-mmmmmm-hhhhhhhh` : date et heure UTC, microsecondes, hasard. Trier les noms, c'est trier par date.

## Sceller
Tout ce qui est chiffré l'est de la même façon : **XChaCha20-Poly1305**, avec un nonce neuf tiré au hasard.
```
scellé = nonce (24 octets) | texte chiffré (même taille que le clair) | tag (16 octets)
```
Le **contexte** (les « données associées ») n'est pas écrit dans le fichier. Il faut redonner le même pour ouvrir :

| Quoi | Clé | Contexte |
|---|---|---|
| `config` | dérivée du mot de passe | les octets 0 à 35 de `config` |
| un bloc | clé 0 | `bloc` puis les 32 octets de l'empreinte |
| une liste | clé 0 | `sauvegarde` puis le nom de la sauvegarde |

## `config` (172 octets)
| Octets | Contenu |
|---|---|
| 0 à 6 | `GRENIER` |
| 7 | version du format : 1 |
| 8 à 19 | réglages d'Argon2id, trois entiers de 32 bits : mémoire en Kio, passes, voies |
| 20 à 35 | sel |
| 36 à 171 | les trois clés de 32 octets, scellées |

La clé qui ouvre les octets 36 à 171 est **Argon2id** version 0x13 (mot de passe, sel, ces réglages), sur 32 octets. Un dépôt neuf utilise 2 Gio, 2 passes et 4 voies. À la lecture, grenier accepte de 64 Mio à 2 Gio, 1 à 10 passes, 1 à 8 voies.

Les trois clés : **0** pour chiffrer, **1** pour nommer, **2** pour découper.

## Un bloc
- **Son empreinte** : BLAKE2b sur 32 octets, avec la clé 1, du contenu en clair.
- **Son contenu** : un morceau de fichier, 1 Mio au plus. Un fichier est la suite de ses blocs, dans l'ordre. Un fichier vide n'a aucun bloc.

### Où finit un bloc
Pas utile pour lire, mais indispensable pour qu'une nouvelle sauvegarde retrouve les blocs déjà là.
- La table a 256 nombres de 64 bits. Le numéro `i` est BLAKE2b sur 8 octets, avec la clé 2, de l'octet `i`.
- L'empreinte roulante part de 0 à chaque bloc. À chaque octet : `e = (e << 1) + table[octet]`, modulo 2⁶⁴.
- Le bloc finit au premier octet où sa taille est d'au moins 64 Kio et où les 18 bits du haut de `e` valent 0. Sinon à 1 Mio, ou à la fin du fichier.

## Une liste
Un **texte** est : longueur (u32) | octets. Ce ne sont pas forcément des caractères UTF-8.
```
version (1 octet) | date (i64, secondes depuis 1970) | dossier d'origine (texte)
version 2 seulement : | nom donné avec --nom (texte)
puis des entrées, jusqu'à la fin
```
La **version 1** est une sauvegarde sans nom, la **version 2** (depuis la V0.8) une sauvegarde avec un nom. Ce nom a 1 à 64 caractères parmi `a-z A-Z 0-9 . _ -`, et ne commence pas par `-`.

Une entrée :
```
chemin (texte) | droits (u32, 0o777 au plus) | date (i64 secondes, u32 nanosecondes) | genre (1 octet)
  genre 0, dossier : rien de plus
  genre 1, fichier : taille (u64) | nombre de blocs (u32) | leurs empreintes (32 octets chacune)
  genre 2, lien    : sa cible (texte)
```
Un lecteur doit refuser la liste entière si une de ces règles n'est pas respectée :
- la première entrée est un dossier au chemin vide : c'est le dossier sauvegardé ;
- les autres chemins sont relatifs. Aucun morceau n'est vide, `.` ou `..`, ni ne contient l'octet 0 ;
- le parent d'une entrée est déjà apparu, et c'est un dossier ;
- aucun chemin n'apparaît deux fois.

Une liste fait 64 Mio au plus.

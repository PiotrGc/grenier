//! La liste des fichiers d'une sauvegarde, le « manifeste » (V0.3) : ce qu'il faut pour tout refaire.
//! Utilisé par : `sauvegarde.rs`. Ne touche pas au disque : il traduit une liste en octets, et l'inverse.
//!
//! C'est ici que les chemins dangereux sont refusés. Une liste ne s'ouvre qu'avec la bonne clé, donc un voleur
//! ne peut pas en fabriquer. On la vérifie quand même : une seule barrière peut tomber, deux rarement.
//!
//! Format (entiers en petit-boutiste, textes précédés de leur longueur sur 4 octets) :
//!   version (1 octet) | date (secondes, i64) | dossier sauvegardé (texte) | nom (texte, version 2 seulement)
//!   puis, jusqu'à la fin, une entrée par fichier, dossier ou lien :
//!   chemin (texte) | droits (u32) | date (i64 secondes, u32 nanosecondes) | genre (1 octet), puis
//!     0 dossier : rien
//!     1 fichier : taille (u64) | nombre de blocs (u32) | leurs empreintes (32 octets chacune)
//!     2 lien    : sa cible (texte)
//!
//! Version 2 (V0.8) : une sauvegarde faite avec `--nom`. Sans nom, on écrit toujours la version 1, comme avant.
//! Un grenier plus ancien refuse la version 2, et son ménage n'efface alors rien : c'est voulu.

use std::collections::HashSet;
use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use crate::depot::Empreinte;

const VERSION: u8 = 1;
const VERSION_NOMMEE: u8 = 2;

/// Un nom de sauvegarde acceptable : 1 à 64 lettres sans accent, chiffres, `.`, `_` ou `-`. Il est affiché au
/// terminal, donc aucun caractère de contrôle. Pas de `-` au début : ce serait une option mal placée.
pub fn nom_correct(nom: &str) -> bool {
    let permis = |o: u8| o.is_ascii_alphanumeric() || b"._-".contains(&o);
    (1..=64).contains(&nom.len()) && !nom.starts_with('-') && nom.bytes().all(permis)
}

/// Ce qu'est une entrée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Genre {
    Dossier,
    Fichier { taille: u64, blocs: Vec<Empreinte> },
    Lien { cible: PathBuf },
}

/// Un fichier, un dossier ou un lien symbolique.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entree {
    /// Relatif au dossier sauvegardé. Vide : ce dossier lui-même.
    pub chemin: PathBuf,
    /// Les 9 bits `rwxrwxrwx`. Les bits spéciaux (setuid…) ne sont pas gardés.
    pub droits: u32,
    /// Date de modification : secondes depuis 1970 (négatif avant), et nanosecondes.
    pub secondes: i64,
    pub nanos: u32,
    pub genre: Genre,
}

/// Une sauvegarde complète.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Manifeste {
    /// Le moment de la sauvegarde, en secondes depuis 1970.
    pub date: i64,
    /// Le dossier d'origine. Pour information : la restauration ne s'en sert jamais comme destination.
    pub source: PathBuf,
    /// Le nom donné avec `--nom`. Le ménage compte ensemble les sauvegardes du même nom.
    pub nom: Option<String>,
    /// Un dossier vient toujours AVANT ce qu'il contient.
    pub entrees: Vec<Entree>,
}

impl Manifeste {
    /// D'où vient cette sauvegarde, pour l'afficher : son nom si elle en a un, et son dossier.
    pub fn origine(&self) -> String {
        match &self.nom {
            Some(nom) => format!("{nom} : {:?}", self.source),
            None => format!("{:?}", self.source),
        }
    }

    /// Traduit la liste en octets.
    pub fn encoder(&self) -> Vec<u8> {
        let mut o = vec![match self.nom {
            Some(_) => VERSION_NOMMEE,
            None => VERSION,
        }];
        o.extend(self.date.to_le_bytes());
        ecrire_texte(&mut o, self.source.as_os_str());
        if let Some(nom) = &self.nom {
            ecrire_texte(&mut o, OsStr::new(nom));
        }
        for e in &self.entrees {
            ecrire_texte(&mut o, e.chemin.as_os_str());
            o.extend(e.droits.to_le_bytes());
            o.extend(e.secondes.to_le_bytes());
            o.extend(e.nanos.to_le_bytes());
            match &e.genre {
                Genre::Dossier => o.push(0),
                Genre::Fichier { taille, blocs } => {
                    o.push(1);
                    o.extend(taille.to_le_bytes());
                    o.extend((blocs.len() as u32).to_le_bytes());
                    blocs.iter().for_each(|b| o.extend(b.0));
                }
                Genre::Lien { cible } => {
                    o.push(2);
                    ecrire_texte(&mut o, cible.as_os_str());
                }
            }
        }
        o
    }

    /// Relit une liste, et vérifie chaque chemin. L'erreur dit ce qui ne va pas.
    pub fn decoder(octets: &[u8]) -> Result<Manifeste, &'static str> {
        let mut l = Lecteur(octets);
        let version = l.octet()?;
        if version != VERSION && version != VERSION_NOMMEE {
            return Err("version de la liste inconnue");
        }
        let date = i64::from_le_bytes(l.tableau()?);
        let source = l.texte()?;
        let nom = if version == VERSION_NOMMEE {
            let nom = l.texte()?;
            let nom = nom.to_str().filter(|n| nom_correct(n));
            Some(nom.ok_or("nom de sauvegarde invalide")?.to_string())
        } else {
            None
        };
        let mut entrees = Vec::new();
        while !l.0.is_empty() {
            entrees.push(Entree {
                chemin: l.texte()?,
                droits: l.u32()?,
                secondes: i64::from_le_bytes(l.tableau()?),
                nanos: l.u32()?,
                genre: match l.octet()? {
                    0 => Genre::Dossier,
                    1 => {
                        let taille = u64::from_le_bytes(l.tableau()?);
                        let nombre = l.u32()?;
                        // Pas de réservation d'après `nombre`, qui peut mentir : on lit, et ça s'arrête à la
                        // fin des octets.
                        let blocs = (0..nombre)
                            .map(|_| l.tableau().map(Empreinte))
                            .collect::<Result<_, _>>()?;
                        Genre::Fichier { taille, blocs }
                    }
                    2 => Genre::Lien { cible: l.texte()? },
                    _ => return Err("genre d'entrée inconnu"),
                },
            });
        }
        verifier(&entrees)?;
        Ok(Manifeste {
            date,
            source,
            nom,
            entrees,
        })
    }
}

/// Les règles qui empêchent une restauration de sortir du dossier choisi :
///   1. chaque morceau d'un chemin est un vrai nom : ni vide (donc pas de chemin absolu), ni `.`, ni `..` ;
///   2. le parent d'une entrée a déjà été annoncé, et comme DOSSIER. Un lien symbolique n'est donc jamais
///      traversé : `lien -> /etc`, puis `lien/passwd`, est refusé ;
///   3. aucun chemin en double.
fn verifier(entrees: &[Entree]) -> Result<(), &'static str> {
    if entrees.is_empty() {
        return Err("liste vide");
    }
    let mut dossiers: HashSet<&Path> = HashSet::new();
    let mut vus: HashSet<&Path> = HashSet::new();
    for (i, e) in entrees.iter().enumerate() {
        let octets = e.chemin.as_os_str().as_bytes();
        if i == 0 {
            // La première entrée est le dossier sauvegardé lui-même.
            if !octets.is_empty() || e.genre != Genre::Dossier {
                return Err("la liste ne commence pas par son dossier");
            }
        } else {
            // Sur les octets bruts, et pas avec `Path::components`, qui efface en silence les `.` et les `//`.
            let correct = |nom: &[u8]| !matches!(nom, b"" | b"." | b"..") && !nom.contains(&0);
            if !octets.split(|&o| o == b'/').all(correct) {
                return Err("chemin dangereux");
            }
            if !e.chemin.parent().is_some_and(|p| dossiers.contains(p)) {
                return Err("chemin dont le parent n'est pas un dossier de la liste");
            }
        }
        if !vus.insert(&e.chemin) {
            return Err("chemin en double");
        }
        if e.genre == Genre::Dossier {
            dossiers.insert(&e.chemin);
        }
        if e.droits > 0o777 || e.nanos >= 1_000_000_000 {
            return Err("droits ou date impossibles");
        }
    }
    Ok(())
}

/// Écrit un texte précédé de sa longueur. Des octets, pas de l'UTF-8 : un nom Linux peut contenir n'importe quoi.
fn ecrire_texte(o: &mut Vec<u8>, texte: &OsStr) {
    o.extend((texte.len() as u32).to_le_bytes());
    o.extend(texte.as_bytes());
}

/// Lit une suite d'octets sans jamais dépasser la fin : trop court donne une erreur, pas une panique.
/// Le champ est ce qui reste à lire.
struct Lecteur<'a>(&'a [u8]);

impl<'a> Lecteur<'a> {
    fn prendre(&mut self, n: usize) -> Result<&'a [u8], &'static str> {
        let (debut, reste) = self.0.split_at_checked(n).ok_or("liste tronquée")?;
        self.0 = reste;
        Ok(debut)
    }
    fn tableau<const N: usize>(&mut self) -> Result<[u8; N], &'static str> {
        Ok(self
            .prendre(N)?
            .try_into()
            .expect("`prendre` rend N octets"))
    }
    fn octet(&mut self) -> Result<u8, &'static str> {
        Ok(self.tableau::<1>()?[0])
    }
    fn u32(&mut self) -> Result<u32, &'static str> {
        Ok(u32::from_le_bytes(self.tableau()?))
    }
    fn texte(&mut self) -> Result<PathBuf, &'static str> {
        let longueur = self.u32()? as usize;
        Ok(OsStr::from_bytes(self.prendre(longueur)?).into())
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use crate::essai::Hasard;

    pub fn entree(chemin: &str, genre: Genre) -> Entree {
        Entree {
            chemin: chemin.into(),
            droits: 0o755,
            secondes: -5,
            nanos: 999_999_999,
            genre,
        }
    }

    /// Une liste qui commence par son dossier, puis contient `suite`.
    pub fn liste(suite: Vec<Entree>) -> Manifeste {
        Manifeste {
            date: 1_798_380_000,
            source: "/quelque/part".into(),
            nom: None,
            entrees: [vec![entree("", Genre::Dossier)], suite].concat(),
        }
    }

    pub fn lien(cible: &str) -> Genre {
        Genre::Lien {
            cible: cible.into(),
        }
    }

    fn fichier() -> Genre {
        Genre::Fichier {
            taille: 12,
            blocs: vec![Empreinte([1; 32]), Empreinte([2; 32])],
        }
    }

    fn exemple() -> Manifeste {
        liste(vec![
            entree("a", Genre::Dossier),
            entree("a/b c\n", fichier()),
            entree("a/lien", lien("../../ailleurs")),
            entree("...", Genre::Dossier),
        ])
    }

    fn exemple_nomme(nom: &str) -> Manifeste {
        Manifeste {
            nom: Some(nom.into()),
            ..exemple()
        }
    }

    #[test]
    fn liste_aller_retour() {
        for m in [exemple(), exemple_nomme("homelab")] {
            assert_eq!(Manifeste::decoder(&m.encoder()), Ok(m));
        }
    }

    /// Le format, octet par octet. Si ce test casse, les dépôts déjà écrits ne s'ouvrent plus : on crée une
    /// nouvelle version, on ne change pas ce test.
    #[test]
    fn les_deux_versions_de_la_liste_sont_figees() {
        let mut m = liste(vec![]);
        m.source = "/a".into();
        let date = b"\xe0\x19\x31\x6b\0\0\0\0";
        let dossier = b"\0\0\0\0\xed\x01\0\0\xfb\xff\xff\xff\xff\xff\xff\xff\xff\xc9\x9a\x3b\0";
        let v1 = [&b"\x01"[..], date, b"\x02\0\0\0/a", dossier].concat();
        assert_eq!(m.encoder(), v1);
        m.nom = Some("nas".into());
        let nom = b"\x03\0\0\0nas";
        let v2 = [&b"\x02"[..], date, b"\x02\0\0\0/a", nom, dossier].concat();
        assert_eq!(m.encoder(), v2);
    }

    #[test]
    fn les_mauvais_noms_sont_refuses() {
        let (juste, long) = ("a".repeat(64), "a".repeat(65));
        for nom in ["homelab", "Nas_2.photos-ete", "0", &juste] {
            assert!(Manifeste::decoder(&exemple_nomme(nom).encoder()).is_ok());
        }
        for nom in [
            "",
            " ",
            "a b",
            "été",
            "a/b",
            "\x1b[2J",
            "a\n",
            "--effacer",
            &long,
        ] {
            let r = Manifeste::decoder(&exemple_nomme(nom).encoder());
            assert_eq!(r, Err("nom de sauvegarde invalide"), "{nom:?}");
        }
    }

    #[test]
    fn les_chemins_dangereux_sont_refuses() {
        for chemin in [
            "..",
            "../x",
            "../../x",
            "a/../../x",
            "a/..",
            "/etc/x",
            "/",
            "a//b",
            "a/",
            "./a",
            "a/./b",
            ".",
            "a\0b",
            "",
        ] {
            let m = liste(vec![entree("a", Genre::Dossier), entree(chemin, fichier())]);
            assert_eq!(
                Manifeste::decoder(&m.encoder()),
                Err("chemin dangereux"),
                "{chemin:?}"
            );
        }
    }

    #[test]
    fn on_ne_passe_jamais_par_un_lien_ni_par_un_parent_inconnu() {
        for suite in [
            vec![entree("l", lien("/etc")), entree("l/x", fichier())],
            vec![entree("f", fichier()), entree("f/x", fichier())],
            vec![entree("absent/x", fichier())],
            // Un dossier remplacé ensuite par un lien du même nom.
            vec![
                entree("d", Genre::Dossier),
                entree("d", lien("/etc")),
                entree("d/x", fichier()),
            ],
        ] {
            let octets = liste(suite.clone()).encoder();
            assert!(Manifeste::decoder(&octets).is_err(), "{suite:?}");
        }
    }

    #[test]
    fn la_liste_commence_par_son_dossier() {
        for entrees in [
            vec![],
            vec![entree("", lien("/etc"))],
            vec![entree("a", Genre::Dossier)],
        ] {
            let m = Manifeste {
                entrees,
                ..exemple()
            };
            assert!(Manifeste::decoder(&m.encoder()).is_err());
        }
    }

    #[test]
    fn droits_et_dates_impossibles_sont_refuses() {
        for (droits, nanos) in [(0o4755, 0), (0o755, 1_000_000_000)] {
            let e = Entree {
                droits,
                nanos,
                ..entree("a", fichier())
            };
            assert!(Manifeste::decoder(&liste(vec![e]).encoder()).is_err());
        }
    }

    /// Fuzzing maison : des listes abîmées au hasard. Aucune panique, et toute liste acceptée se réécrit
    /// exactement comme elle était : le format n'a qu'une seule écriture possible.
    #[test]
    fn une_liste_abimee_ne_fait_jamais_paniquer() {
        let sains = [exemple().encoder(), exemple_nomme("homelab").encoder()];
        let mut h = Hasard(20);
        let mut acceptees = 0;
        for i in 0..200_000 {
            let mut o = sains[i % 2].clone();
            for _ in 0..=h.sous(3) {
                let ici = h.sous(o.len());
                match h.sous(4) {
                    0 => o[ici] = h.nombre() as u8,
                    1 => o[ici] ^= 1 << h.sous(8),
                    2 => o.truncate(ici.max(1)),
                    _ => o.insert(ici, h.nombre() as u8),
                }
            }
            if i % 11 == 0 {
                let n = h.sous(200);
                o = h.octets(n);
            }
            if let Ok(m) = Manifeste::decoder(&o) {
                acceptees += 1;
                assert_eq!(m.encoder(), o);
            }
        }
        // Des modifications anodines (une date) passent : preuve que le test atteint aussi la fin du décodeur.
        assert!(acceptees > 1000, "{acceptees}");
    }
}

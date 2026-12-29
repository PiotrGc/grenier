//! Le dépôt : un dossier où chaque bloc est rangé sous son empreinte, une seule fois (V0.1),
//! et chiffré (V0.2).
//! Utilisé par : la sauvegarde.
//!
//! Disposition :
//!   config           les clés du dépôt, protégées par le mot de passe (voir `crypto.rs`)
//!   blocs/ab/ab34…   un fichier chiffré par bloc ; `ab` : les deux premiers caractères de son empreinte
//!   sauvegardes/…    un fichier chiffré par sauvegarde : la liste de ses fichiers (V0.3)
//!   tmp/             les écritures en cours ; un reste de coupure y est sans danger
//!
//! Le dossier du dépôt porte un verrou (`flock`, V0.4) : partagé par toutes les commandes, sauf le ménage, qui
//! le veut pour lui seul. Sinon, il effacerait les blocs d'une sauvegarde en cours, que sa liste, écrite en
//! dernier, ne protège pas encore.

use std::collections::{BTreeSet, HashSet};
use std::fmt;
use std::fs::{DirBuilder, File, TryLockError};
use std::os::unix::fs::DirBuilderExt;
use std::path::{Path, PathBuf};

use crate::crypto::{self, Cles, Parametres};
use crate::decoupe::{TAILLE_MAX, Table};
use crate::disque;
use crate::erreur::Erreur;

/// L'empreinte d'un bloc : 32 octets qui résument son contenu. Deux blocs différents avec la même empreinte :
/// personne ne sait en fabriquer pour BLAKE2b, et le hasard n'y arrivera pas.
#[derive(Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub struct Empreinte(pub [u8; 32]);

impl Empreinte {
    /// L'inverse de l'affichage. `None` si ce n'est pas de l'hexadécimal, ou si c'est trop court. Un nom trop
    /// long ou en majuscules passe : à l'appelant de comparer (voir `Depot::blocs`).
    fn depuis_nom(nom: &str) -> Option<Empreinte> {
        let mut id = [0; 32];
        for (i, octet) in id.iter_mut().enumerate() {
            *octet = u8::from_str_radix(nom.get(2 * i..2 * i + 2)?, 16).ok()?;
        }
        Some(Empreinte(id))
    }
}

impl fmt::Display for Empreinte {
    /// En hexadécimal : deux caractères par octet. C'est aussi le nom du fichier.
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|o| write!(f, "{o:02x}"))
    }
}
impl fmt::Debug for Empreinte {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{self}")
    }
}

/// Ce qui est arrivé à un bloc qu'on a voulu ranger.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rangement {
    /// Il n'y était pas : il a été écrit.
    Nouveau,
    /// Il y était déjà, intact.
    DejaLa,
    /// Il y était, mais abîmé : il a été réécrit.
    Repare,
}

/// Un dépôt ouvert.
#[derive(Debug)]
pub struct Depot {
    racine: PathBuf,
    cles: Cles,
    /// Les blocs déjà écrits ou relus depuis l'ouverture : inutile de les relire encore.
    verifies: HashSet<Empreinte>,
    /// Les blocs rangés, chiffrés, pas encore écrits (V0.7) : au plus `LOT`.
    en_attente: Vec<(PathBuf, Vec<u8>)>,
    /// Les sous-dossiers de `blocs/` à synchroniser avant de compter sur leurs blocs.
    a_synchroniser: BTreeSet<u8>,
    /// Le dossier du dépôt, ouvert pour porter le verrou. Le noyau rend un verrou quand le programme meurt,
    /// même tué : un dépôt ne reste jamais bloqué.
    verrou: File,
}

impl Drop for Depot {
    /// Rend le verrou tout de suite. Fermer le fichier suffirait, sauf si un autre fil est en train de lancer
    /// un programme : pendant un instant, l'enfant possède une copie du fichier ouvert, donc du verrou.
    fn drop(&mut self) {
        let _ = self.verrou.unlock();
    }
}

/// Traduit un verrou refusé.
fn occupe(racine: &Path, e: TryLockError) -> Erreur {
    match e {
        TryLockError::WouldBlock => Erreur::Refus(format!(
            "{racine:?} est utilisé par une autre commande de grenier : recommence quand elle a fini"
        )),
        TryLockError::Error(e) => Erreur::systeme("verrouiller", racine)(e),
    }
}

impl Depot {
    /// Crée un dépôt vide à `racine`, qui ne doit pas exister. Dossiers fermés aux autres comptes (700).
    /// `parametres` : le coût d'Argon2id, `crypto::PARAMETRES` sauf dans les tests.
    pub fn creer(
        racine: &Path,
        mot_de_passe: &[u8],
        parametres: &Parametres,
    ) -> Result<Depot, Erreur> {
        let creer = |chemin: &Path| {
            DirBuilder::new()
                .mode(0o700)
                .create(chemin)
                .map_err(Erreur::systeme("créer le dossier", chemin))
        };
        creer(racine)?;
        creer(&racine.join("tmp"))?;
        creer(&racine.join("sauvegardes"))?;
        let blocs = racine.join("blocs");
        creer(&blocs)?;
        // Les 256 sous-dossiers tout de suite : plus aucun dossier à créer pendant une sauvegarde.
        for i in 0..=255u8 {
            creer(&blocs.join(format!("{i:02x}")))?;
        }
        disque::synchroniser_dossier(&blocs)?;
        // `config` en dernier : tant qu'il n'est pas là, ce dossier n'est pas un dépôt. Une création coupée
        // ne peut donc pas passer pour un dépôt vide.
        let (cles, config) = crypto::creer_config(mot_de_passe, parametres)?;
        disque::deposer(&racine.join("tmp"), &racine.join("config"), &config)?;
        disque::synchroniser_dossier(racine)?;
        // Le nom du dépôt lui-même est rangé dans le dossier au-dessus.
        if let Some(parent) = racine.parent().filter(|p| !p.as_os_str().is_empty()) {
            disque::synchroniser_dossier(parent)?;
        }
        Depot::avec(racine, cles)
    }

    /// Ouvre un dépôt existant. Erreurs : `Refus` (pas un dépôt), `Abime`, `MotDePasse`.
    pub fn ouvrir(racine: &Path, mot_de_passe: &[u8]) -> Result<Depot, Erreur> {
        let config = disque::lire(&racine.join("config"), crypto::TAILLE_CONFIG as u64)?
            .ok_or_else(|| Erreur::Refus(format!("pas de dépôt grenier dans {racine:?}")))?;
        Depot::avec(racine, crypto::ouvrir_config(mot_de_passe, &config)?)
    }

    /// Prend le verrou partagé. Refusé pendant un ménage.
    fn avec(racine: &Path, cles: Cles) -> Result<Depot, Erreur> {
        let verrou = File::open(racine).map_err(Erreur::systeme("ouvrir", racine))?;
        verrou.try_lock_shared().map_err(|e| occupe(racine, e))?;
        Ok(Depot {
            racine: racine.into(),
            cles,
            verifies: HashSet::new(),
            en_attente: Vec::new(),
            a_synchroniser: BTreeSet::new(),
            verrou,
        })
    }

    /// Prend le dépôt pour soi seul, sans attendre : refusé si une autre commande s'en sert.
    /// Après un refus, ce `Depot` n'a plus de verrou du tout : il ne doit plus servir.
    pub fn verrouiller_seul(&self) -> Result<(), Erreur> {
        // Rendu d'abord : la bibliothèque standard ne garantit rien si on demande un verrou en en tenant un.
        self.verrou
            .unlock()
            .map_err(Erreur::systeme("déverrouiller", &self.racine))?;
        self.verrou.try_lock().map_err(|e| occupe(&self.racine, e))
    }

    /// Change le mot de passe : les mêmes clés, scellées dans un nouveau `config`. Aucun bloc n'est réécrit.
    /// Après une coupure, `config` est l'ancien entier ou le nouveau entier : un des deux mots de passe ouvre.
    /// Le verrou exclusif empêche deux changements à la fois. Prend `self` : après un refus, le dépôt n'a plus
    /// de verrou et ne doit plus servir.
    pub fn changer_mot_de_passe(
        self,
        nouveau: &[u8],
        parametres: &Parametres,
    ) -> Result<(), Erreur> {
        self.verrouiller_seul()?;
        // Un changement coupé a pu laisser dans `tmp/` un `config` complet, ouvert par un mot de passe abandonné.
        self.effacer_restes()?;
        let config = crypto::sceller_config(&self.cles, nouveau, parametres)?;
        // Essayé AVANT de remplacer l'ancien : un `config` qui ne s'ouvre pas ferait perdre tout le dépôt.
        crypto::ouvrir_config(nouveau, &config)?;
        let tmp = self.racine.join("tmp");
        disque::deposer(&tmp, &self.racine.join("config"), &config)?;
        disque::synchroniser_dossier(&self.racine)
    }

    /// Le dossier du dépôt.
    pub fn racine(&self) -> &Path {
        &self.racine
    }

    /// La table de découpe propre à ce dépôt.
    pub fn table(&self) -> Table {
        self.cles.table()
    }

    /// Le fichier où vit ce bloc.
    pub fn chemin_du_bloc(&self, id: &Empreinte) -> PathBuf {
        let nom = id.to_string();
        self.racine.join("blocs").join(&nom[..2]).join(nom)
    }

    /// Range un bloc, s'il n'y est pas déjà. Rend son empreinte et ce qui s'est passé.
    /// L'écriture attend que le lot soit plein, ou `synchroniser` : c'est `deposer_sauvegarde` qui l'appelle,
    /// donc une sauvegarde ne cite jamais un bloc qui attend encore.
    ///
    /// Un bloc déjà présent est RELU avant d'être cru. Sinon, un bloc abîmé par le disque serait partagé par
    /// toutes les sauvegardes suivantes, alors qu'on tient justement le bon contenu : on le répare.
    pub fn ranger(&mut self, bloc: &[u8]) -> Result<(Empreinte, Rangement), Erreur> {
        // On n'écrit jamais ce que `lire` refuserait.
        if bloc.len() > TAILLE_MAX {
            return Err(Erreur::Refus("bloc plus grand que le maximum".into()));
        }
        let id = Empreinte(self.cles.empreinte(bloc));
        if self.verifies.contains(&id) {
            return Ok((id, Rangement::DejaLa));
        }
        let suite = match self.lire(&id) {
            Ok(_) => Rangement::DejaLa,
            Err(Erreur::Abime { raison: ABSENT, .. }) => Rangement::Nouveau,
            Err(Erreur::Abime { .. }) => Rangement::Repare,
            Err(e) => return Err(e),
        };
        if suite != Rangement::DejaLa {
            let scelle = self.cles.sceller(&contexte(&id), bloc)?;
            self.en_attente.push((self.chemin_du_bloc(&id), scelle));
            if self.en_attente.len() == LOT {
                self.ecrire_le_lot()?;
            }
        }
        // Même pour un bloc déjà là : une sauvegarde coupée a pu l'écrire sans synchroniser le dossier.
        self.a_synchroniser.insert(id.0[0]);
        self.verifies.insert(id);
        Ok((id, suite))
    }

    /// Écrit tous les blocs en attente. Après une erreur, ils attendent toujours : aucun n'est oublié.
    fn ecrire_le_lot(&mut self) -> Result<(), Erreur> {
        disque::deposer_ensemble(&self.racine.join("tmp"), &self.en_attente)?;
        self.en_attente.clear();
        Ok(())
    }

    /// `ranger`, puis l'écriture tout de suite : les tests veulent souvent voir le fichier.
    #[cfg(test)]
    pub fn ranger_et_ecrire(&mut self, bloc: &[u8]) -> Result<(Empreinte, Rangement), Erreur> {
        let r = self.ranger(bloc)?;
        self.ecrire_le_lot()?;
        Ok(r)
    }

    /// Attend que tous les blocs rangés soient retrouvables après une coupure.
    fn synchroniser(&mut self) -> Result<(), Erreur> {
        self.ecrire_le_lot()?; // les derniers blocs, qui ne remplissent pas un lot
        while let Some(prefixe) = self.a_synchroniser.first().copied() {
            let dossier = self.racine.join("blocs").join(format!("{prefixe:02x}"));
            disque::synchroniser_dossier(&dossier)?;
            // Retiré seulement APRÈS la réussite.
            self.a_synchroniser.remove(&prefixe);
        }
        Ok(())
    }

    /// Relit et déchiffre un bloc.
    /// Erreur `Abime` : absent, modifié, tronqué, ou pris à un autre nom. Un mauvais contenu n'est jamais rendu.
    pub fn lire(&self, id: &Empreinte) -> Result<Vec<u8>, Erreur> {
        let abime = |raison| Erreur::Abime {
            quoi: format!("bloc {id}"),
            raison,
        };
        let borne = (TAILLE_MAX + crypto::SURCOUT) as u64;
        let scelle = disque::lire(&self.chemin_du_bloc(id), borne)?.ok_or_else(|| abime(ABSENT))?;
        self.cles
            .ouvrir(&contexte(id), &scelle)
            .ok_or_else(|| abime("abîmé ou modifié"))
    }

    /// Enregistre une sauvegarde : le geste qui la fait exister. Tous ses blocs sont d'abord synchronisés,
    /// ICI, pour que l'ordre ne puisse pas être oublié par l'appelant.
    pub fn deposer_sauvegarde(&mut self, nom: &str, liste: &[u8]) -> Result<(), Erreur> {
        if liste.len() > LISTE_MAX {
            return Err(Erreur::Refus(
                "trop de fichiers pour une seule sauvegarde (liste de plus de 64 Mio)".into(),
            ));
        }
        self.synchroniser()?;
        let scelle = self.cles.sceller(&contexte_sauvegarde(nom), liste)?;
        let dossier = self.racine.join("sauvegardes");
        disque::deposer(&self.racine.join("tmp"), &dossier.join(nom), &scelle)?;
        disque::synchroniser_dossier(&dossier)
    }

    /// Relit la liste d'une sauvegarde. Le nom peut venir de la ligne de commande : il est vérifié avant de
    /// devenir un chemin, sinon `../config` ferait lire autre chose.
    pub fn lire_sauvegarde(&self, nom: &str) -> Result<Vec<u8>, Erreur> {
        let abime = |raison| Erreur::Abime {
            quoi: format!("sauvegarde {nom:?}"),
            raison,
        };
        let permis = |o: u8| o.is_ascii_alphanumeric() || o == b'-' || o == b'_';
        if nom.is_empty() || !nom.bytes().all(permis) {
            return Err(abime("ce n'est pas un nom de sauvegarde"));
        }
        let chemin = self.racine.join("sauvegardes").join(nom);
        let scelle = disque::lire(&chemin, (LISTE_MAX + crypto::SURCOUT) as u64)?
            .ok_or_else(|| abime(ABSENT))?;
        self.cles
            .ouvrir(&contexte_sauvegarde(nom), &scelle)
            .ok_or_else(|| abime("abîmée ou modifiée"))
    }

    /// Les noms des sauvegardes, de la plus ancienne à la plus récente (ils commencent par la date).
    pub fn sauvegardes(&self) -> Result<Vec<String>, Erreur> {
        let mut noms: Vec<_> = fichiers(&self.racine.join("sauvegardes"))?
            .iter()
            // Un nom étranger n'est pas caché : `lire_sauvegarde` le refusera, et `verifier` le dira.
            .filter_map(|p| Some(p.file_name()?.to_string_lossy().into_owned()))
            .collect();
        noms.sort_unstable();
        Ok(noms)
    }

    /// Tous les fichiers présents dans `blocs/`.
    pub fn fichiers_de_blocs(&self) -> Result<Vec<PathBuf>, Erreur> {
        let mut tous = Vec::new();
        for dossier in fichiers(&self.racine.join("blocs"))? {
            tous.extend(fichiers(&dossier)?);
        }
        Ok(tous)
    }

    /// Les blocs présents. Un fichier étranger, dont le nom ou la place n'est pas celle d'un bloc, n'y est
    /// pas : le ménage n'efface que ce que grenier a écrit.
    pub fn blocs(&self) -> Result<HashSet<Empreinte>, Erreur> {
        let connu = |p: &PathBuf| {
            let id = Empreinte::depuis_nom(p.file_name()?.to_str()?)?;
            (self.chemin_du_bloc(&id) == *p).then_some(id)
        };
        Ok(self.fichiers_de_blocs()?.iter().filter_map(connu).collect())
    }

    /// Les écritures coupées restées dans `tmp/` : 32 caractères hexadécimaux, le nom que leur donne `deposer`.
    /// Pendant une sauvegarde, ce sont peut-être des écritures EN COURS.
    pub fn restes(&self) -> Result<Vec<PathBuf>, Erreur> {
        let mut restes = fichiers(&self.racine.join("tmp"))?;
        restes.retain(|p| {
            let nom = p.file_name().unwrap_or_default().as_encoded_bytes();
            nom.len() == 32 && nom.iter().all(u8::is_ascii_hexdigit)
        });
        Ok(restes)
    }

    /// Efface ces restes, et attend que ce soit sur le disque. Seulement avec le dépôt pour soi seul
    /// (`verrouiller_seul`).
    pub fn effacer_restes(&self) -> Result<(), Erreur> {
        for reste in self.restes()? {
            disque::effacer(&reste)?;
        }
        disque::synchroniser_dossier(&self.racine.join("tmp"))
    }

    /// Efface des sauvegardes (leurs listes, pas leurs blocs), et attend que ce soit sur le disque : ensuite,
    /// aucune coupure ne peut faire revenir une liste dont les blocs sont partis.
    /// Les noms doivent avoir été acceptés par `lire_sauvegarde`.
    pub fn effacer_sauvegardes(&self, noms: &[String]) -> Result<(), Erreur> {
        for nom in noms {
            disque::effacer(&self.racine.join("sauvegardes").join(nom))?;
        }
        disque::synchroniser_dossier(&self.racine.join("sauvegardes"))
    }
}

/// Les chemins de tout ce que contient un dossier.
fn fichiers(dossier: &Path) -> Result<Vec<PathBuf>, Erreur> {
    let echec = || Erreur::systeme("lister", dossier);
    std::fs::read_dir(dossier)
        .map_err(echec())?
        .map(|e| e.map(|e| e.path()).map_err(echec()))
        .collect()
}

/// La plus grande liste acceptée.
/// shortcut: toute la liste tient en mémoire, au plus 64 Mio (environ 400 000 fichiers) ; la découper en blocs
/// si un jour ça ne suffit plus.
const LISTE_MAX: usize = 64 * 1024 * 1024;

const ABSENT: &str = "absent";

/// Le nombre de blocs écrits ensemble : 32 `fsync` à la fois vont environ dix fois plus vite qu'un par un sur
/// mon disque. Borne aussi la mémoire : 32 blocs de 1 Mio au plus.
const LOT: usize = 32;

/// Le contexte d'un bloc pour le chiffrement : son nom. Un bloc copié à la place d'un autre ne s'ouvre pas.
/// Le mot `bloc` empêche aussi de faire passer un bloc pour autre chose (une liste de sauvegarde).
fn contexte(id: &Empreinte) -> Vec<u8> {
    [b"bloc", &id.0[..]].concat()
}

/// Le contexte d'une sauvegarde : son nom. En renommer une pour la faire passer pour plus récente se voit.
fn contexte_sauvegarde(nom: &str) -> Vec<u8> {
    [b"sauvegarde", nom.as_bytes()].concat()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disque::{GESTES, Geste};
    use crate::essai::{Dossier, Hasard};
    use std::fs;
    use std::process::Command;

    const MDP: &[u8] = b"mot de passe fictif";

    fn neuf(d: &Dossier) -> Depot {
        Depot::creer(&d.chemin("depot"), MDP, &crypto::ESSAI).unwrap()
    }

    /// Rouvre le dépôt du test, sans rien en mémoire.
    fn rouvrir(d: &Dossier) -> Depot {
        Depot::ouvrir(&d.chemin("depot"), MDP).unwrap()
    }

    fn nombre_de_blocs(racine: &Path) -> usize {
        fs::read_dir(racine.join("blocs"))
            .unwrap()
            .map(|p| fs::read_dir(p.unwrap().path()).unwrap().count())
            .sum()
    }

    #[test]
    fn un_bloc_range_deux_fois_ne_prend_qu_une_place() {
        let d = Dossier::nouveau();
        let mut depot = neuf(&d);
        let (id, suite) = depot.ranger_et_ecrire(b"bonjour").unwrap();
        assert_eq!(suite, Rangement::Nouveau);
        assert_eq!(
            depot.ranger_et_ecrire(b"bonjour"),
            Ok((id, Rangement::DejaLa))
        );
        // Et après réouverture, sans rien en mémoire.
        let mut depot = rouvrir(&d);
        GESTES.take();
        assert_eq!(
            depot.ranger_et_ecrire(b"bonjour"),
            Ok((id, Rangement::DejaLa))
        );
        assert_eq!(GESTES.take(), [], "un bloc intact n'est pas réécrit");
        assert_eq!(
            depot.ranger_et_ecrire(b"autre").unwrap().1,
            Rangement::Nouveau
        );
        assert_eq!(nombre_de_blocs(&d.chemin("depot")), 2);
        assert_eq!(depot.lire(&id).unwrap(), b"bonjour");
    }

    #[test]
    fn des_blocs_au_hasard_reviennent_a_l_identique() {
        let d = Dossier::nouveau();
        let mut depot = neuf(&d);
        let mut h = Hasard(10);
        let blocs: Vec<_> = (0..40)
            .map(|_| {
                let n = h.sous(20_000);
                h.octets(n)
            })
            .chain([vec![], vec![0; TAILLE_MAX]])
            .collect();
        let ids: Vec<_> = blocs
            .iter()
            .map(|b| depot.ranger_et_ecrire(b).unwrap().0)
            .collect();
        for (id, bloc) in ids.iter().zip(&blocs) {
            assert_eq!(&depot.lire(id).unwrap(), bloc);
        }
    }

    #[test]
    fn un_bloc_trop_grand_est_refuse() {
        let d = Dossier::nouveau();
        assert!(neuf(&d).ranger_et_ecrire(&vec![0; TAILLE_MAX + 1]).is_err());
    }

    #[test]
    fn chaque_octet_abime_est_detecte_puis_repare() {
        let d = Dossier::nouveau();
        let bloc = Hasard(11).octets(300);
        let (id, _) = neuf(&d).ranger_et_ecrire(&bloc).unwrap();
        let depot = rouvrir(&d);
        let fichier = depot.chemin_du_bloc(&id);
        let sain = fs::read(&fichier).unwrap();
        let abime = |octets: &[u8], quoi: &str| {
            fs::write(&fichier, octets).unwrap();
            let r = depot.lire(&id);
            assert!(matches!(r, Err(Erreur::Abime { .. })), "{quoi} : {r:?}");
        };
        for i in 0..sain.len() {
            let mut faux = sain.clone();
            faux[i] ^= 1 << (i % 8);
            abime(&faux, &format!("octet {i} changé"));
            abime(&sain[..i], &format!("coupé à {i}"));
        }
        abime(&[&sain[..], b"x"].concat(), "allongé");
        // Ranger à nouveau le même bloc le remet en état.
        let mut depot = rouvrir(&d);
        assert_eq!(depot.ranger_et_ecrire(&bloc), Ok((id, Rangement::Repare)));
        assert_eq!(depot.lire(&id).unwrap(), bloc);
    }

    #[test]
    fn un_bloc_a_la_place_d_un_autre_est_refuse() {
        let d = Dossier::nouveau();
        let mut depot = neuf(&d);
        let (a, _) = depot.ranger_et_ecrire(b"premier").unwrap();
        let (b, _) = depot.ranger_et_ecrire(b"second").unwrap();
        fs::copy(depot.chemin_du_bloc(&a), depot.chemin_du_bloc(&b)).unwrap();
        assert!(matches!(depot.lire(&b), Err(Erreur::Abime { .. })));
    }

    #[test]
    fn rien_n_est_lisible_sans_le_mot_de_passe() {
        let d = Dossier::nouveau();
        let bloc = b"un texte bien reconnaissable".repeat(100);
        let (id, _) = neuf(&d).ranger_et_ecrire(&bloc).unwrap();
        let fichier = fs::read(rouvrir(&d).chemin_du_bloc(&id)).unwrap();
        assert!(!fichier.windows(8).any(|f| bloc.windows(8).any(|b| f == b)));
        // Le nom du bloc n'est pas l'empreinte publique, que n'importe qui saurait calculer.
        let publique: [u8; 32] = <blake2::Blake2b256 as blake2::Digest>::digest(&bloc).into();
        assert_ne!(id.0, publique);
        assert_eq!(
            Depot::ouvrir(&d.chemin("depot"), b"un autre mot de passe").unwrap_err(),
            Erreur::MotDePasse
        );
    }

    #[test]
    fn une_creation_coupee_n_est_pas_un_depot() {
        let d = Dossier::nouveau();
        neuf(&d);
        fs::remove_file(d.chemin("depot/config")).unwrap();
        assert!(matches!(
            Depot::ouvrir(&d.chemin("depot"), MDP),
            Err(Erreur::Refus(_))
        ));
    }

    #[test]
    fn changer_de_mot_de_passe_garde_les_blocs_et_ferme_l_ancien() {
        let d = Dossier::nouveau();
        let chemin = d.chemin("depot/config");
        let mut depot = neuf(&d);
        let (id, _) = depot.ranger_et_ecrire(b"bonjour").unwrap();
        let avant = fs::read(&chemin).unwrap();
        GESTES.take();
        depot
            .changer_mot_de_passe(b"un tout nouveau", &crypto::ESSAI)
            .unwrap();
        // Le nom du nouveau `config` est sur le disque avant de dire que c'est fait, et rien d'autre n'a bougé.
        let gestes = GESTES.take();
        assert_eq!(
            gestes[2..],
            [
                Geste::Renomme(chemin.clone()),
                Geste::Synchronise(d.chemin("depot"))
            ]
        );
        let refus = Depot::ouvrir(&d.chemin("depot"), MDP).unwrap_err();
        assert_eq!(refus, Erreur::MotDePasse);
        let depot = Depot::ouvrir(&d.chemin("depot"), b"un tout nouveau").unwrap();
        assert_eq!(depot.lire(&id).unwrap(), b"bonjour");
        // Un sel neuf : deux `config` du même dépôt ne se ressemblent pas.
        assert_ne!(avant[20..36], fs::read(&chemin).unwrap()[20..36]);
    }

    #[test]
    fn changer_de_mot_de_passe_attend_les_autres_commandes() {
        let d = Dossier::nouveau();
        let depot = neuf(&d);
        let autre = rouvrir(&d);
        let r = depot.changer_mot_de_passe(b"un tout nouveau", &crypto::ESSAI);
        assert!(matches!(r, Err(Erreur::Refus(_))), "{r:?}");
        drop(autre);
        rouvrir(&d); // l'ancien mot de passe ouvre toujours : rien n'a changé
    }

    /// Le travail du processus qu'on tue. `#[ignore]` : il ne tourne que lancé par le test suivant.
    #[test]
    #[ignore = "lancé par une_coupure_pendant_le_changement_laisse_un_mot_de_passe"]
    fn enfant_qui_change_le_mot_de_passe() {
        let chemin = std::env::var("GRENIER_ESSAI_DEPOT").unwrap();
        Depot::ouvrir(Path::new(&chemin), MDP)
            .unwrap()
            .changer_mot_de_passe(b"un tout nouveau", &crypto::ESSAI)
            .unwrap();
    }

    #[test]
    fn une_coupure_pendant_le_changement_laisse_un_mot_de_passe() {
        for n in 1.. {
            let d = Dossier::nouveau();
            let (id, _) = neuf(&d).ranger_et_ecrire(b"bonjour").unwrap();
            // nosemgrep: rust.lang.security.current-exe.current-exe
            let sortie = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    "depot::tests::enfant_qui_change_le_mot_de_passe",
                    "--ignored",
                ])
                .env("GRENIER_ESSAI_DEPOT", d.chemin("depot"))
                .env("GRENIER_ESSAI_ARRET", n.to_string())
                .output()
                .unwrap();
            let ouvrir = |mdp: &[u8]| Depot::ouvrir(&d.chemin("depot"), mdp);
            let (ancien, nouveau) = (ouvrir(MDP), ouvrir(b"un tout nouveau"));
            assert!(ancien.is_ok() != nouveau.is_ok(), "arrêt {n}");
            assert_eq!(ancien.or(nouveau).unwrap().lire(&id).unwrap(), b"bonjour");
            if sortie.status.success() {
                assert_eq!(n, 8, "nombre d'instants essayés");
                return;
            }
        }
    }

    /// Un changement coupé laisse dans `tmp/` un `config` complet, qui ouvre le dépôt avec le mot de passe
    /// abandonné. Le changement suivant doit l'effacer : après lui, un seul mot de passe ouvre.
    #[test]
    fn un_changement_coupe_ne_laisse_pas_de_second_mot_de_passe() {
        let d = Dossier::nouveau();
        let depot = neuf(&d);
        let abandonne = crypto::sceller_config(&depot.cles, b"abandonne", &crypto::ESSAI).unwrap();
        let reste = d.chemin("depot/tmp").join("0a".repeat(16));
        fs::write(&reste, abandonne).unwrap();
        depot
            .changer_mot_de_passe(b"un tout nouveau", &crypto::ESSAI)
            .unwrap();
        assert!(!reste.exists());
    }

    #[test]
    fn creer_refuse_un_dossier_existant() {
        let d = Dossier::nouveau();
        assert!(Depot::creer(&d.0, MDP, &crypto::ESSAI).is_err());
    }

    #[test]
    fn synchroniser_couvre_aussi_les_blocs_deja_la() {
        // Un bloc trouvé en place vient peut-être d'une sauvegarde coupée avant le `fsync` du dossier.
        let d = Dossier::nouveau();
        let (id, _) = neuf(&d).ranger_et_ecrire(b"bloc").unwrap();
        let mut depot = rouvrir(&d);
        depot.ranger_et_ecrire(b"bloc").unwrap();
        GESTES.take();
        depot.synchroniser().unwrap();
        let dossier = depot.chemin_du_bloc(&id).parent().unwrap().to_path_buf();
        assert_eq!(GESTES.take(), [Geste::Synchronise(dossier)]);
    }

    #[test]
    fn un_lot_est_ecrit_en_entier_et_dans_l_ordre() {
        let d = Dossier::nouveau();
        let mut depot = neuf(&d);
        GESTES.take();
        // Un lot plein part tout seul ; les 3 blocs suivants attendent `synchroniser`.
        for i in 0..LOT {
            assert_eq!(depot.fichiers_de_blocs().unwrap(), [] as [PathBuf; 0]);
            depot.ranger(&i.to_le_bytes()).unwrap();
        }
        assert_eq!(depot.fichiers_de_blocs().unwrap().len(), LOT);
        for i in LOT..LOT + 3 {
            depot.ranger(&i.to_le_bytes()).unwrap();
        }
        assert_eq!(depot.fichiers_de_blocs().unwrap().len(), LOT);
        depot.synchroniser().unwrap();
        let blocs = depot.fichiers_de_blocs().unwrap();
        assert_eq!(blocs.len(), LOT + 3);
        // Chaque bloc a eu son `fsync`, puis son nom, puis celui de son dossier.
        let gestes = GESTES.take();
        let tmp = d.chemin("depot/tmp");
        let ecrits = |g: &&Geste| matches!(g, Geste::Synchronise(p) if p.starts_with(&tmp));
        assert_eq!(gestes.iter().filter(ecrits).count(), LOT + 3);
        for bloc in blocs {
            let ou = |g: Geste| gestes.iter().rposition(|x| *x == g).unwrap();
            let dossier = Geste::Synchronise(bloc.parent().unwrap().into());
            assert!(ou(Geste::Renomme(bloc.clone())) < ou(dossier));
        }
    }

    /// Un disque qui refuse une écriture : l'erreur arrive jusqu'à l'appelant, et rien n'est oublié.
    #[test]
    fn un_echec_dans_le_lot_n_est_pas_perdu() {
        let d = Dossier::nouveau();
        let mut depot = neuf(&d);
        let ids: Vec<_> = (0..5u8).map(|i| depot.ranger(&[i]).unwrap().0).collect();
        // Un dossier plein à la place du troisième bloc : `rename` échouera pour lui seul.
        let obstacle = depot.chemin_du_bloc(&ids[2]);
        fs::create_dir_all(obstacle.join("plein")).unwrap();
        assert!(depot.deposer_sauvegarde("s", b"liste").is_err());
        assert_eq!(depot.sauvegardes().unwrap(), [] as [String; 0]);
        fs::rename(&obstacle, d.chemin("cote")).unwrap();
        depot.deposer_sauvegarde("s", b"liste").unwrap();
        for (i, id) in ids.iter().enumerate() {
            assert_eq!(rouvrir(&d).lire(id).unwrap(), [i as u8]);
        }
    }

    /// Le travail du processus qu'on tue. `#[ignore]` : il ne tourne que lancé par le test suivant.
    #[test]
    #[ignore = "lancé par une_coupure_ne_perd_rien"]
    fn enfant_qui_range() {
        let mut depot = Depot::ouvrir(
            Path::new(&std::env::var("GRENIER_ESSAI_DEPOT").unwrap()),
            MDP,
        )
        .unwrap();
        depot.ranger_et_ecrire(b"nouveau bloc").unwrap();
        depot.synchroniser().unwrap();
    }

    #[test]
    fn une_coupure_ne_perd_rien() {
        for n in 1.. {
            let d = Dossier::nouveau();
            let mut depot = neuf(&d);
            let (ancien, _) = depot.ranger_et_ecrire(b"ancien bloc").unwrap();
            // On relance ce même programme de test, réduit à `enfant_qui_range`, et il meurt au n-ième instant.
            // Aucun enjeu de sécurité : le test ne fait que se relancer lui-même.
            // nosemgrep: rust.lang.security.current-exe.current-exe
            let sortie = Command::new(std::env::current_exe().unwrap())
                .args(["--exact", "depot::tests::enfant_qui_range", "--ignored"])
                .env("GRENIER_ESSAI_DEPOT", d.chemin("depot"))
                .env("GRENIER_ESSAI_ARRET", n.to_string())
                .output()
                .unwrap();
            // Après la « coupure » : l'ancien bloc est intact, le nouveau est entier ou absent, jamais abîmé.
            let mut depot = rouvrir(&d);
            assert_eq!(depot.lire(&ancien).unwrap(), b"ancien bloc");
            let (id, suite) = depot.ranger_et_ecrire(b"nouveau bloc").unwrap();
            assert_ne!(suite, Rangement::Repare, "arrêt {n}");
            assert_eq!(depot.lire(&id).unwrap(), b"nouveau bloc");
            if sortie.status.success() {
                // Le travail a fini avant l'arrêt demandé : tous les instants ont été essayés.
                assert_eq!(n, 7, "nombre d'instants essayés");
                return;
            }
        }
    }
}

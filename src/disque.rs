//! Les gestes sur le disque qui doivent résister à une coupure de courant (V0.1).
//! Utilisé par : `depot.rs`.
//! Ne sait rien des blocs ni du chiffrement : il écrit et lit des octets.
//!
//! La recette d'une écriture sûre :
//!   1. écrire tout le contenu dans un fichier temporaire ;
//!   2. `fsync` ce fichier : attendre que le contenu soit vraiment sur le disque ;
//!   3. `rename` vers le nom final : une seule opération, le nom désigne l'ancien fichier ou le nouveau ;
//!   4. `fsync` le dossier : attendre que le nom lui-même soit sur le disque.
//!
//! Sans l'étape 2, une coupure peut laisser le bon nom sur un fichier vide.

use std::fs::{self, File, OpenOptions};
use std::io::{Read, Write};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

use crate::erreur::Erreur;

/// Remplit `N` octets avec le hasard du système.
/// Erreur si le système n'en fournit pas : on s'arrête, plutôt que de continuer avec du prévisible.
pub fn hasard<const N: usize>() -> Result<[u8; N], Erreur> {
    let mut octets = [0; N];
    getrandom::fill(&mut octets)
        .map_err(|_| Erreur::Refus("le système ne fournit pas de hasard".into()))?;
    Ok(octets)
}

/// Étapes 1 à 3 de la recette : `cible` contient ensuite exactement `octets`, ou n'a pas changé.
/// `tmp` : le dossier des écritures en cours, sur le même disque que la cible (sinon `rename` échoue).
/// L'étape 4 est laissée à l'appelant (`synchroniser_dossier`) : il peut la faire une fois pour cent blocs.
pub fn deposer(tmp: &Path, cible: &Path, octets: &[u8]) -> Result<(), Erreur> {
    // Un nom au hasard, et pas le numéro du processus : dans un conteneur il vaut toujours 1, et un reste
    // d'une coupure bloquerait toutes les écritures suivantes.
    let temporaire = tmp.join(format!("{:032x}", u128::from_le_bytes(hasard()?)));
    let resultat = ecrire(&temporaire, octets).and_then(|()| {
        fs::rename(&temporaire, cible).map_err(Erreur::systeme("renommer vers", cible))
    });
    if resultat.is_err() {
        // Disque plein, par exemple : on ne laisse pas traîner le temporaire. S'il ne s'efface pas non
        // plus, il ne gêne personne : son nom ne resservira pas.
        let _ = fs::remove_file(&temporaire);
    }
    resultat?;
    noter(Geste::Renomme(cible.into()));
    etape();
    Ok(())
}

/// `deposer` pour plusieurs fichiers à la fois, un fil chacun (V0.7). Au retour sans erreur, tous sont en place.
/// Pourquoi : chaque `fsync` attend le disque quelques millisecondes, mais le disque en traite beaucoup ensemble.
/// Chaque fichier garde sa propre recette, dans le même ordre : une coupure n'a rien de nouveau à casser.
pub fn deposer_ensemble(tmp: &Path, lot: &[(PathBuf, Vec<u8>)]) -> Result<(), Erreur> {
    // `scope` : les fils empruntent `lot` sans copie, et ont tous fini avant qu'on en sorte.
    std::thread::scope(|portee| {
        let mut fils = Vec::new();
        for (cible, octets) in lot {
            let travail = move || (deposer(tmp, cible, octets), gestes_du_fil());
            let fil = std::thread::Builder::new()
                .spawn_scoped(portee, travail)
                .map_err(Erreur::systeme("lancer un fil pour écrire", cible))?;
            fils.push(fil);
        }
        let mut resultat = Ok(());
        for fil in fils {
            let (r, gestes) = fil.join().expect("`deposer` ne panique pas");
            gestes.into_iter().for_each(noter);
            resultat = resultat.and(r); // la première erreur suffit
        }
        resultat
    })
}

/// Étapes 1 et 2 : un nouveau fichier, lisible par moi seul, dont le contenu est sur le disque au retour.
fn ecrire(chemin: &Path, octets: &[u8]) -> Result<(), Erreur> {
    let echec = || Erreur::systeme("écrire", chemin);
    // `create_new` : refuse un nom déjà pris, même par un lien symbolique posé là pour nous détourner.
    let mut fichier = OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(chemin)
        .map_err(echec())?;
    etape();
    // En deux moitiés, pour que les tests puissent couper le courant au milieu.
    let (debut, fin) = octets.split_at(octets.len() / 2);
    fichier.write_all(debut).map_err(echec())?;
    etape();
    fichier.write_all(fin).map_err(echec())?;
    etape();
    synchroniser(&fichier, chemin)?;
    etape();
    Ok(())
}

/// Efface un fichier. Sûr contre une coupure seulement après `synchroniser_dossier` sur son dossier.
pub fn effacer(chemin: &Path) -> Result<(), Erreur> {
    fs::remove_file(chemin).map_err(Erreur::systeme("effacer", chemin))?;
    noter(Geste::Efface(chemin.into()));
    etape();
    Ok(())
}

/// Étape 4 : attend que les noms ajoutés dans ce dossier soient sur le disque.
pub fn synchroniser_dossier(chemin: &Path) -> Result<(), Erreur> {
    let dossier = File::open(chemin).map_err(Erreur::systeme("ouvrir", chemin))?;
    synchroniser(&dossier, chemin)?;
    etape();
    Ok(())
}

/// Le seul endroit qui appelle `fsync` (`sync_all`), pour un fichier comme pour un dossier.
fn synchroniser(ouvert: &File, chemin: &Path) -> Result<(), Erreur> {
    ouvert
        .sync_all()
        .map_err(Erreur::systeme("synchroniser", chemin))?;
    noter(Geste::Synchronise(chemin.into()));
    Ok(())
}

/// Ouvre un fichier ordinaire en lecture, sans suivre un lien symbolique posé à sa place.
/// `O_NONBLOCK` : un tube posé là ferait attendre pour toujours ; il est ouvert tout de suite puis refusé.
pub fn ouvrir_ordinaire(chemin: &Path) -> std::io::Result<File> {
    let fichier = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(chemin)?;
    // Vérifié sur le fichier OUVERT, pas sur le chemin : personne ne peut l'échanger entre-temps.
    if !fichier.metadata()?.is_file() {
        return Err(std::io::ErrorKind::InvalidInput.into());
    }
    Ok(fichier)
}

/// Lit un fichier entier, refusé s'il dépasse `borne` octets : un fichier démesuré ne remplit pas la mémoire.
/// `Ok(None)` : le fichier n'existe pas.
pub fn lire(chemin: &Path, borne: u64) -> Result<Option<Vec<u8>>, Erreur> {
    let fichier = match ouvrir_ordinaire(chemin) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        r => r.map_err(Erreur::systeme("ouvrir", chemin))?,
    };
    let mut octets = Vec::new();
    // Un octet de plus que la borne : s'il arrive, le fichier est trop grand.
    fichier
        .take(borne + 1)
        .read_to_end(&mut octets)
        .map_err(Erreur::systeme("lire", chemin))?;
    if octets.len() as u64 > borne {
        return Err(Erreur::Abime {
            quoi: format!("{chemin:?}"),
            raison: "plus grand que permis",
        });
    }
    Ok(Some(octets))
}

/// Point d'arrêt des TESTS : chaque appel est un instant où le courant pourrait manquer.
/// Avec `GRENIER_ESSAI_ARRET=n`, le processus meurt au n-ième appel, sans rien nettoyer (`abort`).
/// Absent du binaire `--release` : `scripts/verifier.sh` le contrôle.
#[cfg(debug_assertions)]
fn etape() {
    use std::sync::atomic::{AtomicUsize, Ordering};
    static NUMERO: AtomicUsize = AtomicUsize::new(1);
    if let Ok(n) = std::env::var("GRENIER_ESSAI_ARRET")
        && n == NUMERO.fetch_add(1, Ordering::SeqCst).to_string()
    {
        std::process::abort();
    }
}
#[cfg(not(debug_assertions))]
fn etape() {}

/// Ce que les tests retiennent, pour vérifier l'ORDRE des gestes. Tuer un processus ne vide pas la mémoire
/// du noyau : un `fsync` oublié ne se verrait pas autrement.
#[cfg_attr(not(test), allow(dead_code))]
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Geste {
    Synchronise(PathBuf),
    Renomme(PathBuf),
    Efface(PathBuf),
}

#[cfg(test)]
thread_local! {
    /// Un journal par fil : les tests tournent en parallèle.
    pub static GESTES: std::cell::RefCell<Vec<Geste>> = const { std::cell::RefCell::new(Vec::new()) };
}
#[cfg(test)]
fn noter(geste: Geste) {
    GESTES.with_borrow_mut(|g| g.push(geste));
}
#[cfg(not(test))]
fn noter(_: Geste) {}

/// Les gestes retenus par ce fil, pour les rendre à celui qui l'a lancé.
fn gestes_du_fil() -> Vec<Geste> {
    #[cfg(test)]
    return GESTES.take();
    #[cfg(not(test))]
    Vec::new()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::essai::Dossier;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn deposer_remplace_en_600_sans_laisser_de_temporaire() {
        let d = Dossier::nouveau();
        let cible = d.chemin("cible");
        fs::write(&cible, "ancien").unwrap();
        deposer(&d.0, &cible, b"nouveau").unwrap();
        assert_eq!(fs::read(&cible).unwrap(), b"nouveau");
        let droits = fs::metadata(&cible).unwrap().permissions().mode() & 0o777;
        assert_eq!(droits, 0o600);
        assert_eq!(fs::read_dir(&d.0).unwrap().count(), 1);
    }

    #[test]
    fn un_echec_ne_laisse_pas_de_temporaire() {
        let d = Dossier::nouveau();
        fs::create_dir_all(d.chemin("cible/pleine")).unwrap();
        assert!(deposer(&d.0, &d.chemin("cible"), b"x").is_err());
        assert_eq!(fs::read_dir(&d.0).unwrap().count(), 1);
    }

    #[test]
    fn le_contenu_est_synchronise_avant_le_changement_de_nom() {
        let d = Dossier::nouveau();
        let cible = d.chemin("cible");
        GESTES.take();
        deposer(&d.0, &cible, b"x").unwrap();
        let gestes = GESTES.take();
        assert!(matches!(&gestes[0], Geste::Synchronise(p) if p.parent() == Some(&d.0)));
        assert_eq!(gestes[1..], [Geste::Renomme(cible)]);
    }

    #[test]
    fn lire_refuse_lien_tube_dossier_et_fichier_trop_grand() {
        let d = Dossier::nouveau();
        fs::write(d.chemin("vrai"), "12345").unwrap();
        std::os::unix::fs::symlink(d.chemin("vrai"), d.chemin("lien")).unwrap();
        crate::essai::tube(&d.chemin("tube"));
        assert!(lire(&d.chemin("lien"), 10).is_err());
        assert!(lire(&d.chemin("tube"), 10).is_err());
        assert!(lire(&d.0, 10).is_err());
        assert!(lire(&d.chemin("vrai"), 4).is_err());
        assert_eq!(lire(&d.chemin("vrai"), 5), Ok(Some(b"12345".to_vec())));
        assert_eq!(lire(&d.chemin("absent"), 5), Ok(None));
    }
}

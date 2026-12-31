//! La promesse de `FORMAT.md` : un dépôt déjà écrit se lira toujours.
//! `tests/temoin` a été écrit par les VRAIES V0.3 (première sauvegarde) et V0.8 (seconde, nommée `essai`), avec de
//! faux fichiers et un mot de passe public. Si un test casse ici, ne refais pas le témoin : le code a cessé de
//! lire les vieux dépôts, c'est lui qu'il faut corriger.

use std::ffi::OsStr;
use std::fs;
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use grenier::depot::Depot;
use grenier::sauvegarde::{lire_liste, restaurer, sauvegarder, verifier};

const TEMOIN: &str = "tests/temoin";
const MDP: &[u8] = b"mot de passe fictif";

/// Un dossier temporaire effacé à la fin du test.
struct Dossier(PathBuf);
impl Dossier {
    fn nouveau(nom: &str) -> Dossier {
        // Sûr ici : seulement de fausses données, et `create_dir` refuse un nom déjà pris.
        // nosemgrep: rust.lang.security.temp-dir.temp-dir
        let chemin = std::env::temp_dir().join(format!("grenier-{nom}-{}", std::process::id()));
        fs::create_dir(&chemin).unwrap();
        Dossier(chemin)
    }
}
impl Drop for Dossier {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

/// Le contenu de `gros.bin`, assez grand pour faire trois blocs : une suite calculée, toujours la même.
fn gros() -> Vec<u8> {
    let mut x = 1u64;
    let suivant = |_| {
        x = x.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
        (x >> 56) as u8
    };
    (0..700_000).map(suivant).collect()
}

#[test]
fn le_depot_temoin_se_relit() {
    let d = Dossier::nouveau("temoin");
    let depot = Depot::ouvrir(Path::new(TEMOIN), MDP).unwrap();
    let v = verifier(&depot).unwrap();
    assert_eq!(v.problemes, [] as [String; 0]);
    assert_eq!((v.sauvegardes, v.blocs, v.inutilises), (2, 6, 0));

    let noms = depot.sauvegardes().unwrap();
    for (nom, origine, texte) in [
        (&noms[0], "\"/documents\"", "première version\n"),
        (&noms[1], "essai : \"/documents\"", "deuxième version\n"),
    ] {
        assert_eq!(lire_liste(&depot, nom).unwrap().origine(), origine);
        let retour = d.0.join(nom);
        assert_eq!(restaurer(&depot, nom, &retour), Ok(vec![]));
        assert_eq!(fs::read_to_string(retour.join("a.txt")).unwrap(), texte);
        assert!(fs::read(retour.join("gros.bin")).unwrap() == gros());
        assert_eq!(fs::read(retour.join("sous/vide")).unwrap(), b"");
        let bizarre = OsStr::from_bytes(b"sous/pas utf8 \xff");
        assert_eq!(fs::read(retour.join(bizarre)).unwrap(), b"nom bizarre\n");
        let cible = fs::read_link(retour.join("sous/lien")).unwrap();
        assert_eq!(cible, Path::new("../a.txt"));
        for (chemin, droits) in [("a.txt", 0o640), ("sous/vide", 0o400), ("sous", 0o750)] {
            let infos = fs::metadata(retour.join(chemin)).unwrap();
            assert_eq!(infos.mode() & 0o777, droits, "{chemin}");
            let date = (infos.mtime(), infos.mtime_nsec());
            assert_eq!(date, (1_700_000_000, 123_456_789), "{chemin}");
        }
    }
}

/// Lire ne suffit pas : si la découpe ou les empreintes changeaient, tout serait réécrit à la sauvegarde suivante.
#[test]
fn sauvegarder_dans_le_temoin_ne_coute_aucun_bloc() {
    let d = Dossier::nouveau("temoin-suite");
    let copie = d.0.join("depot");
    copier(Path::new(TEMOIN), &copie);
    fs::create_dir_all(copie.join("tmp")).unwrap(); // git ne garde pas les dossiers vides
    let mut depot = Depot::ouvrir(&copie, MDP).unwrap();
    let nom = depot.sauvegardes().unwrap().pop().unwrap();
    let retour = d.0.join("retour");
    assert_eq!(restaurer(&depot, &nom, &retour), Ok(vec![]));
    let b = sauvegarder(&mut depot, &retour, None).unwrap();
    assert_eq!((b.fichiers, b.blocs_nouveaux, b.blocs_repares), (4, 0, 0));
}

/// Copie un dossier et son contenu.
fn copier(source: &Path, cible: &Path) {
    fs::create_dir(cible).unwrap();
    for e in fs::read_dir(source).unwrap() {
        let e = e.unwrap();
        let ici = cible.join(e.file_name());
        if e.file_type().unwrap().is_dir() {
            copier(&e.path(), &ici);
        } else {
            fs::copy(e.path(), ici).unwrap();
        }
    }
}

//! Essais du vrai programme, lancé comme un utilisateur le ferait.
//! Toujours dans un dossier temporaire, avec de faux fichiers et un faux mot de passe.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

/// Un dossier temporaire effacé à la fin du test.
struct Dossier(std::path::PathBuf);
impl Dossier {
    fn nouveau(nom: &str) -> Dossier {
        // Sûr ici : seulement de fausses données, et `create_dir` refuse un nom déjà pris.
        // nosemgrep: rust.lang.security.temp-dir.temp-dir
        let chemin = std::env::temp_dir().join(format!("grenier-{nom}-{}", std::process::id()));
        std::fs::create_dir(&chemin).unwrap();
        Dossier(chemin)
    }
}
impl Drop for Dossier {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Lance `grenier` dans `dossier` et lui envoie `saisie` sur l'entrée standard.
fn grenier(dossier: &Path, arguments: &[&str], saisie: &str) -> Output {
    let mut enfant = Command::new(env!("CARGO_BIN_EXE_grenier"))
        .args(arguments)
        .current_dir(dossier)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    // L'erreur est ignorée : un programme qui refuse la commande n'attend pas la saisie.
    let _ = enfant.stdin.take().unwrap().write_all(saisie.as_bytes());
    enfant.wait_with_output().unwrap()
}

#[test]
fn creer_refuse_les_mauvaises_saisies() {
    let d = Dossier::nouveau("saisies");
    let creer = ["--mot-de-passe-stdin", "creer", "depot"];
    for saisie in [
        "trop court\ntrop court\n",
        "mot de passe fictif\nmot de passe different\n",
        "",
    ] {
        let r = grenier(&d.0, &creer, saisie);
        assert_eq!(r.status.code(), Some(2), "{saisie:?}");
        assert!(!d.0.join("depot").exists());
        assert!(!String::from_utf8_lossy(&r.stderr).contains("fictif"));
    }
}

#[test]
fn le_mot_de_passe_n_est_jamais_accepte_en_argument() {
    let d = Dossier::nouveau("argument");
    for arguments in [
        &["creer", "depot", "mot de passe fictif"][..],
        &["creer", "depot", "--mot-de-passe", "mot de passe fictif"],
        &["creer", "depot", "--mot-de-passe-stdin"],
        &[],
    ] {
        let r = grenier(&d.0, arguments, "");
        assert_eq!(r.status.code(), Some(1), "{arguments:?}");
        assert!(!d.0.join("depot").exists());
    }
}

/// Un nom mal écrit est refusé avant même de demander le mot de passe.
#[test]
fn un_mauvais_nom_de_sauvegarde_est_refuse() {
    let d = Dossier::nouveau("nom");
    for (suite, code) in [
        (&["--nom", ""][..], 2),
        (&["--nom", "deux mots"], 2),
        (&["--nom", "--effacer"], 2),
        (&["--nom"], 1),
        (&["-nom", "homelab"], 1),
        (&["--nom", "homelab", "x"], 1),
    ] {
        let r = grenier(&d.0, &[&["sauvegarder", "depot", "."], suite].concat(), "");
        assert_eq!(r.status.code(), Some(code), "{suite:?}");
        let texte = String::from_utf8_lossy(&r.stderr);
        assert_eq!(texte.contains("nom de sauvegarde"), code == 2, "{texte}");
    }
}

/// Le tour complet, avec le vrai programme et ses vrais réglages : créer, sauvegarder, lister, vérifier,
/// abîmer, restaurer, changer le mot de passe. Neuf calculs d'Argon2id, donc une vingtaine de secondes.
#[test]
fn le_tour_complet_avec_les_vrais_reglages() {
    let d = Dossier::nouveau("tour");
    std::fs::create_dir(d.0.join("source")).unwrap();
    std::fs::write(d.0.join("source/a"), "bonjour").unwrap();
    std::fs::write(d.0.join("source/b"), "salut").unwrap();
    let lancer = |arguments: &[&str], attendu: i32| {
        let tous = [&["--mot-de-passe-stdin"], arguments].concat();
        let r = grenier(&d.0, &tous, &"mot de passe fictif\n".repeat(2));
        let texte = format!(
            "{}{}",
            String::from_utf8_lossy(&r.stdout),
            String::from_utf8_lossy(&r.stderr)
        );
        assert_eq!(r.status.code(), Some(attendu), "{arguments:?} : {texte}");
        texte
    };
    lancer(&["creer", "depot"], 0);
    let texte = lancer(&["sauvegarder", "depot", "source", "--nom", "essai"], 0);
    assert!(texte.contains("2 fichiers"), "{texte}");
    let texte = lancer(&["lister", "depot"], 0);
    assert!(
        texte.contains("2 fichiers") && texte.contains("essai : "),
        "{texte}"
    );
    assert!(lancer(&["verifier", "depot"], 0).contains("0 problème"));
    lancer(&["restaurer", "depot", "derniere", "retour"], 0);
    assert_eq!(std::fs::read(d.0.join("retour/a")).unwrap(), b"bonjour");
    // Tous les blocs effacés : le programme le dit, et son code de sortie aussi.
    for prefixe in std::fs::read_dir(d.0.join("depot/blocs")).unwrap() {
        for bloc in std::fs::read_dir(prefixe.unwrap().path()).unwrap() {
            std::fs::remove_file(bloc.unwrap().path()).unwrap();
        }
    }
    let texte = lancer(&["restaurer", "depot", "derniere", "retour2"], 2);
    assert!(texte.contains("PAS restauré : \"a\""), "{texte}");
    // Le nouveau mot de passe est protégé par les vrais réglages lui aussi, et l'ancien n'ouvre plus.
    let changer = ["--mot-de-passe-stdin", "mot-de-passe", "depot"];
    let saisie = format!("mot de passe fictif\n{}", "le nouveau, fictif\n".repeat(2));
    let r = grenier(&d.0, &changer, &saisie);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let config = std::fs::read(d.0.join("depot/config")).unwrap();
    assert_eq!(config[8..12], (2u32 * 1024 * 1024).to_le_bytes());
    assert!(lancer(&["lister", "depot"], 2).contains("mot de passe"));
}

/// Le seul autre test avec les vrais réglages d'Argon2id (2 Gio, environ 2 secondes par ouverture).
#[test]
fn creer_un_depot_avec_les_vrais_reglages() {
    let d = Dossier::nouveau("vrais-reglages");
    let mdp = "mot de passe fictif\n".repeat(2);
    let creer = ["--mot-de-passe-stdin", "creer", "depot"];
    let r = grenier(&d.0, &creer, &mdp);
    assert!(r.status.success(), "{}", String::from_utf8_lossy(&r.stderr));
    let config = std::fs::read(d.0.join("depot/config")).unwrap();
    // 2 Gio en Kio, écrits dans `config` : le vrai programme n'utilise pas les réglages faibles des tests.
    assert_eq!(config[8..12], (2u32 * 1024 * 1024).to_le_bytes());
    // Une seconde création au même endroit est refusée, et ne touche à rien.
    assert_eq!(grenier(&d.0, &creer, &mdp).status.code(), Some(2));
    assert_eq!(std::fs::read(d.0.join("depot/config")).unwrap(), config);
}

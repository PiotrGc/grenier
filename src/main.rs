//! Le programme `grenier` : lit les arguments, lance la commande, rend un code de sortie.
//! Utilisé par : Piotr, en ligne de commande. La logique est dans la bibliothèque (`lib.rs`).
//!
//! Codes de sortie : 0 succès ; 1 erreur d'usage (l'aide est affichée) ; 2 toute autre erreur.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use grenier::crypto;
use grenier::decoupe::{Decoupeur, Table};
use grenier::depot::Depot;
use grenier::erreur::Erreur;
use grenier::saisie::{self, Saisie};

const AIDE: &str = "\
usage : grenier [--mot-de-passe-stdin] <commande>

commandes :
  creer <depot>        crée un dépôt vide (mot de passe : 12 caractères au moins, demandé deux fois)
  decouper <fichier>   montre les blocs d'un fichier, sans rien écrire
  aide                 affiche cette aide

--mot-de-passe-stdin : lit le mot de passe sur l'entrée standard, une ligne par question (scripts, tests)
Le mot de passe perdu, tout est perdu. Il n'est jamais accepté en argument.
";

fn main() -> ExitCode {
    // `args_os` et pas `args` : un nom de fichier qui n'est pas de l'UTF-8 ne fait pas paniquer le programme.
    // Semgrep rappelle que le premier argument (le nom du programme) peut mentir : `skip(1)` l'ignore.
    // nosemgrep: rust.lang.security.args-os.args-os
    let mut arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    // Acceptée seulement en tête : plus loin, le même texte est un nom de fichier comme un autre.
    let saisie = if arguments
        .first()
        .is_some_and(|a| a == "--mot-de-passe-stdin")
    {
        arguments.remove(0);
        Saisie::EntreeStandard
    } else {
        Saisie::Terminal
    };
    let mots: Vec<Option<&str>> = arguments.iter().map(|a| a.to_str()).collect();
    let resultat = match mots.as_slice() {
        [Some("aide" | "--aide" | "-h" | "--help")] => io::stdout()
            .write_all(AIDE.as_bytes())
            .map_err(echec_affichage),
        [Some("creer"), _] => creer(saisie, Path::new(&arguments[1])),
        // Le chemin est pris tel quel dans `arguments`, même s'il n'est pas de l'UTF-8.
        [Some("decouper"), _] => decouper(Path::new(&arguments[1])),
        _ => {
            eprint!("{AIDE}");
            return ExitCode::from(1);
        }
    };
    match resultat {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("grenier : {e}");
            ExitCode::from(2)
        }
    }
}

/// Traduit une erreur d'affichage (sortie fermée, par exemple).
fn echec_affichage(e: io::Error) -> Erreur {
    Erreur::systeme("afficher sur", Path::new("la sortie"))(e)
}

/// Crée un dépôt vide, avec les vrais réglages d'Argon2id.
fn creer(saisie: Saisie, chemin: &Path) -> Result<(), Erreur> {
    let mot_de_passe = saisie::nouveau_mot_de_passe(saisie)?;
    Depot::creer(chemin, &mot_de_passe, &crypto::PARAMETRES)?;
    println!("dépôt créé : {chemin:?}");
    Ok(())
}

/// Affiche la position et la taille de chaque bloc du fichier. Sert à voir la découpe, rien d'autre.
/// La table vient d'une clé publique (des zéros) : un vrai dépôt a sa clé secrète, donc d'autres blocs.
fn decouper(chemin: &Path) -> Result<(), Erreur> {
    let table = Table::depuis_cle(&[0; 32]);
    let fichier = File::open(chemin).map_err(Erreur::systeme("ouvrir", chemin))?;
    let mut sortie = io::stdout().lock();
    let (mut debut, mut nombre) = (0, 0);
    for bloc in Decoupeur::nouveau(&table, fichier) {
        let taille = bloc.map_err(Erreur::systeme("lire", chemin))?.len();
        writeln!(
            sortie,
            "bloc {nombre:>5}   début {debut:>12}   {taille:>8} octets"
        )
        .map_err(echec_affichage)?;
        debut += taille;
        nombre += 1;
    }
    writeln!(sortie, "{nombre} blocs, {debut} octets").map_err(echec_affichage)
}

//! Le programme `grenier` : lit les arguments, lance la commande, rend un code de sortie.
//! Utilisé par : Piotr, en ligne de commande. La logique est dans la bibliothèque (`lib.rs`).
//!
//! Codes de sortie : 0 succès ; 1 erreur d'usage (l'aide est affichée) ; 2 toute autre erreur.

use std::ffi::OsString;
use std::fs::File;
use std::io::{self, Write};
use std::path::Path;
use std::process::ExitCode;

use grenier::decoupe::{Decoupeur, Table};

const AIDE: &str = "\
usage : grenier <commande>

commandes :
  decouper <fichier>   montre les blocs d'un fichier, sans rien écrire
  aide                 affiche cette aide
";

fn main() -> ExitCode {
    // `args_os` et pas `args` : un nom de fichier qui n'est pas de l'UTF-8 ne fait pas paniquer le programme.
    // Semgrep rappelle que le premier argument (le nom du programme) peut mentir : `skip(1)` l'ignore.
    // nosemgrep: rust.lang.security.args-os.args-os
    let arguments: Vec<OsString> = std::env::args_os().skip(1).collect();
    let mots: Vec<Option<&str>> = arguments.iter().map(|a| a.to_str()).collect();
    let resultat = match mots.as_slice() {
        [Some("aide" | "--aide" | "-h" | "--help")] => io::stdout().write_all(AIDE.as_bytes()),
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

/// Affiche la position et la taille de chaque bloc du fichier. Sert à voir la découpe, rien d'autre.
/// La table vient d'une clé publique (des zéros) : un vrai dépôt aura sa clé secrète.
fn decouper(chemin: &Path) -> io::Result<()> {
    let table = Table::depuis_cle(&[0; 32]);
    let mut sortie = io::stdout().lock();
    let (mut debut, mut nombre) = (0, 0);
    for bloc in Decoupeur::nouveau(&table, File::open(chemin)?) {
        let taille = bloc?.len();
        writeln!(
            sortie,
            "bloc {nombre:>5}   début {debut:>12}   {taille:>8} octets"
        )?;
        debut += taille;
        nombre += 1;
    }
    writeln!(sortie, "{nombre} blocs, {debut} octets")
}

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
use grenier::manifeste::{Genre, nom_correct};
use grenier::saisie::{self, Saisie};
use grenier::sauvegarde;

const AIDE: &str = "\
usage : grenier [--mot-de-passe-stdin] <commande>

commandes :
  creer <depot>        crée un dépôt vide (mot de passe : 12 caractères au moins, demandé deux fois)
  sauvegarder <depot> <dossier> [--nom <nom>]
                       ajoute une sauvegarde du dossier ; le ménage compte ensemble celles du même nom,
                       même si leurs dossiers sont différents (un dossier par date, par exemple)
  lister <depot>       montre les sauvegardes, de la plus ancienne à la plus récente
  restaurer <depot> <sauvegarde> <destination>
                       refait le dossier dans <destination>, qui ne doit pas exister
                       (<sauvegarde> : un nom donné par `lister`, ou `derniere`)
  verifier <depot>     relit tout le dépôt et dit ce qui est abîmé
  menage <depot> <nombre> [--effacer]
                       garde les <nombre> dernières sauvegardes de chaque nom et, pour celles qui
                       n'ont pas de nom, de chaque dossier d'origine ;
                       montre ce qui est en trop, et ne l'efface qu'avec --effacer
  mot-de-passe <depot> change le mot de passe (l'ancien est demandé d'abord, puis le nouveau deux fois)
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
        [Some("sauvegarder"), _, _] => sauvegarder(
            saisie,
            Path::new(&arguments[1]),
            Path::new(&arguments[2]),
            None,
        ),
        [Some("sauvegarder"), _, _, Some("--nom"), Some(nom)] => sauvegarder(
            saisie,
            Path::new(&arguments[1]),
            Path::new(&arguments[2]),
            Some(nom),
        ),
        [Some("lister"), _] => lister(saisie, Path::new(&arguments[1])),
        [Some("restaurer"), _, Some(nom), _] => restaurer(
            saisie,
            Path::new(&arguments[1]),
            nom,
            Path::new(&arguments[3]),
        ),
        [Some("verifier"), _] => verifier(saisie, Path::new(&arguments[1])),
        [Some("menage"), _, Some(n)] => menage(saisie, Path::new(&arguments[1]), n, false),
        [Some("menage"), _, Some(n), Some("--effacer")] => {
            menage(saisie, Path::new(&arguments[1]), n, true)
        }
        [Some("mot-de-passe"), _] => changer_mot_de_passe(saisie, Path::new(&arguments[1])),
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
    dire(format_args!("dépôt créé : {chemin:?}"))
}

/// Affiche une ligne. Contrairement à `println!`, une sortie fermée donne une erreur et pas une panique.
fn dire(ligne: std::fmt::Arguments) -> Result<(), Erreur> {
    writeln!(io::stdout(), "{ligne}").map_err(echec_affichage)
}

/// Demande le mot de passe et ouvre le dépôt.
fn ouvrir(saisie: Saisie, depot: &Path) -> Result<Depot, Erreur> {
    let mot_de_passe = saisie.demander("Mot de passe du dépôt : ")?;
    Depot::ouvrir(depot, &mot_de_passe)
}

/// Des octets en Mio, plus faciles à lire.
fn mio(octets: u64) -> String {
    format!("{:.1} Mio", octets as f64 / (1024.0 * 1024.0))
}

/// Ajoute une sauvegarde et dit ce qu'elle a coûté.
fn sauvegarder(
    saisie: Saisie,
    depot: &Path,
    source: &Path,
    nom: Option<&str>,
) -> Result<(), Erreur> {
    // Contrôlé avant de demander le mot de passe : une faute de frappe se voit tout de suite.
    if let Some(nom) = nom.filter(|n| !nom_correct(n)) {
        return Err(Erreur::Refus(format!(
            "{nom:?} n'est pas un nom de sauvegarde : 1 à 64 lettres sans accent, chiffres, « . », « _ » ou « - »"
        )));
    }
    let b = sauvegarde::sauvegarder(&mut ouvrir(saisie, depot)?, source, nom)?;
    for chemin in &b.ignores {
        // Sur la sortie d'erreur, pour rester visible même si la sortie normale est redirigée.
        eprintln!("pas sauvegardé (ni fichier, ni dossier, ni lien) : {chemin:?}");
    }
    dire(format_args!("sauvegarde {}", b.nom))?;
    dire(format_args!(
        "  {} fichiers, {} lus ; {} blocs nouveaux, {} ajoutés ; {} blocs réparés ; {} ignorés",
        b.fichiers,
        mio(b.octets),
        b.blocs_nouveaux,
        mio(b.octets_nouveaux),
        b.blocs_repares,
        b.ignores.len()
    ))
}

/// Une ligne par sauvegarde : son nom (la date UTC), sa taille, son origine.
fn lister(saisie: Saisie, depot: &Path) -> Result<(), Erreur> {
    let depot = ouvrir(saisie, depot)?;
    let mut illisibles = 0;
    for nom in depot.sauvegardes()? {
        let liste = match sauvegarde::lire_liste(&depot, &nom) {
            Ok(l) => l,
            // Une sauvegarde abîmée ne cache pas les autres.
            Err(e) => {
                eprintln!("{e}");
                illisibles += 1;
                continue;
            }
        };
        let (mut fichiers, mut octets) = (0, 0u64);
        for e in &liste.entrees {
            if let Genre::Fichier { taille, .. } = e.genre {
                fichiers += 1;
                octets = octets.saturating_add(taille);
            }
        }
        let (origine, taille) = (liste.origine(), mio(octets));
        dire(format_args!(
            "{nom}   {fichiers} fichiers, {taille}   {origine}"
        ))?;
    }
    echouer_si(illisibles, "sauvegarde(s) illisible(s)")
}

/// Refait un dossier sauvegardé, et nomme chaque fichier qui n'a pas pu l'être.
fn restaurer(saisie: Saisie, depot: &Path, nom: &str, destination: &Path) -> Result<(), Erreur> {
    let depot = ouvrir(saisie, depot)?;
    let nom = match nom {
        "derniere" => depot
            .sauvegardes()?
            .pop()
            .ok_or_else(|| Erreur::Refus("aucune sauvegarde dans ce dépôt".into()))?,
        _ => nom.to_string(),
    };
    let rates = sauvegarde::restaurer(&depot, &nom, destination)?;
    for (chemin, raison) in &rates {
        eprintln!("PAS restauré : {chemin:?} ({raison})");
    }
    dire(format_args!("{nom} restaurée dans {destination:?}"))?;
    echouer_si(rates.len(), "fichier(s) non restauré(s)")
}

/// Relit tout le dépôt et montre chaque problème.
fn verifier(saisie: Saisie, depot: &Path) -> Result<(), Erreur> {
    let v = sauvegarde::verifier(&ouvrir(saisie, depot)?)?;
    for probleme in &v.problemes {
        eprintln!("{probleme}");
    }
    dire(format_args!(
        "{} sauvegarde(s), {} blocs relus, {} problème(s) ; {} blocs inutilisés (sans danger)",
        v.sauvegardes,
        v.blocs,
        v.problemes.len(),
        v.inutilises
    ))?;
    echouer_si(v.problemes.len(), "problème(s) dans le dépôt")
}

/// Montre les sauvegardes en trop, et les efface si `effacer`.
fn menage(saisie: Saisie, depot: &Path, garder: &str, effacer: bool) -> Result<(), Erreur> {
    // Lu avant de demander le mot de passe : une faute de frappe se voit tout de suite.
    let garder = garder.parse().map_err(|_| {
        Erreur::Refus(format!(
            "{garder:?} n'est pas un nombre de sauvegardes à garder"
        ))
    })?;
    let m = sauvegarde::menage(ouvrir(saisie, depot)?, garder, effacer)?;
    let verdict = if effacer { "effacée" } else { "en trop" };
    for nom in &m.gardees {
        dire(format_args!("gardée    {nom}   {}", m.origines[nom]))?;
    }
    for nom in &m.effacees {
        dire(format_args!("{verdict}   {nom}   {}", m.origines[nom]))?;
    }
    dire(format_args!(
        "{} sauvegarde(s), {} blocs ({}) et {} reste(s) d'écritures coupées {}",
        m.effacees.len(),
        m.blocs,
        mio(m.octets),
        m.restes,
        if effacer {
            "effacés"
        } else {
            "en trop ; rien n'est effacé sans --effacer"
        }
    ))
}

/// Change le mot de passe. L'ancien est vérifié avant de demander le nouveau.
fn changer_mot_de_passe(saisie: Saisie, chemin: &Path) -> Result<(), Erreur> {
    let depot = ouvrir(saisie, chemin)?;
    let nouveau = saisie::nouveau_mot_de_passe(saisie)?;
    depot.changer_mot_de_passe(&nouveau, &crypto::PARAMETRES)?;
    dire(format_args!(
        "mot de passe changé. Une ancienne copie de `config` s'ouvre toujours avec l'ancien : remplace-la"
    ))
}

/// Une erreur si `nombre` n'est pas nul : le code de sortie doit prévenir un script, pas seulement l'écran.
fn echouer_si(nombre: usize, quoi: &str) -> Result<(), Erreur> {
    match nombre {
        0 => Ok(()),
        n => Err(Erreur::Refus(format!("{n} {quoi}"))),
    }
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

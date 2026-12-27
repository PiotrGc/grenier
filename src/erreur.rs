//! Les erreurs de grenier, en un seul type.
//! Utilisé par : tous les modules, et `main.rs` qui affiche le message.

use std::fmt;
use std::io;
use std::path::{Path, PathBuf};

/// Tout ce qui peut mal tourner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Erreur {
    /// Quelque chose du dépôt est absent, abîmé ou modifié : `quoi` dit lequel, `raison` pourquoi.
    Abime { quoi: String, raison: &'static str },
    /// Les clés du dépôt n'ont pas pu être déchiffrées. Mauvais mot de passe ou fichier `config` abîmé : le
    /// chiffrement authentifié ne permet pas de savoir lequel des deux.
    MotDePasse,
    /// Une demande refusée exprès (le dossier existe déjà, un chemin dangereux…).
    Refus(String),
    /// Le système a refusé une opération : `action` sur `chemin`, et ce qu'il a répondu.
    Systeme {
        action: &'static str,
        chemin: PathBuf,
        genre: io::ErrorKind,
    },
}

impl Erreur {
    /// Fabrique le traducteur d'une erreur du système, à donner à `map_err` :
    /// `File::open(p).map_err(Erreur::systeme("ouvrir", p))?`.
    /// `impl FnOnce` : la fonction rend une autre fonction, appelée seulement s'il y a une erreur.
    pub fn systeme(action: &'static str, chemin: &Path) -> impl FnOnce(io::Error) -> Erreur {
        move |e| Erreur::Systeme {
            action,
            chemin: chemin.to_path_buf(),
            genre: e.kind(),
        }
    }
}

impl fmt::Display for Erreur {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Erreur::Abime { quoi, raison } => write!(f, "{quoi} : {raison}"),
            Erreur::MotDePasse => write!(f, "mot de passe incorrect, ou fichier config abîmé"),
            Erreur::Refus(raison) => write!(f, "{raison}"),
            // `{:?}` sur le chemin : les retours à la ligne et les codes de terminal cachés dans un nom de
            // fichier sont échappés. Un nom piégé ne peut donc pas falsifier l'affichage.
            Erreur::Systeme {
                action,
                chemin,
                genre,
            } => write!(f, "{action} {chemin:?} : {genre}"),
        }
    }
}

impl std::error::Error for Erreur {}

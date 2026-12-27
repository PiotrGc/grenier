//! La saisie du mot de passe (V0.2). Reprise de `coffre`, où elle est écrite et testée.
//! Utilisé par : `main.rs`.
//! Le mot de passe n'est JAMAIS accepté en argument : les arguments d'un programme sont visibles par tous les
//! comptes du PC (`ps`) et restent dans l'historique du shell.

use std::fs::{File, OpenOptions};
use std::io::{self, Read, Write};
use std::os::fd::{AsFd, AsRawFd};
use std::path::Path;

use zeroize::Zeroizing;

use crate::erreur::Erreur;

/// Longueur maximale d'une saisie, en octets.
const SAISIE_MAX: usize = 1024;
/// Longueur minimale d'un mot de passe NEUF, en caractères : la même que `coffre`. Un voleur du dépôt peut
/// essayer des mots de passe sans limite de temps.
const MOT_DE_PASSE_MIN: usize = 12;

/// Traduit une erreur du système pendant la saisie.
fn echec_saisie(e: io::Error) -> Erreur {
    Erreur::systeme("lire le mot de passe sur", Path::new("/dev/tty"))(e)
}

/// Où lire les mots de passe et les valeurs.
#[derive(Clone, Copy)]
pub enum Saisie {
    /// Le terminal (`/dev/tty`), sans écho : ce qu'on tape ne s'affiche pas. Le cas normal.
    Terminal,
    /// L'entrée standard, une ligne par question, dans l'ordre des questions (option
    /// `--mot-de-passe-stdin`, pour les tests).
    EntreeStandard,
}

impl Saisie {
    /// Pose `question` et rend la réponse, sans le retour à la ligne final.
    /// Erreurs : `Systeme` si la lecture échoue (pas de terminal, par exemple), `Refus` (voir
    /// `lire_une_ligne`).
    pub fn demander(self, question: &str) -> Result<Zeroizing<Vec<u8>>, Erreur> {
        match self {
            Saisie::Terminal => demander_au_terminal(question),
            Saisie::EntreeStandard => {
                // La question sur stderr : stdout reste réservé au résultat de la commande.
                eprintln!("{question}");
                // `as_fd` emprunte le descripteur 0, `try_clone_to_owned` le duplique (`dup(2)`) : un
                // `File` qui partage la position de lecture de l'entrée standard, et qu'on lit sans tampon.
                let entree = File::from(
                    io::stdin()
                        .as_fd()
                        .try_clone_to_owned()
                        .map_err(echec_saisie)?,
                );
                lire_une_ligne(&entree)
            }
        }
    }
}

/// Pose `question` sur le terminal et lit la réponse sans l'afficher.
/// `/dev/tty` désigne le terminal du processus, même si l'entrée ou la sortie standard sont redirigées.
/// Erreurs : `Systeme` (pas de terminal, réglage impossible), et celles de `lire_une_ligne`.
fn demander_au_terminal(question: &str) -> Result<Zeroizing<Vec<u8>>, Erreur> {
    let terminal = OpenOptions::new()
        .read(true)
        .write(true)
        .open("/dev/tty")
        .map_err(echec_saisie)?;
    let reponse = {
        // L'écho est coupé AVANT d'afficher la question : rien de ce qui est tapé ensuite ne s'affiche.
        let _sans_echo = SansEcho::couper(&terminal)?;
        // `Write` existe pour `&File` : on écrit à travers un emprunt partagé, comme pour la lecture.
        (&terminal)
            .write_all(question.as_bytes())
            .map_err(echec_saisie)?;
        lire_une_ligne(&terminal)
        // Fin du bloc : `_sans_echo` est libéré, son `Drop` remet l'écho (même après une erreur).
    };
    // Entrée n'a pas été affichée (pas d'écho) : on passe à la ligne nous-mêmes.
    (&terminal).write_all(b"\n").map_err(echec_saisie)?;
    reponse
}

/// Le terminal sans écho, le temps d'une saisie. Sa création coupe l'écho ; sa libération (`Drop`) remet
/// le réglage d'origine, que la saisie ait réussi, échoué, ou que le programme panique (Rust libère les
/// variables en remontant une panique).
///
/// Le mode ligne (`ICANON`) est gardé : le noyau gère l'effacement (retour arrière) et ne rend la ligne
/// qu'après Entrée. Ctrl-C (`ISIG`) tue le programme sans passer par `Drop` : bash et zsh remettent alors
/// eux-mêmes le réglage du terminal, comme après toute commande tuée par un signal.
/// La durée de vie `'a` : la garde emprunte le terminal, Rust interdit donc de le fermer avant elle.
struct SansEcho<'a> {
    terminal: &'a File,
    origine: libc::termios,
}

impl<'a> SansEcho<'a> {
    /// Lit le réglage du terminal, le garde, puis coupe l'écho. Erreur `Systeme` si ce n'est pas un terminal.
    fn couper(terminal: &'a File) -> Result<SansEcho<'a>, Erreur> {
        let fd = terminal.as_raw_fd();
        // SÛR : `termios` est une structure C faite seulement d'entiers ; tout à zéro est une valeur valide.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        let mut origine: libc::termios = unsafe { std::mem::zeroed() };
        // SÛR : `fd` est ouvert (emprunté à `terminal`, vivant pendant tout l'appel) ; `origine` est du type
        // exact que `tcgetattr` remplit. Retour vérifié : on n'utilise `origine` que si l'appel a réussi.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        if unsafe { libc::tcgetattr(fd, &mut origine) } == -1 {
            return Err(echec_saisie(io::Error::last_os_error()));
        }
        let mut sans_echo = origine;
        // `&= !ECHO` : met à 0 le seul bit `ECHO`, les autres réglages restent tels quels.
        sans_echo.c_lflag &= !libc::ECHO;
        // SÛR : même descripteur ouvert ; `sans_echo` est une copie modifiée d'une structure valide, lue
        // seulement par le noyau. `TCSANOW` : tout de suite. Retour vérifié.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        if unsafe { libc::tcsetattr(fd, libc::TCSANOW, &sans_echo) } == -1 {
            return Err(echec_saisie(io::Error::last_os_error()));
        }
        Ok(SansEcho { terminal, origine })
    }
}

impl Drop for SansEcho<'_> {
    fn drop(&mut self) {
        // SÛR : le descripteur est ouvert (l'emprunt `'a` le garantit) ; `origine` a été remplie par
        // `tcgetattr` dans `couper`. Retour vérifié : `drop` ne peut pas rendre d'erreur, on prévient.
        // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
        if unsafe { libc::tcsetattr(self.terminal.as_raw_fd(), libc::TCSANOW, &self.origine) } == -1
        {
            eprintln!("grenier : l'écho du terminal n'a pas pu être remis (tape `stty echo`)");
        }
    }
}

/// Lit une ligne sur `entree` (l'entrée standard ou le terminal), octet par octet, dans un tampon réservé
/// une fois pour toutes.
///
/// Pourquoi pas `io::stdin().read_line` : `stdin()` garde un tampon caché de 8 KiB, qui contiendrait une
/// copie des réponses et ne serait jamais effacé. Ici on lit directement le descripteur, un octet à la
/// fois : on ne lit jamais au-delà du `\n`, et aucune copie ne reste ailleurs que dans `ligne`.
/// Pourquoi réserver `SAISIE_MAX` d'avance : un `Vec` qui grandit se réalloue et laisse l'ancienne copie
/// derrière lui, jamais effacée. Celui-ci ne grandit jamais : au-delà de `SAISIE_MAX`, c'est un refus.
/// `mut entree: &File` : `Read` existe pour `&File` ; on lit à travers un emprunt, sans posséder le fichier.
/// Erreurs : `Refus` si la ligne dépasse `SAISIE_MAX` ou si la
/// saisie est finie avant la réponse ; `Systeme`.
fn lire_une_ligne(mut entree: &File) -> Result<Zeroizing<Vec<u8>>, Erreur> {
    let mut ligne = Zeroizing::new(Vec::with_capacity(SAISIE_MAX));
    let mut octet = Zeroizing::new([0u8; 1]);
    loop {
        // `read` rend le nombre d'octets lus : 0 = fin des données (tube fermé, Ctrl-D au terminal).
        if entree.read(&mut octet[..]).map_err(echec_saisie)? == 0 {
            if ligne.is_empty() {
                return Err(Erreur::Refus("saisie terminée avant la réponse".into()));
            }
            return Ok(ligne);
        }
        if octet[0] == b'\n' {
            return Ok(ligne);
        }
        if ligne.len() == SAISIE_MAX {
            return Err(Erreur::Refus("saisie trop longue".into()));
        }
        ligne.push(octet[0]);
    }
}

/// Nombre de caractères d'un mot de passe : « é » compte pour 1, pas pour ses 2 octets UTF-8.
/// `from_utf8` regarde les octets sur place (aucune copie du mot de passe). Des octets qui ne sont pas de
/// l'UTF-8 valide (rare : un clavier produit de l'UTF-8) sont comptés un par un.
fn nombre_de_caracteres(mot_de_passe: &[u8]) -> usize {
    std::str::from_utf8(mot_de_passe).map_or(mot_de_passe.len(), |texte| texte.chars().count())
}

/// Demande un NOUVEAU mot de passe deux fois. Refuse s'il fait moins de `MOT_DE_PASSE_MIN`
/// caractères, ou si les deux saisies diffèrent (une faute de frappe invisible, sans écho, rendrait le
/// dépôt impossible à rouvrir).
pub fn nouveau_mot_de_passe(saisie: Saisie) -> Result<Zeroizing<Vec<u8>>, Erreur> {
    let premier = saisie.demander("Nouveau mot de passe du dépôt : ")?;
    let second = saisie.demander("Encore une fois : ")?;
    // Le message ne dit pas la longueur tapée : même elle renseignerait sur le mot de passe.
    if nombre_de_caracteres(&premier) < MOT_DE_PASSE_MIN {
        return Err(Erreur::Refus(
            "mot de passe trop court : 12 caractères au moins".into(),
        ));
    }
    if *premier != *second {
        return Err(Erreur::Refus(
            "les deux saisies du mot de passe diffèrent".into(),
        ));
    }
    Ok(premier)
}

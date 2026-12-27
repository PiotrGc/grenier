//! grenier : une sauvegarde chiffrée et dédupliquée. Ce fichier ne fait que lister les modules.
//! Utilisé par : `main.rs` (la ligne de commande) et les tests.

pub mod crypto;
pub mod decoupe;
pub mod depot;
pub mod disque;
pub mod erreur;
pub mod manifeste;
pub mod saisie;
pub mod sauvegarde;

#[cfg(test)]
mod essai;

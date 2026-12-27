//! grenier : une sauvegarde chiffrée et dédupliquée. Ce fichier ne fait que lister les modules.
//! Utilisé par : `main.rs` (la ligne de commande) et les tests.

pub mod decoupe;
pub mod depot;
pub mod disque;
pub mod erreur;

#[cfg(test)]
mod essai;

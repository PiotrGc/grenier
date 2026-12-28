//! Le chiffrement de grenier (V0.2). Aucune construction inventée : seulement des bibliothèques reconnues.
//! Utilisé par : `depot.rs`.
//! Ne touche pas au disque : il transforme des octets en octets.
//!
//! Deux étages :
//!   - trois clés du dépôt, tirées au hasard une fois pour toutes : elles chiffrent, nomment et découpent ;
//!   - le mot de passe, transformé en clé par Argon2id, ne chiffre que ces trois clés (fichier `config`).
//!
//! Le fichier `config` (172 octets, entiers en petit-boutiste) :
//!   0..7     signature `GRENIER`
//!   7        version du format (1)
//!   8..20    réglages d'Argon2id : mémoire en Kio, passes, voies (3 × u32)
//!   20..36   sel d'Argon2id
//!   36..172  les trois clés (96 octets) scellées : nonce (24) | texte chiffré (96) | tag (16)

use argon2::{Algorithm, Argon2, Params, Version};
use blake2::Blake2bMac;
use blake2::digest::consts::U32;
use blake2::digest::{FixedOutput, KeyInit as _, Update};
use chacha20poly1305::XChaCha20Poly1305;
use chacha20poly1305::aead::{Aead, Payload};
use zeroize::Zeroizing;

use crate::decoupe::Table;
use crate::disque::hasard;
use crate::erreur::Erreur;

const SIGNATURE: &[u8; 8] = b"GRENIER\x01";
const TAILLE_SEL: usize = 16;
/// 24 octets : le nonce de XChaCha20. Assez long pour être tiré au hasard à chaque fois : même après des
/// milliards de blocs, en tirer deux fois le même est hors de portée.
const TAILLE_NONCE: usize = 24;
/// 16 octets : le tag de Poly1305, qui prouve que rien n'a été modifié.
const TAILLE_TAG: usize = 16;
/// Ce que le chiffrement ajoute à chaque message.
pub const SURCOUT: usize = TAILLE_NONCE + TAILLE_TAG;
/// La partie en clair de `config`.
const TAILLE_CLAIR: usize = 8 + 12 + TAILLE_SEL;
/// La taille exacte de `config`.
pub const TAILLE_CONFIG: usize = TAILLE_CLAIR + 3 * 32 + SURCOUT;

/// Les réglages d'Argon2id, écrits dans `config` pour pouvoir les renforcer un jour sans perdre les vieux dépôts.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Parametres {
    /// Mémoire, en Kio.
    pub m: u32,
    /// Nombre de passes.
    pub t: u32,
    /// Nombre de voies.
    pub p: u32,
}

/// Les réglages d'un dépôt neuf : 2 Gio, 2 passes, 4 voies, comme `coffre`, où ils ont été mesurés (environ
/// 2 secondes). C'est ce que coûte CHAQUE essai de mot de passe à un voleur.
pub const PARAMETRES: Parametres = Parametres {
    m: 2 * 1024 * 1024,
    t: 2,
    p: 4,
};

/// Bornes acceptées à la lecture. `config` n'est pas fiable avant d'être déchiffré : sans plafond, un fichier
/// modifié ferait réserver 4 Tio ou calculer pendant des années. Plancher : 64 Mio, RFC 9106 section 4.
const M: std::ops::RangeInclusive<u32> = 64 * 1024..=2 * 1024 * 1024;
const T: std::ops::RangeInclusive<u32> = 1..=10;
const P: std::ops::RangeInclusive<u32> = 1..=8;

/// Les trois clés du dépôt. `Zeroizing` les remplace par des zéros quand elles sont libérées ; le `Vec`
/// les garde à un seul endroit du tas, sans copie laissée derrière lui quand la structure se déplace.
/// Une clé par usage : la même clé ne sert jamais à deux algorithmes.
pub struct Cles(Zeroizing<Vec<u8>>);

// Écrit à la main : la version automatique afficherait les clés.
impl std::fmt::Debug for Cles {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Cles([masquées])")
    }
}

impl Cles {
    /// Tire trois clés neuves au hasard.
    fn neuves() -> Result<Cles, Erreur> {
        let tirage = Zeroizing::new(hasard::<96>()?);
        Ok(Cles(Zeroizing::new(tirage.to_vec())))
    }

    /// La `n`-ième clé de 32 octets : 0 pour chiffrer, 1 pour nommer, 2 pour découper.
    fn cle(&self, n: usize) -> &[u8; 32] {
        self.0[n * 32..].first_chunk().expect("n vaut 0, 1 ou 2")
    }

    /// Le nom d'un bloc : BLAKE2b de son contenu, avec une clé secrète. Sans la clé, un voleur ne peut pas
    /// calculer le nom d'un fichier connu pour vérifier s'il est dans le dépôt.
    pub fn empreinte(&self, octets: &[u8]) -> [u8; 32] {
        let mut mac = <Blake2bMac<U32>>::new_from_slice(self.cle(1))
            .expect("32 octets : une taille de clé que BLAKE2b accepte toujours");
        mac.update(octets);
        mac.finalize_fixed().into()
    }

    /// La table de découpe de ce dépôt.
    pub fn table(&self) -> Table {
        Table::depuis_cle(self.cle(2))
    }

    /// Chiffre `clair`. `contexte` dit ce que c'est (le nom du bloc, par exemple) : il n'est pas écrit, mais
    /// il faudra redonner le même pour ouvrir. Un message déplacé sous un autre nom ne s'ouvre donc plus.
    pub fn sceller(&self, contexte: &[u8], clair: &[u8]) -> Result<Vec<u8>, Erreur> {
        sceller(self.cle(0), contexte, clair)
    }

    /// Déchiffre ce que `sceller` a produit. `None` : modifié, tronqué, ou mauvais contexte.
    pub fn ouvrir(&self, contexte: &[u8], scelle: &[u8]) -> Option<Vec<u8>> {
        ouvrir(self.cle(0), contexte, scelle)
    }
}

/// Chiffre et authentifie : rend `nonce | texte chiffré | tag`.
/// Le nonce est neuf à CHAQUE appel. Deux messages avec la même clé et le même nonce révéleraient leur
/// différence : c'est l'erreur à ne jamais faire avec ce chiffrement.
fn sceller(cle: &[u8; 32], contexte: &[u8], clair: &[u8]) -> Result<Vec<u8>, Erreur> {
    let nonce: [u8; TAILLE_NONCE] = hasard()?;
    let message = Payload {
        msg: clair,
        aad: contexte, // « données associées » : couvertes par le tag, mais pas chiffrées ni écrites
    };
    let chiffre = XChaCha20Poly1305::new(cle.into())
        .encrypt((&nonce).into(), message)
        .map_err(|_| Erreur::Refus("message trop long pour être chiffré".into()))?;
    Ok([&nonce[..], &chiffre].concat())
}

/// L'inverse de `sceller`. Le tag est vérifié AVANT de rendre un seul octet : on ne travaille jamais sur un
/// contenu modifié. `split_first_chunk` rend `None` si le message est trop court, sans paniquer.
fn ouvrir(cle: &[u8; 32], contexte: &[u8], scelle: &[u8]) -> Option<Vec<u8>> {
    let (nonce, chiffre) = scelle.split_first_chunk::<TAILLE_NONCE>()?;
    let message = Payload {
        msg: chiffre,
        aad: contexte,
    };
    XChaCha20Poly1305::new(cle.into())
        .decrypt(nonce.into(), message)
        .ok()
}

/// Transforme le mot de passe en clé, avec Argon2id : chaque essai doit remplir `m` Kio de mémoire, ce qui
/// ralentit beaucoup celui qui essaie des millions de mots de passe.
/// Erreur `Abime` si un réglage sort des bornes, AVANT tout calcul.
fn deriver(
    mot_de_passe: &[u8],
    sel: &[u8],
    parametres: &Parametres,
) -> Result<Zeroizing<[u8; 32]>, Erreur> {
    let Parametres { m, t, p } = *parametres;
    if !(M.contains(&m) && T.contains(&t) && P.contains(&p)) {
        return Err(config_abimee("réglages d'Argon2 hors bornes"));
    }
    let echec = |e| Erreur::Refus(format!("Argon2 : {e} (il lui faut {} Mio)", m / 1024));
    // Variante et version en toutes lettres : le format ne dépend pas des valeurs par défaut de la crate.
    let params = Params::new(m, t, p, Some(32)).map_err(echec)?;
    let mut cle = Zeroizing::new([0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(mot_de_passe, sel, &mut cle[..])
        .map_err(echec)?;
    Ok(cle)
}

fn config_abimee(raison: &'static str) -> Erreur {
    Erreur::Abime {
        quoi: "fichier config".into(),
        raison,
    }
}

/// Crée les clés d'un dépôt neuf, et le contenu de son fichier `config`.
pub fn creer_config(
    mot_de_passe: &[u8],
    parametres: &Parametres,
) -> Result<(Cles, Vec<u8>), Erreur> {
    let cles = Cles::neuves()?;
    let config = sceller_config(&cles, mot_de_passe, parametres)?;
    Ok((cles, config))
}

/// Le contenu d'un fichier `config` qui protège `cles` par ce mot de passe. Le sel est neuf à chaque appel : sert
/// à créer un dépôt, et à changer son mot de passe sans toucher à ses clés, donc sans réécrire un seul bloc.
pub fn sceller_config(
    cles: &Cles,
    mot_de_passe: &[u8],
    parametres: &Parametres,
) -> Result<Vec<u8>, Erreur> {
    let mut config = SIGNATURE.to_vec();
    for reglage in [parametres.m, parametres.t, parametres.p] {
        config.extend_from_slice(&reglage.to_le_bytes());
    }
    let sel: [u8; TAILLE_SEL] = hasard()?;
    config.extend_from_slice(&sel);
    let cle = deriver(mot_de_passe, &sel, parametres)?;
    // La partie en clair sert de contexte : modifier un réglage ou le sel empêche aussi l'ouverture.
    let scelle = sceller(&cle, &config, &cles.0)?;
    config.extend_from_slice(&scelle);
    Ok(config)
}

/// Retrouve les clés du dépôt depuis son fichier `config`.
/// Erreurs : `Abime` (ce n'est pas un `config` de grenier), `MotDePasse`.
pub fn ouvrir_config(mot_de_passe: &[u8], config: &[u8]) -> Result<Cles, Erreur> {
    if config.len() != TAILLE_CONFIG {
        return Err(config_abimee("mauvaise taille"));
    }
    if !config.starts_with(SIGNATURE) {
        return Err(config_abimee("signature ou version inconnue"));
    }
    let (clair, scelle) = config.split_at(TAILLE_CLAIR);
    let reglage =
        |i: usize| u32::from_le_bytes([clair[i], clair[i + 1], clair[i + 2], clair[i + 3]]);
    let parametres = Parametres {
        m: reglage(8),
        t: reglage(12),
        p: reglage(16),
    };
    let cle = deriver(mot_de_passe, &clair[20..], &parametres)?;
    let cles = ouvrir(&cle, clair, scelle).ok_or(Erreur::MotDePasse)?;
    // 96 octets, forcément : la taille de `config` a été vérifiée au début.
    Ok(Cles(Zeroizing::new(cles)))
}

/// Les réglages des tests : le minimum accepté. Ils ne protègent rien d'autre que de fausses données.
#[cfg(test)]
pub const ESSAI: Parametres = Parametres {
    m: 64 * 1024,
    t: 1,
    p: 1,
};

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    const MDP: &[u8] = b"mot de passe fictif";

    #[test]
    fn config_aller_retour() {
        let (cles, config) = creer_config(MDP, &ESSAI).unwrap();
        assert_eq!(config.len(), TAILLE_CONFIG);
        assert_eq!(ouvrir_config(MDP, &config).unwrap().0, cles.0);
        assert_eq!(
            ouvrir_config(b"autre", &config).unwrap_err(),
            Erreur::MotDePasse
        );
    }

    #[test]
    fn chaque_octet_de_config_modifie_est_refuse() {
        let (_, config) = creer_config(MDP, &ESSAI).unwrap();
        for i in 0..config.len() {
            let mut faux = config.clone();
            faux[i] ^= 1;
            assert!(ouvrir_config(MDP, &faux).is_err(), "octet {i}");
            // Une mauvaise taille est refusée tout de suite, sans lancer Argon2.
            let coupe = ouvrir_config(MDP, &config[..i]).unwrap_err();
            assert_eq!(coupe, config_abimee("mauvaise taille"), "coupé à {i}");
        }
    }

    #[test]
    fn des_reglages_demesures_sont_refuses_sans_calcul() {
        let (_, config) = creer_config(MDP, &ESSAI).unwrap();
        for (i, valeur) in [
            (8, 64 * 1024 - 1),
            (8, 2 * 1024 * 1024 + 1),
            (8, u32::MAX),
            (12, 0),
            (12, 11),
            (16, 0),
            (16, 9),
        ] {
            let mut faux = config.clone();
            faux[i..i + 4].copy_from_slice(&u32::to_le_bytes(valeur));
            let r = ouvrir_config(MDP, &faux);
            assert_eq!(
                r.unwrap_err(),
                config_abimee("réglages d'Argon2 hors bornes")
            );
        }
    }

    #[test]
    fn deux_depots_n_ont_rien_en_commun() {
        let (a, config_a) = creer_config(MDP, &ESSAI).unwrap();
        let (b, config_b) = creer_config(MDP, &ESSAI).unwrap();
        assert_ne!(config_a[20..36], config_b[20..36], "sels");
        assert_ne!(a.empreinte(b"x"), b.empreinte(b"x"));
        // Et les trois clés d'un même dépôt sont différentes entre elles.
        assert_eq!((0..3).map(|n| a.cle(n)).collect::<HashSet<_>>().len(), 3);
    }

    #[test]
    fn un_message_ne_s_ouvre_qu_intact_et_dans_son_contexte() {
        let cles = Cles::neuves().unwrap();
        let scelle = cles.sceller(b"bloc 1", b"bonjour").unwrap();
        assert_eq!(scelle.len(), 7 + SURCOUT);
        assert_eq!(cles.ouvrir(b"bloc 1", &scelle).unwrap(), b"bonjour");
        assert_eq!(cles.ouvrir(b"bloc 2", &scelle), None);
        assert_eq!(Cles::neuves().unwrap().ouvrir(b"bloc 1", &scelle), None);
        for i in 0..scelle.len() {
            let mut faux = scelle.clone();
            faux[i] ^= 0x80;
            assert_eq!(cles.ouvrir(b"bloc 1", &faux), None, "octet {i}");
            assert_eq!(cles.ouvrir(b"bloc 1", &scelle[..i]), None, "coupé à {i}");
        }
    }

    #[test]
    fn un_nonce_ne_ressert_jamais() {
        let cles = Cles::neuves().unwrap();
        let nonces: HashSet<_> = (0..10_000)
            .map(|_| cles.sceller(b"", b"").unwrap()[..TAILLE_NONCE].to_vec())
            .collect();
        assert_eq!(nonces.len(), 10_000);
    }

    #[test]
    fn debug_ne_montre_pas_les_cles() {
        assert_eq!(format!("{:?}", Cles::neuves().unwrap()), "Cles([masquées])");
    }

    #[test]
    fn un_vieux_config_s_ouvre_toujours() {
        // Un `config` fabriqué une fois pour toutes. Si ce test casse, les dépôts existants sont illisibles.
        let config: Vec<u8> = (0..CONFIG_FIGE.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&CONFIG_FIGE[i..i + 2], 16).unwrap())
            .collect();
        let cles = ouvrir_config(MDP, &config).unwrap();
        let nom = cles.empreinte(b"bloc fige");
        assert_eq!(crate::depot::Empreinte(nom).to_string(), EMPREINTE_FIGEE);
    }
    const CONFIG_FIGE: &str = "\
        4752454e4945520100000100010000000100000068b8d119bbca3542335678ccb2917e8d521a562e06f6701bcd6f51d235d3\
        772cc4cc5a70f76f0ade28672d9326acc9f445d27b2f8d9ab3e60a2509cc4a565cda251cebea5eb7d07ac580120dc4a12732\
        07497a9342683a4ae25341b9a212bbc68c0753583efd89fbe0162dfe583581ecb844b6f65421d769474079acb2e8e9dee8bf\
        d3315afb133828ecedf793aa681f56f4e7b0726cc8f5";
    const EMPREINTE_FIGEE: &str =
        "b53ce79dccf2a600cf36b54587cfb6d12f391ddd1100a1654125b5892d469765";

    /// À relancer à la main seulement si le format change exprès (nouvelle version) :
    /// `cargo test fabriquer -- --ignored --nocapture`.
    #[test]
    #[ignore = "fabrique les constantes du test précédent"]
    fn fabriquer_le_config_fige() {
        let (cles, config) = creer_config(MDP, &ESSAI).unwrap();
        let hexa: String = config.iter().map(|o| format!("{o:02x}")).collect();
        println!("CONFIG {hexa}");
        println!(
            "NOM {}",
            crate::depot::Empreinte(cles.empreinte(b"bloc fige"))
        );
    }
}

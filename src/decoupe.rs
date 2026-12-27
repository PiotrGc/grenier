//! La découpe d'un fichier en blocs SELON SON CONTENU (V0.0).
//! Utilisé par : la commande `decouper`, plus tard la sauvegarde.
//! N'écrit rien et ne chiffre rien : il lit des octets et rend des blocs, dans l'ordre. Les recoller bout à
//! bout redonne le fichier.
//!
//! Pourquoi pas des blocs de taille fixe : un octet ajouté au début décalerait tous les blocs suivants, et
//! plus aucun ne serait déjà connu. Ici, la fin d'un bloc est choisie en regardant les octets eux-mêmes :
//! après une modification, la découpe retombe vite sur les mêmes fins de blocs qu'avant.
//!
//! La méthode s'appelle « Gear » (celle de FastCDC, Xia et al., USENIX ATC 2016) : une empreinte roulante de
//! 64 bits, mise à jour à chaque octet par un décalage et une addition.

use std::io::{self, Read};

use blake2::Blake2bMac;
use blake2::digest::consts::U8;
use blake2::digest::{FixedOutput, KeyInit, Update};

/// Aucun bloc plus petit, sauf le dernier d'un fichier. Sans minimum, on aurait des milliers de blocs minuscules.
pub const TAILLE_MIN: usize = 64 * 1024;
/// Aucun bloc plus grand. Borne aussi la mémoire : on ne garde jamais plus d'un bloc maximal à la fois.
pub const TAILLE_MAX: usize = 1024 * 1024;

/// Un bloc finit quand ces 18 bits de l'empreinte valent tous 0, ce qui arrive en moyenne une fois tous les
/// 2^18 octets (256 Kio) après le minimum.
/// Pourquoi les bits du HAUT : à chaque octet l'empreinte se décale d'un cran vers la gauche. Le bit 0 ne
/// dépend que du dernier octet lu, le bit 63 des 64 derniers. Les bits du haut voient donc plus de contexte.
const MASQUE: u64 = !0 << (64 - 18);

/// Un nombre de 64 bits par valeur d'octet : c'est ce que l'empreinte additionne.
/// Changer la table change toutes les fins de blocs. Elle est tirée d'une clé : sans la clé, on ne peut pas
/// refaire la découpe d'un fichier connu pour comparer les tailles.
pub struct Table([u64; 256]);

impl Table {
    /// Calcule la table depuis une clé de 32 octets : la case `i` est BLAKE2b(clé, `i`) sur 8 octets.
    /// La même clé donne toujours la même table : c'est indispensable, sinon rien ne se dédupliquerait
    /// d'une sauvegarde à l'autre.
    pub fn depuis_cle(cle: &[u8; 32]) -> Table {
        // `from_fn` appelle la fonction pour chaque indice de 0 à 255 et range les résultats.
        Table(std::array::from_fn(|i| {
            // `Blake2bMac<U8>` : BLAKE2b avec clé, sortie de 8 octets (la taille fait partie du type).
            let mut mac = <Blake2bMac<U8> as KeyInit>::new_from_slice(cle)
                .expect("32 octets : une taille de clé que BLAKE2b accepte toujours");
            mac.update(&[i as u8]);
            u64::from_le_bytes(mac.finalize_fixed().into())
        }))
    }
}

/// Cherche où finit le premier bloc de `octets`.
/// Sortie : sa taille, ou `None` si aucune fin n'a été trouvée (il faut alors plus d'octets, ou c'est la fin
/// du fichier).
fn fin_du_bloc(table: &Table, octets: &[u8]) -> Option<usize> {
    // L'empreinte repart de 0 à chaque bloc. Comme le minimum dépasse 64 octets, les 64 derniers octets
    // lus l'ont entièrement remplacée quand on commence à la regarder : la fin d'un bloc ne dépend que d'eux.
    let mut empreinte: u64 = 0;
    for (i, &octet) in octets.iter().enumerate() {
        // `wrapping_add` : l'addition déborde exprès (modulo 2^64), sans erreur.
        empreinte = (empreinte << 1).wrapping_add(table.0[octet as usize]);
        let taille = i + 1;
        if taille == TAILLE_MAX || (taille >= TAILLE_MIN && empreinte & MASQUE == 0) {
            return Some(taille);
        }
    }
    None
}

/// Découpe une source (un fichier ouvert, par exemple) en blocs, un par un.
/// `R: Read` : n'importe quoi qui se lit. `'a` : le découpeur emprunte la table, il ne la recopie pas.
pub struct Decoupeur<'a, R: Read> {
    table: &'a Table,
    source: R,
    /// Les octets lus et pas encore rendus. Jamais plus de `TAILLE_MAX`.
    tampon: Vec<u8>,
}

impl<'a, R: Read> Decoupeur<'a, R> {
    /// Prépare la découpe de `source`. Rien n'est lu ici.
    pub fn nouveau(table: &'a Table, source: R) -> Self {
        Decoupeur {
            table,
            source,
            tampon: Vec::new(),
        }
    }
}

// `Iterator` : permet d'écrire `for bloc in Decoupeur::nouveau(…)`.
impl<R: Read> Iterator for Decoupeur<'_, R> {
    type Item = io::Result<Vec<u8>>;

    /// Rend le bloc suivant, `None` à la fin, ou l'erreur de lecture (il faut alors tout arrêter : le
    /// fichier n'a pas été lu en entier).
    fn next(&mut self) -> Option<Self::Item> {
        // On remplit le tampon AVANT de chercher la fin : le résultat ne dépend donc pas de la taille des
        // morceaux que le système nous donne. `read_to_end` continue jusqu'à la borne ou la fin du fichier.
        let manque = (TAILLE_MAX - self.tampon.len()) as u64;
        let lecture = self
            .source
            .by_ref()
            .take(manque)
            .read_to_end(&mut self.tampon);
        if let Err(e) = lecture {
            return Some(Err(e));
        }
        if self.tampon.is_empty() {
            return None;
        }
        // Pas de fin trouvée : le tampon n'est pas plein, donc le fichier est fini. Le reste est le dernier bloc.
        let taille = fin_du_bloc(self.table, &self.tampon).unwrap_or(self.tampon.len());
        // `drain` retire le bloc du tampon ; ce qui suit devient le début du prochain bloc.
        Some(Ok(self.tampon.drain(..taille).collect()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::essai::Hasard;

    fn table() -> Table {
        Table::depuis_cle(&[7; 32])
    }

    fn decouper(octets: &[u8]) -> Vec<Vec<u8>> {
        Decoupeur::nouveau(&table(), octets)
            .map(Result::unwrap)
            .collect()
    }

    #[test]
    fn recoller_redonne_le_fichier() {
        // Des tailles choisies autour des bornes, puis des tailles au hasard.
        let mut h = Hasard(1);
        let mut tailles = vec![0, 1, TAILLE_MIN - 1, TAILLE_MIN, TAILLE_MIN + 1];
        tailles.extend([TAILLE_MAX - 1, TAILLE_MAX, TAILLE_MAX + 1]);
        tailles.extend((0..20).map(|_| h.sous(5 * TAILLE_MAX)));
        for taille in tailles {
            let donnees = h.octets(taille);
            assert_eq!(decouper(&donnees).concat(), donnees, "taille {taille}");
        }
    }

    #[test]
    fn un_fichier_vide_ne_donne_aucun_bloc() {
        assert!(decouper(b"").is_empty());
    }

    #[test]
    fn les_bornes_sont_respectees() {
        let blocs = decouper(&Hasard(2).octets(40 * TAILLE_MAX));
        let (dernier, autres) = blocs.split_last().unwrap();
        assert!(!dernier.is_empty() && dernier.len() <= TAILLE_MAX);
        for b in autres {
            assert!((TAILLE_MIN..=TAILLE_MAX).contains(&b.len()), "{}", b.len());
        }
        // La moyenne attendue est proche de 64 + 256 Kio, un peu moins à cause du maximum.
        let moyenne = 40 * TAILLE_MAX / blocs.len();
        assert!((250_000..400_000).contains(&moyenne), "moyenne {moyenne}");
    }

    #[test]
    fn les_bornes_sont_exactes() {
        let octets = vec![0; 2 * TAILLE_MAX];
        // Table de zéros : l'empreinte vaut toujours 0, donc la fin est trouvée dès que c'est permis.
        assert_eq!(fin_du_bloc(&Table([0; 256]), &octets), Some(TAILLE_MIN));
        // Table de uns : l'empreinte n'a que des bits à 1, donc seul le maximum arrête le bloc.
        assert_eq!(fin_du_bloc(&Table([1; 256]), &octets), Some(TAILLE_MAX));
        assert_eq!(
            fin_du_bloc(&Table([1; 256]), &octets[..TAILLE_MAX - 1]),
            None
        );
    }

    #[test]
    fn des_zeros_font_des_blocs_identiques() {
        // Un cas réel (disque virtuel, fichier creux). Aucune fin naturelle ou toujours la même : les blocs
        // ont tous la même taille, donc un seul sera gardé.
        let blocs = decouper(&vec![0; 5 * TAILLE_MAX]);
        assert!(blocs.windows(2).all(|p| p[0] == p[1]));
    }

    #[test]
    fn un_octet_insere_ne_change_que_les_premiers_blocs() {
        for graine in 0..5 {
            let avant = Hasard(graine).octets(20 * TAILLE_MAX);
            let apres = [b"!", &avant[..]].concat();
            let (a, b) = (decouper(&avant), decouper(&apres));
            // On compte les blocs identiques en partant de la fin.
            let communs = a
                .iter()
                .rev()
                .zip(b.iter().rev())
                .take_while(|(x, y)| x == y)
                .count();
            assert!(a.len() - communs <= 5, "{communs} communs sur {}", a.len());
        }
    }

    /// Une source qui donne peu d'octets à la fois, comme un tube ou un réseau lent.
    struct AuCompteGouttes<'a>(&'a [u8], Hasard);
    impl Read for AuCompteGouttes<'_> {
        fn read(&mut self, sortie: &mut [u8]) -> io::Result<usize> {
            let n = (1 + self.1.sous(9000)).min(sortie.len());
            self.0.read(&mut sortie[..n])
        }
    }

    #[test]
    fn la_decoupe_ne_depend_pas_de_la_facon_de_lire() {
        let donnees = Hasard(3).octets(5 * TAILLE_MAX + 123);
        let lente: Vec<_> = Decoupeur::nouveau(&table(), AuCompteGouttes(&donnees, Hasard(4)))
            .map(Result::unwrap)
            .collect();
        assert_eq!(lente, decouper(&donnees));
    }

    #[test]
    fn une_autre_cle_decoupe_autrement() {
        let donnees = Hasard(5).octets(5 * TAILLE_MAX);
        let autre: Vec<_> = Decoupeur::nouveau(&Table::depuis_cle(&[8; 32]), &donnees[..])
            .map(Result::unwrap)
            .collect();
        assert_ne!(autre, decouper(&donnees));
    }

    #[test]
    fn la_decoupe_est_figee() {
        // Des tailles notées une fois pour toutes. Si ce test casse, une nouvelle version de grenier ne
        // retrouverait plus les blocs déjà gardés : rien ne serait perdu, mais tout serait stocké deux fois.
        let tailles: Vec<_> = decouper(&Hasard(6).octets(3 * TAILLE_MAX))
            .iter()
            .map(Vec::len)
            .collect();
        assert_eq!(
            tailles,
            [
                105123, 508661, 147322, 135749, 95443, 367701, 88551, 163248, 183983, 71336,
                347486, 167613, 145596, 69399, 145018, 403499
            ]
        );
    }

    #[test]
    fn une_erreur_de_lecture_est_rendue() {
        struct Panne;
        impl Read for Panne {
            fn read(&mut self, _: &mut [u8]) -> io::Result<usize> {
                Err(io::Error::other("disque en panne"))
            }
        }
        // Des données, puis la panne : elle ne doit pas passer pour une fin de fichier.
        let source = (&b"debut"[..]).chain(Panne);
        assert!(
            Decoupeur::nouveau(&table(), source)
                .next()
                .unwrap()
                .is_err()
        );
    }
}

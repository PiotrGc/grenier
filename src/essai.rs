//! Outils des tests seulement (jamais dans le binaire) : du hasard qu'on peut rejouer.
//! Utilisé par : les tests des autres modules.

/// Un générateur SplitMix64 : la même graine redonne toujours la même suite. Un test qui échoue avec la
/// graine 7 échouera donc encore avec la graine 7. Ne vaut RIEN pour la cryptographie.
pub struct Hasard(pub u64);

impl Hasard {
    /// Le nombre suivant de la suite.
    pub fn nombre(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    /// Un nombre entre 0 et `borne` exclue.
    pub fn sous(&mut self, borne: usize) -> usize {
        (self.nombre() % borne as u64) as usize
    }

    /// `n` octets au hasard.
    pub fn octets(&mut self, n: usize) -> Vec<u8> {
        let mut v = Vec::with_capacity(n + 8);
        while v.len() < n {
            v.extend_from_slice(&self.nombre().to_le_bytes());
        }
        v.truncate(n);
        v
    }
}

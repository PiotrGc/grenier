"""Tests de mutation à la main : on casse volontairement une ligne du code, et les tests doivent échouer.

Utilisé par : Piotr et Claude, à la validation de chaque version, DANS le conteneur des outils :
    scripts/conteneur.sh python3 -I scripts/mutations.py
Ne modifie rien durablement : chaque fichier muté est remis à l'identique, et c'est vérifié.

Garde-fous (règles du kit Freelance et des erreurs passées) :
- le motif est présent UNE seule fois, sur une seule ligne, sinon la mutation est refusée ;
- le code muté doit compiler : sinon « NE COMPILE PAS », jamais compté comme « DÉTECTÉE » ;
- une mutation témoin, invalide exprès, doit sortir « NE COMPILE PAS » : preuve que ce garde-fou marche ;
- une mutation qui survit est relancée 3 fois avant de conclure ;
- chaque mutation nomme le test qui doit l'attraper (le « pourquoi » de la mutation).
Code de sortie : 0 si tout est détecté et le témoin bien signalé, 1 sinon.
"""

import pathlib
import subprocess
import sys

RACINE = pathlib.Path(__file__).resolve().parent.parent

# (fichier, motif d'origine, remplacement, test qui doit échouer)
MUTATIONS = [
    # decoupe.rs (V0.0)
    ("src/decoupe.rs", "taille == TAILLE_MAX ||", "taille == TAILLE_MAX - 1 ||", "la_decoupe_est_figee, un_octet_insere"),
    ("src/decoupe.rs", "taille >= TAILLE_MIN &&", "taille >= TAILLE_MIN - 1 &&", "les_bornes_sont_exactes"),
    ("src/decoupe.rs", "!0 << (64 - 18)", "!0 >> (64 - 18)", "la_decoupe_est_figee"),
    ("src/decoupe.rs", "(empreinte << 1)", "empreinte", "un_octet_insere_ne_change_que_les_premiers_blocs"),
    ("src/decoupe.rs", "new_from_slice(cle)", "new_from_slice(&[7; 32].map(|x| x | (cle[0] & 0)))", "une_autre_cle_decoupe_autrement"),
    ("src/decoupe.rs", "return Some(Err(e));", "let _ = e;", "une_erreur_de_lecture_est_rendue"),
    ("src/decoupe.rs", "unwrap_or(self.tampon.len())", "unwrap_or(self.tampon.len().min(TAILLE_MIN))", "recoller, la_decoupe_est_figee"),
    ("src/decoupe.rs", "(TAILLE_MAX - self.tampon.len()) as u64", "(TAILLE_MAX - self.tampon.len()).min(5000) as u64", "les_bornes_sont_respectees"),
]

# Invalide exprès (parenthèse manquante) : doit sortir « NE COMPILE PAS ».
TEMOIN = ("src/decoupe.rs", "self.tampon.is_empty()", "self.tampon.is_empty(", "témoin")
# Neutre exprès (seul un commentaire change) : doit sortir « SURVIVANTE ». Preuve que l'outil ne compte pas
# « DÉTECTÉE » un échec qui viendrait d'ailleurs que de la mutation.
TEMOIN_NEUTRE = ("src/decoupe.rs", "// `wrapping_add` : l'addition", "// (neutre) `wrapping_add` : l'addition")


def cargo(*arguments):
    """Lance cargo dans la racine du dépôt ; rend True si la commande réussit. Sortie masquée.
    `--locked` : Cargo.lock n'est jamais modifié en silence."""
    commande = ["cargo", *arguments, "--locked", "--quiet"]
    try:
        return subprocess.run(commande, cwd=RACINE, capture_output=True, timeout=300).returncode == 0
    except subprocess.TimeoutExpired:
        return False  # une mutation peut créer une boucle sans fin : les tests n'ont pas réussi


def essayer(fichier, avant, apres):
    """Applique une mutation, lance les tests, remet le fichier. Rend le verdict (texte)."""
    chemin = RACINE / fichier
    origine = chemin.read_bytes()
    texte = origine.decode()
    n = texte.count(avant)
    if n != 1 or "\n" in avant.strip("\n"):
        return f"MOTIF INVALIDE (trouvé {n} fois)"
    try:
        chemin.write_text(texte.replace(avant, apres))
        if chemin.read_bytes() == origine:
            return "MOTIF INVALIDE (fichier inchangé)"
        if not cargo("test", "--no-run"):
            return "NE COMPILE PAS"
        # Une mutation qui survit est relancée : un test instable ne doit pas faire conclure trop vite.
        for _ in range(3):
            if not cargo("test"):
                return "DÉTECTÉE"
        return "SURVIVANTE"
    finally:
        chemin.write_bytes(origine)
        if chemin.read_bytes() != origine:
            sys.exit(f"ERREUR : {fichier} n'a pas été remis à l'identique, arrêt")


def main():
    # Un argument facultatif garde les mutations d'un seul fichier : `… mutations.py crypto`.
    filtre = sys.argv[1] if len(sys.argv) > 1 else ""
    choisies = [m for m in MUTATIONS if filtre in m[0]]
    if not cargo("test"):
        sys.exit("Les tests échouent AVANT toute mutation : corrige d'abord.")
    detectees = 0
    for fichier, avant, apres, attendu in choisies:
        verdict = essayer(fichier, avant, apres)
        print(f"{verdict:<14} {fichier:<18} {attendu}", flush=True)
        detectees += verdict == "DÉTECTÉE"
    temoin_bon = essayer(*TEMOIN[:3]) == "NE COMPILE PAS"
    print(f"{'NE COMPILE PAS' if temoin_bon else 'MAUVAIS':<14} {TEMOIN[0]:<15} témoin invalide")
    neutre_bon = essayer(*TEMOIN_NEUTRE) == "SURVIVANTE"
    print(f"{'SURVIVANTE' if neutre_bon else 'MAUVAIS':<14} {TEMOIN_NEUTRE[0]:<15} témoin neutre")
    temoin_bon = temoin_bon and neutre_bon
    print(f"\n{detectees}/{len(choisies)} détectées, témoins {'bons' if temoin_bon else 'MAUVAIS'}")
    sys.exit(0 if detectees == len(choisies) and temoin_bon else 1)


if __name__ == "__main__":
    main()

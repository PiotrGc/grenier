"""Tests de mutation à la main : on casse volontairement une ligne du code, et les tests doivent échouer.

Utilisé par : Piotr et Claude, à la validation de chaque version, DANS le conteneur des outils :
    scripts/conteneur.sh python3 -I scripts/mutations.py
Ne modifie jamais le vrai code : tout se passe dans des copies temporaires.

Garde-fous (règles du kit Freelance et des erreurs passées) :
- le motif est présent UNE seule fois, sur une seule ligne, sinon la mutation est refusée ;
- le code muté doit compiler : sinon « NE COMPILE PAS », jamais compté comme « DÉTECTÉE » ;
- une mutation témoin, invalide exprès, doit sortir « NE COMPILE PAS » : preuve que ce garde-fou marche ;
- une mutation neutre, elle, doit survivre : un échec venu d'ailleurs se verrait ;
- une mutation qui survit est relancée une fois avant de conclure ;
- chaque mutation nomme le test qui doit l'attraper (le « pourquoi » de la mutation).
Code de sortie : 0 si tout est détecté et le témoin bien signalé, 1 sinon.
"""

import concurrent.futures
import pathlib
import queue
import shutil
import subprocess
import sys
import tempfile

RACINE = pathlib.Path(__file__).resolve().parent.parent
OUVRIERS = 4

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
    # disque.rs (V0.1)
    ("src/disque.rs", "synchroniser(&fichier, chemin)?;", "let _ = &fichier;", "le_contenu_est_synchronise_avant_le_changement_de_nom"),
    ("src/disque.rs", "let _ = fs::remove_file(&temporaire);", "let _ = &temporaire;", "un_echec_ne_laisse_pas_de_temporaire"),
    ("src/disque.rs", ".mode(0o600)", ".mode(0o644)", "deposer_remplace_en_600"),
    ("src/disque.rs", "libc::O_NOFOLLOW | libc::O_NONBLOCK", "libc::O_NONBLOCK", "lire_refuse_lien"),
    ("src/disque.rs", "if !fichier.metadata()?.is_file() {", "if false {", "lire_refuse_tube"),
    ("src/disque.rs", ".take(borne + 1)", ".take(borne)", "lire_refuse_fichier_trop_grand"),
    # depot.rs (V0.1)
    ("src/depot.rs", "if empreinte(&octets) != *id {", "if false {", "chaque_octet_abime_est_detecte_puis_repare"),
    ("src/depot.rs", "Err(Erreur::Abime { .. }) => Rangement::Repare,", "Err(Erreur::Abime { .. }) => Rangement::DejaLa,", "chaque_octet_abime_est_detecte_puis_repare"),
    ("src/depot.rs", "if suite != Rangement::DejaLa {", "if true {", "un_bloc_range_deux_fois_ne_prend_qu_une_place"),
    ("src/depot.rs", "self.a_synchroniser.insert(id.0[0]);", "if suite == Rangement::Nouveau { self.a_synchroniser.insert(id.0[0]); }", "synchroniser_couvre_aussi_les_blocs_deja_la"),
    ("src/depot.rs", "disque::synchroniser_dossier(&dossier)?;", "let _ = &dossier;", "synchroniser_couvre_aussi_les_blocs_deja_la"),
    ("src/depot.rs", "if bloc.len() > TAILLE_MAX {", "if false {", "un_bloc_trop_grand_est_refuse"),
]

# Invalide exprès (parenthèse manquante) : doit sortir « NE COMPILE PAS ».
TEMOIN = ("src/decoupe.rs", "self.tampon.is_empty()", "self.tampon.is_empty(", "témoin")
# Neutre exprès (seul un commentaire change) : doit sortir « SURVIVANTE ». Preuve que l'outil ne compte pas
# « DÉTECTÉE » un échec qui viendrait d'ailleurs que de la mutation.
TEMOIN_NEUTRE = ("src/decoupe.rs", "// `wrapping_add` : l'addition", "// (neutre) `wrapping_add` : l'addition", "témoin neutre")


def cargo(copie, *arguments):
    """Lance cargo dans une copie du dépôt ; rend True si la commande réussit. Sortie masquée.
    `--locked` : Cargo.lock n'est jamais modifié en silence."""
    commande = ["cargo", *arguments, "--locked", "--quiet"]
    try:
        return subprocess.run(commande, cwd=copie, capture_output=True, timeout=120).returncode == 0
    except subprocess.TimeoutExpired:
        return False  # une mutation peut créer une boucle sans fin : les tests n'ont pas réussi


def essayer(copie, fichier, avant, apres):
    """Applique une mutation dans la copie, lance les tests, remet le fichier. Rend le verdict (texte)."""
    chemin = copie / fichier
    origine = chemin.read_bytes()
    texte = origine.decode()
    n = texte.count(avant)
    if n != 1 or "\n" in avant.strip("\n") or avant == apres:
        return f"MOTIF INVALIDE (trouvé {n} fois)"
    try:
        chemin.write_text(texte.replace(avant, apres))
        if not cargo(copie, "test", "--no-run"):
            return "NE COMPILE PAS"
        # Une mutation qui survit est relancée : un test instable ne doit pas faire conclure trop vite.
        for _ in range(2):
            if not cargo(copie, "test"):
                return "DÉTECTÉE"
        return "SURVIVANTE"
    finally:
        chemin.write_bytes(origine)


def copier(dossier, numero):
    """Copie le dépôt (sans .git) dans un dossier temporaire, avec ce qui est déjà compilé."""
    copie = pathlib.Path(dossier) / str(numero)
    shutil.copytree(RACINE, copie, ignore=shutil.ignore_patterns(".git", "release"), symlinks=True)
    return copie


def main():
    # Un argument facultatif garde les mutations d'un seul fichier : `… mutations.py crypto`.
    filtre = sys.argv[1] if len(sys.argv) > 1 else ""
    travaux = [(m, "DÉTECTÉE") for m in MUTATIONS if filtre in m[0]]
    travaux += [(TEMOIN, "NE COMPILE PAS"), (TEMOIN_NEUTRE, "SURVIVANTE")]
    with tempfile.TemporaryDirectory() as dossier:
        # Une copie par ouvrier : ils travaillent en même temps sans se gêner, et le vrai `src/` n'est
        # jamais touché. `libres` prête une copie à celui qui en a besoin.
        libres = queue.Queue()
        with concurrent.futures.ThreadPoolExecutor(OUVRIERS) as ouvriers:
            copies = list(ouvriers.map(lambda n: copier(dossier, n), range(OUVRIERS)))
            if not cargo(copies[0], "test"):
                sys.exit("Les tests échouent AVANT toute mutation : corrige d'abord.")
            for copie in copies:
                libres.put(copie)

            def travailler(travail):
                (fichier, avant, apres, raison), attendu = travail
                copie = libres.get()
                try:
                    return essayer(copie, fichier, avant, apres), attendu, fichier, raison
                finally:
                    libres.put(copie)

            bons = 0
            for verdict, attendu, fichier, raison in ouvriers.map(travailler, travaux):
                bon = verdict == attendu
                bons += bon
                print(f"{'  ' if bon else '! '}{verdict:<15} {fichier:<18} {raison}", flush=True)
    print(f"\n{bons}/{len(travaux)} verdicts attendus (dont 2 témoins)")
    sys.exit(0 if bons == len(travaux) else 1)


if __name__ == "__main__":
    main()

"""Tests de mutation à la main : on casse volontairement une ligne du code, et les tests doivent échouer.

Utilisé par : Piotr, à la validation de chaque version, DANS le conteneur des outils :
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
import re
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
    ("src/decoupe.rs", "unwrap_or(self.tampon.len())", "unwrap_or(self.tampon.len().min(TAILLE_MIN))", "la_decoupe_est_figee, recoller"),
    ("src/decoupe.rs", "(TAILLE_MAX - self.tampon.len()) as u64", "(TAILLE_MAX - self.tampon.len()).min(5000) as u64", "les_bornes_sont_respectees"),
    # disque.rs (V0.1)
    ("src/disque.rs", "synchroniser(&fichier, chemin)?;", "let _ = &fichier;", "le_contenu_est_synchronise_avant_le_changement_de_nom"),
    ("src/disque.rs", "let _ = fs::remove_file(&temporaire);", "let _ = &temporaire;", "un_echec_ne_laisse_pas_de_temporaire"),
    ("src/disque.rs", ".mode(0o600)", ".mode(0o644)", "deposer_remplace_en_600"),
    ("src/disque.rs", "libc::O_NOFOLLOW | libc::O_NONBLOCK", "libc::O_NONBLOCK", "lire_refuse_lien_tube_dossier_et_fichier_trop_grand"),
    ("src/disque.rs", "if !fichier.metadata()?.is_file() {", "if false {", "lire_refuse_lien_tube_dossier_et_fichier_trop_grand"),
    ("src/disque.rs", ".take(borne + 1)", ".take(borne)", "lire_refuse_lien_tube_dossier_et_fichier_trop_grand"),
    # depot.rs (V0.1)
    ("src/depot.rs", "Err(Erreur::Abime { .. }) => Rangement::Repare,", "Err(Erreur::Abime { .. }) => Rangement::DejaLa,", "chaque_octet_abime_est_detecte_puis_repare"),
    ("src/depot.rs", "if suite != Rangement::DejaLa {", "if true {", "un_bloc_range_deux_fois_ne_prend_qu_une_place"),
    ("src/depot.rs", "self.a_synchroniser.insert(id.0[0]);", "if suite == Rangement::Nouveau { self.a_synchroniser.insert(id.0[0]); }", "synchroniser_couvre_aussi_les_blocs_deja_la"),
    ("src/depot.rs", "disque::synchroniser_dossier(&dossier)?;", "let _ = &dossier;", "synchroniser_couvre_aussi_les_blocs_deja_la"),
    ("src/depot.rs", "if bloc.len() > TAILLE_MAX {", "if false {", "un_bloc_trop_grand_est_refuse"),
    # depot.rs (V0.2)
    ("src/depot.rs", '[b"bloc", &id.0[..]].concat()', '[b"bloc", &id.0[..0]].concat()', "un_bloc_a_la_place_d_un_autre_est_refuse"),
    # crypto.rs (V0.2)
    ("src/crypto.rs", "let nonce: [u8; TAILLE_NONCE] = hasard()?;", "let nonce = [0u8; TAILLE_NONCE];", "un_nonce_ne_ressert_jamais"),
    ("src/crypto.rs", "aad: contexte, //", "aad: &[], //", "un_message_ne_s_ouvre_qu_intact_et_dans_son_contexte"),
    ("src/crypto.rs", "let sel: [u8; TAILLE_SEL] = hasard()?;", "let sel = [0u8; TAILLE_SEL];", "deux_depots_n_ont_rien_en_commun"),
    ("src/crypto.rs", "let tirage = Zeroizing::new(hasard::<96>()?);", "let tirage = [7u8; 96];", "deux_depots_n_ont_rien_en_commun"),
    ("src/crypto.rs", "new_from_slice(self.cle(1))", "new_from_slice(self.cle(0))", "un_vieux_config_s_ouvre_toujours"),
    ("src/crypto.rs", "self.0[n * 32..]", "self.0[n * 0..]", "deux_depots_n_ont_rien_en_commun (clés différentes)"),
    ("src/crypto.rs", "if !(M.contains(&m) && T.contains(&t) && P.contains(&p)) {", "if !(M.contains(&m) && T.contains(&t)) {", "des_reglages_demesures (voies)"),
    ("src/crypto.rs", "if !(M.contains(&m) && T.contains(&t) && P.contains(&p)) {", "if !(M.contains(&m) && P.contains(&p)) {", "des_reglages_demesures (passes)"),
    ("src/crypto.rs", "RangeInclusive<u32> = 64 * 1024..=", "RangeInclusive<u32> = 64 * 1024 - 1..=", "des_reglages_demesures (mémoire, plancher)"),
    ("src/crypto.rs", "..=2 * 1024 * 1024;", "..=2 * 1024 * 1024 + 1;", "des_reglages_demesures (mémoire, plafond)"),
    ("src/crypto.rs", "Algorithm::Argon2id", "Algorithm::Argon2d", "un_vieux_config_s_ouvre_toujours"),
    ("src/crypto.rs", "Version::V0x13", "Version::V0x10", "un_vieux_config_s_ouvre_toujours"),
    ("src/crypto.rs", "sceller(&cle, &config, &cles.0)?", "sceller(&cle, &config[..8], &cles.0)?", "config_aller_retour"),
    ("src/crypto.rs", "if config.len() != TAILLE_CONFIG {", "if config.len() < TAILLE_CLAIR {", "chaque_octet_de_config_modifie_est_refuse"),
    ("src/crypto.rs", 'write!(f, "Cles([masquées])")', 'write!(f, "Cles({:?})", self.0)', "debug_ne_montre_pas_les_cles"),
    # depot.rs (V0.3)
    ("src/depot.rs", "self.synchroniser()?;", "let _ = Depot::synchroniser;", "la_liste_vient_apres_la_synchronisation_de_tous_les_blocs"),
    ("src/depot.rs", "disque::synchroniser_dossier(&dossier)\n", "Ok(())\n", "la_liste_vient_apres_la_synchronisation_de_tous_les_blocs"),
    ("src/depot.rs", '[b"sauvegarde", nom.as_bytes()].concat()', 'nom[..0].as_bytes().to_vec()', "une_sauvegarde_renommee_est_refusee"),
    ("src/depot.rs", "if nom.is_empty() || !nom.bytes().all(permis) {", "if nom.is_empty() {", "les_noms_de_sauvegarde_ne_sont_pas_des_chemins"),
    ("src/depot.rs", "noms.sort_unstable();", "noms.sort_unstable_by(|a, b| b.cmp(a));", "une_seconde_sauvegarde_ne_coute_que_les_changements"),
    # manifeste.rs (V0.3)
    ("src/manifeste.rs", 'b"" | b"." | b".."', 'b"" | b"."', "les_chemins_dangereux_sont_refuses"),
    ("src/manifeste.rs", 'b"" | b"." | b".."', 'b"" | b".."', "les_chemins_dangereux_sont_refuses"),
    ("src/manifeste.rs", 'b"" | b"." | b".."', 'b"." | b".."', "les_chemins_dangereux_sont_refuses"),
    ("src/manifeste.rs", "&& !nom.contains(&0)", "", "les_chemins_dangereux_sont_refuses"),
    ("src/manifeste.rs", "is_some_and(|p| dossiers.contains(p))", "is_some_and(|p| vus.contains(p))", "on_ne_passe_jamais_par_un_lien_ni_par_un_parent_inconnu"),
    ("src/manifeste.rs", "if !vus.insert(&e.chemin) {", "if !vus.insert(&e.chemin) && false {", "on_ne_passe_jamais_par_un_lien_ni_par_un_parent_inconnu"),
    ("src/manifeste.rs", "if !octets.is_empty() || e.genre != Genre::Dossier {", "if !octets.is_empty() {", "la_liste_commence_par_son_dossier"),
    ("src/manifeste.rs", "if e.droits > 0o777 ||", "if", "droits_et_dates_impossibles_sont_refuses"),
    # sauvegarde.rs (V0.3)
    ("src/sauvegarde.rs", "starts_with(&source)", "starts_with(source.join(\"x\"))", "tubes_et_mauvaises_sources"),
    ("src/sauvegarde.rs", "bilan.ignores.push(relatif);", "", "tubes_et_mauvaises_sources"),
    ("src/sauvegarde.rs", "(i.ctime(), i.ctime_nsec())", "(0, 0)", "un_fichier_qui_change_pendant_la_lecture_arrete_tout"),
    ("src/sauvegarde.rs", ".create_new(true) //", ".create(true) //", "un_fichier_restaure_ne_suit_ni_n_ecrase_rien"),
    ("src/sauvegarde.rs", "if ecrits != taille {", "if false {", "une_taille_qui_ment_est_signalee"),
    ("src/sauvegarde.rs", "Ok(t) if t != taille =>", "Ok(t) if t != taille && false =>", "une_taille_qui_ment_est_signalee"),
    ("src/sauvegarde.rs", "fs::remove_file(chemin).map_err(Erreur::systeme(\"effacer\", chemin))?;", "", "une_taille_qui_ment_est_signalee"),
    ("src/sauvegarde.rs", "for e in liste.entrees.iter().rev() {", "for e in liste.entrees.iter() {", "les_droits_des_dossiers_sont_remis_en_dernier"),
    ("src/sauvegarde.rs", ".set_permissions(Permissions::from_mode(e.droits))", ".set_permissions(Permissions::from_mode(0o600))", "des_dossiers_au_hasard_reviennent_a_l_identique"),
    ("src/sauvegarde.rs", "v.problemes.push(e.to_string());", "", "une_sauvegarde_renommee_est_refusee"),
    # l'écriture par lots (V0.7)
    ("src/depot.rs", "self.ecrire_le_lot()?; //", "//", "un_lot_est_ecrit_en_entier_et_dans_l_ordre"),
    ("src/depot.rs", "if self.en_attente.len() == LOT {", "if self.en_attente.len() > LOT {", "un_lot_est_ecrit_en_entier_et_dans_l_ordre"),
    ("src/disque.rs", "resultat = resultat.and(r);", "let _ = r;", "un_echec_dans_le_lot_n_est_pas_perdu"),
    # le ménage (V0.4)
    ("src/sauvegarde.rs", "if garder == 0 {", "if false {", "le_menage_refuse_au_moindre_doute"),
    ("src/sauvegarde.rs", "depot.verrouiller_seul()?;", "let _ = Depot::verrouiller_seul;", "le_menage_veut_le_depot_pour_lui_seul"),
    ("src/sauvegarde.rs", "depot.sauvegardes()?.into_iter().rev()", "depot.sauvegardes()?.into_iter()", "le_menage_garde_les_dernieres_de_chaque_dossier"),
    ("src/sauvegarde.rs", "None => Groupe::Dossier(liste.source),", "None => Groupe::Dossier(PathBuf::new()),", "le_menage_garde_les_dernieres_de_chaque_dossier"),
    ("src/sauvegarde.rs", "if *deja == garder {", "if *deja > garder {", "le_menage_garde_les_dernieres_de_chaque_dossier"),
    ("src/sauvegarde.rs", "utiles.extend(blocs);", "drop(blocs);", "le_menage_garde_les_dernieres_de_chaque_dossier"),
    ("src/sauvegarde.rs", "if let Some(premier) = v.problemes.first() {", "if let Some(premier) = v.problemes.first().filter(|_| false) {", "le_menage_refuse_au_moindre_doute"),
    ("src/sauvegarde.rs", "    depot.effacer_restes()?;", "", "le_menage_efface_les_restes_d_ecritures_coupees"),
    ("src/depot.rs", "nom.len() == 32 && nom", "nom.len() < 33 || nom", "le_menage_efface_les_restes_d_ecritures_coupees"),
    ("src/depot.rs", 'disque::synchroniser_dossier(&self.racine.join("tmp"))', "Ok(())", "les_listes_partent_avant_les_blocs"),
    ("src/sauvegarde.rs", "if !effacer {", "if false {", "le_menage_garde_les_dernieres_de_chaque_dossier"),
    ("src/depot.rs", "(self.chemin_du_bloc(&id) == *p).then_some(id)", "Some(id)", "le_menage_ne_touche_pas_aux_fichiers_etrangers"),
    ("src/depot.rs", 'disque::synchroniser_dossier(&self.racine.join("sauvegardes"))', "Ok(())", "les_listes_partent_avant_les_blocs"),
    ("src/depot.rs", "self.verrou.try_lock()", "self.verrou.try_lock_shared()", "le_menage_veut_le_depot_pour_lui_seul"),
    ("src/depot.rs", "verrou.try_lock_shared().map_err(|e| occupe(racine, e))?;", "", "le_menage_veut_le_depot_pour_lui_seul"),
    # le format figé, relu dans le dépôt témoin (V1.0)
    ("src/crypto.rs", "Table::depuis_cle(self.cle(2))", "Table::depuis_cle(self.cle(1))", "sauvegarder_dans_le_temoin_ne_coute_aucun_bloc"),
    ("src/depot.rs", '[b"bloc", &id.0[..]].concat()', '[b"blob", &id.0[..]].concat()', "le_depot_temoin_se_relit"),
    # les sauvegardes nommées (V0.8)
    ("src/sauvegarde.rs", "Some(nom) => Groupe::Nom(nom),", "Some(_) => Groupe::Dossier(liste.source),", "le_menage_compte_ensemble_les_sauvegardes_du_meme_nom"),
    ("src/sauvegarde.rs", "Some(nom) => Groupe::Nom(nom),", "Some(_) => Groupe::Nom(String::new()),", "le_menage_compte_ensemble_les_sauvegardes_du_meme_nom"),
    ("src/sauvegarde.rs", "nom: nom.map(String::from),", "nom: nom.map(String::from).filter(|_| false),", "le_menage_compte_ensemble_les_sauvegardes_du_meme_nom"),
    ("src/manifeste.rs", "None => VERSION,", "None => VERSION_NOMMEE,", "les_deux_versions_de_la_liste_sont_figees"),
    ("src/manifeste.rs", ".filter(|n| nom_correct(n))", "", "les_mauvais_noms_sont_refuses"),
    ("src/manifeste.rs", "&& !nom.starts_with('-')", "", "les_mauvais_noms_sont_refuses"),
    ("src/manifeste.rs", "(1..=64).contains(&nom.len())", "nom.len() <= 64", "les_mauvais_noms_sont_refuses"),
    ("src/manifeste.rs", "(1..=64).contains(&nom.len())", "!nom.is_empty()", "les_mauvais_noms_sont_refuses"),
    ("src/manifeste.rs", "&& nom.bytes().all(permis)", "", "les_mauvais_noms_sont_refuses"),
    ("src/main.rs", "nom.filter(|n| !nom_correct(n))", "nom.filter(|_| false)", "un_mauvais_nom_de_sauvegarde_est_refuse"),
    # le changement de mot de passe (V0.6)
    ("src/depot.rs", "        self.effacer_restes()?;", "", "un_changement_coupe_ne_laisse_pas_de_second_mot_de_passe"),
    ("src/depot.rs", "        self.verrouiller_seul()?;", "        let _ = Depot::verrouiller_seul;", "changer_de_mot_de_passe_attend_les_autres_commandes"),
    ("src/depot.rs", "crypto::sceller_config(&self.cles, nouveau, parametres)?;", "crypto::creer_config(nouveau, parametres)?.1;", "changer_de_mot_de_passe_garde_les_blocs_et_ferme_l_ancien"),
    ("src/depot.rs", "disque::synchroniser_dossier(&self.racine)\n", "Ok(())\n", "changer_de_mot_de_passe_garde_les_blocs_et_ferme_l_ancien"),
    # saisie.rs (V0.2)
    ("src/saisie.rs", "if nombre_de_caracteres(&premier) < MOT_DE_PASSE_MIN {", "if false {", "creer_refuse_les_mauvaises_saisies"),
    ("src/saisie.rs", "if *premier != *second {", "if false {", "creer_refuse_les_mauvaises_saisies"),
]

# Invalide exprès (parenthèse manquante) : doit sortir « NE COMPILE PAS ».
TEMOIN = ("src/decoupe.rs", "self.tampon.is_empty()", "self.tampon.is_empty(", "témoin")
# Neutre exprès (seul un commentaire change) : doit sortir « SURVIVANTE ». Preuve que l'outil ne compte pas
# « DÉTECTÉE » un échec qui viendrait d'ailleurs que de la mutation.
TEMOIN_NEUTRE = ("src/decoupe.rs", "// `wrapping_add` : l'addition", "// (neutre) `wrapping_add` : l'addition", "témoin neutre")


def tests_verts(copie, nom=""):
    """Lance les tests dont le nom contient `nom` (tous par défaut), sauf celui des vrais réglages d'Argon2id : quatre fois 2 Gio en même temps ne
    tiendraient pas dans la mémoire du conteneur, et l'échec passerait pour une mutation détectée."""
    return cargo(copie, "test", options=["--", nom, "--skip", "vrais_reglages"])


def cargo(copie, *arguments, options=()):
    """Lance cargo dans une copie du dépôt ; rend True si la commande réussit. Sortie masquée.
    `--locked` : Cargo.lock n'est jamais modifié en silence."""
    commande = ["cargo", *arguments, "--locked", "--quiet", *options]
    try:
        return subprocess.run(commande, cwd=copie, capture_output=True, timeout=120).returncode == 0
    except subprocess.TimeoutExpired:
        return False  # une mutation peut créer une boucle sans fin : les tests n'ont pas réussi


def essayer(copie, fichier, avant, apres, raison):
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
        # D'abord le seul test nommé, bien plus rapide. S'il ne voit rien, toute la suite.
        nom = re.match(r"\w*", raison).group()
        if nom != "témoin" and not tests_verts(copie, nom):
            return "DÉTECTÉE"
        # Une mutation qui survit est relancée : un test instable ne doit pas faire conclure trop vite.
        for _ in range(2):
            if not tests_verts(copie):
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
            if not tests_verts(copies[0]):
                sys.exit("Les tests échouent AVANT toute mutation : corrige d'abord.")
            for copie in copies:
                libres.put(copie)

            def travailler(travail):
                (fichier, avant, apres, raison), attendu = travail
                copie = libres.get()
                try:
                    return essayer(copie, fichier, avant, apres, raison), attendu, fichier, raison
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

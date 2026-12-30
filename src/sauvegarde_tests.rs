//! Les tests de `sauvegarde.rs`, dans leur propre fichier parce qu'ils sont longs.
//! Tout se passe dans des dossiers temporaires, avec de faux fichiers.

use super::*;
use crate::crypto::ESSAI;
use crate::disque::{GESTES, Geste};
use crate::essai::{Dossier, Hasard};
use crate::manifeste::tests::{entree, lien, liste};
use std::cell::RefCell;
use std::ffi::OsString;
use std::os::unix::ffi::OsStringExt;
use std::process::Command;

const MDP: &[u8] = b"mot de passe fictif";

thread_local! {
    /// Un geste à faire au milieu de la lecture d'un fichier, pour jouer le programme qui écrit en même temps.
    static PENDANT: RefCell<Option<Box<dyn Fn()>>> = const { RefCell::new(None) };
}
pub fn pendant_la_lecture() {
    PENDANT.with_borrow(|p| p.iter().for_each(|geste| geste()));
}

fn neuf(d: &Dossier) -> Depot {
    Depot::creer(&d.chemin("depot"), MDP, &ESSAI).unwrap()
}

fn rouvrir(d: &Dossier) -> Depot {
    Depot::ouvrir(&d.chemin("depot"), MDP).unwrap()
}

/// Tout ce qui doit revenir à l'identique : genre, droits, date, contenu ou cible. Trié par chemin.
fn photo(racine: &Path) -> Vec<(PathBuf, String, Vec<u8>)> {
    let mut vues = Vec::new();
    let mut a_voir = vec![racine.to_path_buf()];
    while let Some(p) = a_voir.pop() {
        let i = fs::symlink_metadata(&p).unwrap();
        let mut infos = format!("{:o} {}.{}", i.mode(), i.mtime(), i.mtime_nsec());
        let mut contenu = Vec::new();
        if i.is_dir() {
            a_voir.extend(fs::read_dir(&p).unwrap().map(|e| e.unwrap().path()));
        } else if i.is_symlink() {
            contenu = fs::read_link(&p).unwrap().into_os_string().into_vec();
            infos = "lien".into(); // la date d'un lien n'est pas gardée
        } else {
            contenu = fs::read(&p).unwrap();
        }
        vues.push((p.strip_prefix(racine).unwrap().into(), infos, contenu));
    }
    vues.sort();
    vues
}

/// Une arborescence au hasard : noms bizarres, fichiers vides ou gros, liens cassés, droits et dates variés.
fn arbre_au_hasard(racine: &Path, h: &mut Hasard) {
    fs::create_dir(racine).unwrap();
    let mut dossiers = vec![racine.to_path_buf()];
    let mut reglages = Vec::new();
    for i in 0..30 {
        let debut: &[u8] = [
            &b"simple"[..],
            b"avec espace",
            b"\xff\xfe pas utf8",
            b"ligne\nbis",
            b"...",
        ][h.sous(5)];
        let nom = OsString::from_vec([debut, i.to_string().as_bytes()].concat());
        let chemin = dossiers[h.sous(dossiers.len())].join(nom);
        match h.sous(6) {
            0 | 1 => {
                fs::create_dir(&chemin).unwrap();
                dossiers.push(chemin.clone());
            }
            2 => {
                let cible = ["/etc/absent", "../../..", "simple0", "."][h.sous(4)];
                symlink(cible, &chemin).unwrap();
                continue;
            }
            n => {
                let taille = [0, h.sous(500), h.sous(2_000_000)][n - 3];
                fs::write(&chemin, h.octets(taille)).unwrap();
            }
        }
        reglages.push((chemin, h.sous(0o1000) as u32, h.sous(2_000_000_000) as u64));
    }
    for (chemin, droits, date) in reglages.iter().rev() {
        let ouvert = File::open(chemin).unwrap();
        let date = UNIX_EPOCH + Duration::new(*date, 123_456_789);
        ouvert
            .set_permissions(Permissions::from_mode(*droits))
            .unwrap();
        ouvert
            .set_times(FileTimes::new().set_modified(date))
            .unwrap();
    }
}

/// La plupart des tests sauvegardent sans nom.
fn sauvegarder(depot: &mut Depot, source: &Path) -> Result<Bilan, Erreur> {
    super::sauvegarder(depot, source, None)
}

/// Une petite arborescence connue, pour les tests qui ont besoin de compter.
fn petit_arbre(racine: &Path) {
    fs::create_dir_all(racine.join("sous/dossier")).unwrap();
    fs::write(racine.join("a"), "premier fichier").unwrap();
    fs::write(racine.join("sous/b"), "second fichier").unwrap();
    fs::write(racine.join("sous/dossier/c"), "premier fichier").unwrap(); // même contenu que `a`
    symlink("../a", racine.join("sous/lien")).unwrap();
}

#[test]
fn des_dossiers_au_hasard_reviennent_a_l_identique() {
    let d = Dossier::nouveau();
    let mut depot = neuf(&d);
    for graine in 0..8 {
        let source = d.chemin(&format!("source{graine}"));
        let retour = d.chemin(&format!("retour{graine}"));
        arbre_au_hasard(&source, &mut Hasard(100 + graine));
        let b = sauvegarder(&mut depot, &source).unwrap();
        assert_eq!(b.ignores, [] as [PathBuf; 0]);
        // Relu par un dépôt rouvert, qui n'a rien gardé en mémoire.
        assert_eq!(restaurer(&rouvrir(&d), &b.nom, &retour), Ok(vec![]));
        assert!(photo(&source) == photo(&retour), "graine {graine}");
    }
    let v = verifier(&depot).unwrap();
    assert_eq!((v.sauvegardes, v.inutilises), (8, 0));
    assert_eq!(v.problemes, [] as [String; 0]);
}

#[test]
fn une_seconde_sauvegarde_ne_coute_que_les_changements() {
    let d = Dossier::nouveau();
    let source = d.chemin("source");
    petit_arbre(&source);
    let gros = Hasard(30).octets(6_000_000);
    fs::write(source.join("gros"), &gros).unwrap();
    let mut depot = neuf(&d);
    let b = sauvegarder(&mut depot, &source).unwrap();
    // `a` et `c` ont le même contenu : un seul bloc pour les deux.
    assert_eq!((b.fichiers, b.octets), (4, 6_000_044));
    assert_eq!(b.octets_nouveaux, 6_000_029);
    // Rien n'a changé : rien n'est ajouté.
    let b2 = sauvegarder(&mut rouvrir(&d), &source).unwrap();
    assert_eq!((b2.blocs_nouveaux, b2.blocs_repares), (0, 0));
    // Même faites dans la même seconde, les sauvegardes restent dans l'ordre.
    assert_eq!(depot.sauvegardes().unwrap(), [&b.nom[..], &b2.nom[..]]);
    // Un octet inséré au début du gros fichier : seuls quelques blocs sont ajoutés.
    fs::write(source.join("gros"), [b"!", &gros[..]].concat()).unwrap();
    let b3 = sauvegarder(&mut rouvrir(&d), &source).unwrap();
    assert!((1..=5).contains(&b3.blocs_nouveaux), "{b3:?}");
    // Et la première sauvegarde n'a pas bougé.
    restaurer(&depot, &b.nom, &d.chemin("retour")).unwrap();
    assert_eq!(fs::read(d.chemin("retour/gros")).unwrap(), gros);
}

#[test]
fn tubes_et_mauvaises_sources() {
    let d = Dossier::nouveau();
    let source = d.chemin("source");
    petit_arbre(&source);
    crate::essai::tube(&source.join("tube"));
    let mut depot = neuf(&d);
    // Un tube est signalé, et n'empêche pas le reste (ni ne bloque la lecture).
    let b = sauvegarder(&mut depot, &source).unwrap();
    assert_eq!((b.fichiers, b.ignores), (3, vec![PathBuf::from("tube")]));
    // Un fichier à la place d'un dossier, un dossier absent, un dossier qui contient le dépôt.
    for mauvaise in [source.join("a"), d.chemin("absent"), d.0.clone()] {
        assert!(sauvegarder(&mut depot, &mauvaise).is_err(), "{mauvaise:?}");
    }
    assert_eq!(depot.sauvegardes().unwrap().len(), 1);
}

#[test]
fn un_fichier_qui_change_pendant_la_lecture_arrete_tout() {
    let d = Dossier::nouveau();
    let source = d.chemin("source");
    petit_arbre(&source);
    let mut depot = neuf(&d);
    let a = source.join("a");
    // Même taille et même date de modification : seule `ctime` trahit le changement.
    let date = fs::metadata(&a).unwrap().modified().unwrap();
    PENDANT.set(Some(Box::new(move || {
        std::thread::sleep(Duration::from_millis(20)); // l'horloge des fichiers avance par petits pas
        fs::write(&a, "PREMIER fichier").unwrap();
        let ouvert = OpenOptions::new().write(true).open(&a).unwrap();
        ouvert
            .set_times(FileTimes::new().set_modified(date))
            .unwrap();
    })));
    let r = sauvegarder(&mut depot, &source);
    PENDANT.set(None);
    assert!(
        matches!(&r, Err(Erreur::Refus(m)) if m.contains("a changé")),
        "{r:?}"
    );
    assert_eq!(depot.sauvegardes().unwrap().len(), 0);
    assert!(sauvegarder(&mut depot, &source).is_ok());
}

#[test]
fn restaurer_n_ecrase_jamais_rien() {
    let d = Dossier::nouveau();
    petit_arbre(&d.chemin("source"));
    let mut depot = neuf(&d);
    let nom = sauvegarder(&mut depot, &d.chemin("source")).unwrap().nom;
    fs::create_dir(d.chemin("existe")).unwrap();
    symlink("existe", d.chemin("lien")).unwrap();
    for destination in ["existe", "lien"] {
        assert!(restaurer(&depot, &nom, &d.chemin(destination)).is_err());
    }
    assert_eq!(fs::read_dir(d.chemin("existe")).unwrap().count(), 0);
}

/// La seconde barrière, essayée sans la première : même si une liste piégée passait, un fichier ne s'écrit
/// ni par-dessus un autre, ni à travers un lien.
#[test]
fn un_fichier_restaure_ne_suit_ni_n_ecrase_rien() {
    let d = Dossier::nouveau();
    let depot = neuf(&d);
    fs::write(d.chemin("precieux"), "intact").unwrap();
    symlink(d.chemin("precieux"), d.chemin("lien")).unwrap();
    symlink(d.chemin("absent"), d.chemin("casse")).unwrap();
    let e = entree("f", Genre::Dossier);
    for nom in ["precieux", "lien", "casse"] {
        assert!(restaurer_un_fichier(&depot, &e, 0, &[], &d.chemin(nom)).is_err());
    }
    assert_eq!(fs::read(d.chemin("precieux")).unwrap(), b"intact");
    assert!(!d.chemin("absent").exists());
}

/// Un dossier que son propriétaire ne peut pas traverser (600), avec un autre dedans : ses droits doivent être
/// remis APRÈS ceux de son contenu.
#[test]
fn les_droits_des_dossiers_sont_remis_en_dernier() {
    let d = Dossier::nouveau();
    fs::set_permissions(&d.0, Permissions::from_mode(0o777)).unwrap();
    // Les tests tournent en root dans le conteneur, et root ignore les droits. `setfsuid` donne à ce seul fil
    // l'identité d'un compte ordinaire (nobody) pour tout ce qui touche aux fichiers.
    // SÛR : l'appel ne prend qu'un nombre, aucun pointeur, et ne change que le fil de ce test.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    unsafe { libc::setfsuid(65534) };
    let mut depot = neuf(&d);
    let ferme = Entree {
        droits: 0o600,
        ..entree("ferme", Genre::Dossier)
    };
    let l = liste(vec![ferme, entree("ferme/dedans", Genre::Dossier)]);
    depot.deposer_sauvegarde("s", &l.encoder()).unwrap();
    let r = restaurer(&depot, "s", &d.chemin("retour"));
    let traversable = fs::metadata(d.chemin("retour/ferme/dedans")).is_ok();
    // SÛR : comme au-dessus. On redevient root, pour pouvoir effacer le dossier du test.
    // nosemgrep: rust.lang.security.unsafe-usage.unsafe-usage
    unsafe { libc::setfsuid(0) };
    assert_eq!(r, Ok(vec![]));
    assert!(
        !traversable,
        "le test ne tourne pas vraiment en compte ordinaire"
    );
}

/// Des listes piégées, chiffrées avec la BONNE clé : le pire cas. Rien ne doit apparaître hors du dossier
/// choisi, ni même dedans : la liste est refusée avant la première écriture.
#[test]
fn une_liste_piegee_ne_sort_jamais_du_dossier_choisi() {
    let d = Dossier::nouveau();
    let mut depot = neuf(&d);
    let bloc = depot.ranger_et_ecrire(b"piege").unwrap().0;
    let fichier = || Genre::Fichier {
        taille: 5,
        blocs: vec![bloc],
    };
    let dehors = d.chemin("dehors");
    fs::create_dir(&dehors).unwrap();
    let absolu = dehors.join("x").to_str().unwrap().to_string();
    let pieges = [
        vec![entree("../x", fichier())],
        vec![entree("../../x", fichier())],
        vec![entree("a", Genre::Dossier), entree("a/../../x", fichier())],
        vec![entree(&absolu, fichier())],
        vec![
            entree("l", lien(dehors.to_str().unwrap())),
            entree("l/x", fichier()),
        ],
        vec![
            entree("l", lien("../dehors")),
            entree("l", Genre::Dossier),
            entree("l/x", fichier()),
        ],
    ];
    let avant = photo(&dehors);
    for (i, piege) in pieges.into_iter().enumerate() {
        let nom = format!("piege{i}");
        depot
            .deposer_sauvegarde(&nom, &liste(piege).encoder())
            .unwrap();
        assert!(restaurer(&depot, &nom, &d.chemin("retour")).is_err(), "{i}");
        assert!(!d.chemin("retour").exists(), "{i}");
        assert!(!d.chemin("x").exists(), "{i}");
        assert_eq!(photo(&dehors), avant, "{i}");
    }
    assert_eq!(verifier(&depot).unwrap().problemes.len(), 6);
}

#[test]
fn une_taille_qui_ment_est_signalee() {
    let d = Dossier::nouveau();
    let mut depot = neuf(&d);
    let blocs = vec![depot.ranger_et_ecrire(b"12345").unwrap().0];
    let fausse = liste(vec![entree("f", Genre::Fichier { taille: 6, blocs })]);
    depot
        .deposer_sauvegarde("fausse", &fausse.encoder())
        .unwrap();
    assert_eq!(verifier(&depot).unwrap().problemes.len(), 1);
    let rates = restaurer(&depot, "fausse", &d.chemin("retour")).unwrap();
    assert_eq!(rates.len(), 1);
    assert!(!d.chemin("retour/f").exists());
}

#[test]
fn les_noms_de_sauvegarde_ne_sont_pas_des_chemins() {
    let d = Dossier::nouveau();
    let depot = neuf(&d);
    for nom in ["../config", "..", "", "/etc/passwd", "a/b", "a\0b"] {
        assert!(matches!(
            depot.lire_sauvegarde(nom),
            Err(Erreur::Abime {
                raison: "ce n'est pas un nom de sauvegarde",
                ..
            })
        ));
    }
}

/// Le dépôt abîmé octet par octet, puis fichier par fichier : chaque dégât est vu par `verifier`, et un fichier
/// restauré est toujours le bon.
#[test]
fn chaque_octet_abime_du_depot_est_signale() {
    let d = Dossier::nouveau();
    let source = d.chemin("source");
    petit_arbre(&source);
    let mut depot = neuf(&d);
    let nom = sauvegarder(&mut depot, &source).unwrap().nom;
    let mut fichiers = depot.fichiers_de_blocs().unwrap();
    assert_eq!(fichiers.len(), 2);
    fichiers.push(d.chemin("depot/sauvegardes").join(&nom));
    let problemes = || verifier(&depot).unwrap().problemes.len();
    for f in &fichiers {
        let sain = fs::read(f).unwrap();
        for i in 0..sain.len() {
            let mut faux = sain.clone();
            faux[i] ^= 1 << (i % 8);
            fs::write(f, &faux).unwrap();
            assert!(problemes() > 0, "{f:?}, octet {i}");
        }
        fs::remove_file(f).unwrap();
        // Une sauvegarde effacée en entier ne se voit pas : c'est une limite connue, écrite dans le README.
        assert_eq!(problemes() > 0, f.starts_with(d.chemin("depot/blocs")));
        fs::write(f, &sain).unwrap();
        assert_eq!(problemes(), 0);
    }
    // Un seul bloc perdu : les autres fichiers reviennent, et celui qui manque est nommé.
    let (b, _) = rouvrir(&d).ranger_et_ecrire(b"second fichier").unwrap();
    fs::write(depot.chemin_du_bloc(&b), "n'importe quoi").unwrap();
    let rates = restaurer(&depot, &nom, &d.chemin("retour")).unwrap();
    assert_eq!(rates.len(), 1);
    assert_eq!(rates[0].0, Path::new("sous/b"));
    assert!(!d.chemin("retour/sous/b").exists());
    assert_eq!(
        fs::read(d.chemin("retour/sous/dossier/c")).unwrap(),
        b"premier fichier"
    );
    // Une nouvelle sauvegarde du même dossier répare le bloc, y compris pour l'ancienne.
    assert_eq!(
        sauvegarder(&mut rouvrir(&d), &source)
            .unwrap()
            .blocs_repares,
        1
    );
    assert_eq!(problemes(), 0);
}

#[test]
fn une_sauvegarde_renommee_est_refusee() {
    let d = Dossier::nouveau();
    petit_arbre(&d.chemin("source"));
    let mut depot = neuf(&d);
    let nom = sauvegarder(&mut depot, &d.chemin("source")).unwrap().nom;
    let dossier = d.chemin("depot/sauvegardes");
    fs::rename(
        dossier.join(nom),
        dossier.join("2099-01-01_000000-000000-00000000"),
    )
    .unwrap();
    assert_eq!(verifier(&depot).unwrap().problemes.len(), 1);
}

/// L'ordre des gestes, celui qui protège d'une coupure : tous les blocs et leurs dossiers sont synchronisés
/// avant que la sauvegarde existe, et la sauvegarde l'est avant d'annoncer la réussite.
#[test]
fn la_liste_vient_apres_la_synchronisation_de_tous_les_blocs() {
    let d = Dossier::nouveau();
    petit_arbre(&d.chemin("source"));
    let mut depot = neuf(&d);
    GESTES.take();
    let nom = sauvegarder(&mut depot, &d.chemin("source")).unwrap().nom;
    let gestes = GESTES.take();
    let dossier = d.chemin("depot/sauvegardes");
    let existe = Geste::Renomme(dossier.join(nom));
    let instant = gestes.iter().position(|g| *g == existe).unwrap();
    for bloc in depot.fichiers_de_blocs().unwrap() {
        let ou = |g: Geste| gestes.iter().position(|x| *x == g).unwrap();
        let range = ou(Geste::Renomme(bloc.clone()));
        let sur = ou(Geste::Synchronise(bloc.parent().unwrap().into()));
        assert!(range < sur && sur < instant);
    }
    assert_eq!(gestes[instant + 1..], [Geste::Synchronise(dossier)]);
}

/// Le travail du processus qu'on tue. `#[ignore]` : il ne tourne que lancé par le test suivant.
#[test]
#[ignore = "lancé par une_coupure_ne_perd_jamais_une_sauvegarde"]
fn enfant_qui_sauvegarde() {
    let ici = PathBuf::from(std::env::var("GRENIER_ESSAI_DEPOT").unwrap());
    let mut depot = Depot::ouvrir(&ici.join("depot"), MDP).unwrap();
    sauvegarder(&mut depot, &ici.join("source")).unwrap();
}

/// On coupe à chaque instant d'une seconde sauvegarde. À chaque fois : la première se restaure à l'identique,
/// la seconde est absente ou complète, et recommencer marche.
#[test]
fn une_coupure_ne_perd_jamais_une_sauvegarde() {
    let mut absentes = 0;
    for n in 1.. {
        let d = Dossier::nouveau();
        let source = d.chemin("source");
        petit_arbre(&source);
        let ancienne = photo(&source);
        let premiere = sauvegarder(&mut neuf(&d), &source).unwrap().nom;
        fs::write(source.join("a"), "contenu tout neuf").unwrap();
        fs::write(source.join("nouveau"), "encore un").unwrap();
        // Aucun enjeu de sécurité : le test ne fait que se relancer lui-même.
        // nosemgrep: rust.lang.security.current-exe.current-exe
        let sortie = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sauvegarde::tests::enfant_qui_sauvegarde",
                "--ignored",
            ])
            .env("GRENIER_ESSAI_DEPOT", &d.0)
            .env("GRENIER_ESSAI_ARRET", n.to_string())
            .output()
            .unwrap();
        let mut depot = rouvrir(&d);
        assert_eq!(
            verifier(&depot).unwrap().problemes,
            [] as [String; 0],
            "arrêt {n}"
        );
        assert_eq!(restaurer(&depot, &premiere, &d.chemin("r1")), Ok(vec![]));
        assert!(photo(&d.chemin("r1")) == ancienne, "arrêt {n}");
        let noms = depot.sauvegardes().unwrap();
        if noms.len() == 1 {
            absentes += 1;
            assert!(!sortie.status.success());
        } else {
            assert_eq!(restaurer(&depot, &noms[1], &d.chemin("r2")), Ok(vec![]));
            assert!(photo(&d.chemin("r2")) == photo(&source), "arrêt {n}");
        }
        assert!(sauvegarder(&mut depot, &source).is_ok(), "arrêt {n}");
        if sortie.status.success() {
            // 2 blocs et 1 liste, 5 instants chacun ; 1 par dossier synchronisé ; la liste en a un de plus.
            assert!(
                absentes >= 15 && n >= 18,
                "{absentes} arrêts avant la liste, {n} en tout"
            );
            return;
        }
    }
}

/// Un dépôt avec deux sauvegardes de `source` ; seul le lien n'a pas changé entre les deux.
/// Rend le nom de l'ancienne et de la nouvelle. Le dépôt est refermé : le ménage le veut pour lui seul.
fn deux_sauvegardes(d: &Dossier) -> (String, String) {
    let source = d.chemin("source");
    petit_arbre(&source);
    let mut depot = neuf(d);
    let ancienne = sauvegarder(&mut depot, &source).unwrap().nom;
    fs::write(source.join("a"), "a tout neuf").unwrap();
    fs::write(source.join("sous/b"), "b tout neuf").unwrap();
    fs::write(source.join("sous/dossier/c"), "c tout neuf").unwrap();
    (ancienne, sauvegarder(&mut depot, &source).unwrap().nom)
}

#[test]
fn le_menage_garde_les_dernieres_de_chaque_dossier() {
    let d = Dossier::nouveau();
    // `autre` n'est sauvegardé qu'une fois, avant tout le reste : c'est sa seule copie.
    let autre = d.chemin("autre");
    petit_arbre(&autre);
    let seule = sauvegarder(&mut neuf(&d), &autre).unwrap().nom;
    let source = d.chemin("source");
    fs::create_dir(&source).unwrap();
    let mut noms = Vec::new();
    for i in 0..4 {
        fs::write(source.join("f"), format!("version {i}")).unwrap();
        // Un contenu commun aux deux dossiers : son bloc sert encore à `autre`.
        fs::write(source.join("commun"), "premier fichier").unwrap();
        noms.push(sauvegarder(&mut rouvrir(&d), &source).unwrap().nom);
    }
    // À blanc : la même réponse, et rien n'a bougé.
    let avant = photo(&d.chemin("depot"));
    let prevu = menage(rouvrir(&d), 2, false).unwrap();
    assert!(photo(&d.chemin("depot")) == avant);
    let fait = menage(rouvrir(&d), 2, true).unwrap();
    assert_eq!(prevu, fait);
    let attendues = [&noms[3], &noms[2], &seule].map(String::clone);
    assert_eq!(fait.gardees, attendues);
    assert_eq!(fait.effacees, [&noms[1], &noms[0]].map(String::clone));
    // Deux blocs en trop : « version 0 » et « version 1 ». 9 octets chacun, plus le chiffrement.
    let taille = 9 + crate::crypto::SURCOUT as u64;
    assert_eq!((fait.blocs, fait.octets), (2, 2 * taille));

    let depot = rouvrir(&d);
    let v = verifier(&depot).unwrap();
    assert_eq!(v.problemes, [] as [String; 0]);
    assert_eq!((v.sauvegardes, v.inutilises), (3, 0));
    assert_eq!(restaurer(&depot, &seule, &d.chemin("r1")), Ok(vec![]));
    assert!(photo(&d.chemin("r1")) == photo(&autre));
    assert_eq!(restaurer(&depot, &noms[3], &d.chemin("r2")), Ok(vec![]));
    assert!(photo(&d.chemin("r2")) == photo(&source));
}

/// Le cas du homelab : un dossier neuf par date, tous sauvegardés sous le même nom.
#[test]
fn le_menage_compte_ensemble_les_sauvegardes_du_meme_nom() {
    let d = Dossier::nouveau();
    neuf(&d);
    let jour = |i: usize| d.chemin(&format!("jour{i}"));
    for i in 0..4 {
        fs::create_dir(jour(i)).unwrap();
        fs::write(jour(i).join("f"), format!("version {i}")).unwrap();
        fs::write(jour(i).join("commun"), "le même tous les jours").unwrap();
    }
    let faire = |i, nom| {
        let r = super::sauvegarder(&mut rouvrir(&d), &jour(i), nom);
        r.unwrap().nom
    };
    // Avant les noms : ces deux-là sont chacune la seule de leur dossier.
    let anciennes = [faire(0, None), faire(1, None)];
    // `photos` a les mêmes blocs que `homelab` ce jour-là.
    let photos = faire(2, Some("photos"));
    let h: Vec<_> = (0..4).map(|i| faire(i, Some("homelab"))).collect();
    let avant = photo(&d.chemin("depot"));
    let prevu = menage(rouvrir(&d), 1, false).unwrap();
    assert!(photo(&d.chemin("depot")) == avant);
    assert_eq!(prevu.effacees, [&h[2], &h[1], &h[0]].map(String::clone));
    let gardees = [&h[3], &photos, &anciennes[1], &anciennes[0]].map(String::clone);
    assert_eq!(prevu.gardees, gardees);
    // Tous leurs blocs servent encore ailleurs.
    assert_eq!(prevu.blocs, 0);
    assert_eq!(prevu.origines[&h[0]], format!("homelab : {:?}", jour(0)));
    assert_eq!(prevu.origines[&anciennes[0]], format!("{:?}", jour(0)));

    assert_eq!(menage(rouvrir(&d), 1, true).unwrap(), prevu);
    let depot = rouvrir(&d);
    assert_eq!(verifier(&depot).unwrap().problemes, [] as [String; 0]);
    for (nom, i) in gardees.iter().zip([3, 2, 1, 0]) {
        let retour = d.chemin(&format!("retour{i}"));
        assert_eq!(restaurer(&depot, nom, &retour), Ok(vec![]));
        assert!(photo(&retour) == photo(&jour(i)));
    }
}

#[test]
fn le_menage_refuse_au_moindre_doute() {
    let d = Dossier::nouveau();
    let (ancienne, nouvelle) = deux_sauvegardes(&d);
    let refuse = |garder, quoi: &str| {
        let avant = photo(&d.chemin("depot"));
        assert!(menage(rouvrir(&d), garder, true).is_err(), "{quoi}");
        assert!(photo(&d.chemin("depot")) == avant, "{quoi}");
    };
    refuse(0, "garder zéro sauvegarde");
    // Une liste illisible, même celle qui allait partir.
    let liste = d.chemin("depot/sauvegardes").join(&ancienne);
    let saine = fs::read(&liste).unwrap();
    fs::write(&liste, &saine[1..]).unwrap();
    refuse(1, "liste abîmée");
    fs::write(&liste, &saine).unwrap();
    // Un bloc de la sauvegarde gardée a disparu.
    let (b, _) = rouvrir(&d).ranger_et_ecrire(b"b tout neuf").unwrap();
    fs::remove_file(rouvrir(&d).chemin_du_bloc(&b)).unwrap();
    refuse(1, "bloc absent");
    rouvrir(&d).ranger_et_ecrire(b"b tout neuf").unwrap();
    // Présent mais abîmé, dans la sauvegarde gardée : l'ancienne est peut-être la seule bonne.
    let bloc = rouvrir(&d).chemin_du_bloc(&b);
    let sain = fs::read(&bloc).unwrap();
    fs::write(&bloc, &sain[1..]).unwrap();
    refuse(1, "bloc abîmé");
    fs::write(&bloc, &sain).unwrap();
    // Un fichier étranger parmi les listes.
    let etranger = d.chemin("depot/sauvegardes/.directory");
    fs::write(&etranger, "").unwrap();
    refuse(1, "fichier étranger");
    fs::remove_file(&etranger).unwrap();
    // Tout est revenu : le ménage passe.
    let m = menage(rouvrir(&d), 1, true).unwrap();
    assert_eq!((m.gardees, m.effacees), (vec![nouvelle], vec![ancienne]));
}

/// Une écriture coupée laisse un temporaire : le ménage, seul dans le dépôt, sait que plus personne ne l'écrit.
#[test]
fn le_menage_efface_les_restes_d_ecritures_coupees() {
    let d = Dossier::nouveau();
    deux_sauvegardes(&d);
    let reste = d.chemin("depot/tmp").join("0a".repeat(16));
    let etranger = d.chemin("depot/tmp/notes.txt");
    fs::write(&reste, "moitié de bloc").unwrap();
    fs::write(&etranger, "à moi").unwrap();
    assert_eq!(menage(rouvrir(&d), 1, false).unwrap().restes, 1);
    assert!(reste.exists());
    assert_eq!(menage(rouvrir(&d), 1, true).unwrap().restes, 1);
    assert!(!reste.exists() && etranger.exists());
}

#[test]
fn le_menage_ne_touche_pas_aux_fichiers_etrangers() {
    let d = Dossier::nouveau();
    deux_sauvegardes(&d);
    let zeros = "0".repeat(64);
    // Presque le nom d'un bloc : trop long, en majuscules, ou dans le mauvais dossier.
    let etrangers = [
        d.chemin("depot/blocs/00/notes.txt"),
        d.chemin("depot/blocs/00").join(format!("{zeros}.bak")),
        d.chemin("depot/blocs/aa").join("AA".repeat(32)),
        d.chemin("depot/blocs/01").join(&zeros),
    ];
    for f in &etrangers {
        fs::write(f, "à moi").unwrap();
    }
    menage(rouvrir(&d), 1, true).unwrap();
    for f in &etrangers {
        assert_eq!(fs::read(f).unwrap(), "à moi".as_bytes(), "{f:?}");
    }
}

/// Une sauvegarde en cours a déjà rangé des blocs qu'aucune liste ne cite : le ménage les effacerait.
#[test]
fn le_menage_veut_le_depot_pour_lui_seul() {
    let d = Dossier::nouveau();
    deux_sauvegardes(&d);
    let mut en_cours = rouvrir(&d);
    let (id, _) = en_cours
        .ranger_et_ecrire(b"pas encore dans une liste")
        .unwrap();
    assert!(matches!(
        menage(rouvrir(&d), 1, true),
        Err(Erreur::Refus(_))
    ));
    assert!(en_cours.lire(&id).is_ok());
    // À blanc, il ne détruit rien : il n'a pas besoin d'être seul.
    assert!(menage(rouvrir(&d), 1, false).is_ok());
    drop(en_cours);
    // Et pendant un ménage, personne d'autre n'entre.
    let seul = rouvrir(&d);
    seul.verrouiller_seul().unwrap();
    assert!(matches!(
        Depot::ouvrir(&d.chemin("depot"), MDP),
        Err(Erreur::Refus(_))
    ));
    drop(seul);
    assert!(menage(rouvrir(&d), 1, true).is_ok());
}

/// L'ordre qui protège d'une coupure de courant : l'effacement des listes est sur le disque avant qu'un
/// premier bloc parte.
#[test]
fn les_listes_partent_avant_les_blocs() {
    let d = Dossier::nouveau();
    let (ancienne, _) = deux_sauvegardes(&d);
    let depot = rouvrir(&d);
    GESTES.take();
    let m = menage(depot, 1, true).unwrap();
    let gestes = GESTES.take();
    let dossier = d.chemin("depot/sauvegardes");
    assert_eq!(
        gestes[..2],
        [
            Geste::Efface(dossier.join(ancienne)),
            Geste::Synchronise(dossier)
        ]
    );
    let blocs = d.chemin("depot/blocs");
    let bloc = |g: &Geste| matches!(g, Geste::Efface(p) if p.starts_with(&blocs));
    assert!(m.blocs == 2 && gestes.len() == 5 && gestes[2..4].iter().all(bloc));
}

/// Le travail du processus qu'on tue. `#[ignore]` : il ne tourne que lancé par le test suivant.
#[test]
#[ignore = "lancé par un_menage_coupe_ne_perd_rien"]
fn enfant_qui_fait_le_menage() {
    let ici = PathBuf::from(std::env::var("GRENIER_ESSAI_DEPOT").unwrap());
    menage(Depot::ouvrir(&ici.join("depot"), MDP).unwrap(), 1, true).unwrap();
}

/// On coupe à chaque instant d'un ménage. À chaque fois : la sauvegarde gardée se restaure à l'identique, et
/// recommencer finit le travail.
#[test]
fn un_menage_coupe_ne_perd_rien() {
    for n in 1.. {
        let d = Dossier::nouveau();
        let (_, nouvelle) = deux_sauvegardes(&d);
        // Aucun enjeu de sécurité : le test ne fait que se relancer lui-même.
        // nosemgrep: rust.lang.security.current-exe.current-exe
        let sortie = Command::new(std::env::current_exe().unwrap())
            .args([
                "--exact",
                "sauvegarde::tests::enfant_qui_fait_le_menage",
                "--ignored",
            ])
            .env("GRENIER_ESSAI_DEPOT", &d.0)
            .env("GRENIER_ESSAI_ARRET", n.to_string())
            .output()
            .unwrap();
        let depot = rouvrir(&d);
        let v = verifier(&depot).unwrap();
        assert_eq!(v.problemes, [] as [String; 0], "arrêt {n}");
        assert_eq!(restaurer(&depot, &nouvelle, &d.chemin("r")), Ok(vec![]));
        assert!(photo(&d.chemin("r")) == photo(&d.chemin("source")), "{n}");
        drop(depot);
        assert_eq!(
            menage(rouvrir(&d), 1, true).unwrap().gardees,
            [nouvelle],
            "arrêt {n}"
        );
        assert_eq!(verifier(&rouvrir(&d)).unwrap().inutilises, 0, "arrêt {n}");
        if sortie.status.success() {
            // Une liste, son dossier, deux blocs, `tmp/` : cinq instants, tous essayés.
            assert_eq!(n, 6, "nombre d'instants essayés");
            return;
        }
    }
}

#[test]
fn les_dates_lisibles_sont_justes() {
    for (secondes, attendu) in [
        (0, "1970-01-01_000000"),
        (-1, "1969-12-31_235959"),
        (951_782_400, "2000-02-29_000000"),
        (1_709_251_199, "2024-02-29_235959"),
        (1_798_761_599, "2026-12-31_235959"),
        (4_107_542_400, "2100-03-01_000000"),
    ] {
        assert_eq!(date_lisible(secondes), attendu);
    }
}

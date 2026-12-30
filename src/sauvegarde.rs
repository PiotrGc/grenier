//! Sauvegarder un dossier, le restaurer, vérifier le dépôt (V0.3), faire le ménage (V0.4).
//! Utilisé par : `main.rs`.
//!
//! L'ordre fait la sûreté : tous les blocs d'abord, la liste des fichiers en dernier. Avant la liste, la
//! sauvegarde n'existe pas ; après, elle est complète. Une coupure ne laisse au pire que des blocs en trop.

use std::collections::{HashMap, HashSet};
use std::fs::{self, DirBuilder, File, FileTimes, Metadata, OpenOptions, Permissions};
use std::io::Write;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::decoupe::{Decoupeur, Table};
use crate::depot::{Depot, Empreinte, Rangement};
use crate::disque;
use crate::erreur::Erreur;
use crate::manifeste::{Entree, Genre, Manifeste};

/// Ce qu'une sauvegarde a fait.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Bilan {
    /// Le nom de la sauvegarde créée.
    pub nom: String,
    pub fichiers: usize,
    /// Octets lus dans les fichiers.
    pub octets: u64,
    pub blocs_nouveaux: usize,
    /// Octets des blocs nouveaux, avant chiffrement : ce que cette sauvegarde a vraiment coûté.
    pub octets_nouveaux: u64,
    pub blocs_repares: usize,
    /// Ce qui n'a pas été gardé (tubes, sockets, périphériques). À montrer : rien n'est ignoré en silence.
    pub ignores: Vec<PathBuf>,
}

/// Sauvegarde le dossier `source` dans le dépôt.
/// S'arrête à la première erreur (fichier illisible, ou modifié pendant la lecture) SANS créer de sauvegarde :
/// une sauvegarde qui existe est toujours complète. Les blocs déjà rangés serviront à la prochaine.
/// `nom` : le groupe où le ménage la comptera (V0.8). Sans nom, il la compte avec celles du même dossier.
pub fn sauvegarder(depot: &mut Depot, source: &Path, nom: Option<&str>) -> Result<Bilan, Erreur> {
    // `canonicalize` : le vrai chemin, sans lien ni `..`, pour pouvoir comparer avec celui du dépôt.
    let reel = |p: &Path| fs::canonicalize(p).map_err(Erreur::systeme("trouver", p));
    let source = reel(source)?;
    if reel(depot.racine())?.starts_with(&source) {
        return Err(Erreur::Refus(
            "le dépôt est dans le dossier à sauvegarder : il se sauvegarderait lui-même".into(),
        ));
    }
    // `unwrap_or_default` : 0 si l'horloge est réglée avant 1970.
    let maintenant = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default();
    let date = maintenant.as_secs() as i64;
    let table = depot.table();
    let mut bilan = Bilan::default();
    let mut entrees = Vec::new();
    // Les chemins encore à visiter, relatifs à `source`. Une pile plutôt que des appels récursifs : une
    // arborescence très profonde ne fait pas déborder la mémoire. Un dossier sort de la pile avant son contenu.
    let mut a_voir = vec![PathBuf::new()];
    while let Some(relatif) = a_voir.pop() {
        let chemin = source.join(&relatif);
        // `symlink_metadata` ne suit pas les liens : un lien est gardé comme lien.
        let infos = fs::symlink_metadata(&chemin).map_err(Erreur::systeme("examiner", &chemin))?;
        let (infos, genre) = if infos.is_dir() {
            let mut noms = Vec::new();
            for e in fs::read_dir(&chemin).map_err(Erreur::systeme("lister", &chemin))? {
                noms.push(e.map_err(Erreur::systeme("lister", &chemin))?.file_name());
            }
            // Triés (à l'envers, la pile les remet à l'endroit) : le même dossier donne toujours la même liste.
            noms.sort_unstable_by(|a, b| b.cmp(a));
            a_voir.extend(noms.iter().map(|n| relatif.join(n)));
            (infos, Genre::Dossier)
        } else if relatif.as_os_str().is_empty() {
            return Err(Erreur::Refus(format!("{source:?} n'est pas un dossier")));
        } else if infos.is_file() {
            sauvegarder_un_fichier(depot, &table, &chemin, &mut bilan)?
        } else if infos.is_symlink() {
            let cible = fs::read_link(&chemin).map_err(Erreur::systeme("lire le lien", &chemin))?;
            (infos, Genre::Lien { cible })
        } else {
            bilan.ignores.push(relatif);
            continue;
        };
        entrees.push(Entree {
            chemin: relatif,
            droits: infos.mode() & 0o777,
            secondes: infos.mtime(),
            nanos: infos.mtime_nsec() as u32,
            genre,
        });
    }
    let liste = Manifeste {
        date,
        source,
        nom: nom.map(String::from),
        entrees,
    }
    .encoder();
    // On relit sa propre liste avant de l'écrire : une liste que `restaurer` refuserait n'est jamais créée.
    if let Err(raison) = Manifeste::decoder(&liste) {
        return Err(Erreur::Refus(format!("sauvegarde impossible : {raison}")));
    }
    // Les microsecondes gardent l'ordre de deux sauvegardes faites dans la même seconde. Le hasard évite que
    // deux sauvegardes lancées exactement ensemble s'écrasent.
    let micros = maintenant.subsec_micros();
    let hasard = u32::from_le_bytes(disque::hasard()?);
    bilan.nom = format!("{}-{micros:06}-{hasard:08x}", date_lisible(date));
    depot.deposer_sauvegarde(&bilan.nom, &liste)?;
    Ok(bilan)
}

/// Découpe et range un fichier. Rend ses informations, lues sur le fichier OUVERT, et ses blocs.
fn sauvegarder_un_fichier(
    depot: &mut Depot,
    table: &Table,
    chemin: &Path,
    bilan: &mut Bilan,
) -> Result<(Metadata, Genre), Erreur> {
    let fichier = disque::ouvrir_ordinaire(chemin).map_err(Erreur::systeme("ouvrir", chemin))?;
    let examiner = || {
        fichier
            .metadata()
            .map_err(Erreur::systeme("examiner", chemin))
    };
    let avant = examiner()?;
    let mut blocs = Vec::new();
    let mut taille = 0;
    for bloc in Decoupeur::nouveau(table, &fichier) {
        let bloc = bloc.map_err(Erreur::systeme("lire", chemin))?;
        let (id, rangement) = depot.ranger(&bloc)?;
        taille += bloc.len() as u64;
        blocs.push(id);
        match rangement {
            Rangement::Nouveau => {
                bilan.blocs_nouveaux += 1;
                bilan.octets_nouveaux += bloc.len() as u64;
            }
            Rangement::Repare => bilan.blocs_repares += 1,
            Rangement::DejaLa => {}
        }
    }
    #[cfg(test)]
    tests::pendant_la_lecture();
    // Le fichier a-t-il bougé pendant la lecture ? On aurait alors un mélange de l'ancien et du nouveau, qui
    // n'a jamais existé. `ctime` change à chaque écriture, et un programme ne peut pas la remettre en arrière.
    let trace = |i: &Metadata| {
        let (modifie, change) = ((i.mtime(), i.mtime_nsec()), (i.ctime(), i.ctime_nsec()));
        (i.len(), modifie, change)
    };
    if trace(&avant) != trace(&examiner()?) || taille != avant.len() {
        return Err(Erreur::Refus(format!(
            "{chemin:?} a changé pendant la lecture : arrête ce qui l'écrit, puis recommence"
        )));
    }
    bilan.fichiers += 1;
    bilan.octets += taille;
    Ok((avant, Genre::Fichier { taille, blocs }))
}

/// Restaure une sauvegarde dans `destination`, qui ne doit pas exister : rien n'est jamais écrasé.
/// Rend les fichiers qui n'ont PAS pu être restaurés, avec la raison : un bloc abîmé ne prive pas des autres
/// fichiers. Toute autre erreur (disque plein) arrête tout.
///
/// Pourquoi on ne sort jamais de `destination` : `Manifeste::decoder` a refusé les `..`, les chemins absolus
/// et tout parent qui n'est pas un dossier de la liste. Chaque parent a donc été créé ici, juste avant, dans
/// un dossier neuf fermé aux autres comptes (700).
pub fn restaurer(
    depot: &Depot,
    nom: &str,
    destination: &Path,
) -> Result<Vec<(PathBuf, Erreur)>, Erreur> {
    let liste = lire_liste(depot, nom)?;
    let mut rates = Vec::new();
    for e in &liste.entrees {
        let chemin = &destination.join(&e.chemin);
        match &e.genre {
            // `create` échoue si le nom existe : c'est ce qui refuse une destination déjà là.
            Genre::Dossier => DirBuilder::new()
                .mode(0o700)
                .create(chemin)
                .map_err(Erreur::systeme("créer le dossier", chemin))?,
            Genre::Lien { cible } => {
                symlink(cible, chemin).map_err(Erreur::systeme("créer le lien", chemin))?
            }
            Genre::Fichier { taille, blocs } => {
                match restaurer_un_fichier(depot, e, *taille, blocs, chemin) {
                    Err(raison @ Erreur::Abime { .. }) => {
                        // Pas de fichier à moitié restauré, qui passerait pour bon.
                        fs::remove_file(chemin).map_err(Erreur::systeme("effacer", chemin))?;
                        rates.push((e.chemin.clone(), raison));
                    }
                    r => r?,
                }
            }
        }
    }
    // Les droits et les dates des dossiers à la fin, du plus profond au moins profond : écrire dans un
    // dossier change sa date, et un dossier en lecture seule aurait refusé son contenu.
    for e in liste.entrees.iter().rev() {
        if e.genre == Genre::Dossier {
            let chemin = &destination.join(&e.chemin);
            let dossier = File::open(chemin).map_err(Erreur::systeme("ouvrir", chemin))?;
            droits_et_date(&dossier, e, chemin)?;
        }
    }
    Ok(rates)
}

/// Recrée un fichier à partir de ses blocs, chacun vérifié avant d'être écrit.
fn restaurer_un_fichier(
    depot: &Depot,
    e: &Entree,
    taille: u64,
    blocs: &[Empreinte],
    chemin: &Path,
) -> Result<(), Erreur> {
    let mut fichier = OpenOptions::new()
        .write(true)
        .create_new(true) // jamais par-dessus un fichier, ni à travers un lien
        .mode(0o600)
        .open(chemin)
        .map_err(Erreur::systeme("créer", chemin))?;
    let mut ecrits = 0;
    for id in blocs {
        let bloc = depot.lire(id)?;
        fichier
            .write_all(&bloc)
            .map_err(Erreur::systeme("écrire", chemin))?;
        ecrits += bloc.len() as u64;
    }
    if ecrits != taille {
        return Err(mauvaise_taille(&e.chemin));
    }
    droits_et_date(&fichier, e, chemin)
}

fn mauvaise_taille(chemin: &Path) -> Erreur {
    Erreur::Abime {
        quoi: format!("fichier {chemin:?}"),
        raison: "la taille ne correspond pas à ses blocs",
    }
}

/// Remet les droits et la date de modification, sur le fichier ouvert.
fn droits_et_date(ouvert: &File, e: &Entree, chemin: &Path) -> Result<(), Erreur> {
    let secondes = Duration::from_secs(e.secondes.unsigned_abs());
    // `checked_…` : une date absurde ne fait pas paniquer, elle n'est pas remise.
    let date = if e.secondes < 0 {
        UNIX_EPOCH.checked_sub(secondes)
    } else {
        UNIX_EPOCH.checked_add(secondes)
    }
    .and_then(|d| d.checked_add(Duration::from_nanos(e.nanos.into())));
    ouvert
        .set_permissions(Permissions::from_mode(e.droits))
        .map_err(Erreur::systeme("régler les droits de", chemin))?;
    if let Some(date) = date {
        ouvert
            .set_times(FileTimes::new().set_modified(date))
            .map_err(Erreur::systeme("régler la date de", chemin))?;
    }
    Ok(())
}

/// Lit et contrôle la liste d'une sauvegarde.
pub fn lire_liste(depot: &Depot, nom: &str) -> Result<Manifeste, Erreur> {
    Manifeste::decoder(&depot.lire_sauvegarde(nom)?).map_err(|raison| Erreur::Abime {
        quoi: format!("sauvegarde {nom:?}"),
        raison,
    })
}

/// Ce que `verifier` a trouvé.
#[derive(Debug, Default)]
pub struct Verification {
    pub sauvegardes: usize,
    pub blocs: usize,
    /// Une phrase par problème. Vide : tout est restaurable.
    pub problemes: Vec<String>,
    /// Blocs qu'aucune sauvegarde n'utilise : restes d'une sauvegarde coupée. Sans danger.
    pub inutilises: usize,
}

/// Relit TOUT le dépôt : chaque liste, chaque bloc de chaque fichier. C'est la seule façon de savoir qu'une
/// sauvegarde est restaurable. Continue après un problème, pour tous les montrer.
/// Ne voit pas une sauvegarde effacée en entier : rien d'autre dans le dépôt ne dit qu'elle existait.
pub fn verifier(depot: &Depot) -> Result<Verification, Erreur> {
    let mut v = Verification::default();
    // La taille de chaque bloc déjà lu, ou son erreur : un bloc partagé n'est lu qu'une fois.
    let mut lus: HashMap<Empreinte, Result<u64, Erreur>> = HashMap::new();
    for nom in depot.sauvegardes()? {
        v.sauvegardes += 1;
        let liste = match lire_liste(depot, &nom) {
            Ok(l) => l,
            Err(e) => {
                v.problemes.push(e.to_string());
                continue;
            }
        };
        for e in liste.entrees {
            let Genre::Fichier { taille, blocs } = e.genre else {
                continue;
            };
            let lire = |id: &Empreinte| depot.lire(id).map(|b| b.len() as u64);
            let total: Result<u64, Erreur> = blocs
                .iter()
                .map(|id| lus.entry(*id).or_insert_with(|| lire(id)).clone())
                .sum();
            let resultat = match total {
                Ok(t) if t != taille => Err(mauvaise_taille(&e.chemin)),
                r => r,
            };
            if let Err(raison) = resultat {
                let phrase = format!("{nom}, fichier {:?} : {raison}", e.chemin);
                v.problemes.push(phrase);
            }
        }
    }
    let utilises: HashSet<_> = lus.keys().map(|id| depot.chemin_du_bloc(id)).collect();
    let presents = depot.fichiers_de_blocs()?;
    v.inutilises = presents.iter().filter(|p| !utilises.contains(*p)).count();
    v.blocs = lus.len();
    Ok(v)
}

/// Ce que le ménage a effacé, ou effacerait.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Menage {
    /// Les sauvegardes gardées, de la plus récente à la plus ancienne.
    pub gardees: Vec<String>,
    /// Les sauvegardes en trop, de la plus récente à la plus ancienne.
    pub effacees: Vec<String>,
    /// Pour chacune des deux listes : d'où elle vient (`Manifeste::origine`), à montrer avant d'effacer.
    pub origines: HashMap<String, String>,
    /// Les blocs que plus aucune sauvegarde gardée n'utilise, restes de coupures compris.
    pub blocs: usize,
    /// Les écritures coupées restées dans `tmp/`.
    pub restes: usize,
    /// La place que prennent ces blocs sur le disque.
    pub octets: u64,
}

/// Ce que le ménage compte ensemble. Un nom et un dossier ne se mélangent jamais : une sauvegarde sans nom
/// n'est pas effacée parce que de plus récentes, avec un nom, existent.
#[derive(PartialEq, Eq, Hash)]
enum Groupe {
    Nom(String),
    Dossier(PathBuf),
}

/// Garde les `garder` dernières sauvegardes de CHAQUE groupe, et efface les autres avec leurs blocs. Un groupe :
/// les sauvegardes du même nom ou, sans nom, celles du même dossier d'origine.
/// Compter par groupe : sinon, un dossier sauvegardé tous les jours ferait effacer la seule copie d'un autre.
/// `effacer` à `false` : dit ce qui partirait, sans toucher à rien.
///
/// La seule fonction qui détruit des données. Tout est donc lu et contrôlé avant le premier effacement :
///   - une liste illisible arrête tout : on ne sait plus de quels blocs elle a besoin ;
///   - un bloc absent ou abîmé aussi, d'où la relecture complète : si la sauvegarde gardée est abîmée, la
///     vieille est peut-être la seule bonne.
///
/// Puis les listes partent d'abord, les blocs ensuite. Une coupure ne laisse au pire que des blocs en trop,
/// que le ménage suivant efface.
/// Prend le `Depot` au lieu de l'emprunter : après un ménage, ce qu'il a en mémoire serait faux.
pub fn menage(depot: Depot, garder: usize, effacer: bool) -> Result<Menage, Erreur> {
    if garder == 0 {
        return Err(Erreur::Refus(
            "garder 0 sauvegarde effacerait tout le dépôt".into(),
        ));
    }
    if effacer {
        depot.verrouiller_seul()?;
    }
    let v = verifier(&depot)?;
    if let Some(premier) = v.problemes.first() {
        return Err(Erreur::Refus(format!(
            "rien n'est effacé, {} problème(s) dans le dépôt (lance `verifier`) : {premier}",
            v.problemes.len()
        )));
    }
    let mut m = Menage::default();
    let mut gardees_par_groupe: HashMap<Groupe, usize> = HashMap::new();
    let mut utiles: HashSet<Empreinte> = HashSet::new();
    // De la plus récente à la plus ancienne : les premières vues de chaque groupe sont celles qu'on garde.
    for nom in depot.sauvegardes()?.into_iter().rev() {
        let liste = lire_liste(&depot, &nom)?;
        m.origines.insert(nom.clone(), liste.origine());
        let groupe = match liste.nom {
            Some(nom) => Groupe::Nom(nom),
            None => Groupe::Dossier(liste.source),
        };
        let deja = gardees_par_groupe.entry(groupe).or_default();
        if *deja == garder {
            m.effacees.push(nom);
            continue;
        }
        *deja += 1;
        for e in liste.entrees {
            if let Genre::Fichier { blocs, .. } = e.genre {
                utiles.extend(blocs);
            }
        }
        m.gardees.push(nom);
    }
    m.restes = depot.restes()?.len();
    let en_trop: Vec<PathBuf> = depot
        .blocs()?
        .difference(&utiles)
        .map(|id| depot.chemin_du_bloc(id))
        .collect();
    m.blocs = en_trop.len();
    for bloc in &en_trop {
        let infos = fs::symlink_metadata(bloc).map_err(Erreur::systeme("examiner", bloc))?;
        m.octets += infos.len();
    }
    if !effacer {
        return Ok(m);
    }
    depot.effacer_sauvegardes(&m.effacees)?;
    for bloc in &en_trop {
        disque::effacer(bloc)?;
    }
    depot.effacer_restes()?;
    Ok(m)
}

/// `1798380902` devient `2026-12-27_141502` (heure UTC). Trier ces noms, c'est trier par date.
/// Le calcul du jour est l'algorithme `civil_from_days` de Howard Hinnant : on compte les années à partir du
/// 1er mars, pour que le 29 février tombe en fin d'année et ne gêne plus.
pub fn date_lisible(secondes: i64) -> String {
    let (jours, reste) = (secondes.div_euclid(86_400), secondes.rem_euclid(86_400));
    let z = jours + 719_468; // jours depuis le 1er mars de l'an 0
    let ere = z.div_euclid(146_097); // une « ère » : 400 ans, toujours 146 097 jours
    let jour_ere = z.rem_euclid(146_097);
    let annee_ere = (jour_ere - jour_ere / 1460 + jour_ere / 36_524 - jour_ere / 146_096) / 365;
    let jour_annee = jour_ere - (365 * annee_ere + annee_ere / 4 - annee_ere / 100);
    let mois_mars = (5 * jour_annee + 2) / 153; // 0 = mars, 11 = février
    let jour = jour_annee - (153 * mois_mars + 2) / 5 + 1;
    let mois = (mois_mars + 2) % 12 + 1;
    let annee = annee_ere + ere * 400 + i64::from(mois <= 2);
    let (h, m, s) = (reste / 3600, reste / 60 % 60, reste % 60);
    format!("{annee:04}-{mois:02}-{jour:02}_{h:02}{m:02}{s:02}")
}

#[cfg(test)]
#[path = "sauvegarde_tests.rs"]
mod tests;

#!/usr/bin/env bash
# Lance une commande dans le conteneur des outils Rust, avec le dépôt monté dans /depot.
# Utilisé par : scripts/verifier.sh, et à la main (ex. `scripts/conteneur.sh cargo test nom`).
# Le conteneur ne voit que ce dépôt et le volume Docker du cache de Cargo : les tests ne peuvent pas toucher
# mes vrais fichiers.
set -euo pipefail

racine="$(cd "$(dirname "$0")/.." && pwd)"
image="grenier-outils:1.100.1"

# L'image se construit une fois, depuis outils.Dockerfile (image officielle épinglée par digest).
if ! docker image inspect "$image" >/dev/null 2>&1; then
    docker build --quiet -t "$image" -f "$racine/outils.Dockerfile" "$racine/scripts" >/dev/null
fi

# Docker est rootless : root dans le conteneur = piotr sur l'hôte, donc les fichiers créés (target/) sont
# à piotr. Ne jamais ajouter `-u $(id -u)`, qui donnerait un utilisateur sans droits sur le montage.
# `.git` et `scripts` en lecture seule : ce qu'ils contiennent s'exécute aussi sur l'hôte. Une dépendance
# piégée, lancée pendant une compilation, ne peut donc pas s'y cacher.
# Le volume nommé garde les crates téléchargées entre deux lancements.
tty=()
[ -t 0 ] && tty=(-it)
# 4 cœurs et 6 Gio au plus : le PC reste utilisable pendant les tests (Argon2 demande 2 Gio à lui seul).
exec docker run --rm --cpus 4 --memory 6g "${tty[@]}" \
    -v "$racine":/depot -w /depot \
    -v "$racine/.git":/depot/.git:ro -v "$racine/scripts":/depot/scripts:ro \
    -v grenier-cargo-registry:/usr/local/cargo/registry \
    "$image" "$@"

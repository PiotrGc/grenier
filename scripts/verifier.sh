#!/usr/bin/env bash
# La commande unique qui doit être verte avant chaque commit : format, lint, tests.
# Utilisé par : Piotr et Claude à la main, et la CI.
# Tout tourne dans le conteneur (scripts/conteneur.sh) : pas de Rust sur l'hôte.
set -euo pipefail
cd "$(dirname "$0")/.."

# `-D warnings` : un avertissement de clippy compte comme une erreur.
# `--locked` : cargo échoue au lieu de modifier Cargo.lock en silence (une dépendance ne change jamais sans
# qu'on le voie dans un commit).
scripts/conteneur.sh sh -c '
    set -e
    cargo fmt --check
    cargo clippy --locked --all-targets --quiet -- -D warnings
    cargo test --locked --quiet
'
echo "verifier.sh : tout est vert"

#!/usr/bin/env bash
# Cherche des secrets oubliés (Gitleaks, dans tout l'historique) et des erreurs connues (Semgrep).
# Utilisé par : Piotr et Claude avant chaque push, et la CI. Le dépôt est monté en lecture seule.
set -euo pipefail
cd "$(dirname "$0")/.."

docker run --rm -v "$PWD:/repo:ro" \
    ghcr.io/gitleaks/gitleaks:v8.30.1@sha256:c00b6bd0aeb3071cbcb79009cb16a60dd9e0a7c60e2be9ab65d25e6bc8abbb7f \
    git /repo --no-banner --redact
# `--error` : une alerte fait échouer la commande. `--metrics=off` : rien n'est envoyé à Semgrep.
docker run --rm -v "$PWD:/src:ro" \
    semgrep/semgrep:1.187.0@sha256:0c8dfa7aa1ca8c50233ec9110e8cd88d139dedd603d56507493f74c6f4b3e062 \
    semgrep scan --config p/default --config p/rust --config p/secrets --exclude target --metrics=off --error --quiet /src
echo "securite.sh : rien trouvé"

#!/usr/bin/env bash
# Stampa le note della versione indicata (es. 1.3.0) prese da CHANGELOG.md. Esce con errore se la sezione manca.
set -euo pipefail
version="${1#v}"
file="${2:-CHANGELOG.md}"
# awk legge il file da solo e fino in fondo: con `tr ... | awk` e un'uscita anticipata, sul Mac della CI iOS `tr`
# riceveva «Broken pipe» appena il CHANGELOG superava il buffer della pipe e, con pipefail, lo script falliva (v1.6.2).
notes="$(awk -v v="$version" '
  { sub(/\r$/, "") }
  $0 ~ "^## \\[" v "\\]" { on = 1; next }
  on && /^## \[/ { on = 0; done = 1 }
  on && !done { print }
' "$file")"
if [ -z "$(printf '%s' "$notes" | tr -d '[:space:]')" ]; then
  echo "Nessuna sezione [$version] in $file" >&2
  exit 1
fi
printf '%s\n' "$notes"

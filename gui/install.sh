#!/usr/bin/env bash
# Compila o servidor e instala o Extra Display (janela + atalho) para o usuário atual.
set -euo pipefail
ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
BIN="${HOME}/.local/bin"
APPS="${HOME}/.local/share/applications"

(cd "$ROOT" && cargo build --release -p server)
mkdir -p "$BIN" "$APPS"
install -m755 "$ROOT/target/release/server" "$BIN/extra-display-server"
install -m755 "$ROOT/gui/extra-display-gui.py" "$BIN/extra-display-gui"
sed "s|@BIN@|$BIN|" "$ROOT/gui/extra-display.desktop" > "$APPS/extra-display.desktop"
update-desktop-database "$APPS" 2>/dev/null || true
echo "Instalado. Abra \"Extra Display\" no menu de aplicativos."

#!/bin/sh
# Instala zk-terminal: descarga el binario de la última versión publicada en
# GitHub para tu sistema. Si no hay uno, lo compila con Rust (cargo).
#
#   curl -fsSL https://raw.githubusercontent.com/Zackness/ZK-CLI/main/install.sh | sh
#
# Variables opcionales:
#   ZK_INSTALL_DIR   carpeta destino (por defecto ~/.local/bin)
#   ZK_VERSION       versión a instalar, p. ej. v0.1.0 (por defecto la última)
#   ZK_BASE_URL      otra fuente de descargas (espejo o pruebas)
set -eu

REPO="Zackness/ZK-CLI"
BIN="zk-terminal"
DIR="${ZK_INSTALL_DIR:-$HOME/.local/bin}"

say() { printf '%s\n' "$*"; }
fail() { say "error: $*" >&2; exit 1; }

os=$(uname -s)
arch=$(uname -m)
case "$os" in
  Linux) os_part="unknown-linux-gnu" ;;
  Darwin) os_part="apple-darwin" ;;
  *) fail "sistema no soportado: $os (en Windows usa WSL)" ;;
esac
case "$arch" in
  x86_64 | amd64) arch_part="x86_64" ;;
  aarch64 | arm64) arch_part="aarch64" ;;
  *) arch_part="" ;;
esac

from_source() {
  if ! command -v cargo >/dev/null 2>&1; then
    fail "no hay binario para $os/$arch y no está Rust. Instálalo con https://rustup.rs y vuelve a ejecutar esto."
  fi
  say "Compilando con cargo (tarda unos minutos)…"
  cargo install --git "https://github.com/$REPO" --locked
  say "Listo: $(command -v $BIN || echo "$HOME/.cargo/bin/$BIN")"
  exit 0
}

[ -n "$arch_part" ] || from_source
target="$arch_part-$os_part"
asset="$BIN-$target.tar.gz"
base="${ZK_BASE_URL:-https://github.com/$REPO/releases}"
if [ -n "${ZK_VERSION:-}" ]; then
  url="$base/download/$ZK_VERSION/$asset"
else
  url="$base/latest/download/$asset"
fi

tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
say "Descargando $asset…"
if command -v curl >/dev/null 2>&1; then
  curl -fsSL "$url" -o "$tmp/$asset" || from_source
elif command -v wget >/dev/null 2>&1; then
  wget -q "$url" -O "$tmp/$asset" || from_source
else
  fail "hace falta curl o wget"
fi

tar -xzf "$tmp/$asset" -C "$tmp"
mkdir -p "$DIR"
install -m 755 "$tmp/$BIN" "$DIR/$BIN" 2>/dev/null || { cp "$tmp/$BIN" "$DIR/$BIN"; chmod 755 "$DIR/$BIN"; }
say "Instalado: $DIR/$BIN ($("$DIR/$BIN" --version 2>/dev/null || echo "$BIN"))"

case ":$PATH:" in
  *":$DIR:"*) say "Ábrelo en cualquier carpeta con: $BIN" ;;
  *)
    say ""
    say "$DIR no está en tu PATH. Agrégalo con:"
    say "  echo 'export PATH=\"$DIR:\$PATH\"' >> ~/.bashrc && . ~/.bashrc"
    ;;
esac
say "Para usar la IA instala al menos un agente (Junie, Codex, Claude Code o Gemini CLI); F7 dentro de la app ofrece instalarlos."

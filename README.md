# zk-terminal

**Un IDE completo dentro de la terminal, con agentes de IA.** Abres un repo y editas al instante, como en VS Code. Trabajas con Junie, Codex, Claude o Gemini desde el mismo lugar, revisas lo que cambiaron antes de aceptarlo y saltas entre repos sin cerrar nada.

```
┌ 1 Chats ───────────┐┌ 2 Editor · src/main.rs ─────────────────┐┌ 3 Archivos ─┐
│ Junie              ││  main.rs ● │ app.rs                     ││ ▾ src/      │
│  Ejecuté cargo     ││  5▲│ fn main() {                        ││ ›  main.rs  │
│  check: sin errores││  6●│     let n: i32 = "texto";          ││    app.rs   │
│ Cambios 2 archivos ││  7 │     let s = String::new();         ││             │
│  · M src/app.rs    │└────────────────────────────────────────┘└─────────────┘
│  Ctrl+D revisar    │┌ 4 Terminal ─────────────────────────────────────────────┐
└────────────────────┘│ $ cargo test                                            │
 EDITAR │ ^P abrir archivo  ^F buscar   ✖ mismatched types  ✖1 ▲0  Rust  Ln 6, Col 9
```

## Instalar

En Linux, macOS o WSL (Windows):

```bash
curl -fsSL https://raw.githubusercontent.com/Zackness/ZK-CLI/main/install.sh | sh
```

Descarga el binario ya compilado para tu sistema en `~/.local/bin`. Si no hay binario para tu plataforma, lo compila con Rust.

Con Rust instalado, también puedes compilarlo tú:

```bash
cargo install --git https://github.com/Zackness/ZK-CLI --locked
```

Para actualizar, repite el mismo comando.

## Usar

```bash
zk-terminal              # abre la carpeta actual
zk-terminal ~/mi-repo    # abre otra carpeta
zk-terminal src/main.rs  # abre la carpeta de ese archivo, con el archivo abierto
```

Pulsa **F1** dentro de la app para ver todos los atajos.

## Lo principal

### Editor (estilo VS Code)

| Atajo | Acción |
|---|---|
| Escribir | edita directo, sin modos |
| Shift+flechas, arrastrar | seleccionar |
| Ctrl+C / X / V | copiar / cortar / pegar (sin selección: la línea) |
| Ctrl+Z / Ctrl+Y | deshacer / rehacer |
| Ctrl+A | seleccionar todo |
| Ctrl+F | buscar en el archivo |
| Ctrl+S | guardar |
| Ctrl+W | cerrar pestaña |
| Alt+N / Alt+P | pestaña siguiente / anterior |

Lo copiado llega también al portapapeles del sistema (OSC 52: Windows Terminal, iTerm2, WezTerm, kitty y por SSH).

### Moverse rápido

| Atajo | Acción |
|---|---|
| **Alt+X** | paleta de comandos: todas las acciones por nombre (o Ctrl+Shift+P) |
| **Ctrl+P** | abrir un archivo por nombre (`archivo:42` va a la línea) |
| **Alt+F** | buscar texto en todo el proyecto |
| **Alt+O** | cambiar de repo: los demás siguen abiertos y corriendo |
| Alt+1..4 | ir a los paneles agentes · editor · archivos · terminal |
| Alt+h/j/k/l | moverse entre paneles |

### Código

| Atajo | Acción |
|---|---|
| F12 | ir a la definición |
| Ctrl+Espacio | autocompletar (también se abre tras `.` y `::`) |
| Alt+E / Alt+Shift+E | siguiente / anterior error |

Necesita el servidor de lenguaje instalado:

| Lenguaje | Servidor | Instalar |
|---|---|---|
| Rust | rust-analyzer | `rustup component add rust-analyzer` |
| TypeScript / JavaScript | typescript-language-server | `npm i -g typescript typescript-language-server` |
| Python | pyright | `npm i -g pyright` |
| Go | gopls | `go install golang.org/x/tools/gopls@latest` |
| C / C++ | clangd | `sudo apt install clangd` |

### Git (Alt+G)

Archivos cambiados con su diff, preparar (Espacio), preparar todo (a), commit (c), descartar (d, dos veces). La rama actual se ve en la barra de título.

### Archivos (panel 3)

`n` archivo nuevo · `N` carpeta nueva · `m` renombrar o mover · `d` borrar.

## Agentes de IA

F7 abre un chat con **Junie, Codex, Claude Code o Gemini CLI**. Cada uno corre por debajo y zk-terminal muestra su respuesta en vivo, sus pasos (`● cargo check`) y sus pedidos de permiso y sus preguntas: respondes con el número de la opción o escribiendo la respuesta cuando el agente pide texto. Si una respuesta no llegó (se cerró la app o la PC), **Ctrl+R** la vuelve a pedir.

- **`@archivo`** en el mensaje abre el buscador; el contenido del archivo viaja con el mensaje.
- **Varios chats responden a la vez**: Junie con el backend y Codex con el frontend, cada uno en su chat (● en la lista).
- **Mismo encargo a varios agentes (Alt+A)**: eliges 2 o 3 agentes y escribes el encargo una vez. Cada uno trabaja en su propia copia del repo (`git worktree`, con tus cambios sin commit incluidos), sin pisarse. Revisas lo que hizo cada uno con Ctrl+D y, en la revisión, **T** trae al repo los cambios del que te convenza. Cerrar su chat borra la copia.
- **Ctrl+D revisa lo que cambió el agente** en ese turno: diff por archivo, aceptar o rechazar por archivo o por bloque, o deshacer el turno completo. Funciona con cualquier agente y no toca tu `.git`.
- La conversación se guarda; al volver a abrir el repo sigue ahí.
- La lista de chats muestra los **tokens y el costo** de cada chat cuando el agente los informa.
- **Reglas del proyecto en `ZK.md`**: lo que escribas ahí va con el primer mensaje de cada chat, a cualquier agente. Desde la paleta (Alt+X) se crea el archivo y se generan `AGENTS.md`, `CLAUDE.md` y `GEMINI.md` a partir de él (sin tocar los que tengan contenido propio).
- Ctrl+O abre el agente en una terminal (para iniciar sesión o autorizar un servidor MCP).

Cada agente se instala aparte, con su propia cuenta. Si falta, zk-terminal ofrece instalarlo.

## Mapa del proyecto para los agentes

```bash
zk-terminal --index      # crea .zk/INDEX.md y un índice local
zk-terminal --search "cómo se guardan los chats"
```

Los agentes leen el mapa en lugar de recorrer todo el repo, y gastan menos contexto.

## Datos

Todo queda en tu máquina: `~/.local/share/zk-terminal/` (o `$ZK_DATA_DIR`). Ahí están los chats, los borradores sin guardar, el estado de cada repo y los puntos de restauración de los agentes.

## Licencia

[PolyForm Noncommercial 1.0.0](LICENSE). Puedes usar, estudiar, modificar y compartir zk-terminal **para cualquier fin no comercial**: uso personal, estudio, proyectos propios, organizaciones sin fines de lucro, educación o gobierno. **No se permite venderlo ni usarlo con fines comerciales.** Si quieres una licencia comercial, escribe al autor desde [GitHub](https://github.com/Zackness).

Quien comparta una copia o una versión modificada debe incluir esta licencia y la línea `Required Notice:` del archivo [LICENSE](LICENSE).

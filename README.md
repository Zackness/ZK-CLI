# zk-terminal

**Un IDE completo dentro de la terminal, con agentes de IA.** Abres un repo y editas al instante, como en VS Code. Trabajas con Junie, Codex, Claude o Gemini desde el mismo lugar, revisas lo que cambiaron antes de aceptarlo y saltas entre repos sin cerrar nada.

```
┌ 1 Agentes / repos ─┐┌ 2 Editor · Junie ───────────────────────┐┌ 3 Archivos ─┐
│ Junie ●            ││  Junie  │ main.rs ● │ app.rs             ││ ▾ src/      │
│  Codex ○           ││  Ejecuté cargo check: sin errores        ││ ›  main.rs  │
│ + Nuevo agente     ││  Cambios en 2 archivos · Ctrl+D revisar  ││    app.rs   │
│ Repositorios       ││  · M src/app.rs                          ││             │
│  ● ZK-CLI          │└─────────────────────────────────────────┘└─────────────┘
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

### Vista previa web

Deja el servidor de desarrollo ejecutándose en la terminal (por ejemplo, `npm run dev`) y pulsa **Alt+V**. La URL sugerida es `http://localhost:3000`; usa **Ctrl+U** para borrarla y escribir la dirección que indique Astro, Next.js u otro framework. La URL se abre en el navegador del sistema y la recarga en caliente depende del framework. No hay un navegador integrado en zk-terminal.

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
| **Alt+V** | abrir una URL de desarrollo en el navegador del sistema |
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

### Plugins de Herdr

Abre la paleta con **Alt+X**, busca **Plugins de Herdr** y pulsa Enter. Puedes instalar un repositorio público con `g` y `owner/repo` (o `owner/repo/subdirectorio`), o vincular con `l` una carpeta local que contenga `herdr-plugin.toml`. La instalación necesita `git`; descargar un plugin no ejecuta su código ni sus builds.

Selecciona el plugin para ver sus acciones, panes, builds y hooks. Antes de ejecutar cualquier comando, zk-terminal muestra el `argv` y solicita confirmación; después lo abre en una pestaña PTY con su directorio raíz. Los plugins vinculados e instalados se guardan bajo `$ZK_DATA_DIR/plugins` (por defecto `~/.local/share/zk-terminal/plugins`).

Esta primera compatibilidad interpreta los comandos del manifiesto, pero **no implementa la API IPC/socket de Herdr**: los panes se ejecutan como procesos PTY, y los builds/hooks deben iniciarse manualmente. El enrutamiento automático de eventos y enlaces, y los comandos de plugins que llaman a la CLI/socket de Herdr, todavía no funcionan; por eso `herdr-web-browser` puede requerir adaptaciones.

## Agentes de IA

**F7** o **Nuevo agente** abre un selector con búsqueda para elegir **Junie, Codex, Claude Code, Gemini CLI o una IA local**. La columna **Agentes** muestra las conversaciones y su estado, además de permitir cambiar entre los repos abiertos. Al elegir una conversación, aparece como pestaña en el editor junto a los archivos; **Esc** vuelve a la lista. Cada repo mantiene sus propios chats, archivos y configuración.

Los agentes externos muestran sus respuestas, pasos, permisos y preguntas; responde con el número de una opción o con texto cuando te lo pidan. Abrir un enlace de autenticación en el navegador **no concede el permiso automáticamente**: termina el login y luego elige **Ya lo abrí**. Si una respuesta no llegó (se cerró la app o la PC), **Ctrl+R** la vuelve a pedir. Para cerrar una conversación, selecciona su fila y pulsa **x** o **Delete**, o usa **Ctrl+W** desde el chat; confirma con **y/Enter**. La confirmación elimina la conversación y su historial de este repo.

- **`@archivo`** en el mensaje abre el buscador; el contenido del archivo viaja con el mensaje.
- **Varios chats responden a la vez**: Junie con el backend y Codex con el frontend, cada uno en su chat (● en la lista).
- **Mismo encargo a varios agentes (Alt+A)**: eliges 2 o 3 agentes y escribes el encargo una vez. Cada uno trabaja en su propia copia del repo (`git worktree`, con tus cambios sin commit incluidos), sin pisarse. Revisas lo que hizo cada uno con Ctrl+D y, en la revisión, **T** trae al repo los cambios del que te convenza. Cerrar su chat borra la copia.
- **Ctrl+D revisa lo que cambió el agente** en ese turno: diff por archivo, aceptar o rechazar por archivo o por bloque, o deshacer el turno completo. Funciona con cualquier agente y no toca tu `.git`.
- La conversación se guarda; al volver a abrir el repo sigue ahí.
- La lista de chats muestra los **tokens y el costo** de cada chat cuando el agente los informa.
- **IA local (Nemotron, Ollama u otro servidor compatible)**: elige **IA local** en el selector. La primera vez crea `.zk/local-model.json` con `http://127.0.0.1:11434/v1` y el modelo `nemotron`; puedes editarlo desde Alt+X → **Configurar modelo de IA local**. El servicio/modelo debe estar iniciado e instalado por separado. zk-terminal solo acepta una URL `http://` de loopback y usa el endpoint OpenAI-compatible `/chat/completions`; no descarga modelos ni envía prompts a un servicio remoto. Esta primera versión es chat de texto: no puede ejecutar herramientas ni modificar archivos por su cuenta.
- **Reglas del proyecto en `ZK.md`**: lo que escribas ahí va con el primer mensaje de cada chat, a cualquier agente. Desde la paleta (Alt+X) se crea el archivo y se generan `AGENTS.md`, `CLAUDE.md` y `GEMINI.md` a partir de él (sin tocar los que tengan contenido propio).
- Ctrl+O abre el agente en una terminal (para iniciar sesión o autorizar un servidor MCP).

### Servidores MCP

En la paleta (**Alt+X**), elige **Configurar servidores MCP de este repo** para abrir `.zk/mcp.json`. Añade servidores locales `stdio` bajo `mcpServers`, con `command`, `args` opcionales y `env` opcional. Antes de conectarlos, zk-terminal muestra el comando, argumentos y nombres de variables y pide permiso; nunca muestra los valores de `env`. Los entrega a Junie/Gemini por ACP, a Claude con `--mcp-config` y a Codex mediante opciones de configuración de esa ejecución. Si el archivo cambia, vuelve a pedir permiso.

```json
{
  "mcpServers": {
    "mis-herramientas": {
      "command": "node",
      "args": ["/ruta/al/servidor-mcp.js"],
      "env": {"API_TOKEN": "tu-token"}
    }
  }
}
```

El archivo es específico del repo. Los servidores ejecutan programas con los permisos de tu usuario; no pongas secretos en un archivo que vayas a versionar. Esta integración inicial admite servidores `stdio`, no endpoints MCP remotos.

Cada agente externo se instala aparte, con su propia cuenta. Si falta, zk-terminal ofrece instalarlo.

Ejemplo de `.zk/local-model.json`:

```json
{
  "baseUrl": "http://127.0.0.1:11434/v1",
  "model": "nemotron",
  "apiKeyEnv": ""
}
```

Si el servidor local requiere una clave, pon el nombre de una variable de entorno en `apiKeyEnv`; el valor de la clave no se guarda en el archivo.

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

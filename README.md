# zk-terminal

[![Última versión](https://img.shields.io/github/v/release/Zackness/ZK-CLI?label=release)](https://github.com/Zackness/ZK-CLI/releases)
[![Licencia](https://img.shields.io/badge/licencia-PolyForm%20Noncommercial-blue)](LICENSE)

**zk-terminal es un IDE de terminal y un orquestador de agentes de IA.** Abre un repositorio, edita y ejecuta código, trabaja con varios agentes a la vez y revisa sus cambios antes de incorporarlos. Para encargos grandes, crea tareas coordinadas, las valida y puede repartir trabajo entre equipos conectados por SSH.

| | Qué puedes hacer |
|---|---|
| **Desarrollar** | Editar archivos, usar Git, terminal, búsqueda y servidores LSP desde una TUI. |
| **Colaborar** | Usar Junie, Codex, Claude Code, Gemini CLI o un modelo local; comparar agentes en worktrees separados y aceptar cambios por archivo o bloque. |
| **Orquestar** | Ejecutar `/run <encargo>` para descomponer trabajo en tareas persistentes, respetar dependencias, validar resultados y pedir aprobación antes de integrarlos. |
| **Distribuir** | Ejecutar tareas independientes en esta máquina y en workers SSH propios; abrir sesiones PTY remotas, separarse y reconectarse después. |

Los agentes externos y sus cuentas se instalan por separado. zk-terminal coordina sus CLI; no incluye modelos. La ejecución distribuida y las sesiones remotas son funciones propias basadas en SSH, no requieren Herdr.

[Instalar](#instalar) · [Empezar](#usar) · [Funciones](#lo-principal) · [Agentes y orquestación](#agentes-de-ia) · [Workers y sesiones remotas](#workers-ssh-para-ejecuciones-distribuidas)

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
- **Ejecuciones persistentes (`/run <encargo>`)**: el encargo se descompone en tareas aisladas con `git worktree`. Para validar antes de promover, configura `.zk/validation.json` con comandos en formato `argv`; los resultados y códigos de salida se guardan con la tarea. Si no hay comandos configurados, la tarea queda esperando aprobación manual con `/approve` o se descarta con `/reject`.

Ejemplo de `.zk/validation.json` (cada comando se ejecuta en el `worktree`; para usar una shell, inclúyela explícitamente en el `argv`):

```json
{
  "commands": [["cargo", "test"], ["cargo", "fmt", "--check"]],
  "require_approval": true,
  "timeout_seconds": 600
}
```

`timeout_seconds` limita por separado cada comando (por defecto, 600 segundos; rango permitido: 1–86 400). Si vence, el proceso se detiene, se registra el diagnóstico y la tarea sigue el flujo de reintento. Solo se promueven automáticamente los cambios si todos los comandos terminan correctamente y `require_approval` es `false`. Si la integración entra en conflicto con cambios del repo principal, la tarea falla y no los sobrescribe.

#### Workers SSH para ejecuciones distribuidas

zk-terminal puede repartir las subtareas independientes de `/run` entre este equipo y otros equipos Linux/macOS accesibles por SSH. Es una implementación propia: usa OpenSSH y Git, no ejecuta Herdr ni depende de su API. La configuración `.zk/workers.json` guarda alias/destinos SSH (no claves ni contraseñas):

```json
{
  "workers": [
    {"name": "build-box", "host": "usuario@192.168.1.40", "slots": 2},
    {"name": "gpu-box", "host": "gpu-box", "slots": 1}
  ]
}
```

`host` puede ser un alias de `~/.ssh/config`; `slots` limita trabajos simultáneos en ese equipo (1–8, predeterminado 1; máximo 16 workers). El scheduler combina esos espacios con cuatro espacios locales y reparte la carga. Configura SSH por clave o `ssh-agent` para que una conexión no interactiva funcione; cada worker necesita `git`, `tar`, el CLI del agente seleccionado y su propia sesión/autorización. Usa solo equipos de confianza: reciben los archivos versionados o no ignorados del proyecto. La carpeta se copia al worker por SSH para cada intento y al terminar se devuelve un diff binario a su `worktree` local. El directorio `.git` local y archivos ignorados como `.env` no se envían; la copia remota crea una base Git temporal para producir el diff. Las validaciones de `.zk/validation.json` siguen ejecutándose en la máquina local.

Este primer paso distribuye las tareas de `/run`; no replica la TUI ni permite cambiar a una sesión interactiva remota. Los servidores MCP tampoco se envían a workers, por lo que las tareas con MCP se mantienen locales. Si un worker falla, la tarea conserva el flujo persistente de error y reintento.

#### Daemon y reconexión de sesiones remotas

Para mantener un proceso interactivo vivo en otro equipo, instala zk-terminal también allí y configura SSH por clave o `ssh-agent` sin preguntas interactivas. Desde esta máquina puedes crear una sesión PTY remota; el daemon se inicia automáticamente:

```bash
zk-terminal remote build-box new --cwd /home/usuario/proyecto --title "Claude" -- claude
zk-terminal remote build-box list
zk-terminal remote build-box attach ID
zk-terminal remote build-box recover ID
```

`new` devuelve el ID de sesión y el comando continúa en el worker aunque cierres la conexión SSH o salgas del cliente. Vuelve con `attach ID`; **Ctrl+]** se separa sin terminar el proceso. `kill ID` termina una sesión, y `zk-terminal remote build-box status` comprueba el daemon. `zk-terminal daemon start|status|stop [--all]` administra los servicios de esta máquina. `stop` reinicia solo el frontal de control y conserva las sesiones PTY; `stop --all` también termina las sesiones y el supervisor.

El frontal y el supervisor PTY usan sockets Unix privados dentro de `$ZK_DATA_DIR` (por defecto `~/.local/share/zk-terminal`), con permisos `0700` en la carpeta y `0600` en los sockets; el acceso entre equipos viaja por SSH autenticado, no por un puerto TCP abierto. El supervisor separado mantiene los PTY abiertos y guarda hasta 192 KiB recientes por sesión, así que las sesiones siguen ejecutándose y pueden volver a adjuntarse después de detener o reiniciar el frontal. Si el propio supervisor o el equipo se apagan, el proceso PTY no puede reanudarse; zk-terminal conserva el registro y el historial, y marca esas sesiones como interrumpidas. `remote HOST recover ID` vuelve a lanzar desde el inicio el mismo comando con sus argumentos originales y crea un ID nuevo; no restaura el estado interno del programa ni sus procesos anteriores. Los registros antiguos que no guardaron argumentos exactos siguen disponibles para consultar, pero no se pueden reiniciar automáticamente. Para terminar todo explícitamente usa `zk-terminal daemon stop --all`; los registros se guardan en `$ZK_DATA_DIR/daemon-sessions` con permisos privados. Esta interfaz de sesiones remotas funciona en Linux/macOS y es independiente de los workers temporales de `/run`; no hace que `/run` reanude un trabajo interrumpido.

En la TUI pulsa **Alt+R** (también disponible desde la paleta **Alt+X**) y escribe uno de estos comandos para abrir una sesión como pestaña del editor:

```text
build-box list
build-box attach ID
build-box recover ID
build-box new --cwd /home/usuario/proyecto --title "Claude" -- claude
build-box kill ID
```

`list` muestra el estado de las sesiones, `attach` reconecta una existente, `recover` reinicia una interrumpida en una pestaña nueva, `new` crea y adjunta una sesión, y `kill` termina el proceso remoto. Dentro de una pestaña remota, las teclas y el pegado se envían al PTY; **Ctrl+W**, **Ctrl+]** o salir de zk-terminal separa el cliente sin matar la sesión. Las pestañas se mantienen mientras la TUI está abierta y se pueden volver a abrir con `attach ID` después de cerrarla.

Para validar la conexión con un segundo equipo real (no un SSH simulado), instala allí `zk-terminal`, configura acceso SSH no interactivo y ejecuta desde este repo:

```bash
ZK_REAL_SSH_HOST=usuario@equipo cargo test --test ssh_acceptance -- --ignored --nocapture
```

La prueba crea un directorio con nombre único bajo `/tmp`, arranca un shell de prueba, comprueba entrada/salida por el gateway y que el replay siga disponible tras separar y reconectar; al finalizar termina solo esa sesión y elimina ese directorio. No detiene el daemon remoto ni modifica sesiones existentes. Esta prueba requiere que el host acepte SSH por clave y tenga `zk-terminal` accesible en el `PATH` de una sesión no interactiva.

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

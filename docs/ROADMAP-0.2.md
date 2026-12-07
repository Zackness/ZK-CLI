# Camino a la 0.2.0: lo que solo tiene zk-terminal

La 0.1.0 cubre lo que se espera de un IDE (editor, pestañas, búsqueda, git, LSP) y el chat con agentes con revisión de cambios. La 0.2.0 apuesta por lo que VS Code y Cursor no resuelven bien: **trabajar con varios agentes a la vez y elegir el mejor resultado**, con el contexto justo.

## 1. Contexto con `@archivo` en el chat ✅
Escribir `@` en el chat abre el buscador de archivos (como Ctrl+P). El archivo elegido queda como `@ruta` y su contenido viaja con el mensaje, así el agente no tiene que buscarlo.

## 2. Varios chats respondiendo a la vez ✅
Hoy solo un chat responde a la vez. En la 0.2.0, Junie puede estar revisando el backend mientras Codex arregla el frontend, cada uno en su chat, con indicador en la lista de chats.

## 3. Agentes en paralelo: «mismo encargo, varios agentes» ✅
Mandar un mismo pedido a 2 o 3 agentes. Cada uno trabaja en su propia copia del repo (`git worktree`), sin pisarse. Al terminar, una vista compara sus cambios lado a lado y aplicas el que prefieras (o partes de cada uno) con la revisión que ya existe (Ctrl+D).

## 4. Reglas del proyecto en un solo archivo ✅
`ZK.md` en la raíz (se versiona; `.zk/` no). Va con el primer mensaje de cada chat y genera AGENTS.md, CLAUDE.md y GEMINI.md sin pisar los que tengan contenido propio.

## 5. Uso y costo ✅
Tokens y costo por chat y por agente, cuando el agente los informa (Junie, Claude y Codex lo hacen), visibles en la lista de chats.

## 6. Paleta de comandos ✅
Alt+X (o Ctrl+Shift+P en terminales que lo distingan): todas las acciones por nombre, con su atajo al lado. Facilita descubrir lo que hace la app.

## Fuera de la 0.2.0
Depurador, extensiones, vista previa de Markdown, modo por API directa con clave propia (queda para la 0.3.0).

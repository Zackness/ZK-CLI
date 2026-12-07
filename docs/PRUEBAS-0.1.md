# Pruebas manuales antes de publicar la 0.1.0

Los tests automáticos (`cargo test`) cubren la lógica y dibujan la pantalla en memoria. Esto es lo que solo se ve en una terminal de verdad. Marca cada punto en Windows Terminal (WSL) y, si puedes, en otra terminal (macOS o por SSH).

Prepara: `cargo install --path . --locked` y abre `zk-terminal` dentro de un repo real (por ejemplo `~/restructure-startupven`).

## Editor
- [ ] Al abrir un archivo, escribir edita directo (la barra dice **EDITAR**).
- [ ] Shift+flechas y arrastrar con el ratón seleccionan; el clic mueve el cursor.
- [ ] Ctrl+C copia y **el texto llega al portapapeles de Windows** (pégalo en el navegador).
- [ ] Pegar con Ctrl+V de la terminal (texto de varias líneas) queda bien indentado.
- [ ] Ctrl+Z / Ctrl+Y deshacen y rehacen por rachas.
- [ ] Ctrl+F busca mientras escribes; Enter va al siguiente.
- [ ] La selección se ve con fondo resaltado (en el editor y en las listas).

## Pestañas y archivos
- [ ] Ctrl+P encuentra archivos escribiendo parte del nombre; `archivo:42` va a la línea.
- [ ] Varias pestañas: Alt+N/P y Ctrl+RePág/AvPág alternan; el clic en la pestaña también.
- [ ] Ctrl+W en una pestaña con cambios pide confirmar.
- [ ] Cerrar la app con pestañas abiertas y reabrir: vuelven, con los cambios sin guardar.
- [ ] Panel Archivos: `n` crea, `m` renombra, `d` borra (con confirmación).

## Proyecto
- [ ] Alt+F busca en todo el repo y abre el resultado con el texto seleccionado.
- [ ] Alt+O cambia a otro repo; al volver, terminales y chats siguen igual.
- [ ] Alt+G muestra los cambios, prepara, hace commit y descarta; la rama se ve arriba.

## Código (LSP)
- [ ] En un `.rs`, un error aparece marcado (●) y subrayado; el mensaje sale en la barra.
- [ ] F12 sobre una función va a su definición.
- [ ] Escribir `algo.` abre el autocompletado; Enter inserta.
- [ ] En un `.ts` sin typescript-language-server, avisa una sola vez cómo instalarlo.

## Agentes
- [ ] F7 → Junie: la respuesta aparece mientras llega; los pasos (`● …`) se ven.
- [ ] Pedirle que edite un archivo: aparece «Cambios · N archivos»; Ctrl+D lo revisa.
- [ ] En la revisión: `x` rechaza un bloque, `r` un archivo, `R R` deshace el turno.
- [ ] La rueda del ratón sube por el historial del chat.

## Instalación
- [ ] `install.sh` instala en `~/.local/bin` y `zk-terminal --version` responde.
- [ ] El binario de GitHub Releases arranca en otra máquina o distribución.

## Rendimiento
- [ ] Abrir un repo grande es instantáneo; Ctrl+P y Alt+F responden sin congelarse.
- [ ] Con un agente respondiendo, escribir en el editor no se traba.

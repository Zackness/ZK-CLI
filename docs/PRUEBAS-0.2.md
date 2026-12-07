# Pruebas manuales de la 0.2.0

Además de [PRUEBAS-0.1.md](PRUEBAS-0.1.md), en una terminal de verdad:

## Chat
- [ ] `@` al inicio de una palabra abre el buscador; el archivo queda como `@ruta`.
- [ ] Preguntar «¿qué hace @src/main.rs?»: el agente responde sin tener que buscarlo.
- [ ] Dos chats a la vez (por ejemplo Junie y Codex): ambos con «● respondiendo…».
- [ ] Al terminar un chat que no estás viendo, la barra lo avisa.
- [ ] La lista de chats muestra tokens (y costo, si el agente lo informa).

## Mismo encargo a varios agentes (Alt+A)
- [ ] Ofrece los agentes instalados y deja marcar con Tab.
- [ ] Crea un chat por agente (`⇉ …`) y todos trabajan a la vez.
- [ ] El repo no cambia mientras trabajan (Alt+G sin cambios nuevos).
- [ ] Ctrl+D en cada chat muestra lo que hizo ese agente.
- [ ] T trae los cambios del elegido; Alt+G los muestra en el repo.
- [ ] Cerrar esos chats borra sus copias (`git worktree list` queda limpio).

## Reglas y paleta
- [ ] Alt+X → «Reglas del proyecto» crea y abre `ZK.md`.
- [ ] Un chat nuevo respeta lo escrito en `ZK.md` (por ejemplo «responde en inglés»).
- [ ] Alt+X → «Generar AGENTS.md…» escribe los archivos y no toca uno escrito a mano.
- [ ] Alt+X encuentra acciones escribiendo parte del nombre y muestra su atajo.

## Facilidad de uso
- [ ] La primera vez aparece la tarjeta de bienvenida; con cualquier tecla se va y no vuelve.
- [ ] La barra de arriba muestra repo, rama y «Alt+X comandos · F1 ayuda» sin cortarse.
- [ ] Sin archivo abierto, el editor muestra «Abre algo para empezar»; al escribir queda en blanco.
- [ ] El título del editor muestra la ruta relativa al repo (`src/main.rs ●` con cambios).
- [ ] F1: escribir filtra (por ejemplo «git»), las flechas y la rueda desplazan.
- [ ] La lista de chats se lee completa en un panel angosto; el clic en «⇉ Mismo encargo…» abre la ventana.

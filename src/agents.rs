//! Catálogo de agentes de IA que se pueden lanzar en el panel de Agentes.
//!
//! Cada agente corre en su propio PTY: se abre tu shell y se escribe el comando, así
//! heredas tu PATH (nvm, npm global, etc.) y tus credenciales/suscripciones ya iniciadas.
//! Si el agente termina, la pestaña queda en tu shell.

pub struct Preset {
    pub name: &'static str,
    /// Comando que se escribe en el shell (vacío = solo shell).
    pub command: &'static str,
    pub desc: &'static str,
}

pub const PRESETS: &[Preset] = &[
    Preset {
        name: "Claude Code",
        command: "claude",
        desc: "Anthropic",
    },
    Preset {
        name: "Codex",
        command: "codex",
        desc: "OpenAI",
    },
    Preset {
        name: "Gemini CLI",
        command: "gemini",
        desc: "Google",
    },
    Preset {
        name: "Junie",
        command: "junie",
        desc: "JetBrains",
    },
    Preset {
        name: "Shell",
        command: "",
        desc: "terminal vacía: ejecuta el agente o modelo local que quieras",
    },
];

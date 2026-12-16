//! Conector común de las aplicaciones de escritorio de Iurefficient
//! (IureTranscribe, iureditor, IureDav, IureOCR) con una instancia.
//!
//! - [`account`]: identidad de la instancia (dominio normalizado) y del usuario, y la
//!   cuenta activa compartida (qué instancia y correo usó la última app que inició sesión).
//! - [`registry`]: las instancias registradas en este equipo (varias a la vez), cuál es la
//!   predeterminada y [`registry::EntityRef`], la referencia con instancia entre apps.
//! - [`secrets`]: credenciales en el llavero del sistema, compartidas entre apps.
//! - [`webdav`]: árbol de documentos (listar, subir, descargar) con contraseña `iurdav_…`.
//! - [`mcp`]: cliente del servidor MCP de la instancia (sólo lectura, token `iurmcp_…`).
//! - [`mcp_server`]: servidor MCP local por stdio (`<App> --mcp`); cada app pone sus herramientas.
//! - [`rest`]: API REST con sesión de cookies (JWT + CSRF + refresco).
//! - [`api`]: operaciones tipadas: proyectos, documentos, minutas por blueprint, CRM, horas.
//! - [`chat`]: chat con el asistente de IA de la instancia (conversaciones, respuesta en
//!   streaming por SSE y fuentes citadas).
//! - [`pim`]: agenda, contactos y clientes, tareas, avisos, comentarios, tickets, correo del
//!   CRM y ayudas de IA (lo que usa IureDesk).
//! - [`releases`]: aviso de versiones nuevas publicadas en GitHub.
//! - [`lang`]: idioma de la interfaz (inglés por defecto, español si el sistema lo está).
//! - [`apps`]: catálogo de las apps de escritorio: detección, lanzamiento y última versión.
//! - [`agents`]: registrar el servidor MCP local de una app en Claude Desktop y VS Code.
//! - [`paths`]: carpeta de configuración del anfitrión, también desde Flatpak.
//!
//! Sin dependencias de Tauri ni de ninguna interfaz: cada app pone su propia UI encima.

pub mod account;
pub mod agents;
pub mod api;
pub mod apps;
pub mod chat;
pub mod lang;
pub mod mcp;
pub mod mcp_server;
pub mod paths;
pub mod pim;
pub mod registry;
pub mod releases;
pub mod rest;
#[cfg(feature = "keyring")]
pub mod secrets;
pub mod webdav;

pub use account::{Account, ActiveAccount};
pub use registry::EntityRef;

/// Nombre de agente HTTP que envían las apps (cada una añade su nombre y versión).
pub fn user_agent(app: &str, version: &str) -> String {
    format!("{app}/{version} iurefficient-connect/{}", env!("CARGO_PKG_VERSION"))
}

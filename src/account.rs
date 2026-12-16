//! Identidad de la instancia y del usuario.

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use url::Url;

use crate::{lang, tr};

/// Una instancia de Iurefficient y el usuario que la usa. Las credenciales
/// (contraseña WebDAV, token MCP, sesión REST) viven aparte, en [`crate::secrets`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    /// Raíz de la instancia, siempre con barra final, sin ruta ni query: `https://2.ds.iurefficient.com/`.
    pub base: Url,
    pub email: String,
}

impl Account {
    /// Acepta `2.ds.iurefficient.com`, `https://2.ds.iurefficient.com/` o una URL con ruta
    /// (`…/webdav/`), y la reduce a la raíz de la instancia.
    pub fn new(domain: &str, email: &str) -> Result<Self> {
        let d = domain.trim().trim_end_matches('/');
        if d.is_empty() {
            return Err(anyhow!(tr!(
                "Enter your instance domain (e.g. 2.ds.iurefficient.com)",
                "Indica el dominio de tu instancia (p. ej. 2.ds.iurefficient.com)"
            )));
        }
        let base = base_url(d)?;
        let email = email.trim().to_string();
        if email.is_empty() {
            return Err(anyhow!(lang::pick("The user email is missing", "Falta el correo del usuario")));
        }
        Ok(Self { base, email })
    }

    /// `host[:puerto]`, útil como identificador estable (llavero, perfiles, registro).
    pub fn host(&self) -> String {
        host_of(&self.base)
    }

    /// Página principal de la instancia, para «Abrir en Iurefficient».
    pub fn web_url(&self) -> String {
        self.base.to_string()
    }

    /// URL absoluta de una ruta de la API (`/api/...`).
    pub fn api(&self, path: &str) -> Result<Url> {
        Ok(self.base.join(path.trim_start_matches('/'))?)
    }
}

/// Raíz de la instancia a partir de lo que escriba el usuario (sin esquema = `https`).
fn base_url(domain: &str) -> Result<Url> {
    let d = domain.trim().trim_end_matches('/');
    let with_scheme = if d.contains("://") { d.to_string() } else { format!("https://{d}") };
    let mut base =
        Url::parse(&with_scheme).map_err(|e| anyhow!(tr!("Invalid domain: {e}", "Dominio no válido: {e}")))?;
    if base.host_str().map_or(true, str::is_empty) {
        return Err(anyhow!(lang::pick("Invalid domain", "Dominio no válido")));
    }
    base.set_path("/");
    base.set_query(None);
    base.set_fragment(None);
    Ok(base)
}

fn host_of(base: &Url) -> String {
    match base.port() {
        Some(p) => format!("{}:{p}", base.host_str().unwrap_or_default()),
        None => base.host_str().unwrap_or_default().to_string(),
    }
}

/// `host[:puerto]` de una instancia escrita como sea (`2.ds.iurefficient.com`,
/// `https://2.ds.iurefficient.com/webdav/`), igual que [`Account::host`]. Sirve para comparar
/// la instancia de una referencia con la de una cuenta.
pub fn normalize_host(domain: &str) -> Result<String> {
    let d = domain.trim().trim_end_matches('/');
    if d.is_empty() {
        return Err(anyhow!(lang::pick("Invalid domain", "Dominio no válido")));
    }
    Ok(host_of(&base_url(d)?))
}

// ---------------------------------------------------------------------------
// Cuenta activa compartida entre las apps
// ---------------------------------------------------------------------------

/// Qué instancia y qué correo usó la última app que inició sesión en este equipo.
///
/// Es lo que permite que, tras conectar IureDav, IureTranscribe e iureditor
/// arranquen ya conectados: con esto saben qué entrada del llavero buscar. No es
/// un secreto (las credenciales van al llavero), por eso vive en un archivo
/// legible: `<config>/iurefficient/cuenta-activa.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ActiveAccount {
    /// `host[:puerto]` de la instancia, como lo devuelve [`Account::host`].
    pub domain: String,
    pub email: String,
    /// App que la escribió (`IureDav`, `IureTranscribe`, `iureditor`).
    #[serde(default)]
    pub app: String,
    /// Segundos desde la época Unix.
    #[serde(default)]
    pub updated_at: u64,
}

impl ActiveAccount {
    pub fn account(&self) -> Result<Account> {
        Account::new(&self.domain, &self.email)
    }
}

/// Carpeta de configuración común a las tres apps (`~/.config/iurefficient`,
/// `~/Library/Application Support/iurefficient`, `%APPDATA%\iurefficient`).
pub fn shared_config_dir() -> Option<PathBuf> {
    crate::paths::host_config_dir().map(|d| d.join("iurefficient"))
}

/// Nombre del archivo de la cuenta activa dentro de [`shared_config_dir`].
pub(crate) const ACTIVE_FILE: &str = "cuenta-activa.json";

/// La cuenta activa: desde 0.11, la predeterminada del [registro](crate::registry), ya mezclada
/// con lo que haya escrito una app anterior en `cuenta-activa.json`.
pub fn active() -> Option<ActiveAccount> {
    let reg = crate::registry::load();
    let e = reg.default_entry()?;
    let a = ActiveAccount {
        domain: e.domain.clone(),
        email: e.email.clone(),
        app: e.added_by.clone(),
        updated_at: reg.updated_at,
    };
    a.account().ok()?;
    Some(a)
}

/// Registra `acc` y la deja como predeterminada (y como cuenta activa para las apps anteriores
/// a 0.11). Se llama al iniciar sesión. Una app que maneja varias instancias usa
/// [`crate::registry::add`], que no cambia la predeterminada.
pub fn set_active(acc: &Account, app: &str) -> Result<()> {
    crate::registry::add(acc, app)?;
    crate::registry::set_default(acc)
}

/// Se llama al cerrar sesión: si `acc` era la predeterminada, lo pasa a ser otra cuenta
/// registrada. `acc` sigue en el registro (para volver a entrar sin escribir el dominio); sin su
/// sesión en el llavero, las demás apps la ven vencida. Para quitarla: [`crate::registry::remove`].
pub fn clear_active(acc: &Account) -> Result<()> {
    crate::registry::release_default(acc)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cuenta_activa_serializa_y_valida() {
        let a = ActiveAccount {
            domain: "2.ds.iurefficient.com".into(),
            email: "a@b.c".into(),
            app: "IureDav".into(),
            updated_at: 1,
        };
        let json = serde_json::to_string(&a).unwrap();
        let b: ActiveAccount = serde_json::from_str(&json).unwrap();
        assert_eq!(a, b);
        assert_eq!(b.account().unwrap().web_url(), "https://2.ds.iurefficient.com/");
        // Campos nuevos opcionales: un archivo antiguo sin `app` sigue leyéndose.
        let c: ActiveAccount = serde_json::from_str(r#"{"domain":"x.com","email":"a@b.c"}"#).unwrap();
        assert_eq!(c.app, "");
        assert!(ActiveAccount { domain: String::new(), email: "a@b.c".into(), app: String::new(), updated_at: 0 }
            .account()
            .is_err());
    }

    #[test]
    fn normaliza_dominio() {
        let a = Account::new("2.ds.iurefficient.com", "a@b.c").unwrap();
        assert_eq!(a.web_url(), "https://2.ds.iurefficient.com/");
        assert_eq!(a.host(), "2.ds.iurefficient.com");
        let a = Account::new("https://demo.iurefficient.com/webdav/", " a@b.c ").unwrap();
        assert_eq!(a.web_url(), "https://demo.iurefficient.com/");
        assert_eq!(a.email, "a@b.c");
        let a = Account::new("http://127.0.0.1:8099", "a@b.c").unwrap();
        assert_eq!(a.host(), "127.0.0.1:8099");
        assert_eq!(a.api("/api/auth/me").unwrap().as_str(), "http://127.0.0.1:8099/api/auth/me");
        assert!(Account::new("", "a@b.c").is_err());
        assert!(Account::new("x.com", "").is_err());
    }

    #[test]
    fn normaliza_host() {
        assert_eq!(normalize_host("2.ds.iurefficient.com").unwrap(), "2.ds.iurefficient.com");
        assert_eq!(normalize_host(" https://2.DS.iurefficient.com/webdav/ ").unwrap(), "2.ds.iurefficient.com");
        assert_eq!(normalize_host("http://127.0.0.1:8099/").unwrap(), "127.0.0.1:8099");
        assert!(normalize_host("").is_err());
        assert!(normalize_host("https://exa mple.com").is_err());
    }
}

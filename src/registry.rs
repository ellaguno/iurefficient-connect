//! Registro de cuentas: las instancias de Iurefficient con las que este equipo trabaja.
//!
//! Hasta 0.10 las apps conocían una sola cuenta, la de `cuenta-activa.json`. Desde 0.11 la lista
//! completa vive en `<config>/iurefficient/cuentas.json` (sin secretos: las credenciales siguen en
//! el llavero, por `host:correo`), y una de ellas es la **predeterminada**: la que abre una app que
//! no sabe elegir y la que se escribe en `cuenta-activa.json` para las apps anteriores a 0.11.
//!
//! Convivencia con las apps viejas, que solo leen y escriben `cuenta-activa.json`:
//!
//! - Al leer, la cuenta activa se suma al registro si no estaba, y si una app vieja la escribió
//!   después del último cambio del registro, pasa a ser la predeterminada.
//! - Cada cambio de la predeterminada reescribe `cuenta-activa.json`.
//! - Al primer arranque, sin `cuentas.json`, el registro nace de la cuenta activa.
//!
//! Varias apps pueden escribir a la vez: los cambios van con un archivo de bloqueo y se escriben
//! a un temporal que luego se renombra, así nadie lee un archivo a medias.

use std::fs::{self, OpenOptions};
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, Result};
use serde::{Deserialize, Serialize};

use crate::account::{self, ActiveAccount};
use crate::{lang, tr, Account};

/// Versión del formato de `cuentas.json`.
const FORMAT: u32 = 1;
/// Tope de cuentas en el registro.
pub const MAX_ACCOUNTS: usize = 64;
/// Tope del archivo: uno más grande no es nuestro.
const MAX_FILE: u64 = 256 * 1024;
/// Largo máximo del alias, en caracteres.
const MAX_ALIAS: usize = 64;
/// Espera por el bloqueo (intentos × pausa ≈ 3 s) y edad a la que se da por abandonado.
const LOCK_TRIES: u32 = 75;
const LOCK_PAUSE: Duration = Duration::from_millis(40);
const LOCK_STALE: Duration = Duration::from_secs(10);

/// Una cuenta registrada.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Entry {
    /// `host[:puerto]` de la instancia, como lo devuelve [`Account::host`].
    pub domain: String,
    pub email: String,
    /// Nombre corto que elige el usuario («Despacho», «Cliente 7»); vacío = se muestra el host.
    #[serde(default)]
    pub alias: String,
    /// Color para distinguirla, `#rrggbb`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color: Option<String>,
    /// App que la agregó (`IureDesk`, `IureDav`…).
    #[serde(default)]
    pub added_by: String,
    /// Segundos desde la época Unix.
    #[serde(default)]
    pub added_at: u64,
}

impl Entry {
    pub fn account(&self) -> Result<Account> {
        Account::new(&self.domain, &self.email)
    }

    /// Nombre para mostrar: el alias o, sin él, el host.
    pub fn label(&self) -> &str {
        if self.alias.is_empty() {
            &self.domain
        } else {
            &self.alias
        }
    }

    fn is(&self, acc: &Account) -> bool {
        self.domain == acc.host() && self.email == acc.email
    }
}

/// Cuenta predeterminada, por instancia y correo.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct DefaultKey {
    pub domain: String,
    pub email: String,
}

/// Contenido de `cuentas.json`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct Registry {
    #[serde(default)]
    pub version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<DefaultKey>,
    #[serde(default)]
    pub accounts: Vec<Entry>,
    /// Último cambio, en segundos desde la época Unix.
    #[serde(default)]
    pub updated_at: u64,
}

impl Registry {
    /// La entrada de una cuenta.
    pub fn get(&self, acc: &Account) -> Option<&Entry> {
        self.accounts.iter().find(|e| e.is(acc))
    }

    /// La entrada predeterminada (si la clave guardada ya no está, la primera).
    pub fn default_entry(&self) -> Option<&Entry> {
        self.default
            .as_ref()
            .and_then(|d| self.accounts.iter().find(|e| e.domain == d.domain && e.email == d.email))
            .or_else(|| self.accounts.first())
    }

    /// La cuenta predeterminada.
    pub fn default_account(&self) -> Option<Account> {
        self.default_entry().and_then(|e| e.account().ok())
    }

    /// ¿Es `acc` la predeterminada?
    pub fn is_default(&self, acc: &Account) -> bool {
        self.default_entry().is_some_and(|e| e.is(acc))
    }

    /// La cuenta de una instancia (`2.ds.iurefficient.com`, con o sin `https://`). Si hay varias
    /// cuentas en la misma instancia, la predeterminada y si no, la primera.
    pub fn find(&self, instance: &str) -> Option<&Entry> {
        let host = account::normalize_host(instance).ok()?;
        if let Some(d) = self.default_entry().filter(|e| e.domain == host) {
            return Some(d);
        }
        self.accounts.iter().find(|e| e.domain == host)
    }

    fn set_default_key(&mut self, acc: &Account) {
        self.default = Some(DefaultKey { domain: acc.host(), email: acc.email.clone() });
    }

    /// Mezcla la cuenta activa que dejó una app (quizá anterior a 0.11). Devuelve si cambió algo
    /// del registro y si hay que reescribir `cuenta-activa.json`.
    fn reconcile(&mut self, active: Option<&ActiveAccount>) -> (bool, bool) {
        let mut changed = false;
        let Some(a) = active else {
            // Sin archivo (nunca hubo o una app vieja cerró sesión): se vuelve a escribir si hay
            // predeterminada; sin sesión en el llavero las apps la verán «vencida», no la usarán.
            return (false, self.default_entry().is_some());
        };
        let Ok(acc) = a.account() else { return (false, false) };
        if self.get(&acc).is_none() {
            if self.accounts.len() >= MAX_ACCOUNTS {
                return (false, false);
            }
            self.accounts.push(Entry {
                domain: acc.host(),
                email: acc.email.clone(),
                alias: String::new(),
                color: None,
                added_by: a.app.clone(),
                added_at: a.updated_at,
            });
            changed = true;
        }
        if self.is_default(&acc) {
            if self.default.is_none() {
                self.set_default_key(&acc);
                changed = true;
            }
            return (changed, false);
        }
        // La activa difiere: si es más nueva que el registro la escribió una app vieja al iniciar
        // sesión y manda; si es más vieja falló una escritura y manda el registro.
        if a.updated_at >= self.updated_at {
            self.set_default_key(&acc);
            (true, false)
        } else {
            (changed, true)
        }
    }
}

// ---------------------------------------------------------------------------
// API pública (carpeta compartida de la suite)
// ---------------------------------------------------------------------------

fn shared_dir() -> Result<PathBuf> {
    account::shared_config_dir()
        .ok_or_else(|| anyhow!(lang::pick("no configuration folder", "no hay carpeta de configuración")))
}

/// El registro, ya mezclado con la cuenta activa. Nunca falla: sin carpeta o con el archivo
/// dañado devuelve lo que pueda (vacío en el peor caso).
pub fn load() -> Registry {
    match shared_dir() {
        Ok(dir) => load_in(&dir),
        Err(_) => Registry::default(),
    }
}

/// Las cuentas registradas.
pub fn accounts() -> Vec<Entry> {
    load().accounts
}

/// La cuenta predeterminada.
pub fn default_account() -> Option<Account> {
    load().default_account()
}

/// La cuenta registrada de una instancia (ver [`Registry::find`]).
pub fn find(instance: &str) -> Option<Account> {
    load().find(instance).and_then(|e| e.account().ok())
}

/// Registra `acc` (si ya estaba, no cambia nada). La primera cuenta pasa a ser la
/// predeterminada. Se llama al iniciar sesión en una instancia.
pub fn add(acc: &Account, app: &str) -> Result<Entry> {
    add_in(&shared_dir()?, acc, app)
}

/// Quita `acc` del registro. Si era la predeterminada, lo pasa a ser la siguiente (o ninguna).
/// No toca el llavero: borrar la sesión y las contraseñas es cosa de la app.
pub fn remove(acc: &Account) -> Result<()> {
    remove_in(&shared_dir()?, acc)
}

/// Hace predeterminada a `acc`, que tiene que estar registrada.
pub fn set_default(acc: &Account) -> Result<()> {
    set_default_in(&shared_dir()?, acc)
}

/// Si `acc` es la predeterminada, lo pasa a ser otra cuenta registrada (la primera que no sea
/// ella). Ver [`crate::account::clear_active`].
pub fn release_default(acc: &Account) -> Result<()> {
    release_default_in(&shared_dir()?, acc)
}

/// Cambia el alias y el color (`#rrggbb`; otro valor lo quita) de `acc`.
pub fn set_label(acc: &Account, alias: &str, color: Option<&str>) -> Result<()> {
    set_label_in(&shared_dir()?, acc, alias, color)
}

// ---------------------------------------------------------------------------
// Implementación sobre una carpeta dada (las pruebas usan una temporal)
// ---------------------------------------------------------------------------

fn registry_path(dir: &Path) -> PathBuf {
    dir.join("cuentas.json")
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

/// Lee un archivo pequeño; `None` si no existe, es demasiado grande o no se puede leer.
fn read_small(path: &Path) -> Option<String> {
    let meta = fs::metadata(path).ok()?;
    if meta.len() > MAX_FILE {
        log::warn!("{} mide {} bytes: se ignora", path.display(), meta.len());
        return None;
    }
    fs::read_to_string(path).ok()
}

/// Registro tal como está en disco, saneado (sin entradas inválidas ni repetidas, con tope).
fn read_registry(dir: &Path) -> Option<Registry> {
    let path = registry_path(dir);
    let text = read_small(&path)?;
    let mut reg: Registry = match serde_json::from_str(&text) {
        Ok(r) => r,
        Err(e) => {
            log::warn!("{} dañado ({e}): se guarda una copia y se empieza de nuevo", path.display());
            let _ = fs::copy(&path, dir.join("cuentas.json.dañado"));
            return None;
        }
    };
    let mut seen = Vec::new();
    reg.accounts.retain(|e| {
        let Ok(acc) = e.account() else { return false };
        let key = (acc.host(), acc.email);
        if seen.contains(&key) {
            return false;
        }
        seen.push(key);
        true
    });
    for e in &mut reg.accounts {
        e.alias = clean_alias(&e.alias);
        e.color = e.color.as_deref().and_then(clean_color);
    }
    reg.accounts.truncate(MAX_ACCOUNTS);
    Some(reg)
}

fn read_active(dir: &Path) -> Option<ActiveAccount> {
    let text = read_small(&dir.join(account::ACTIVE_FILE))?;
    let a: ActiveAccount = serde_json::from_str(&text).ok()?;
    a.account().ok()?;
    Some(a)
}

fn load_in(dir: &Path) -> Registry {
    let mut reg = read_registry(dir).unwrap_or_default();
    let active = read_active(dir);
    let (changed, rewrite_active) = reg.reconcile(active.as_ref());
    if changed || rewrite_active {
        // Persistir lo mezclado es una cortesía: si no se puede, la lectura sigue sirviendo.
        if let Err(e) = mutate_in(dir, |_| Ok(())) {
            log::warn!("no se pudo actualizar el registro de cuentas: {e:#}");
        }
    }
    reg
}

/// Aplica `f` al registro bajo el bloqueo y lo guarda junto con la cuenta activa.
fn mutate_in<T>(dir: &Path, f: impl FnOnce(&mut Registry) -> Result<T>) -> Result<T> {
    fs::create_dir_all(dir)?;
    let _lock = Lock::take(dir)?;
    let mut reg = read_registry(dir).unwrap_or_default();
    let active = read_active(dir);
    let before_default = reg.default_entry().map(|e| (e.domain.clone(), e.email.clone()));
    let (_, mut rewrite_active) = reg.reconcile(active.as_ref());
    let out = f(&mut reg)?;
    let after = reg.default_entry().cloned();
    if after.as_ref().map(|e| (e.domain.clone(), e.email.clone())) != before_default {
        rewrite_active = true;
    }
    let ts = now();
    reg.version = FORMAT;
    reg.updated_at = ts;
    write_atomic(&registry_path(dir), &serde_json::to_string_pretty(&reg)?)?;
    if rewrite_active {
        let path = dir.join(account::ACTIVE_FILE);
        match after {
            Some(e) => {
                let a = ActiveAccount { domain: e.domain, email: e.email, app: e.added_by, updated_at: ts };
                write_atomic(&path, &serde_json::to_string_pretty(&a)?)?;
            }
            None => match fs::remove_file(&path) {
                Ok(()) => {}
                Err(e) if e.kind() == ErrorKind::NotFound => {}
                Err(e) => return Err(e.into()),
            },
        }
    }
    Ok(out)
}

fn add_in(dir: &Path, acc: &Account, app: &str) -> Result<Entry> {
    mutate_in(dir, |reg| {
        if let Some(e) = reg.get(acc) {
            return Ok(e.clone());
        }
        if reg.accounts.len() >= MAX_ACCOUNTS {
            return Err(anyhow!(tr!(
                "You can register at most {MAX_ACCOUNTS} Iurefficient accounts",
                "Se pueden registrar como mucho {MAX_ACCOUNTS} cuentas de Iurefficient"
            )));
        }
        let e = Entry {
            domain: acc.host(),
            email: acc.email.clone(),
            alias: String::new(),
            color: None,
            added_by: app.to_string(),
            added_at: now(),
        };
        reg.accounts.push(e.clone());
        if reg.default.is_none() {
            reg.set_default_key(acc);
        }
        Ok(e)
    })
}

fn remove_in(dir: &Path, acc: &Account) -> Result<()> {
    mutate_in(dir, |reg| {
        let was_default = reg.is_default(acc);
        reg.accounts.retain(|e| !e.is(acc));
        if was_default {
            reg.default = reg.accounts.first().map(|e| DefaultKey { domain: e.domain.clone(), email: e.email.clone() });
        }
        Ok(())
    })
}

fn set_default_in(dir: &Path, acc: &Account) -> Result<()> {
    mutate_in(dir, |reg| {
        if reg.get(acc).is_none() {
            return Err(anyhow!(tr!(
                "{} is not a registered account",
                "{} no es una cuenta registrada",
                format!("{} ({})", acc.email, acc.host())
            )));
        }
        reg.set_default_key(acc);
        Ok(())
    })
}

fn release_default_in(dir: &Path, acc: &Account) -> Result<()> {
    mutate_in(dir, |reg| {
        if reg.is_default(acc) {
            if let Some(e) = reg.accounts.iter().find(|e| !e.is(acc)) {
                reg.default = Some(DefaultKey { domain: e.domain.clone(), email: e.email.clone() });
            }
        }
        Ok(())
    })
}

fn set_label_in(dir: &Path, acc: &Account, alias: &str, color: Option<&str>) -> Result<()> {
    mutate_in(dir, |reg| {
        let Some(e) = reg.accounts.iter_mut().find(|e| e.is(acc)) else {
            return Err(anyhow!(tr!(
                "{} is not a registered account",
                "{} no es una cuenta registrada",
                format!("{} ({})", acc.email, acc.host())
            )));
        };
        e.alias = clean_alias(alias);
        e.color = color.and_then(clean_color);
        Ok(())
    })
}

/// Alias sin espacios de sobra ni caracteres de control, acotado.
fn clean_alias(s: &str) -> String {
    let t: String = s.chars().filter(|c| !c.is_control()).take(MAX_ALIAS).collect();
    t.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// `#rrggbb` en minúsculas, o nada.
fn clean_color(s: &str) -> Option<String> {
    let hex = s.trim().strip_prefix('#')?;
    (hex.len() == 6 && hex.chars().all(|c| c.is_ascii_hexdigit())).then(|| format!("#{}", hex.to_ascii_lowercase()))
}

/// Escribe a un temporal y lo renombra: quien lea ve el archivo viejo o el nuevo, nunca a medias.
pub(crate) fn write_atomic(path: &Path, text: &str) -> Result<()> {
    let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("archivo");
    let tmp = path.with_file_name(format!(".{name}.{}.tmp", std::process::id()));
    fs::write(&tmp, text)?;
    if let Err(e) = fs::rename(&tmp, path) {
        let _ = fs::remove_file(&tmp);
        return Err(e.into());
    }
    Ok(())
}

/// Bloqueo entre procesos con un archivo `cuentas.json.lock` creado en exclusiva. Uno de más de
/// [`LOCK_STALE`] es de una app que se cerró a medias y se quita.
struct Lock(PathBuf);

impl Lock {
    fn take(dir: &Path) -> Result<Self> {
        let path = dir.join("cuentas.json.lock");
        for _ in 0..LOCK_TRIES {
            match OpenOptions::new().write(true).create_new(true).open(&path) {
                Ok(_) => return Ok(Self(path)),
                Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                    let stale = fs::metadata(&path)
                        .and_then(|m| m.modified())
                        .ok()
                        .and_then(|t| t.elapsed().ok())
                        .is_some_and(|age| age > LOCK_STALE);
                    if stale {
                        let _ = fs::remove_file(&path);
                    } else {
                        std::thread::sleep(LOCK_PAUSE);
                    }
                }
                Err(e) => return Err(e.into()),
            }
        }
        Err(anyhow!(lang::pick(
            "Another app is changing the account list; try again",
            "Otra app está cambiando la lista de cuentas; inténtalo de nuevo"
        )))
    }
}

impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

// ---------------------------------------------------------------------------
// Referencia a algo de una instancia
// ---------------------------------------------------------------------------

/// Algo de una instancia (caso, documento, ticket…) tal como viaja entre apps (MCP, enlaces,
/// archivos). Sin `instance` es de la predeterminada: así siguen valiendo las referencias de las
/// apps anteriores a 0.11, que solo mandaban el tipo y el id.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Hash)]
pub struct EntityRef {
    /// `host[:puerto]` de la instancia.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instance: Option<String>,
    /// `case`, `document`, `ticket`, `lead`, `task`…
    pub kind: String,
    pub id: String,
}

impl EntityRef {
    /// Referencia a `id` en la instancia de `acc`.
    pub fn new(acc: &Account, kind: &str, id: &str) -> Self {
        Self { instance: Some(acc.host()), kind: kind.to_string(), id: id.to_string() }
    }

    /// La instancia, normalizada; sin ella, la de la cuenta predeterminada de `reg`.
    pub fn instance_in(&self, reg: &Registry) -> Option<String> {
        match &self.instance {
            Some(i) => account::normalize_host(i).ok(),
            None => reg.default_entry().map(|e| e.domain.clone()),
        }
    }

    /// La cuenta registrada con la que se abre: la de su instancia o, sin instancia, la
    /// predeterminada. `None` si la instancia no está registrada en este equipo.
    pub fn account_in(&self, reg: &Registry) -> Option<Account> {
        match &self.instance {
            Some(i) => reg.find(i).and_then(|e| e.account().ok()),
            None => reg.default_account(),
        }
    }

    /// Igual que [`EntityRef::account_in`] con el registro del equipo.
    pub fn account(&self) -> Option<Account> {
        self.account_in(&load())
    }

    /// ¿Es de la instancia de `acc`? Sin instancia, solo si `acc` es la predeterminada de `reg`.
    pub fn belongs_to(&self, acc: &Account, reg: &Registry) -> bool {
        self.instance_in(reg).is_some_and(|i| i == acc.host())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    struct TempDir(PathBuf);

    impl TempDir {
        fn new() -> Self {
            static N: AtomicU32 = AtomicU32::new(0);
            let p = std::env::temp_dir().join(format!(
                "iurefficient-registry-{}-{}",
                std::process::id(),
                N.fetch_add(1, Ordering::Relaxed)
            ));
            let _ = fs::remove_dir_all(&p);
            fs::create_dir_all(&p).unwrap();
            Self(p)
        }
    }

    impl Drop for TempDir {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn acc(d: &str) -> Account {
        Account::new(d, "ana@despacho.mx").unwrap()
    }

    fn active_in(dir: &Path) -> Option<ActiveAccount> {
        read_active(dir)
    }

    fn write_active(dir: &Path, domain: &str, app: &str, ts: u64) {
        let a =
            ActiveAccount { domain: domain.into(), email: "ana@despacho.mx".into(), app: app.into(), updated_at: ts };
        fs::write(dir.join(account::ACTIVE_FILE), serde_json::to_string(&a).unwrap()).unwrap();
    }

    #[test]
    fn registro_vacio_y_primera_cuenta_predeterminada() {
        let t = TempDir::new();
        assert!(load_in(&t.0).accounts.is_empty());
        add_in(&t.0, &acc("2.ds.iurefficient.com"), "IureDesk").unwrap();
        add_in(&t.0, &acc("https://5.ds.iurefficient.com/webdav/"), "IureDav").unwrap();
        add_in(&t.0, &acc("2.ds.iurefficient.com"), "IureDav").unwrap(); // repetida: no cambia
        let r = load_in(&t.0);
        assert_eq!(r.accounts.len(), 2);
        assert_eq!(r.accounts[0].added_by, "IureDesk");
        assert_eq!(r.default_entry().unwrap().domain, "2.ds.iurefficient.com");
        assert_eq!(active_in(&t.0).unwrap().domain, "2.ds.iurefficient.com");
        assert_eq!(r.version, FORMAT);
    }

    #[test]
    fn predeterminada_reescribe_la_cuenta_activa() {
        let t = TempDir::new();
        let (a2, a5, a7) = (acc("2.ds.iurefficient.com"), acc("5.ds.iurefficient.com"), acc("7.ds.iurefficient.com"));
        for a in [&a2, &a5, &a7] {
            add_in(&t.0, a, "IureDesk").unwrap();
        }
        set_default_in(&t.0, &a7).unwrap();
        assert!(load_in(&t.0).is_default(&a7));
        assert_eq!(active_in(&t.0).unwrap().domain, "7.ds.iurefficient.com");
        // Quitar la predeterminada: pasa a la primera que queda.
        remove_in(&t.0, &a7).unwrap();
        let r = load_in(&t.0);
        assert!(r.is_default(&a2));
        assert_eq!(active_in(&t.0).unwrap().domain, "2.ds.iurefficient.com");
        // Quitar todas: no queda cuenta activa.
        remove_in(&t.0, &a2).unwrap();
        remove_in(&t.0, &a5).unwrap();
        assert!(load_in(&t.0).accounts.is_empty());
        assert!(active_in(&t.0).is_none());
        // Solo una registrada puede ser predeterminada.
        assert!(set_default_in(&t.0, &a5).is_err());
        assert!(set_label_in(&t.0, &a5, "x", None).is_err());
    }

    #[test]
    fn cerrar_sesion_cede_la_predeterminada() {
        let t = TempDir::new();
        let (a2, a5) = (acc("2.ds.iurefficient.com"), acc("5.ds.iurefficient.com"));
        add_in(&t.0, &a2, "IureDesk").unwrap();
        release_default_in(&t.0, &a2).unwrap(); // sola: sigue siéndolo
        assert!(load_in(&t.0).is_default(&a2));
        add_in(&t.0, &a5, "IureDesk").unwrap();
        release_default_in(&t.0, &a5).unwrap(); // no era la predeterminada: nada
        assert!(load_in(&t.0).is_default(&a2));
        release_default_in(&t.0, &a2).unwrap();
        let r = load_in(&t.0);
        assert!(r.is_default(&a5));
        assert_eq!(r.accounts.len(), 2);
        assert_eq!(active_in(&t.0).unwrap().domain, "5.ds.iurefficient.com");
    }

    #[test]
    fn migra_desde_la_cuenta_activa() {
        let t = TempDir::new();
        write_active(&t.0, "2.ds.iurefficient.com", "IureTranscribe", 100);
        let r = load_in(&t.0);
        assert_eq!(r.accounts.len(), 1);
        assert_eq!(r.accounts[0].added_by, "IureTranscribe");
        assert!(r.is_default(&acc("2.ds.iurefficient.com")));
        // Quedó escrito en disco.
        assert_eq!(read_registry(&t.0).unwrap().accounts.len(), 1);
    }

    #[test]
    fn una_app_vieja_que_inicia_sesion_despues_manda() {
        let t = TempDir::new();
        add_in(&t.0, &acc("2.ds.iurefficient.com"), "IureDesk").unwrap();
        // Una app 0.10 escribe otra cuenta activa después del registro.
        let ts = read_registry(&t.0).unwrap().updated_at + 5;
        write_active(&t.0, "5.ds.iurefficient.com", "iureditor", ts);
        let r = load_in(&t.0);
        assert_eq!(r.accounts.len(), 2);
        assert!(r.is_default(&acc("5.ds.iurefficient.com")));
    }

    #[test]
    fn una_cuenta_activa_vieja_no_pisa_el_registro() {
        let t = TempDir::new();
        let (a2, a5) = (acc("2.ds.iurefficient.com"), acc("5.ds.iurefficient.com"));
        add_in(&t.0, &a2, "IureDesk").unwrap();
        add_in(&t.0, &a5, "IureDesk").unwrap();
        set_default_in(&t.0, &a5).unwrap();
        // Una escritura fallida dejó la activa vieja.
        write_active(&t.0, "2.ds.iurefficient.com", "IureDesk", 1);
        let r = load_in(&t.0);
        assert!(r.is_default(&a5));
        assert_eq!(active_in(&t.0).unwrap().domain, "5.ds.iurefficient.com");
        // Sin archivo de cuenta activa se vuelve a escribir.
        fs::remove_file(t.0.join(account::ACTIVE_FILE)).unwrap();
        load_in(&t.0);
        assert_eq!(active_in(&t.0).unwrap().domain, "5.ds.iurefficient.com");
    }

    #[test]
    fn archivo_hostil() {
        let t = TempDir::new();
        // Dañado: se guarda copia y se empieza de nuevo.
        fs::write(registry_path(&t.0), "{no es json").unwrap();
        assert!(load_in(&t.0).accounts.is_empty());
        assert!(t.0.join("cuentas.json.dañado").exists());
        // Entradas inválidas, repetidas, alias y colores raros.
        let json = r##"{"version":1,"default":{"domain":"nada","email":""},"accounts":[
            {"domain":"","email":"a@b.c"},
            {"domain":"2.ds.iurefficient.com","email":"ana@despacho.mx","alias":"  Mi\u0007  despacho ","color":"#A1B2C3"},
            {"domain":"2.ds.iurefficient.com","email":"ana@despacho.mx","alias":"repetida"},
            {"domain":"5.ds.iurefficient.com","email":"ana@despacho.mx","color":"rojo"}]}"##;
        fs::write(registry_path(&t.0), json).unwrap();
        let r = load_in(&t.0);
        assert_eq!(r.accounts.len(), 2);
        assert_eq!(r.accounts[0].alias, "Mi despacho");
        assert_eq!(r.accounts[0].color.as_deref(), Some("#a1b2c3"));
        assert_eq!(r.accounts[1].color, None);
        // La predeterminada guardada no existe: vale la primera.
        assert_eq!(r.default_entry().unwrap().domain, "2.ds.iurefficient.com");
        // Demasiado grande: se ignora.
        fs::write(registry_path(&t.0), " ".repeat(MAX_FILE as usize + 1)).unwrap();
        assert!(read_registry(&t.0).is_none());
    }

    #[test]
    fn tope_de_cuentas() {
        let t = TempDir::new();
        for i in 0..MAX_ACCOUNTS {
            add_in(&t.0, &acc(&format!("{i}.ds.iurefficient.com")), "x").unwrap();
        }
        assert!(add_in(&t.0, &acc("otra.iurefficient.com"), "x").is_err());
        assert_eq!(load_in(&t.0).accounts.len(), MAX_ACCOUNTS);
    }

    #[test]
    fn alias_y_color() {
        let t = TempDir::new();
        let a = acc("7.ds.iurefficient.com");
        add_in(&t.0, &a, "IureDesk").unwrap();
        set_label_in(&t.0, &a, &"x".repeat(200), Some("#0F766E")).unwrap();
        let r = load_in(&t.0);
        let e = r.get(&a).unwrap();
        assert_eq!(e.alias.chars().count(), MAX_ALIAS);
        assert_eq!(e.color.as_deref(), Some("#0f766e"));
        set_label_in(&t.0, &a, "  ", Some("#12345")).unwrap();
        let e = load_in(&t.0).get(&a).cloned().unwrap();
        assert_eq!(e.label(), "7.ds.iurefficient.com");
        assert_eq!(e.color, None);
    }

    #[test]
    fn escrituras_concurrentes_no_pierden_cuentas() {
        let t = TempDir::new();
        let dir = t.0.clone();
        let hilos: Vec<_> = (0..8)
            .map(|i| {
                let dir = dir.clone();
                std::thread::spawn(move || add_in(&dir, &acc(&format!("{i}.ds.iurefficient.com")), "x").unwrap())
            })
            .collect();
        for h in hilos {
            h.join().unwrap();
        }
        assert_eq!(load_in(&t.0).accounts.len(), 8);
        assert!(!t.0.join("cuentas.json.lock").exists());
    }

    #[test]
    fn referencias_con_y_sin_instancia() {
        let t = TempDir::new();
        let (a2, a7) = (acc("2.ds.iurefficient.com"), acc("7.ds.iurefficient.com"));
        add_in(&t.0, &a2, "IureDesk").unwrap();
        add_in(&t.0, &a7, "IureDesk").unwrap();
        let reg = load_in(&t.0);

        let r = EntityRef::new(&a7, "case", "241");
        let json = serde_json::to_string(&r).unwrap();
        assert_eq!(json, r#"{"instance":"7.ds.iurefficient.com","kind":"case","id":"241"}"#);
        assert_eq!(r.account_in(&reg), Some(a7.clone()));
        assert!(r.belongs_to(&a7, &reg));
        assert!(!r.belongs_to(&a2, &reg));

        // Formato viejo, sin instancia: la predeterminada.
        let viejo: EntityRef = serde_json::from_str(r#"{"kind":"case","id":"241"}"#).unwrap();
        assert_eq!(viejo.instance, None);
        assert_eq!(viejo.account_in(&reg), Some(a2.clone()));
        assert!(viejo.belongs_to(&a2, &reg));
        assert!(!serde_json::to_string(&viejo).unwrap().contains("instance"));

        // La instancia se normaliza y una no registrada no se abre.
        let url: EntityRef =
            serde_json::from_str(r#"{"instance":"https://7.ds.iurefficient.com/","kind":"case","id":"1"}"#).unwrap();
        assert_eq!(url.account_in(&reg), Some(a7));
        let ajena = EntityRef { instance: Some("9.ds.iurefficient.com".into()), kind: "case".into(), id: "1".into() };
        assert_eq!(ajena.account_in(&reg), None);
    }
}

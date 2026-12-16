//! Rutas del anfitrión compartidas por las apps de la suite.
//!
//! Dentro de Flatpak el runtime fija `XDG_CONFIG_HOME=~/.var/app/<id>/config` y la app no
//! puede cambiarlo, así que [`dirs::config_dir`] apunta a la carpeta privada del sandbox.
//! Lo que comparten las apps (la cuenta de Iurefficient, los perfiles de IureDav, la
//! configuración de Claude Desktop y de VS Code) vive en la `~/.config` real, que con
//! `--filesystem=home` sí se ve desde dentro. [`host_config_dir`] devuelve esa.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Archivo que Flatpak pone en la raíz del sandbox; fuera de él no existe.
#[cfg(target_os = "linux")]
const FLATPAK_INFO: &str = "/.flatpak-info";

/// Carpeta de configuración del anfitrión (`~/.config` en Linux,
/// `~/Library/Application Support` en macOS, `%APPDATA%` en Windows).
///
/// Igual que [`dirs::config_dir`], salvo en Linux dentro de Flatpak, donde devuelve
/// `$HOME/.config` en lugar de la carpeta del sandbox. Úsala para todo lo que se comparte
/// con otras apps; lo privado de cada app puede seguir en [`dirs::config_dir`].
pub fn host_config_dir() -> Option<PathBuf> {
    static DIR: OnceLock<Option<PathBuf>> = OnceLock::new();
    DIR.get_or_init(|| resolve_config_dir(in_flatpak(), dirs::home_dir().as_deref(), dirs::config_dir())).clone()
}

/// ¿Corre el proceso dentro de un sandbox de Flatpak?
#[cfg(target_os = "linux")]
fn in_flatpak() -> bool {
    Path::new(FLATPAK_INFO).exists()
}

#[cfg(not(target_os = "linux"))]
fn in_flatpak() -> bool {
    false
}

/// La decisión, sin tocar el entorno: dentro de Flatpak, `<home>/.config`; si no, la
/// carpeta que dio `dirs` (o esa misma si no se conoce el home).
fn resolve_config_dir(in_flatpak: bool, home: Option<&Path>, config_dir: Option<PathBuf>) -> Option<PathBuf> {
    match (in_flatpak, home) {
        (true, Some(h)) => Some(h.join(".config")),
        _ => config_dir,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fuera_de_flatpak_usa_dirs() {
        let got = resolve_config_dir(false, Some(Path::new("/home/ana")), Some(PathBuf::from("/x/config")));
        assert_eq!(got, Some(PathBuf::from("/x/config")));
    }

    #[test]
    fn dentro_de_flatpak_usa_el_home_del_anfitrion() {
        let sandbox = PathBuf::from("/home/ana/.var/app/com.iurefficient.IureDesk/config");
        let got = resolve_config_dir(true, Some(Path::new("/home/ana")), Some(sandbox));
        assert_eq!(got, Some(PathBuf::from("/home/ana/.config")));
    }

    #[test]
    fn dentro_de_flatpak_sin_home_cae_en_dirs() {
        let got = resolve_config_dir(true, None, Some(PathBuf::from("/x/config")));
        assert_eq!(got, Some(PathBuf::from("/x/config")));
    }

    #[test]
    fn sin_nada_es_none() {
        assert_eq!(resolve_config_dir(false, None, None), None);
    }

    #[test]
    fn host_config_dir_es_estable() {
        assert_eq!(host_config_dir(), host_config_dir());
    }
}

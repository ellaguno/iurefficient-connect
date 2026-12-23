[Read in English](README.md)

# iurefficient-connect

Conector común, en Rust, de las aplicaciones de escritorio de Iurefficient
([IureTranscribe](https://github.com/ellaguno/iuretranscribe),
[iureditor](https://github.com/ellaguno/iureditor), [IureDav](https://github.com/ellaguno/iuredav),
[IureOCR](https://github.com/ellaguno/iureocr))
con una instancia de [Iurefficient](https://iurefficient.com). Sin dependencias de
Tauri ni de ninguna interfaz: cada app pone su propia pantalla encima.

| Módulo | Qué hace | Credencial |
| --- | --- | --- |
| `account` | Normaliza el dominio (`2.ds.iurefficient.com` → `https://2.ds.iurefficient.com/`) e identifica al usuario | — |
| `registry` | **Varias instancias a la vez**: la lista de cuentas del equipo (`<config>/iurefficient/cuentas.json`: instancia, correo, alias, color), cuál es la predeterminada (la que se escribe en `cuenta-activa.json` para las apps anteriores a 0.11, con migración en los dos sentidos) y `EntityRef`, la referencia `{instance, kind, id}` que viaja entre apps (sin `instance` = la predeterminada) | — |
| `secrets` | Guarda y lee credenciales en el llavero del sistema, **compartidas entre las apps** (Secret Service, Llaveros de macOS, Administrador de credenciales de Windows) | — |
| `webdav` | Árbol de documentos: listar carpetas con permisos, subir (con progreso, reintento como `.txt` si la instancia rechaza `.srt`/`.vtt`), descargar | contraseña de aplicación `iurdav_…` |
| `mcp` | Servidor MCP de sólo lectura: `listar_proyectos`, `buscar_en_expedientes`, `detalle_proyecto`, … | token `iurmcp_…` |
| `rest` | API REST con sesión de cookies (JWT + CSRF), inicio de sesión con TOTP opcional, refresco automático del acceso, sesión exportable al llavero | correo y contraseña |
| `api` | Operaciones tipadas sobre la sesión REST: proyectos (`cases`), documentos (subir, listar, descargar), minutas por blueprint (`ai_options`, `compose`, `compose_status`), compromisos → tareas, horas (`add_time_entry`), CRM (leads, oportunidades, adjuntos, actividades), chat con IA (`global_chat`) y **contraseñas de aplicación WebDAV** (`create_webdav_token`: la app inicia sesión con la cuenta y crea la `iurdav_…` sin que el usuario la vea) y **tokens de agente MCP** (`list_mcp_tokens`, `create_mcp_token`, `revoke_mcp_token`: el `iurmcp_…` para Microsoft 365 Copilot u otro agente, con la URL del servidor) | sesión REST |
| `chat` | Chat con el asistente de IA de la instancia: conversaciones (`new_conversation`, `delete_conversation`, `conversations` para listarlas, `messages` para leer una: las mismas que el usuario ve en la web), pregunta con respuesta completa (`ask`) o **en streaming** por SSE (`ask_streaming`: los fragmentos según los escribe el modelo, retoma desde el cursor si el flujo se corta, detecta un fallo del worker por el estado del mensaje) y las fuentes citadas. Usa siempre una conversación: sin ella, la instancia toma como historial todo el chat del usuario (o todo el del proyecto) | sesión REST |
| `mcp_server` | Servidor MCP local por stdio (`<App> --mcp`) para Claude Desktop, VS Code y otros clientes: protocolo, cancelación y progreso; cada app define sus herramientas con el trait `Handler` | — |
| `agents` | Registrar el servidor MCP local de una app (`<App> --mcp`) en Claude Desktop (escribe `claude_desktop_config.json` sin tocar el resto) y en VS Code (enlace `vscode:mcp/install`), y saber si ya está conectado | — |
| `releases` | Aviso de versiones nuevas publicadas en GitHub | — |
| `lang` | Idioma de la interfaz compartido por las apps: inglés por defecto, español si el sistema está en español; todos los mensajes del conector (y la descripción de las apps en `apps`) salen en ese idioma. Macro `tr!(inglés, español, …)` para los textos de las apps | — |
| `apps` | Catálogo de las apps de escritorio: detecta cuáles están instaladas (Linux, Windows, macOS), las lanza con argumentos («Abrir con iureditor») y consulta su última versión | — |
| `paths` | Carpeta de configuración del anfitrión (`host_config_dir`), donde se comparte lo común de la suite: igual que `dirs::config_dir`, salvo dentro de Flatpak, donde devuelve `~/.config` y no la carpeta del sandbox (`~/.var/app/<id>/config`) | — |

## Uso

```rust
use iurefficient_connect::{registry, EntityRef};

registry::add(&acc, "MiApp")?;                        // al iniciar sesión; la primera es la predeterminada
for e in registry::accounts() { /* e.label(), e.color, e.account()? */ }
registry::set_default(&otra)?;                        // también reescribe cuenta-activa.json
let caso = EntityRef::new(&acc, "case", "241");       // {"instance":"2.ds…","kind":"case","id":"241"}
let con_que = caso.account();                         // la cuenta registrada de esa instancia
```

```rust
use iurefficient_connect::{Account, webdav::WebDav, user_agent};

let acc = Account::new("2.ds.iurefficient.com", "yo@despacho.com")?;
let dav = WebDav::new(acc.clone(), "iurdav_…", &user_agent("MiApp", "1.0.0"))?;
let raiz = dav.list("").await?;                       // Clientes, General, Vistas (solo navegar)
let subido = dav.upload_with_fallback("Clientes/Acme/Proyecto 1", path, |enviado, total| {}).await?;
```

```rust
use iurefficient_connect::rest::{Session, Login};

let s = Session::new(acc, &user_agent("MiApp", "1.0.0"))?;
match s.login("contraseña").await? {
    Login::Ok(user) => { /* sesión abierta */ }
    Login::TotpRequired { totp_token } => { s.verify_totp(&totp_token, "123456").await?; }
}
secrets::guardar(&acc, secrets::Kind::Session, &serde_json::to_string(&s.export())?)?;
```

```rust
use iurefficient_connect::{lang, tr};

// Al arrancar y cada vez que cambia el ajuste («auto», «en» o «es»):
lang::set(lang::resolve(&settings.ui_language));

// Textos propios de la app: primero inglés, después español.
let msg = tr!("Uploaded {name}", "Se subió {name}");
let etiqueta = lang::pick("Settings", "Ajustes");
```

## Reglas del servidor que el conector respeta

- `PUT` a una ruta nueva crea un documento (201); a una existente, una versión (204).
- `DELETE`, `MOVE`, `COPY` y `MKCOL` devuelven 405 por diseño: el ciclo de vida lo gobierna la aplicación.
- `Vistas (solo navegar)/` no admite escrituras.
- Las instancias no admiten `.srt`/`.vtt` por defecto; el conector reintenta como `.txt`.
- El JWT vive en cookies httpOnly (acceso 1 h, refresco 30 días) con CSRF de doble envío.

## Pruebas

```bash
cargo test
# Integración contra el doble de pruebas de IureDav (o una instancia real):
python3 ../iuredav/tests/servidor-falso.py 8099 &
IURE_TEST_URL=http://127.0.0.1:8099 IURE_TEST_USER=prueba@ejemplo.com IURE_TEST_PASS=iurdav_falso cargo test -- integration --nocapture
```

Sin el feature `keyring` (`--no-default-features`) el crate no necesita D-Bus en Linux.

## Apoya este proyecto

☕ Si este proyecto te sirve, puedes apoyarlo: [cómprame un café](https://buymeacoffee.com/ellaguno).

## Licencia

Apache License 2.0 — ver [LICENSE](LICENSE).

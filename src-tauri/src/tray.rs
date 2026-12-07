//! Symbol im Infobereich (Windows) bzw. in der Menüleiste (macOS): Zustand
//! läuft oder steht, Tooltip mit Projekt und Dauer, unter macOS die Dauer
//! als Titel neben dem Symbol. Rechtsklick (Windows) bzw. Klick mit
//! gedrückter Ctrl-Taste (macOS) öffnet das Menü mit den Favoriten,
//! Linksklick das Fenster.

use crate::api::{Auswahl, Eintrag, Timer};
use crate::texte::Texte;
use crate::zeichen::Form;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};
use tauri::image::Image;
use tauri::menu::{Menu, MenuBuilder};
use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
use tauri::{AppHandle, Wry};

pub const ID: &str = "horaka";

static SYMBOL_LAEUFT: OnceLock<Image<'static>> = OnceLock::new();
static SYMBOL_STEHT: OnceLock<Image<'static>> = OnceLock::new();
static LETZTES_MENUE: Mutex<Option<Vec<String>>> = Mutex::new(None);
static LETZTER_RECHTSKLICK: Mutex<Option<Instant>> = Mutex::new(None);

fn symbol(laeuft: bool) -> Image<'static> {
    let speicher = if laeuft {
        &SYMBOL_LAEUFT
    } else {
        &SYMBOL_STEHT
    };
    speicher
        .get_or_init(|| {
            #[cfg(target_os = "macos")]
            let bytes: &[u8] = if laeuft {
                include_bytes!("../icons/tray/mac-laeuft.png")
            } else {
                include_bytes!("../icons/tray/mac-steht.png")
            };
            #[cfg(not(target_os = "macos"))]
            let bytes: &[u8] = if laeuft {
                include_bytes!("../icons/tray/win-laeuft.png")
            } else {
                include_bytes!("../icons/tray/win-steht.png")
            };
            Image::from_bytes(bytes).expect("Tray-Symbol")
        })
        .clone()
}

// Windows hält im Menü links eine Spalte für Symbole frei: dort stehen
// die Symbole der App (Quellen assets/menu-*.svg, 32 px nach
// icons/menu), vor Favoriten der Play-Pfeil in der Projektfarbe
// (`zeichen.rs`). macOS hat diese Spalte nicht und bleibt bei reinem Text mit
// ▶ und ■ vor Favoriten und laufenden Timern.
/// `&` im Menütext markiert sonst ein Tastenkürzel („B&R“ würde zu „BR“).
fn maskiert(text: impl AsRef<str>) -> String {
    text.as_ref().replace('&', "&&")
}

#[cfg(windows)]
fn eintrag(
    app: &AppHandle,
    id: impl Into<tauri::menu::MenuId>,
    text: impl AsRef<str>,
    an: bool,
    bild: Option<Image<'static>>,
) -> tauri::Result<tauri::menu::IconMenuItem<Wry>> {
    tauri::menu::IconMenuItem::with_id(app, id, maskiert(text), an, bild, None::<&str>)
}

#[cfg(not(windows))]
fn eintrag(
    app: &AppHandle,
    id: impl Into<tauri::menu::MenuId>,
    text: impl AsRef<str>,
    an: bool,
    _bild: Option<Image<'static>>,
) -> tauri::Result<tauri::menu::MenuItem<Wry>> {
    tauri::menu::MenuItem::with_id(app, id, maskiert(text), an, None::<&str>)
}

/// Play- oder Stopp-Zeichen in der Farbe des Projekts.
#[cfg(windows)]
fn zeichen(auswahl: &Auswahl, projekt: i64, form: Form) -> Option<Image<'static>> {
    let farbe = auswahl.projekt(projekt).map_or("", |p| p.color.as_str());
    Some(Image::new_owned(
        crate::zeichen::rgba(farbe, form),
        crate::zeichen::GROESSE,
        crate::zeichen::GROESSE,
    ))
}

#[cfg(not(windows))]
fn zeichen(_auswahl: &Auswahl, _projekt: i64, _form: Form) -> Option<Image<'static>> {
    None
}

/// Text einer laufenden Zeile mit ihrer Dauer. Unter Windows steht die Dauer
/// nach einem Tabulator rechtsbündig (wie Tastenkürzel im Menü), der Text
/// davor höchstens 40 Zeichen; unter macOS in Klammern dahinter.
fn mit_dauer(vor: &str, text: &str, e: &Eintrag) -> String {
    let zeit = dauer(seit(&e.started_at));
    if cfg!(windows) {
        let text = if text.chars().count() > 40 {
            format!("{}…", text.chars().take(39).collect::<String>())
        } else {
            text.to_string()
        };
        format!("{vor}{text}\t{zeit}")
    } else {
        format!("{vor}{text} ({zeit})")
    }
}

static ICON_STOPP: OnceLock<Option<Image<'static>>> = OnceLock::new();
static ICON_FENSTER: OnceLock<Option<Image<'static>>> = OnceLock::new();
static ICON_EINSTELLUNGEN: OnceLock<Option<Image<'static>>> = OnceLock::new();
static ICON_BROWSER: OnceLock<Option<Image<'static>>> = OnceLock::new();
static ICON_BEENDEN: OnceLock<Option<Image<'static>>> = OnceLock::new();

#[cfg(windows)]
fn menu_icon(
    speicher: &'static OnceLock<Option<Image<'static>>>,
    bytes: &'static [u8],
) -> Option<Image<'static>> {
    speicher
        .get_or_init(|| Image::from_bytes(bytes).ok())
        .clone()
}

#[cfg(not(windows))]
fn menu_icon(
    _speicher: &'static OnceLock<Option<Image<'static>>>,
    _bytes: &'static [u8],
) -> Option<Image<'static>> {
    None
}

const VOR_START: &str = if cfg!(windows) { "" } else { "▶ " };
const VOR_LAUFEND: &str = if cfg!(windows) { "" } else { "■ " };

pub fn menue_geschlossen() {
    *LETZTER_RECHTSKLICK
        .lock()
        .unwrap_or_else(|e| e.into_inner()) = None;
}

fn menue_offen_vermutet() -> bool {
    LETZTER_RECHTSKLICK
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .is_some_and(|um| um.elapsed() < Duration::from_secs(5))
}

pub fn einrichten(app: &AppHandle) -> tauri::Result<()> {
    let (menu, signatur) = menu_bauen(app, None, None)?;
    *LETZTES_MENUE.lock().unwrap_or_else(|e| e.into_inner()) = Some(signatur);

    TrayIconBuilder::with_id(ID)
        .icon(symbol(false))
        .icon_as_template(cfg!(target_os = "macos"))
        .tooltip("Horaka")
        .menu(&menu)
        .show_menu_on_left_click(false)
        .on_menu_event(|app, event| {
            menue_geschlossen();
            crate::menu_ereignis(app, event.id.as_ref());
        })
        .on_tray_icon_event(|tray, event| {
            tauri_plugin_positioner::on_tray_event(tray.app_handle(), &event);
            match event {
                TrayIconEvent::Click {
                    button: MouseButton::Left,
                    button_state: MouseButtonState::Up,
                    ..
                } => {
                    crate::fenster_umschalten(tray.app_handle());
                }
                TrayIconEvent::Click {
                    button: MouseButton::Right,
                    ..
                } => {
                    *LETZTER_RECHTSKLICK
                        .lock()
                        .unwrap_or_else(|e| e.into_inner()) = Some(Instant::now());
                }
                _ => {}
            }
        })
        .build(app)?;

    Ok(())
}

/// Dauer als „1:05“ (Stunden:Minuten).
pub fn dauer(sekunden: i64) -> String {
    let minuten = sekunden.max(0) / 60;
    format!("{}:{:02}", minuten / 60, minuten % 60)
}

/// Symbol, Tooltip, Titel und Menü nach dem aktuellen Stand. Im Hintergrund
/// (`hintergrund = true`) wird das Windows-Menü nicht neu gesetzt, solange es
/// unverändert ist oder gerade erst per Rechtsklick geöffnet wurde (sonst
/// verwirft Windows die Win32-Menü-IDs während des Klicks).
pub fn aktualisieren(
    app: &AppHandle,
    timer: Option<&Timer>,
    auswahl: Option<&Auswahl>,
    hintergrund: bool,
) {
    let Some(tray) = app.tray_by_id(ID) else {
        return;
    };
    let t = Texte::fuer_system();
    let laeuft = timer.map(|t| t.running).unwrap_or(false);

    let tooltip = match (timer, auswahl) {
        (Some(timer), Some(auswahl)) if timer.running => {
            let zeilen: Vec<String> = timer
                .entries
                .iter()
                .map(|e| {
                    format!(
                        "{} ({})",
                        auswahl.eintrag_name(e, t.fahrt),
                        dauer(seit(&e.started_at))
                    )
                })
                .collect();
            format!("Horaka\n{}", zeilen.join("\n"))
        }
        _ => format!("Horaka · {}", t.kein_timer),
    };

    let _ = tray.set_icon(Some(symbol(laeuft)));
    #[cfg(target_os = "macos")]
    let _ = tray.set_icon_as_template(true);
    let _ = tray.set_tooltip(Some(tooltip));

    // Unter macOS steht die Dauer des zuletzt gestarteten Timers neben dem Symbol.
    #[cfg(target_os = "macos")]
    {
        let titel = timer
            .filter(|t| t.running)
            .and_then(|t| t.entry.as_ref())
            .map(|e| dauer(seit(&e.started_at)));
        let _ = tray.set_title(titel);
    }

    if hintergrund && cfg!(windows) && menue_offen_vermutet() {
        return;
    }

    let signatur = menu_signatur(timer, auswahl);
    let unveraendert = {
        let alt = LETZTES_MENUE.lock().unwrap_or_else(|e| e.into_inner());
        alt.as_ref() == Some(&signatur)
    };
    if unveraendert {
        return;
    }

    if let Ok((menu, neu)) = menu_bauen(app, timer, auswahl) {
        if tray.set_menu(Some(menu)).is_ok() {
            *LETZTES_MENUE.lock().unwrap_or_else(|e| e.into_inner()) = Some(neu);
        }
    }
}

/// Sekunden seit einem Zeitpunkt der API (ISO 8601 mit Versatz).
pub fn seit(iso: &str) -> i64 {
    crate::zeit::sekunden_seit(iso).unwrap_or(0)
}

fn favoriten_liste(auswahl: &Auswahl) -> Vec<(i64, Option<i64>)> {
    let mut favoriten: Vec<(i64, Option<i64>)> = Vec::new();
    for k in &auswahl.favorites {
        if !favoriten.contains(&(k.project_id, k.activity_id)) {
            favoriten.push((k.project_id, k.activity_id));
        }
    }
    favoriten
}

/// Wie in der Kompaktansicht: ein Favorit ohne Tätigkeit läuft, wenn
/// irgendetwas im Projekt läuft (außer einer Fahrt).
fn passt_favorit(f: &(i64, Option<i64>), e: &Eintrag) -> bool {
    !e.ist_fahrt() && f.0 == e.project_id && (f.1.is_none() || f.1 == e.activity_id)
}

fn menu_signatur(timer: Option<&Timer>, auswahl: Option<&Auswahl>) -> Vec<String> {
    let t = Texte::fuer_system();
    let mut teile = Vec::new();

    if let (Some(timer), Some(auswahl)) = (timer, auswahl) {
        let favoriten = favoriten_liste(auswahl);
        let laufende: &[Eintrag] = if timer.running { &timer.entries } else { &[] };

        for e in laufende
            .iter()
            .filter(|e| !favoriten.iter().any(|f| passt_favorit(f, e)))
        {
            let farbe = auswahl
                .projekt(e.project_id)
                .map_or("", |p| p.color.as_str());
            teile.push(format!(
                "stopp:{}:{}|{}|{farbe}",
                e.project_id,
                e.activity_id.unwrap_or(0),
                mit_dauer(VOR_LAUFEND, &auswahl.eintrag_name(e, t.fahrt), e),
            ));
        }
        if !laufende.is_empty() {
            teile.push(format!("stop|{}", t.alle_stoppen));
        }
        for f in &favoriten {
            let text = auswahl.bezeichnung(f.0, f.1);
            let farbe = auswahl.projekt(f.0).map_or("", |p| p.color.as_str());
            match laufende.iter().find(|e| passt_favorit(f, e)) {
                Some(e) => teile.push(format!(
                    "stopp:{}:{}|{}|{farbe}",
                    f.0,
                    f.1.unwrap_or(0),
                    mit_dauer(VOR_LAUFEND, &text, e),
                )),
                None => teile.push(format!(
                    "start:{}:{}|{VOR_START}{text}|{farbe}",
                    f.0,
                    f.1.unwrap_or(0),
                )),
            }
        }
    }

    teile.push(format!(
        "static|{}|{}|{}|{}",
        t.fenster_oeffnen, t.einstellungen, t.im_browser, t.beenden
    ));
    teile
}

fn menu_bauen(
    app: &AppHandle,
    timer: Option<&Timer>,
    auswahl: Option<&Auswahl>,
) -> tauri::Result<(Menu<Wry>, Vec<String>)> {
    let t = Texte::fuer_system();
    let signatur = menu_signatur(timer, auswahl);
    let mut menu = MenuBuilder::new(app);

    if let (Some(timer), Some(auswahl)) = (timer, auswahl) {
        let favoriten = favoriten_liste(auswahl);
        let laufende: &[Eintrag] = if timer.running { &timer.entries } else { &[] };

        // Laufende Timer ohne Favorit stehen oben, ebenfalls zum Stoppen.
        for e in laufende
            .iter()
            .filter(|e| !favoriten.iter().any(|f| passt_favorit(f, e)))
        {
            menu = menu.item(&eintrag(
                app,
                format!("stopp:{}:{}", e.project_id, e.activity_id.unwrap_or(0)),
                mit_dauer(VOR_LAUFEND, &auswahl.eintrag_name(e, t.fahrt), e),
                true,
                zeichen(auswahl, e.project_id, Form::Stopp),
            )?);
        }
        if !laufende.is_empty() {
            menu = menu
                .item(&eintrag(
                    app,
                    "stop",
                    t.alle_stoppen,
                    true,
                    menu_icon(&ICON_STOPP, include_bytes!("../icons/menu/stopp.png")),
                )?)
                .separator();
        }

        for f in &favoriten {
            let text = auswahl.bezeichnung(f.0, f.1);
            let item = match laufende.iter().find(|e| passt_favorit(f, e)) {
                Some(e) => eintrag(
                    app,
                    format!("stopp:{}:{}", f.0, f.1.unwrap_or(0)),
                    mit_dauer(VOR_LAUFEND, &text, e),
                    true,
                    zeichen(auswahl, f.0, Form::Stopp),
                )?,
                None => eintrag(
                    app,
                    format!("start:{}:{}", f.0, f.1.unwrap_or(0)),
                    format!("{VOR_START}{text}"),
                    true,
                    zeichen(auswahl, f.0, Form::Start),
                )?,
            };
            menu = menu.item(&item);
        }
        if !favoriten.is_empty() {
            menu = menu.separator();
        }
    }

    let gebaut = menu
        .item(&eintrag(
            app,
            "zeigen",
            t.fenster_oeffnen,
            true,
            menu_icon(&ICON_FENSTER, include_bytes!("../icons/menu/fenster.png")),
        )?)
        .item(&eintrag(
            app,
            "einstellungen",
            t.einstellungen,
            true,
            menu_icon(
                &ICON_EINSTELLUNGEN,
                include_bytes!("../icons/menu/einstellungen.png"),
            ),
        )?)
        .item(&eintrag(
            app,
            "app",
            t.im_browser,
            true,
            menu_icon(&ICON_BROWSER, include_bytes!("../icons/menu/browser.png")),
        )?)
        .separator()
        .item(&eintrag(
            app,
            "beenden",
            t.beenden,
            true,
            menu_icon(&ICON_BEENDEN, include_bytes!("../icons/menu/beenden.png")),
        )?)
        .build()?;

    Ok((gebaut, signatur))
}

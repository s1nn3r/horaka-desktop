//! Zugang zur REST-API von Horaka (https://api.horaka.com/v1). Nur die
//! Trigger-Endpunkte: `GET /track/choices`, `GET /timer` und
//! `POST /track/{start,stop,switch}` mit Idempotency-Key und
//! `PATCH /track/entries/{id}` für Notiz, Start und Ende. Woher der Token
//! kommt (OAuth oder Gerätetoken) und wie er erneuert wird, regelt
//! `zugang.rs`.

use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use std::sync::{Mutex, OnceLock};
use std::time::Duration;

/// Adresse der API, für Tests überschreibbar mit `HORAKA_API_URL`.
pub fn basis() -> String {
    std::env::var("HORAKA_API_URL")
        .unwrap_or_else(|_| "https://api.horaka.com/v1".to_string())
        .trim_end_matches('/')
        .to_string()
}

/// Fehler für die Oberfläche: `code` aus der API (`unauthorized`,
/// `forbidden`, `project_not_allowed` …) oder eigene (`network`,
/// `keychain`), `detail` ist die Meldung der API in der Sprache des Kontos.
#[derive(Debug, Clone, Serialize)]
pub struct Fehler {
    pub code: String,
    pub detail: Option<String>,
}

impl Fehler {
    pub fn neu(code: &str, detail: Option<String>) -> Self {
        Self {
            code: code.to_string(),
            detail,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Eintrag {
    pub id: i64,
    pub project_id: i64,
    pub activity_id: Option<i64>,
    pub started_at: String,
    pub note: Option<String>,
    /// `work` oder `travel` (seit Horaka b14a); fehlt bei älteren Servern.
    #[serde(default)]
    pub kind: Option<String>,
}

impl Eintrag {
    pub fn ist_fahrt(&self) -> bool {
        self.kind.as_deref() == Some("travel")
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Timer {
    pub running: bool,
    pub count: i64,
    pub elapsed_seconds: Option<i64>,
    pub entry: Option<Eintrag>,
    pub entries: Vec<Eintrag>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Taetigkeit {
    pub id: i64,
    pub name: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Projekt {
    pub id: i64,
    pub name: String,
    pub client_id: i64,
    pub client_name: String,
    pub color: String,
    pub status: String,
    pub activities: Vec<Taetigkeit>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Kombination {
    pub project_id: i64,
    pub activity_id: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Auswahl {
    pub projects: Vec<Projekt>,
    pub favorites: Vec<Kombination>,
    pub recent: Vec<Kombination>,
    pub parallel_timers: bool,
}

impl Auswahl {
    pub fn projekt(&self, id: i64) -> Option<&Projekt> {
        self.projects.iter().find(|p| p.id == id)
    }

    /// „Kunde · Projekt“ und, falls vorhanden, die Tätigkeit dahinter.
    pub fn bezeichnung(&self, projekt_id: i64, taetigkeit_id: Option<i64>) -> String {
        let Some(projekt) = self.projekt(projekt_id) else {
            return format!("#{projekt_id}");
        };
        let mut text = format!("{} · {}", projekt.client_name, projekt.name);
        if let Some(t) = taetigkeit_id.and_then(|id| projekt.activities.iter().find(|a| a.id == id))
        {
            text.push_str(&format!(" · {}", t.name));
        }
        text
    }

    /// Bezeichnung eines laufenden Eintrags; eine Fahrt hat keine Tätigkeit, sondern „Fahrt“.
    pub fn eintrag_name(&self, e: &Eintrag, fahrt: &str) -> String {
        if e.ist_fahrt() {
            format!("{} · {fahrt}", self.bezeichnung(e.project_id, None))
        } else {
            self.bezeichnung(e.project_id, e.activity_id)
        }
    }
}

#[derive(Deserialize)]
struct Huelle<T> {
    data: T,
}

#[derive(Deserialize)]
struct FehlerHuelle {
    errors: Vec<FehlerEintrag>,
}

#[derive(Deserialize)]
struct FehlerEintrag {
    code: Option<String>,
    title: Option<String>,
    detail: Option<String>,
}

static HTTP_CLIENT: OnceLock<reqwest::Client> = OnceLock::new();

pub fn http() -> reqwest::Client {
    HTTP_CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .user_agent(concat!("HorakaDesktop/", env!("CARGO_PKG_VERSION")))
                .timeout(Duration::from_secs(15))
                .build()
                .expect("HTTP-Client")
        })
        .clone()
}

/// Sprachen der App (Fenster, Tray, Meldungen).
pub const SPRACHEN: [&str; 8] = ["de", "en", "fr", "es", "it", "nl", "pl", "pt"];

/// Sprache aus den Einstellungen; `system` (oder leer) heißt Betriebssystem.
static WAHL: Mutex<String> = Mutex::new(String::new());

pub fn sprache_waehlen(wahl: &str) {
    let mut w = WAHL.lock().unwrap_or_else(|e| e.into_inner());
    *w = wahl.to_string();
}

/// Sprache der App und der Meldungen der API: gewählt, sonst die des
/// Systems, sonst Englisch.
pub fn sprache() -> &'static str {
    let wahl = WAHL.lock().unwrap_or_else(|e| e.into_inner()).clone();
    let gesucht = if wahl.is_empty() || wahl == "system" {
        sys_locale::get_locale().unwrap_or_default().to_lowercase()
    } else {
        wahl
    };
    SPRACHEN
        .into_iter()
        .find(|code| gesucht.starts_with(code))
        .unwrap_or("en")
}

async fn anfrage<T: DeserializeOwned>(
    methode: reqwest::Method,
    pfad: &str,
    token: &str,
    rumpf: Option<serde_json::Value>,
) -> Result<T, Fehler> {
    let mut anfrage = http()
        .request(methode.clone(), format!("{}/{}", basis(), pfad))
        .bearer_auth(token)
        .header("Accept", "application/json")
        .header("Accept-Language", sprache());

    if methode == reqwest::Method::POST {
        anfrage = anfrage.header("Idempotency-Key", uuid::Uuid::new_v4().to_string());
    }
    if let Some(r) = rumpf {
        anfrage = anfrage.json(&r);
    }

    let antwort = anfrage
        .send()
        .await
        .map_err(|e| Fehler::neu("network", Some(e.to_string())))?;
    let status = antwort.status();

    // 204 ohne Rumpf (Verwerfen): nur für T = () gedacht.
    if status == reqwest::StatusCode::NO_CONTENT {
        return serde_json::from_value(serde_json::Value::Null)
            .map_err(|e| Fehler::neu("invalid_response", Some(e.to_string())));
    }
    if status.is_success() {
        return antwort
            .json::<Huelle<T>>()
            .await
            .map(|h| h.data)
            .map_err(|e| Fehler::neu("invalid_response", Some(e.to_string())));
    }

    let erster = antwort
        .json::<FehlerHuelle>()
        .await
        .ok()
        .and_then(|h| h.errors.into_iter().next());
    let code = match status.as_u16() {
        401 => "unauthorized".to_string(),
        429 => "rate_limited".to_string(),
        _ => erster
            .as_ref()
            .and_then(|e| e.code.clone())
            .unwrap_or_else(|| format!("http_{}", status.as_u16())),
    };

    Err(Fehler::neu(
        &code,
        erster.and_then(|e| e.detail.or(e.title)),
    ))
}

/// Ein Aufruf mit gültigem Token. Lehnt die API einen OAuth-Token ab
/// (abgelaufen oder widerrufen), wird er einmal erneuert und der Aufruf
/// wiederholt; scheitert auch das, ist die Verbindung weg.
async fn aufrufen<T: DeserializeOwned>(
    methode: reqwest::Method,
    pfad: &str,
    rumpf: Option<serde_json::Value>,
) -> Result<T, Fehler> {
    let token = crate::zugang::gueltiger_token(None).await?;
    match anfrage(methode.clone(), pfad, &token, rumpf.clone()).await {
        Err(f) if f.code == "unauthorized" && crate::zugang::ist_oauth() => {
            let neu = crate::zugang::gueltiger_token(Some(&token)).await?;
            anfrage(methode, pfad, &neu, rumpf).await
        }
        ergebnis => ergebnis,
    }
}

pub async fn auswahl_mit(token: &str) -> Result<Auswahl, Fehler> {
    anfrage(reqwest::Method::GET, "track/choices", token, None).await
}

pub async fn auswahl() -> Result<Auswahl, Fehler> {
    aufrufen(reqwest::Method::GET, "track/choices", None).await
}

pub async fn timer() -> Result<Timer, Fehler> {
    aufrufen(reqwest::Method::GET, "timer", None).await
}

/// Notiz eines eigenen Eintrags (laufend oder bis 24 Stunden nach dem
/// Ende); `None` löscht sie. Dazu auf Wunsch Start und Ende (ISO 8601,
/// das Ende nur an beendeten Einträgen).
pub async fn notiz_setzen(
    id: i64,
    notiz: Option<String>,
    start: Option<String>,
    ende: Option<String>,
) -> Result<Eintrag, Fehler> {
    let mut daten = serde_json::json!({ "note": notiz });
    if let Some(start) = start {
        daten["started_at"] = start.into();
    }
    if let Some(ende) = ende {
        daten["ended_at"] = ende.into();
    }
    aufrufen(
        reqwest::Method::PATCH,
        &format!("track/entries/{id}"),
        Some(daten),
    )
    .await
}

/// Start eines eigenen Eintrags nachträglich korrigieren (`started_at`,
/// ISO 8601); der Server rundet nach den Regeln des Workspace.
pub async fn start_setzen(id: i64, start: String) -> Result<Eintrag, Fehler> {
    aufrufen(
        reqwest::Method::PATCH,
        &format!("track/entries/{id}"),
        Some(serde_json::json!({ "started_at": start })),
    )
    .await
}

/// Für Werte in der Adresse: alles außer A-Z, a-z, 0-9 und -._~ als %XX.
fn prozentkodiert(text: &str) -> String {
    text.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'.' | b'_' | b'~' => {
                (b as char).to_string()
            }
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// Eigenen laufenden Timer ganz verwerfen (der Eintrag verschwindet).
pub async fn verwerfen(id: i64) -> Result<(), Fehler> {
    aufrufen(
        reqwest::Method::DELETE,
        &format!("track/entries/{id}"),
        None,
    )
    .await
}

/// Vorschläge für das Notizfeld: zuletzt und häufig genutzte Zeilen aus
/// eigenen Notizen des Projekts (mit Tätigkeit nur dieser); Zeilen aus
/// `notiz` (schon im Feld) ersetzt der Server durch die nächsten.
pub async fn notizvorschlaege(
    projekt: i64,
    taetigkeit: Option<i64>,
    notiz: &str,
) -> Result<Vec<String>, Fehler> {
    let mut pfad = format!("track/note-suggestions?project={projekt}");
    if let Some(t) = taetigkeit {
        pfad.push_str(&format!("&activity={t}"));
    }
    if !notiz.trim().is_empty() {
        pfad.push_str("&note=");
        pfad.push_str(&prozentkodiert(notiz.trim()));
    }
    aufrufen(reqwest::Method::GET, &pfad, None).await
}

/// `aktion` ist start, stop, toggle oder switch. Ohne Projekt stoppt stop alle
/// laufenden Timer.
pub async fn ausloesen(
    aktion: &str,
    projekt: Option<i64>,
    taetigkeit: Option<i64>,
) -> Result<Timer, Fehler> {
    if !matches!(aktion, "start" | "stop" | "toggle" | "switch") {
        return Err(Fehler::neu("invalid_action", None));
    }

    let mut rumpf = serde_json::Map::new();
    if let Some(p) = projekt {
        rumpf.insert("project".into(), p.into());
    }
    if let Some(t) = taetigkeit {
        rumpf.insert("activity".into(), t.into());
    }

    aufrufen(
        reqwest::Method::POST,
        &format!("track/{aktion}"),
        Some(serde_json::Value::Object(rumpf)),
    )
    .await
}

#[cfg(test)]
mod tests {
    #[test]
    fn prozentkodiert() {
        assert_eq!(super::prozentkodiert("Ä b&c\nd"), "%C3%84%20b%26c%0Ad");
    }
}

//! Cuentas atrás y alarmas, y el archivo donde se guardan.

use anyhow::{Context, Result};
use chrono::{DateTime, Datelike, Days, Local, TimeDelta, TimeZone, Utc};
use serde::{Deserialize, Serialize};
use std::{
    fs::{self, File},
    io::ErrorKind,
    path::PathBuf,
};

/// Duración máxima de una cuenta atrás.
const MAX_TIMER: i64 = 100 * 3600;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// En segundos. `left` es lo que queda mientras está en pausa.
    Timer { total: i64, left: i64 },
    /// Minuto del día y días de la semana (bit 0 = lunes; 0 = una sola vez).
    Alarm { minute: u16, days: u8 },
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Alert {
    pub id: u32,
    pub name: String,
    pub kind: Kind,
    /// Cuándo suena, en segundos desde 1970. `None`: en pausa o apagada.
    pub at: Option<i64>,
}

impl Alert {
    pub fn due(&self, now: i64) -> bool {
        self.at.is_some_and(|at| at <= now)
    }

    /// Título para el aviso.
    pub fn title(&self) -> String {
        match (&self.kind, self.name.is_empty()) {
            (_, false) => self.name.clone(),
            (Kind::Timer { total, .. }, _) => format!("Cuenta atrás de {}", spoken(*total)),
            (Kind::Alarm { .. }, _) => "Alarma".into(),
        }
    }

    /// Pausa o reanuda una cuenta atrás; enciende o apaga una alarma.
    pub fn toggle(&mut self, now: i64) {
        self.at = match (&mut self.kind, self.at) {
            (Kind::Timer { left, .. }, Some(at)) => {
                *left = (at - now).max(0);
                None
            }
            (Kind::Timer { left, .. }, None) => Some(now + *left),
            (Kind::Alarm { .. }, Some(_)) => None,
            (Kind::Alarm { minute, days }, None) => next_alarm(&Local, *minute, *days, now),
        };
    }

    pub fn add_minute(&mut self) {
        if let Kind::Timer { total, left } = &mut self.kind {
            *total += 60;
            match &mut self.at {
                Some(at) => *at += 60,
                None => *left += 60,
            }
        }
    }
}

pub fn now() -> i64 {
    // Redondeo hacia arriba: una cuenta atrás nunca suena antes de tiempo.
    (Utc::now().timestamp_millis() + 999) / 1000
}

pub fn local(at: i64) -> DateTime<Local> {
    DateTime::from_timestamp(at, 0).unwrap_or_default().with_timezone(&Local)
}

/// Próxima vez que toca una alarma, siempre después de `now`.
pub fn next_alarm<Tz: TimeZone>(tz: &Tz, minute: u16, days: u8, now: i64) -> Option<i64> {
    let today = DateTime::from_timestamp(now, 0)?.with_timezone(tz).date_naive();
    (0..=7).find_map(|n| {
        let day = today.checked_add_days(Days::new(n))?;
        if days != 0 && days & (1 << day.weekday().num_days_from_monday()) == 0 {
            return None;
        }
        let time = day.and_hms_opt(minute as u32 / 60, minute as u32 % 60, 0)?;
        // Si esa hora no existe por el cambio al horario de verano, una más.
        let at = tz
            .from_local_datetime(&time)
            .earliest()
            .or_else(|| tz.from_local_datetime(&(time + TimeDelta::hours(1))).earliest())?
            .timestamp();
        (at > now).then_some(at)
    })
}

/// Para un aviso que ya ha sonado: la cuenta atrás se borra y la alarma pasa
/// a su siguiente día, o se apaga si era de una sola vez.
pub fn dismiss(list: &mut Vec<Alert>, id: u32, now: i64) {
    list.retain_mut(|a| match a.kind {
        _ if a.id != id => true,
        Kind::Timer { .. } => false,
        Kind::Alarm { minute, days } => {
            a.at = if days == 0 { None } else { next_alarm(&Local, minute, days, now) };
            true
        }
    });
}

pub fn add(list: &mut Vec<Alert>, name: &str, kind: Kind, now: i64) {
    let id = list.iter().map(|a| a.id).max().unwrap_or(0) + 1;
    let at = match kind {
        Kind::Timer { total, .. } => Some(now + total),
        Kind::Alarm { minute, days } => next_alarm(&Local, minute, days, now),
    };
    list.push(Alert { id, name: name.trim().into(), kind, at });
}

/// «10» (minutos), «45s», «1h 30m», «2 min 30 s».
pub fn parse_duration(text: &str) -> Option<i64> {
    let text = text.trim().to_lowercase();
    if let Ok(minutes) = text.parse::<u32>() {
        return Some(minutes as i64 * 60).filter(|s| (1..=MAX_TIMER).contains(s));
    }
    let (mut total, mut number, mut unit) = (0i64, String::new(), String::new());
    // El espacio final cierra la última pareja.
    for c in text.chars().filter(|c| !c.is_whitespace()).chain(['0']) {
        if c.is_ascii_digit() {
            if !unit.is_empty() {
                let scale = match unit.as_str() {
                    "h" => 3600,
                    "m" | "min" => 60,
                    "s" | "seg" => 1,
                    _ => return None,
                };
                total = total.checked_add(number.parse::<u32>().ok()? as i64 * scale)?;
                number.clear();
                unit.clear();
            }
            number.push(c);
        } else {
            unit.push(c);
        }
    }
    // Queda solo el «0» añadido: si hay algo más, faltaba la unidad.
    (number == "0" && (1..=MAX_TIMER).contains(&total)).then_some(total)
}

/// «7», «7:30», «07.30». Devuelve el minuto del día.
pub fn parse_time(text: &str) -> Option<u16> {
    let text = text.trim();
    let (h, m) = text.split_once([':', '.']).unwrap_or((text, "00"));
    let number = |s: &str| s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse::<u16>().ok())?;
    let (h, m) = (number(h)?, number(m).filter(|_| m.len() == 2)?);
    (h < 24 && m < 60).then_some(h * 60 + m)
}

/// «1:02:03» o «02:03».
pub fn digits(secs: i64) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}:{m:02}:{s:02}") } else { format!("{m:02}:{s:02}") }
}

/// «1 h 30 min», «45 s».
pub fn spoken(secs: i64) -> String {
    let parts = [(secs / 86400, "d"), (secs / 3600 % 24, "h"), (secs / 60 % 60, "min"), (secs % 60, "s")];
    let text: Vec<_> = parts.iter().filter(|(n, _)| *n > 0).map(|(n, u)| format!("{n} {u}")).collect();
    if text.is_empty() { "0 s".into() } else { text.join(" ") }
}

#[derive(Clone)]
pub struct Store {
    pub dir: PathBuf,
}

impl Store {
    pub fn open() -> Self {
        let home = std::env::var_os("HOME").map(PathBuf::from).unwrap_or_default();
        let data = std::env::var_os("XDG_DATA_HOME").map(PathBuf::from).filter(|p| p.is_absolute());
        Self { dir: data.unwrap_or_else(|| home.join(".local/share")).join("clock-rs") }
    }

    pub fn load(&self) -> Result<Vec<Alert>> {
        let path = self.dir.join("alerts.json");
        match fs::read(&path) {
            Ok(bytes) => serde_json::from_slice(&bytes).with_context(|| format!("{} no es válido", path.display())),
            Err(e) if e.kind() == ErrorKind::NotFound => Ok(Vec::new()),
            Err(e) => Err(e).with_context(|| format!("no se puede leer {}", path.display())),
        }
    }

    /// Bloqueo entre procesos: la ventana y el aviso pueden coincidir.
    pub fn lock(&self, name: &str) -> Result<File> {
        fs::create_dir_all(&self.dir).with_context(|| format!("no se puede crear {}", self.dir.display()))?;
        let file = File::create(self.dir.join(name))?;
        file.lock()?;
        Ok(file)
    }

    pub fn update(&self, change: impl FnOnce(&mut Vec<Alert>)) -> Result<Vec<Alert>> {
        let _lock = self.lock("alerts.lock")?;
        let mut list = self.load()?;
        change(&mut list);
        let new = self.dir.join("alerts.json.new");
        fs::write(&new, serde_json::to_vec_pretty(&list)?)?;
        fs::rename(&new, self.dir.join("alerts.json"))?;
        Ok(list)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::FixedOffset;

    #[test]
    fn duraciones() {
        for (text, secs) in [("10", 600), ("45s", 45), ("1h 30m", 5400), ("2 min 30 s", 150), (" 1H ", 3600)] {
            assert_eq!(parse_duration(text), Some(secs), "{text}");
        }
        for text in ["", "0", "0s", "h", "10x", "1h 30", "-5", "1:30", "101h", "99999999999", "4294967295h"] {
            assert_eq!(parse_duration(text), None, "{text}");
        }
        assert_eq!((digits(3723), digits(59)), ("1:02:03".into(), "00:59".into()));
        assert_eq!((spoken(5400), spoken(90061)), ("1 h 30 min".into(), "1 d 1 h 1 min 1 s".into()));
    }

    #[test]
    fn horas() {
        for (text, minute) in [("7", 420), ("07:30", 450), ("7.05", 425), ("23:59", 1439), ("0:00", 0)] {
            assert_eq!(parse_time(text), Some(minute), "{text}");
        }
        for text in ["", ":", "24:00", "7:60", "7:3", "7:", "+7:30", "a"] {
            assert_eq!(parse_time(text), None, "{text}");
        }
    }

    #[test]
    fn proxima_alarma() {
        let tz = FixedOffset::east_opt(3600).unwrap();
        // Sábado 26 de diciembre de 2026.
        let at = |d, h, m| tz.with_ymd_and_hms(2026, 12, d, h, m, 0).unwrap().timestamp();
        let now = at(26, 15, 0);
        assert_eq!(next_alarm(&tz, 16 * 60, 0, now), Some(at(26, 16, 0)));
        assert_eq!(next_alarm(&tz, 7 * 60, 0, now), Some(at(27, 7, 0)));
        assert_eq!(next_alarm(&tz, 15 * 60, 0, now), Some(at(27, 15, 0)), "la de ahora mismo es la de mañana");
        assert_eq!(next_alarm(&tz, 7 * 60 + 30, 0b0001_1111, now), Some(at(28, 7, 30)), "lunes a viernes");
        let next_saturday = tz.with_ymd_and_hms(2027, 1, 2, 7, 0, 0).unwrap().timestamp();
        assert_eq!(next_alarm(&tz, 7 * 60, 0b0010_0000, now), Some(next_saturday));
    }

    #[test]
    fn pausar_posponer_y_parar() {
        let mut list = Vec::new();
        add(&mut list, " té ", Kind::Timer { total: 300, left: 300 }, 1000);
        add(&mut list, "", Kind::Alarm { minute: 450, days: 0 }, 1000);
        add(&mut list, "", Kind::Alarm { minute: 450, days: 127 }, 1000);
        assert_eq!((list[0].name.as_str(), list[0].at), ("té", Some(1300)));
        list[0].toggle(1100);
        assert_eq!((list[0].at, list[0].due(9999)), (None, false));
        list[0].add_minute();
        list[0].toggle(5000);
        assert_eq!(list[0].at, Some(5260));
        assert!(!list[0].due(5259) && list[0].due(5260));
        let late = list[2].at.unwrap() + 10;
        for id in [1, 2, 3] {
            dismiss(&mut list, id, late);
        }
        assert_eq!(list.len(), 2, "la cuenta atrás se borra");
        assert_eq!(list[0].at, None, "la de una vez se apaga");
        assert!(list[1].at.unwrap() > late, "la diaria sigue");
    }

    #[test]
    fn un_archivo_estropeado_no_se_pisa() {
        let store = Store { dir: std::env::temp_dir().join(format!("clock-rs-test-{}", std::process::id())) };
        let _ = fs::remove_dir_all(&store.dir);
        assert_eq!(store.load().unwrap(), []);
        store.update(|l| add(l, "a", Kind::Timer { total: 60, left: 60 }, 0)).unwrap();
        assert_eq!(store.load().unwrap().len(), 1);
        fs::write(store.dir.join("alerts.json"), "{roto").unwrap();
        assert!(store.update(|l| l.clear()).is_err());
        assert_eq!(fs::read_to_string(store.dir.join("alerts.json")).unwrap(), "{roto");
        fs::remove_dir_all(&store.dir).unwrap();
    }
}

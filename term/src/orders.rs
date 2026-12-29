//! Las órdenes que se van escribiendo: cuándo empiezan, cuándo acaban y en qué
//! línea están. Lo cuenta bash con lo que se le pone en `PROMPT_COMMAND`, sin
//! tocar sus archivos: los avisos van como títulos de ventana y el indicador,
//! como un enlace, que sigue a su línea aunque el texto se mueva o se parta.

use std::{
    collections::BTreeMap,
    fs::File,
    io::Read,
    time::{Duration, Instant},
};

const BASH: &str = include_str!("orders.bash");
/// Más atrás ya no quedan líneas suyas.
const KEPT: usize = 10_000;

pub struct Order {
    start: Instant,
    /// Lo que ha tardado y con qué código ha acabado.
    pub end: Option<(Duration, i32)>,
    /// Vacío si bash no la ha guardado en su historial.
    pub text: String,
}

#[derive(Default)]
pub struct Orders {
    /// Solo la conoce este shell: un archivo que se enseñe en la terminal no
    /// puede hacer pasar por orden lo que lleve dentro.
    key: String,
    all: BTreeMap<u32, Order>,
}

impl Orders {
    pub fn new() -> Self {
        let mut bytes = [0u8; 16];
        let read = File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut bytes));
        // Sin clave no hay marcas.
        let key = read.map(|()| bytes.iter().map(|b| format!("{b:02x}")).collect()).unwrap_or_default();
        Self { key, all: BTreeMap::new() }
    }

    /// Lo que ejecuta bash antes de cada indicador, con lo que ya hubiera.
    pub fn prompt_command(&self, own: &str) -> String {
        if self.key.is_empty() {
            return own.into();
        }
        let bash = BASH.replace("CLAVE", &self.key);
        let (status, rest) = bash.split_once('\n').unwrap_or_default();
        // Lo suyo va antes que lo nuestro: puede rehacer el indicador.
        format!("{status}\n{own}\n{rest}")
    }

    pub fn told(&mut self, title: &str) {
        let Some(message) = title.strip_prefix("trs;").and_then(|t| t.strip_prefix(&self.key)?.strip_prefix(';')) else { return };
        if self.key.is_empty() {
            return;
        }
        let mut parts = message.splitn(4, ';');
        let (kind, number) = (parts.next(), parts.next().and_then(|n| n.parse::<u32>().ok()));
        match (kind, number) {
            (Some("run"), Some(number)) => {
                self.all.insert(number, Order { start: Instant::now(), end: None, text: String::new() });
                while self.all.len() > KEPT {
                    self.all.pop_first();
                }
            }
            (Some("end"), Some(number)) => {
                let Some(order) = self.all.get_mut(&number).filter(|o| o.end.is_none()) else { return };
                let code = parts.next().and_then(|c| c.parse().ok()).unwrap_or(0);
                order.end = Some((order.start.elapsed(), code));
                order.text = plain(parts.next().unwrap_or_default());
            }
            _ => {}
        }
    }

    /// El número de la orden de un indicador, por su enlace.
    pub fn number(&self, link: &str) -> Option<u32> {
        let rest = link.strip_prefix("trs:")?.strip_prefix(&self.key)?.strip_prefix(':')?;
        rest.parse().ok().filter(|_| !self.key.is_empty())
    }

    pub fn get(&self, number: u32) -> Option<&Order> {
        self.all.get(&number)
    }
}

/// Deshace lo que hace `orders.bash` para que quepa en un título.
fn plain(text: &str) -> String {
    let (mut out, mut chars) = (String::new(), text.chars());
    while let Some(c) = chars.next() {
        out.push(match c {
            '\\' => match chars.next() {
                Some('n') => '\n',
                Some('s') => ';',
                _ => '\\',
            },
            c => c,
        });
    }
    out.trim().into()
}

/// Lo que ha tardado y, si ha fallado, cómo. Lo que acaba bien al momento no
/// dice nada, salvo que se pregunte.
pub fn label((time, code): (Duration, i32), asked: bool) -> String {
    let time = (asked || time.as_secs() > 0).then(|| match time.as_secs() {
        0..10 => format!("{:.*} s", if time.as_secs() == 0 { 2 } else { 1 }, time.as_secs_f32()).replace('.', ","),
        s @ 10..60 => format!("{s} s"),
        s @ 60..3600 => format!("{} min {} s", s / 60, s % 60),
        s => format!("{} h {} min", s / 3600, s / 60 % 60),
    });
    let code = match code {
        0 => None,
        // Ctrl+C no es un fallo.
        130 => Some("parada".into()),
        code => Some(format!("error {code}")),
    };
    code.into_iter().chain(time).collect::<Vec<_>>().join(" · ")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn solo_cuentan_los_avisos_con_la_clave() {
        let mut o = Orders::new();
        assert_eq!(o.key.len(), 32);
        let key = o.key.clone();
        o.told("trs;otra;run;1");
        o.told("un título normal");
        assert!(o.get(1).is_none() && o.number("trs:otra:1").is_none() && o.number("https://a.es").is_none());
        o.told(&format!("trs;{key};run;1"));
        assert!(o.get(1).unwrap().end.is_none());
        o.told(&format!(r"trs;{key};end;1;2;echo 'a\\nb'\s ls\nfin"));
        let order = o.get(1).unwrap();
        assert_eq!((order.end.unwrap().1, order.text.as_str()), (2, "echo 'a\\nb'; ls\nfin"));
        // Un Intro sin nada vuelve a avisar del final, y no la cambia.
        o.told(&format!("trs;{key};end;1;0;"));
        assert_eq!(o.get(1).unwrap().end.unwrap().1, 2);
        assert_eq!(o.number(&format!("trs:{key}:1")), Some(1));
        // Sin clave no vale nada.
        let mut none = Orders::default();
        none.told("trs;;run;1");
        assert!(none.get(1).is_none() && none.number("trs::1").is_none());
    }

    #[test]
    fn el_tiempo_se_lee_de_un_vistazo() {
        let label = |ms, code, asked| label((Duration::from_millis(ms), code), asked);
        assert_eq!(label(40, 0, false), "");
        assert_eq!(label(40, 0, true), "0,04 s");
        assert_eq!(label(3210, 0, false), "3,2 s");
        assert_eq!(label(125_000, 0, false), "2 min 5 s");
        assert_eq!(label(3_900_000, 0, false), "1 h 5 min");
        assert_eq!(label(40, 1, false), "error 1");
        assert_eq!(label(12_000, 130, false), "parada · 12 s");
    }
}

//! Arrastrar y soltar: qué se lleva, dónde cae y qué pasa al soltarlo. Lo que
//! viene de esta ventana y lo que viene de otra siguen el mismo camino.

use super::*;
use std::fs;
use ui_kit::{Act, Answer, Drag, Format, Over};

/// Lo que hay que mover el ratón para que sea arrastrar y no pulsar.
const STILL: f32 = 8.0;
const CHIP: egui::Vec2 = vec2(300.0, 62.0);

/// Los archivos que se tienen encima.
pub struct Load {
    data: Arc<Format>,
    paths: Vec<PathBuf>,
    /// Dónde hay discos montados: dentro de uno se mueve, entre dos se copia.
    disks: Vec<PathBuf>,
}

/// Dónde caería y qué se haría.
struct Landing {
    rect: Rect,
    dir: PathBuf,
    what: What,
    answer: Answer,
}

/// Si con esta pulsación se está arrastrando lo que hay debajo.
pub fn is_pulled(r: &egui::Response) -> bool {
    let far = |i: &egui::InputState| {
        let (from, to) = (i.pointer.press_origin()?, i.pointer.latest_pos()?);
        Some(i.pointer.primary_down() && from.distance(to) > STILL)
    };
    r.is_pointer_button_down_on() && r.ctx.input(far) == Some(true)
}

impl Load {
    fn new(data: Arc<Format>) -> Self {
        let mounts = fs::read_to_string("/proc/self/mountinfo").unwrap_or_default();
        let mut disks = places::all_mounts(&mounts);
        // Para el núcleo, todo lo de GVfs es un mismo disco.
        disks.extend(net::shares().into_iter().map(|s| s.path));
        Self { paths: jobs::from_clipboard(&data).0, disks, data }
    }

    fn disk(&self, path: &Path) -> Option<&PathBuf> {
        self.disks.iter().filter(|d| path.starts_with(d)).max_by_key(|d| d.components().count())
    }

    /// Qué hacer al soltarlo en `dir`, como en los demás gestores: mover dentro
    /// del mismo disco y copiar entre dos, salvo que se diga con Ctrl o Mayús.
    fn landing(&self, over: &Over, dir: &Path, jobs: &Jobs, keys: Modifiers) -> Option<(What, Answer)> {
        // Sacarlo de la papelera sin su ficha la dejaría huérfana.
        let can_move = over.can_move && !self.paths.iter().any(|p| jobs.trashed(p).is_some());
        if self.paths.is_empty() || self.paths.iter().any(|p| dir.starts_with(p)) {
            return None;
        }
        if jobs.trashed(dir).is_some() {
            return can_move.then_some((What::Trash, Answer { act: Act::Move, only: true }));
        }
        let here = self.paths.iter().all(|p| p.parent() == Some(dir));
        let same_disk = || self.paths.iter().all(|p| self.disk(p) == self.disk(dir));
        let both = can_move && over.can_copy;
        let act = match both {
            true if keys.ctrl => Act::Copy,
            true if keys.shift || same_disk() => Act::Move,
            false if can_move => Act::Move,
            _ => Act::Copy,
        };
        // Donde ya está solo tiene sentido pedir otra igual.
        if here && !(keys.ctrl && act == Act::Copy) {
            return None;
        }
        let only = !both || here || keys.ctrl || keys.shift;
        Some((if act == Act::Move { What::Move } else { What::Copy }, Answer { act, only }))
    }
}

impl Files {
    /// `copy`: se ha empezado con Ctrl. Solo lo sabe esta ventana, y en COSMIC
    /// la que lo reciba no puede preguntarlo: se ofrece ya solo para copiar.
    pub(super) fn drag(&mut self, item: Item, copy: bool, pal: Palette) {
        let tab = self.tab();
        let pane = match (&tab.search, &tab.side) {
            (Some(search), _) => &search.pane,
            (_, Some(side)) if item.side => side,
            _ => &tab.main,
        };
        // Arrastrar algo suelto no cambia lo elegido: cerraría la carpeta de al lado.
        let paths = match pane.chosen.contains(&item.path) {
            true => pane.selection().map(|e| e.path.clone()).collect(),
            false => vec![item.path.clone()],
        };
        let name = match &paths[..] {
            [one] => one.file_name().unwrap_or_default().to_string_lossy().into_owned(),
            many => items(many.len()),
        };
        self.last_click = None;
        self.clipboard.drag(Drag {
            formats: jobs::to_drag(&paths),
            can_move: !copy && !paths.iter().any(|p| self.jobs.trashed(p).is_some()),
            size: CHIP,
            paint: Box::new(move |ui| paint_chip(ui, &name, item.kind, &pal)),
        });
    }

    /// Mira dónde caería lo que hay encima, lo señala y, si se ha soltado, lo
    /// hace. Va lo último: hasta aquí no se sabe dónde ha quedado cada cosa.
    pub(super) fn land(&mut self, ui: &Ui, targets: Vec<(Rect, PathBuf)>, pal: &Palette) {
        self.landing = None;
        let Some(over) = self.clipboard.over().cloned() else {
            self.load = None;
            return;
        };
        let Some(data) = &over.data else { return };
        if self.load.as_ref().is_none_or(|l| !Arc::ptr_eq(&l.data, data)) {
            self.load = Some(Load::new(data.clone()));
        }
        let Some(load) = &self.load else { return };
        let busy = self.chooser.is_some() || self.is_asking() || self.choice.is_some() || self.preview.is_some() || self.settings.is_some();
        let under = targets.into_iter().rfind(|(rect, _)| rect.contains(over.pos)).filter(|_| !busy);
        let landing = under.and_then(|(rect, dir)| {
            let (what, answer) = load.landing(&over, &dir, &self.jobs, ui.input(|i| i.modifiers))?;
            Some(Landing { rect, dir, what, answer })
        });
        let Some(act) = over.dropped else {
            self.clipboard.answer(landing.as_ref().map(|l| l.answer));
            self.landing = Some(match &landing {
                Some(l) => {
                    ui.painter().rect(l.rect.shrink(2.0), 8.0, pal.accent.gamma_multiply(0.1), Stroke::new(2.0, pal.accent), StrokeKind::Inside);
                    let name = l.dir.file_name().map_or("/".into(), |n| n.to_string_lossy());
                    match l.what {
                        What::Trash => format!("Suelta para tirar {} a la papelera", items(load.paths.len())),
                        What::Move => format!("Suelta para mover {} a «{name}»", items(load.paths.len())),
                        _ => format!("Suelta para copiar {} en «{name}»", items(load.paths.len())),
                    }
                }
                None if load.paths.is_empty() => "Solo se pueden soltar archivos.".into(),
                None => "Aquí no se puede soltar.".into(),
            });
            return;
        };
        self.clipboard.finish(landing.is_some());
        let paths = self.load.take().map(|l| l.paths).unwrap_or_default();
        let Some(Landing { dir, what, .. }) = landing else { return };
        self.notice = None;
        match (what, act) {
            (What::Trash, _) => self.trash(paths),
            (_, act) => self.paste(dir, paths, act == Act::Move),
        }
        ui.ctx().request_repaint();
    }
}

/// Un nombre con su icono, algo apartado de la flecha para no quedar debajo.
fn paint_chip(ui: &Ui, name: &str, kind: Kind, pal: &Palette) {
    let p = ui.painter();
    let room = CHIP.x - 14.0 - 62.0;
    let galley = p.layout_job(view::elided(name, FontId::proportional(14.5), pal.text, room));
    let chip = Rect::from_min_size(pos2(14.0, 16.0), vec2(galley.size().x + 58.0, 42.0));
    p.rect(chip, 10.0, pal.card, Stroke::new(1.0, pal.accent), StrokeKind::Inside);
    look::paint_kind(p, Rect::from_center_size(pos2(chip.left() + 24.0, chip.center().y), vec2(22.0, 22.0)), kind, pal.accent);
    p.galley(pos2(chip.left() + 44.0, chip.center().y - galley.size().y / 2.0), galley, pal.text);
}

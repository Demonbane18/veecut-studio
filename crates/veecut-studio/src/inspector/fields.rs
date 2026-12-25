//! The rows the inspector's forms are made of, and what makes a drag or a typed value one edit:
//! while it goes on the form keeps a draft, and the app gets the change when it ends. Each row
//! returns true when the person changed its value.
use super::*;
use crate::kit;

// ---------- one edit per gesture ----------

#[derive(Clone, Copy)]
struct Signal {
    field: Id,
    holding: bool,
}

#[derive(Clone)]
struct PendingGesture {
    field: Id,
    seen_on: u64,
    ops: Vec<Op>,
}

#[derive(Clone, Default)]
struct Gestures {
    signal: Option<Signal>,
    pending: Option<PendingGesture>,
}

impl Gestures {
    fn finish_form(&mut self, pass: u64, ops: Vec<Op>) -> Vec<Op> {
        let Some(signal) = self.signal.take() else {
            return ops;
        };
        if self
            .pending
            .as_ref()
            .is_some_and(|p| p.field == signal.field)
        {
            self.pending = None;
        }
        if !signal.holding || ops.is_empty() {
            return ops;
        }
        self.pending
            .replace(PendingGesture {
                field: signal.field,
                seen_on: pass,
                ops,
            })
            .map_or_else(Vec::new, |p| p.ops)
    }
}

fn gestures<R>(ctx: &egui::Context, f: impl FnOnce(&mut Gestures) -> R) -> R {
    ctx.data_mut(|data| f(data.get_temp_mut_or_default(Id::unique("inspector-gestures"))))
}

/// Every form ends with this: it holds back what is still being dragged or typed.
pub(super) fn finish_form(ui: &Ui, ops: Vec<Op>) -> Vec<Op> {
    let pass = ui.ctx().cumulative_pass_nr();
    gestures(ui.ctx(), |g| g.finish_form(pass, ops))
}

/// A hidden field cannot return a focus-loss response. Finish its last draft anyway.
pub(crate) fn finish_frame(ctx: &egui::Context) -> Vec<Op> {
    let pass = ctx.cumulative_pass_nr();
    gestures(ctx, |g| {
        if g.pending.as_ref().is_some_and(|p| p.seen_on != pass) {
            g.pending.take().map_or_else(Vec::new, |p| p.ops)
        } else {
            Vec::new()
        }
    })
}

/// Finish a field before an app action that reads or replaces the document.
pub(crate) fn take_draft(ctx: &egui::Context) -> Vec<Op> {
    gestures(ctx, |g| g.pending.take().map_or_else(Vec::new, |p| p.ops))
}

/// What is being dragged or typed right now, for the picture to show before it is done.
pub(crate) fn draft(ctx: &egui::Context) -> Vec<Op> {
    gestures(ctx, |g| {
        g.pending.as_ref().map_or_else(Vec::new, |p| p.ops.clone())
    })
}

/// Any control whose value is a draft for as long as it is held or typed in.
pub(super) fn draft_widget<T: Clone + PartialEq + Send + Sync + 'static>(
    ui: &mut Ui,
    value: &mut T,
    widget: impl FnOnce(&mut Ui, &mut T) -> Response,
) -> bool {
    draft_control(ui, value, |ui, draft| {
        let response = widget(ui, draft);
        response.is_pointer_button_down_on() || (response.has_focus() && !response.drag_stopped())
    })
}

fn draft_control<T: Clone + PartialEq + Send + Sync + 'static>(
    ui: &mut Ui,
    value: &mut T,
    widget: impl FnOnce(&mut Ui, &mut T) -> bool,
) -> bool {
    let field = ui.next_auto_id().with("inspector-draft");
    let pending = gestures(ui.ctx(), |g| {
        g.pending.as_ref().is_some_and(|p| p.field == field)
    });
    let previous = ui
        .data_mut(|data| data.remove_temp::<Option<T>>(field))
        .flatten();
    let mut draft = previous
        .filter(|_| pending)
        .unwrap_or_else(|| value.clone());
    let holding = widget(ui, &mut draft);
    let changed = draft != *value;
    if pending || (changed && holding) {
        gestures(ui.ctx(), |g| g.signal = Some(Signal { field, holding }));
    }
    if holding && changed {
        ui.data_mut(|data| data.insert_temp(field, Some(draft.clone())));
    }
    *value = draft;
    changed
}

// ---------- ops ----------

pub(super) fn set(path: &str, value: Value) -> Op {
    Op::Set {
        path: path.into(),
        value,
    }
}

/// Merge patch that turns `old` into `new`; None when they are equal.
pub(crate) fn patch_op(old: &Item, new: &Item) -> Option<Op> {
    let (o, n) = (
        serde_json::to_value(old).ok()?,
        serde_json::to_value(new).ok()?,
    );
    diff(&o, &n).map(|patch| Op::Patch {
        item: old.id.clone(),
        patch,
    })
}

/// RFC 7386 merge patch from `old` to `new`. Keys that vanish become explicit nulls, so a
/// cleared optional field or style override is really removed. Arrays are replaced whole.
fn diff(old: &Value, new: &Value) -> Option<Value> {
    if old == new {
        return None;
    }
    let (Value::Object(o), Value::Object(n)) = (old, new) else {
        return Some(new.clone());
    };
    let mut patch = Map::new();
    for (k, v) in n {
        match o.get(k) {
            Some(ov) => {
                if let Some(d) = diff(ov, v) {
                    patch.insert(k.clone(), d);
                }
            }
            None => {
                patch.insert(k.clone(), v.clone());
            }
        }
    }
    for k in o.keys().filter(|k| !n.contains_key(*k)) {
        patch.insert(k.clone(), Value::Null);
    }
    Some(Value::Object(patch))
}

// ---------- rows ----------

/// Seconds to a hundredth.
pub(super) const TIME: Unit = Unit::new(1.0, 2, " s");

pub(super) fn section(
    ui: &mut Ui,
    title: &str,
    open: bool,
    body: impl FnOnce(&mut Ui) -> bool,
) -> bool {
    kit::section(ui, title, open, |_| {}, body).unwrap_or(false)
}

/// A name and a slider with its value. A double-click puts `reset` back.
pub(super) fn slider<T: Numeric + Send + Sync>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    range: RangeInclusive<T>,
    unit: Unit,
    reset: T,
) -> bool {
    draft_control(ui, value, |ui, value| {
        let response = kit::slider_row(ui, label, value, range, unit, reset);
        // A click on the rail keeps the keyboard there, and is done all the same.
        let done = response.drag_stopped() || response.clicked();
        response.is_pointer_button_down_on() || (response.has_focus() && !done)
    })
}

/// A slider for a share of the picture's `height`, which people read in its pixels.
pub(super) fn size_slider(
    ui: &mut Ui,
    label: &str,
    value: &mut f32,
    range: RangeInclusive<f32>,
    height: f32,
) -> bool {
    let reset = *range.start();
    slider(ui, label, value, range, pixels(height), reset)
}

pub(super) fn pixels(height: f32) -> Unit {
    Unit::new(f64::from(height), 0, " px")
}

/// A number box without a name.
pub(super) fn number<T: Numeric + Send + Sync>(
    ui: &mut Ui,
    value: &mut T,
    range: RangeInclusive<T>,
    speed: f64,
    unit: Unit,
) -> bool {
    draft_widget(ui, value, |ui, value| {
        ui.add_sized(
            egui::vec2(72.0, 26.0),
            DragValue::new(value)
                .range(range)
                .clamp_existing_to_range(false)
                .speed(speed)
                .custom_formatter(move |value, _| unit.show(value))
                .custom_parser(move |words| unit.read(words)),
        )
    })
}

/// A name and a number box, for a value without natural ends for a slider.
pub(super) fn drag<T: Numeric + Send + Sync>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    range: RangeInclusive<T>,
    speed: f64,
    unit: Unit,
) -> bool {
    kit::row(ui, label, |ui| number(ui, value, range, speed, unit))
}

pub(super) fn toggle(ui: &mut Ui, label: &str, on: &mut bool) -> bool {
    kit::toggle_row(ui, label, on).changed()
}

/// A name and a menu of `options`, each called what `name` says.
pub(super) fn pick<T: Copy + PartialEq>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    options: impl IntoIterator<Item = T>,
    name: impl Fn(T) -> &'static str,
) -> bool {
    let options: Vec<_> = options
        .into_iter()
        .map(|value| (value, name(value)))
        .collect();
    kit::choice_row(ui, label, value, &options).changed()
}

/// A name, and under it a few choices that are too wide to stand beside it.
pub(super) fn choices<T: Copy + PartialEq>(
    ui: &mut Ui,
    label: &str,
    value: &mut T,
    all: &[(T, &str)],
) -> bool {
    ui.add_space(4.0);
    ui.label(egui::RichText::new(label).color(theme::TEXT_MUTED));
    kit::segments(ui, value, all)
}

pub(super) fn color(ui: &mut Ui, label: &str, color: &mut Color) -> bool {
    draft_color(ui, color, |ui, swatch| {
        kit::color_row(ui, label, swatch).changed()
    })
}

/// The swatch of a colour without a name.
pub(super) fn color_button(ui: &mut Ui, color: &mut Color) -> bool {
    draft_color(ui, color, |ui, swatch| {
        ui.color_edit_button_srgba(swatch).changed()
    })
}

fn draft_color(
    ui: &mut Ui,
    color: &mut Color,
    pick: impl FnOnce(&mut Ui, &mut egui::Color32) -> bool,
) -> bool {
    draft_control(ui, color, |ui, color| {
        let mut swatch = content_color(*color);
        if pick(ui, &mut swatch) {
            let [r, g, b, a] = swatch.to_srgba_unmultiplied();
            *color = Color { r, g, b, a };
        }
        ui.input(|input| input.pointer.primary_down())
    })
}

/// A switch that gives an optional value, `default` at first, or takes it away. While it is on,
/// what `edit` adds stands beside it.
pub(super) fn optional<T>(
    ui: &mut Ui,
    label: &str,
    value: &mut Option<T>,
    default: T,
    edit: impl FnOnce(&mut Ui, &mut T) -> bool,
) -> bool {
    kit::row(ui, label, |ui| {
        let mut on = value.is_some();
        let mut changed = kit::switch(ui, label, &mut on).changed();
        if changed {
            *value = on.then_some(default);
        }
        if let Some(value) = value {
            changed |= edit(ui, value);
        }
        changed
    })
}

/// The same with rows of its own under the switch.
pub(super) fn optional_rows<T>(
    ui: &mut Ui,
    label: &str,
    value: &mut Option<T>,
    default: T,
    edit: impl FnOnce(&mut Ui, &mut T) -> bool,
) -> bool {
    let mut on = value.is_some();
    let mut changed = kit::toggle_row(ui, label, &mut on).changed();
    if changed {
        *value = on.then_some(default);
    }
    if let Some(value) = value {
        changed |= ui.push_id(label, |ui| edit(ui, value)).inner;
    }
    changed
}

pub(super) fn point(ui: &mut Ui, point: &mut Point) -> bool {
    slider(ui, "Across", &mut point.x, 0.0..=1.0, Unit::PERCENT, 0.5)
        | slider(ui, "Down", &mut point.y, 0.0..=1.0, Unit::PERCENT, 0.5)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::Stage;
    use veecut_engine::ops;

    #[test]
    fn a_dragged_slider_is_one_edit_when_it_is_let_go() {
        let mut project = Project::new("t", VideoKind::default(), Canvas::vertical());
        let mut stage = Stage::new([300.0, 100.0]);
        let mut edits = Vec::new();
        let mut draw = |stage: &mut Stage, project: &Project, events| {
            stage.frame(events, |ui| {
                let mut captions = project.captions.clone();
                let mut staged = Vec::new();
                if size_slider(ui, "Size", &mut captions.size, 0.01..=0.2, 1920.0) {
                    staged.push(set("/captions", json!(captions)));
                }
                edits = finish_form(ui, staged);
                assert!(finish_frame(ui.ctx()).is_empty());
            });
            edits.clone()
        };
        assert!(draw(&mut stage, &project, vec![]).is_empty());
        let rail = stage
            .parts
            .iter()
            .find(|part| part.role == egui::Role::Slider)
            .unwrap()
            .rect;
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: egui::Modifiers::NONE,
        };
        let (from, to) = (rail.center(), rail.right_center() - egui::vec2(8.0, 0.0));
        for events in [
            vec![egui::Event::PointerMoved(from)],
            vec![button(from, true)],
            vec![egui::Event::PointerMoved(to)],
        ] {
            assert!(draw(&mut stage, &project, events).is_empty());
        }
        let edits = draw(&mut stage, &project, vec![button(to, false)]);
        assert_eq!(edits.len(), 1);
        ops::apply_all(&mut project, &edits).unwrap();
        assert!(project.captions.size > 0.15, "{}", project.captions.size);
        assert!(draw(&mut stage, &project, vec![]).is_empty());
    }
}

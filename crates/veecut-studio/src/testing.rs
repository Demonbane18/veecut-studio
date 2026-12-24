//! Drives the interface without a window and finds its parts by their names, as a screen reader
//! does, so that a test can press an icon that shows no words.

use eframe::egui::{
    self, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Role, Ui, Vec2,
    accesskit::{Node, NodeId},
};

/// Something on screen: what it is called, what it is, and where.
#[derive(Clone, Debug)]
pub(crate) struct Part {
    pub name: String,
    pub role: Role,
    pub rect: Rect,
    pub enabled: bool,
    pub focusable: bool,
}

/// Everything named or pressable in a frame drawn after `ctx.enable_accesskit()`.
pub(crate) fn parts(output: &egui::FullOutput) -> Vec<Part> {
    let Some(tree) = &output.platform_output.accesskit_update else {
        return vec![];
    };
    let words = |node: &Node| {
        let own = node
            .label()
            .or((node.role() == Role::Label).then(|| node.value()).flatten());
        own.map(str::to_owned)
    };
    let named = |id: &NodeId| {
        let (_, node) = tree.nodes.iter().find(|(other, _)| other == id)?;
        words(node)
    };
    tree.nodes
        .iter()
        .filter_map(|(_, node)| {
            let bounds = node.bounds()?;
            let name = words(node).or_else(|| node.labelled_by().iter().find_map(named));
            Some(Part {
                name: name.unwrap_or_default(),
                role: node.role(),
                rect: Rect::from_min_max(
                    egui::pos2(bounds.x0 as f32, bounds.y0 as f32),
                    egui::pos2(bounds.x1 as f32, bounds.y1 as f32),
                ),
                enabled: !node.is_disabled(),
                focusable: node.supports_action(egui::accesskit::Action::Focus),
            })
        })
        .collect()
}

/// The last part called `name`: what a click there would reach. A part that acts comes before
/// words that only say the same.
pub(crate) fn find<'a>(parts: &'a [Part], name: &str) -> Option<&'a Part> {
    let mut called = parts.iter().rev().filter(|part| part.name == name);
    let last = called.clone().next();
    called.find(|part| part.focusable).or(last)
}

/// Asserts that all of `names` are on screen, from left to right, none over another.
pub(crate) fn assert_row(parts: &[Part], names: &[&str], screen: Rect) {
    let mut left = screen.left();
    for name in names {
        let part = find(parts, name).unwrap_or_else(|| panic!("no {name:?} on screen"));
        assert!(
            part.rect.left() >= left - 0.5,
            "{part:?} begins before {left}"
        );
        assert!(screen.contains_rect(part.rect), "{part:?} is cut off");
        left = part.rect.right();
    }
}

pub(crate) fn click_at(pos: Pos2) -> Vec<Event> {
    let button = |pressed| Event::PointerButton {
        pos,
        button: PointerButton::Primary,
        pressed,
        modifiers: Modifiers::NONE,
    };
    vec![Event::PointerMoved(pos), button(true), button(false)]
}

pub(crate) fn key(key: Key, modifiers: Modifiers) -> Event {
    Event::Key {
        key,
        physical_key: None,
        pressed: true,
        repeat: false,
        modifiers,
    }
}

/// A small screen that draws one piece of the interface, frame by frame.
pub(crate) struct Stage {
    pub ctx: egui::Context,
    size: Vec2,
    time: f64,
    pub parts: Vec<Part>,
}

impl Stage {
    pub fn new(size: impl Into<Vec2>) -> Self {
        let ctx = egui::Context::default();
        crate::theme::apply(&ctx);
        crate::theme::set_motion(&ctx, true);
        ctx.enable_accesskit();
        Self {
            ctx,
            size: size.into(),
            time: 0.0,
            parts: vec![],
        }
    }

    pub fn frame(&mut self, events: Vec<Event>, mut draw: impl FnMut(&mut Ui)) {
        self.time += 0.05;
        let input = RawInput {
            screen_rect: Some(Rect::from_min_size(Pos2::ZERO, self.size)),
            time: Some(self.time),
            events,
            ..Default::default()
        };
        let output = self.ctx.run_ui(input, |ui| draw(ui));
        self.parts = parts(&output);
        output.drop_without_applying_deltas();
    }

    /// Draws until the layout has settled.
    pub fn settle(&mut self, mut draw: impl FnMut(&mut Ui)) {
        for _ in 0..3 {
            self.frame(vec![], &mut draw);
        }
    }

    pub fn part(&self, name: &str) -> &Part {
        find(&self.parts, name).unwrap_or_else(|| {
            let names: Vec<_> = self.parts.iter().map(|part| &part.name).collect();
            panic!("nothing is called {name:?}, only {names:?}")
        })
    }

    pub fn click(&mut self, name: &str, draw: impl FnMut(&mut Ui)) {
        let at = self.part(name).rect.center();
        self.click_at(at, draw);
    }

    pub fn click_at(&mut self, at: Pos2, mut draw: impl FnMut(&mut Ui)) {
        for event in click_at(at) {
            self.frame(vec![event], &mut draw);
        }
        self.frame(vec![], draw);
    }
}

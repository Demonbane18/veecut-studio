//! Drives the interface without a window and finds its parts by their names, as a screen reader
//! does, so that a test can press an icon that shows no words.

use eframe::egui::{self, Event, Key, Modifiers, PointerButton, Pos2, RawInput, Rect, Ui, Vec2};

pub(crate) use crate::app::capture::{Part, find, parts};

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

/// What has the keyboard, by its name.
pub(crate) fn focused(ctx: &egui::Context, parts: &[Part]) -> Option<String> {
    let id = ctx.memory(|memory| memory.focused())?;
    let at = ctx.read_response(id)?.rect;
    let mut parts = parts.iter();
    let part = parts.find(|part| {
        let near = part.rect.center().distance(at.center()) < 1.0;
        part.focusable && near && (part.rect.size() - at.size()).length() < 2.0
    })?;
    Some(part.name.clone())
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

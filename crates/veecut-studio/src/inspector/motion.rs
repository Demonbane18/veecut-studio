//! Keys: where an item is, how large and how clear, at moments of its time.
use super::*;

/// As many as one item can have.
const MOST: usize = 64;

pub(super) fn form(
    ui: &mut Ui,
    item: &Item,
    motion: &mut Option<Motion>,
    playhead: f64,
    fps: f64,
    opacity_only: bool,
) -> bool {
    section(ui, "Motion", false, |ui| {
        let here = key_at_playhead(motion.as_ref(), item, playhead, fps);
        let inside = (item.start..=item.end()).contains(&playhead);
        let mut added = None;
        if let Some(index) = here {
            let icon = Icon::DIAMOND.tint(theme::ACCENT).filled(true);
            if ui.button((icon, "Remove key")).clicked() {
                if let Some(keys) = motion.as_mut().map(|motion| &mut motion.keys) {
                    keys.remove(index);
                    if keys.is_empty() {
                        *motion = None;
                    }
                }
                return true;
            }
        } else {
            let room = motion
                .as_ref()
                .is_none_or(|motion| motion.keys.len() < MOST);
            let add = egui::Button::new((Icon::DIAMOND, "Add key"));
            if ui.add_enabled(inside && room, add).clicked() {
                let t = (playhead - item.start).clamp(0.0, item.duration);
                let motion = motion.get_or_insert_with(Motion::default);
                added = Some(insert_key(item, motion, t));
            }
        }
        let Some(motion) = motion else { return false };
        let mut changed = added.is_some();
        let mut sort = false;
        let len = motion.keys.len();
        for index in 0..len {
            let mut key = motion.keys[index];
            let previous = key;
            let title = crate::timeline::fine_clock(item.start + key_time(&key, item.duration));
            ui.push_id(index, |ui| {
                let mut header = egui::CollapsingHeader::new(title)
                    .id_salt("motion-key")
                    .default_open(len == 1 || here == Some(index));
                if added == Some(index) {
                    header = header.open(Some(true));
                }
                header.show_unindented(ui, |ui| {
                    key_fields(ui, &mut key, item.duration, opacity_only)
                });
            });
            if key.t != previous.t {
                let t = key_time(&key, item.duration);
                if motion
                    .keys
                    .iter()
                    .enumerate()
                    .any(|(i, other)| i != index && key_time(other, item.duration) == t)
                {
                    ui.weak("Another key is already at that time.");
                    key.t = previous.t;
                } else {
                    sort = true;
                }
            }
            changed |= key != previous;
            motion.keys[index] = key;
        }
        if sort {
            motion
                .keys
                .sort_by(|a, b| key_time(a, item.duration).total_cmp(&key_time(b, item.duration)));
        }
        changed
    })
}

/// A negative time counts from the end of the item.
fn key_time(key: &Key, duration: f64) -> f64 {
    if key.t < 0.0 { duration + key.t } else { key.t }
}

fn key_at_playhead(motion: Option<&Motion>, item: &Item, playhead: f64, fps: f64) -> Option<usize> {
    let frame = (playhead * fps).round();
    motion?
        .keys
        .iter()
        .enumerate()
        .filter_map(|(index, key)| {
            let time = item.start + key_time(key, item.duration);
            ((time * fps).round() == frame).then_some((index, (time - playhead).abs()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

fn insert_key(item: &Item, motion: &mut Motion, t: f64) -> usize {
    let pose = pose_at(item, t);
    let index = motion
        .keys
        .partition_point(|key| key_time(key, item.duration) < t);
    motion.keys.insert(
        index,
        Key {
            t,
            x: pose.x,
            y: pose.y,
            scale: pose.scale,
            scale_x: pose.scale_x,
            rotate: pose.rotate,
            opacity: pose.opacity,
            reveal: pose.reveal,
            ease: Ease::Linear,
        },
    );
    index
}

fn key_fields(ui: &mut Ui, key: &mut Key, duration: f64, opacity_only: bool) {
    let percent = Unit::PERCENT;
    drag(ui, "Time", &mut key.t, -duration..=duration, 0.01, TIME);
    if !opacity_only {
        drag(ui, "Across", &mut key.x, -4.0..=4.0, 0.005, percent);
        drag(ui, "Down", &mut key.y, -4.0..=4.0, 0.005, percent);
        drag(ui, "Scale", &mut key.scale, 0.001..=16.0, 0.01, percent);
        drag(ui, "Stretch", &mut key.scale_x, 0.001..=16.0, 0.01, percent);
        let turn = -3600.0..=3600.0;
        drag(ui, "Rotate", &mut key.rotate, turn, 0.5, Unit::DEGREES);
        slider(ui, "Reveal", &mut key.reveal, 0.0..=1.0, percent, 1.0);
    }
    slider(ui, "Opacity", &mut key.opacity, 0.0..=1.0, percent, 1.0);
    let eases = [
        Ease::Linear,
        Ease::In,
        Ease::Out,
        Ease::InOut,
        Ease::Back,
        Ease::Expo,
        Ease::Step,
    ];
    pick(ui, "Ease", &mut key.ease, eases, |ease| match ease {
        Ease::Linear => "Even",
        Ease::In => "Starts slow",
        Ease::Out => "Ends slow",
        Ease::InOut => "Slow at both ends",
        Ease::Back => "Overshoots",
        Ease::Expo => "Sudden",
        Ease::Step => "Jumps",
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn playhead_keys_reuse_current_pose_and_resolve_end_offsets() {
        let body = ItemBody::Adjust(Adjust::default());
        let mut item = Item::new("item", 3.0, 2.0, body);
        let mut motion = Motion {
            keys: vec![
                Key::default(),
                Key {
                    t: -0.5,
                    x: 0.6,
                    opacity: 0.4,
                    ease: Ease::Linear,
                    ..Key::default()
                },
            ],
            ..Motion::default()
        };
        item.motion = Some(motion.clone());
        assert_eq!(key_at_playhead(Some(&motion), &item, 4.507, 30.0), Some(1));
        assert_eq!(key_at_playhead(Some(&motion), &item, 3.75, 30.0), None);

        assert_eq!(insert_key(&item, &mut motion, 0.75), 1);
        assert_eq!(motion.keys[1].x, 0.3);
        assert_eq!(motion.keys[1].opacity, 0.7);
        assert_eq!(motion.keys[2].t, -0.5);
        assert_eq!(key_at_playhead(Some(&motion), &item, 3.75, 30.0), Some(1));
    }
}

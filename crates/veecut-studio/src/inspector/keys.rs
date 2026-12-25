//! Keyframes: where an item is, how large and how clear, at moments of its time. The diamond in
//! "Size and place" sets one; here they are in a list.
use super::*;

/// As many as one item can have.
const MOST: usize = 64;

/// The diamond: takes away the keyframe at the playhead, or sets one there. From the first one on
/// every change of size and place goes into a keyframe.
pub(super) fn toggle(state: &mut Inspector, scene: &Scene, item: &mut Item) {
    let fps = scene.project.canvas.fps;
    let here = at_playhead(item.motion.as_ref(), item, scene.playhead, fps);
    if scene.keyed(item)
        && let Some(index) = here
    {
        let motion = item.motion.as_mut().expect("it has a keyframe");
        if motion.keys.len() > 1 {
            motion.keys.remove(index);
        } else {
            // The last one goes, and the item stays as it is.
            state.keyed.remove(&item.id);
            settle(item, scene.local(item));
        }
    } else {
        begin(state, scene, item);
    }
    place::keep_animation(item);
}

/// Every change goes into a keyframe from now on, the first of them at the playhead.
fn begin(state: &mut Inspector, scene: &Scene, item: &mut Item) {
    let t = scene.local(item);
    if scene.keyed(item) {
        let mut motion = item.motion.clone().unwrap_or_default();
        if motion.keys.len() < MOST {
            insert(item, &mut motion, t);
            item.motion = Some(motion);
        }
    } else {
        state.keyed.insert(item.id.clone());
        let motion = item.motion.get_or_insert_default();
        match motion.keys.first_mut() {
            // How it stands without keyframes becomes the first one.
            Some(key) => key.t = t,
            None => motion.keys.push(Key {
                t,
                ..Key::default()
            }),
        }
    }
}

/// One pose for the whole item, the one it has at `t`.
fn settle(item: &mut Item, t: f64) {
    let pose = pose_at(item, t);
    let Some(motion) = &mut item.motion else {
        return;
    };
    let key = Key {
        x: pose.x,
        y: pose.y,
        scale: pose.scale,
        scale_x: pose.scale_x,
        rotate: pose.rotate,
        opacity: pose.opacity,
        reveal: pose.reveal,
        ..Key::default()
    };
    motion.keys = vec![key];
    if key == Key::default() {
        item.motion = None;
    }
}

pub(super) fn form(ui: &mut Ui, state: &mut Inspector, scene: &Scene, item: &mut Item) -> bool {
    let before = item.clone();
    let mut on = scene.keyed(item);
    if fields::toggle(ui, "Keyframes", &mut on) {
        if on {
            begin(state, scene, item);
        } else {
            state.keyed.remove(&item.id);
            settle(item, scene.local(item));
        }
        place::keep_animation(item);
    } else if on {
        list(ui, scene, item);
    }
    *item != before
}

fn list(ui: &mut Ui, scene: &Scene, item: &mut Item) {
    let fps = scene.project.canvas.fps;
    let here = at_playhead(item.motion.as_ref(), item, scene.playhead, fps);
    let opacity_only = matches!(item.body, ItemBody::Adjust(_));
    let (start, length) = (item.start, item.duration);
    let Some(motion) = &mut item.motion else {
        ui.weak("Change size or place to set one");
        return;
    };
    let mut remove = None;
    let mut sort = false;
    let alone = motion.keys.len() == 1;
    let times: Vec<f64> = motion.keys.iter().map(|key| time(key, length)).collect();
    for (index, key) in motion.keys.iter_mut().enumerate() {
        ui.push_id(index, |ui| {
            let title = crate::timeline::fine_clock(start + time(key, length));
            let away = |ui: &mut Ui| {
                let bin = kit::icon_button(Icon::TRASH, "Remove");
                if ui.add_enabled(!alone, bin).clicked() {
                    remove = Some(index);
                }
                let go = kit::icon_button(Icon::CROSSHAIR, "Go there").on(here == Some(index));
                if ui.add(go).clicked() {
                    request_seek(ui.ctx(), start + times[index]);
                }
            };
            let was = key.t;
            kit::section(ui, &title, here == Some(index), away, |ui| {
                key_fields(ui, key, length, opacity_only);
            });
            if key.t != was {
                let t = time(key, length);
                // Two at one moment cannot both count.
                let taken = times
                    .iter()
                    .enumerate()
                    .any(|(i, at)| i != index && *at == t);
                if taken {
                    key.t = was;
                } else {
                    sort = true;
                }
            }
        });
    }
    if let Some(index) = remove {
        motion.keys.remove(index);
    }
    if sort {
        motion
            .keys
            .sort_by(|a, b| time(a, length).total_cmp(&time(b, length)));
    }
}

/// A negative time counts from the end of the item.
fn time(key: &Key, duration: f64) -> f64 {
    if key.t < 0.0 { duration + key.t } else { key.t }
}

pub(super) fn at_playhead(
    motion: Option<&Motion>,
    item: &Item,
    playhead: f64,
    fps: f64,
) -> Option<usize> {
    let frame = (playhead * fps).round();
    motion?
        .keys
        .iter()
        .enumerate()
        .filter_map(|(index, key)| {
            let at = item.start + time(key, item.duration);
            ((at * fps).round() == frame).then_some((index, (at - playhead).abs()))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(index, _)| index)
}

/// Adds a key with the pose of `item` at `t` to `motion`, and says where it went.
pub(super) fn insert(item: &Item, motion: &mut Motion, t: f64) -> usize {
    let pose = pose_at(item, t);
    let index = motion
        .keys
        .partition_point(|key| time(key, item.duration) < t);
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

/// What the picture does not offer: the time, how it gets there, stretching and revealing.
fn key_fields(ui: &mut Ui, key: &mut Key, duration: f64, opacity_only: bool) {
    let percent = Unit::PERCENT;
    drag(ui, "Time", &mut key.t, -duration..=duration, 0.01, TIME);
    let eases = [
        Ease::Linear,
        Ease::In,
        Ease::Out,
        Ease::InOut,
        Ease::Back,
        Ease::Expo,
        Ease::Step,
    ];
    pick(ui, "Pace", &mut key.ease, eases, |ease| match ease {
        Ease::Linear => "Even",
        Ease::In => "Starts slow",
        Ease::Out => "Ends slow",
        Ease::InOut => "Slow at both ends",
        Ease::Back => "Overshoots",
        Ease::Expo => "Sudden",
        Ease::Step => "Jumps",
    });
    if !opacity_only {
        let stretch = 0.05..=4.0;
        slider(ui, "Stretch", &mut key.scale_x, stretch, percent, 1.0);
        slider(ui, "Reveal", &mut key.reveal, 0.0..=1.0, percent, 1.0);
    }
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
        assert_eq!(at_playhead(Some(&motion), &item, 4.507, 30.0), Some(1));
        assert_eq!(at_playhead(Some(&motion), &item, 3.75, 30.0), None);

        assert_eq!(insert(&item, &mut motion, 0.75), 1);
        assert_eq!(motion.keys[1].x, 0.3);
        assert_eq!(motion.keys[1].opacity, 0.7);
        assert_eq!(motion.keys[2].t, -0.5);
        assert_eq!(at_playhead(Some(&motion), &item, 3.75, 30.0), Some(1));
    }

    #[test]
    fn a_diamond_at_two_moments_makes_a_move_and_the_switch_takes_it_off_in_place() {
        let mut project = place::tests::project();
        let mut state = Inspector::default();
        for (at, dx) in [(1.0, 0.2), (3.0, 0.2)] {
            let keyed = state.keyed.clone();
            let scene = place::tests::scene(&project, &keyed, at);
            let (kind, item) = scene.find("pip").unwrap();
            let mut next = item.clone();
            toggle(&mut state, &scene, &mut next);
            let scene = Scene {
                keyed: &state.keyed,
                ..scene
            };
            let next = scene.changed(kind, &next, Change::Move(dx, 0.0));
            *project.item_mut("pip").unwrap() = next;
        }
        project.validate().unwrap();
        let x = |project: &Project, at: f64| {
            let none = HashSet::new();
            let scene = place::tests::scene(project, &none, at);
            let (kind, item) = scene.find("pip").unwrap();
            scene.place(kind, item).unwrap().center.x
        };
        assert!((x(&project, 0.0) - 0.9).abs() < 1e-3);
        assert!((x(&project, 2.0) - 1.0).abs() < 1e-3, "halfway there");
        assert!((x(&project, 5.0) - 1.1).abs() < 1e-3);
        let mut item = project.item("pip").unwrap().clone();
        settle(&mut item, 2.0);
        *project.item_mut("pip").unwrap() = item;
        assert!((x(&project, 0.0) - 1.0).abs() < 1e-3 && (x(&project, 5.0) - 1.0).abs() < 1e-3);
    }
}

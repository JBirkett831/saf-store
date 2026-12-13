//! The Saf Store drop: a tall water drop with the title, the search field,
//! one line for news (looking, offline, no match) and the app rows, which
//! scroll and fade out at the drop's edge.

use std::{
    path::{Path, PathBuf},
    time::Instant,
};

pub use crate::scene::{Item, Scene};
pub use crate::store::{REMOVE, SEARCH_HINT, TITLE};
use crate::{
    pk::Step,
    scene::{Area, Oval},
    store::{Act, INSTALL, KEEP, OPEN, RowState, Store, remove_question},
    text::{fit, width, wrap},
};

/// Where the app icons are (the safyre-app-icons package).
pub const ICON_DIR: &str = "/usr/share/saf-store/icons";

/// The window's oval is shrunk by this, leaving room for meniscus's edge.
const FRAME: f32 = 0.94;
const TITLE_SIZE: f32 = 20.0;
const TEXT: f32 = 13.0;
const SMALL: f32 = 11.5;
const ROW_H: f32 = 62.0;
const DESC_LINE: f32 = 15.0;
const BUTTON_W: f32 = 84.0;
const BUTTON_H: f32 = 30.0;
const DARK: f32 = 0.1;
const MID: f32 = 0.42;
const WHITE: f32 = 1.0;

/// What the view keeps that the store doesn't: scrolling and where icons are.
#[derive(Debug, Clone)]
pub struct Look {
    pub icon_dir: PathBuf,
    /// How far the rows are scrolled up, logical px.
    pub scroll: f32,
}

impl Default for Look {
    fn default() -> Look {
        Look {
            icon_dir: PathBuf::from(ICON_DIR),
            scroll: 0.0,
        }
    }
}

fn text(items: &mut Vec<Item>, x: f32, y: f32, s: &str, size: f32, grey: f32, alpha: f32) {
    if !s.is_empty() {
        items.push(Item::Text {
            x,
            y,
            text: s.to_string(),
            size,
            grey,
            alpha,
        });
    }
}

fn centred(items: &mut Vec<Item>, cx: f32, y: f32, s: &str, size: f32, grey: f32, alpha: f32) {
    text(items, cx - width(s, size) / 2.0, y, s, size, grey, alpha);
}

fn rect(x: f32, y: f32, w: f32, h: f32) -> Area {
    Area::Rect { x, y, w, h }
}

/// A pill button with its label, clickable when `act` is given.
fn button(scene: &mut Scene, x: f32, y: f32, label: &str, tone: f32, act: Option<Act>) {
    let alpha = if act.is_some() { 1.0 } else { 0.45 };
    scene.items.push(Item::Pill {
        x,
        y,
        w: BUTTON_W,
        h: BUTTON_H,
        tone,
        glow: 0.0,
        focus: false,
        alpha,
    });
    let ink = if tone > 0.75 { WHITE } else { DARK };
    centred(&mut scene.items, x, y, label, TEXT, ink, alpha);
    if let Some(a) = act {
        scene.targets.push((
            rect(x - BUTTON_W / 2.0, y - BUTTON_H / 2.0, BUTTON_W, BUTTON_H),
            a,
            true,
        ));
    }
}

fn icon_file(dir: &Path, package: &str) -> Option<String> {
    let p = dir.join(format!("{package}.svg"));
    p.is_file().then(|| p.display().to_string())
}

fn secs(now: Instant) -> f32 {
    use std::sync::OnceLock;
    static START: OnceLock<Instant> = OnceLock::new();
    now.saturating_duration_since(*START.get_or_init(Instant::now))
        .as_secs_f32()
}

pub fn build(store: &Store, look: &Look, w: f32, h: f32, now: Instant) -> Scene {
    let mut scene = Scene::default();
    let (cx, cy) = (w / 2.0, h / 2.0);
    let frame = Oval {
        cx,
        cy,
        rx: w / 2.0 * FRAME,
        ry: h / 2.0 * FRAME,
    };
    scene.frame = Some(frame);
    let ry = frame.ry;

    centred(
        &mut scene.items,
        cx,
        cy - 0.82 * ry,
        TITLE,
        TITLE_SIZE,
        DARK,
        1.0,
    );

    // The search field: always takes typing.
    let sy = cy - 0.68 * ry;
    let sw = (2.0 * frame.half_chord(sy - cy) * 0.8).min(320.0);
    scene.items.push(Item::Pill {
        x: cx,
        y: sy,
        w: sw,
        h: 34.0,
        tone: 0.0,
        glow: 0.0,
        focus: true,
        alpha: 1.0,
    });
    let tx = cx - sw / 2.0 + 18.0;
    if store.query.is_empty() {
        text(&mut scene.items, tx, sy, SEARCH_HINT, TEXT, MID, 1.0);
        scene.items.push(Item::Bar {
            x: tx - 3.0,
            y: sy,
            w: 1.5,
            h: 16.0,
            grey: DARK,
            alpha: 1.0,
        });
    } else {
        let shown = fit(&store.query, TEXT, sw - 40.0);
        text(&mut scene.items, tx, sy, &shown, TEXT, DARK, 1.0);
        let end = tx + width(&shown, TEXT) + 2.0;
        scene.items.push(Item::Bar {
            x: end,
            y: sy,
            w: 1.5,
            h: 16.0,
            grey: DARK,
            alpha: 1.0,
        });
    }
    if let Some(m) = store.message() {
        centred(&mut scene.items, cx, cy - 0.56 * ry, &m, SMALL, MID, 1.0);
    }

    // The rows fade out above (under the search) and at the drop's bottom.
    let clip = Oval {
        cx,
        cy: cy + 0.165 * ry,
        rx: frame.rx * 1.3,
        ry: 0.785 * ry,
    };
    scene.clip = Some(clip);
    scene.items.push(Item::Clip(Some(clip)));
    let top = cy - 0.45 * ry;
    let mut y = top + ROW_H / 2.0 - look.scroll;
    for app in store.listed() {
        let p = &app.package;
        // As wide as the fade lets it be, inside the drop.
        let row_w = (2.0 * clip.half_chord(y - clip.cy) * 0.9)
            .min(2.0 * frame.half_chord(y - cy) * 0.94)
            .clamp(260.0, 470.0);
        let x0 = cx - row_w / 2.0;
        let state = store.rows.get(p).cloned().unwrap_or(RowState::Idle);
        let open = store.open.as_deref() == Some(p.as_str());
        let desc = if open && !app.description.is_empty() {
            wrap(&app.description, SMALL, row_w - 70.0)
        } else {
            Vec::new()
        };
        let row_h = ROW_H + desc.len() as f32 * DESC_LINE;
        // The whole row opens it (buttons, pushed later, sit on top).
        scene.targets.push((
            rect(x0, y - ROW_H / 2.0, row_w, row_h),
            Act::Toggle(p.clone()),
            true,
        ));

        let ix = x0 + 22.0;
        match icon_file(&look.icon_dir, p) {
            Some(name) => scene.items.push(Item::Icon {
                x: ix,
                y,
                size: 36.0,
                name,
                grey: DARK,
                alpha: 1.0,
            }),
            None => scene.items.push(Item::Drop {
                x: ix,
                y,
                w: 28.0,
                h: 28.0,
                glow: 0.0,
                alpha: 1.0,
            }),
        }

        let bx = x0 + row_w - BUTTON_W / 2.0 - 6.0;
        let text_w = row_w - 56.0 - BUTTON_W - 18.0;
        let lx = x0 + 50.0;
        let (line, line_grey) = match &state {
            RowState::Failed(m) => (m.clone(), DARK),
            RowState::ConfirmRemove => (remove_question(&app.name), DARK),
            _ => (app.line.clone(), MID),
        };
        text(
            &mut scene.items,
            lx,
            y - 9.0,
            &fit(&app.name, TEXT, text_w),
            TEXT,
            DARK,
            1.0,
        );
        if matches!(state, RowState::ConfirmRemove | RowState::Failed(_)) {
            // Room for the question: two lines if needed.
            for (i, l) in wrap(&line, SMALL, text_w).iter().take(2).enumerate() {
                text(
                    &mut scene.items,
                    lx,
                    y + 9.0 + i as f32 * 13.0,
                    l,
                    SMALL,
                    line_grey,
                    1.0,
                );
            }
        } else {
            text(
                &mut scene.items,
                lx,
                y + 9.0,
                &fit(&line, SMALL, text_w),
                SMALL,
                line_grey,
                1.0,
            );
        }
        for (i, l) in desc.iter().enumerate() {
            text(
                &mut scene.items,
                lx,
                y + 9.0 + (i + 1) as f32 * DESC_LINE,
                l,
                SMALL,
                DARK,
                1.0,
            );
        }

        match state {
            RowState::Working { step, .. } => {
                let fill = match step {
                    Step::Percent(n) => n as f32 / 100.0,
                    // Waiting: a little water rocking.
                    Step::Waiting => 0.06 + 0.04 * (secs(now) * 3.0).sin(),
                };
                scene.items.push(Item::Tube {
                    x: bx,
                    y,
                    w: BUTTON_W,
                    h: 14.0,
                    fill,
                    alpha: 1.0,
                });
                scene.animating |= step == Step::Waiting;
            }
            RowState::ConfirmRemove => {
                button(
                    &mut scene,
                    bx,
                    y - 17.0,
                    KEEP,
                    0.0,
                    Some(Act::Keep(p.clone())),
                );
                button(
                    &mut scene,
                    bx,
                    y + 17.0,
                    REMOVE,
                    1.0,
                    Some(Act::Remove(p.clone())),
                );
            }
            _ => {
                let removable = store.can_remove(p);
                let by = if removable { y - 7.0 } else { y };
                match store.button(p) {
                    Some(INSTALL) => {
                        let act = store.online.then(|| Act::Install(p.clone()));
                        button(&mut scene, bx, by, INSTALL, 1.0, act);
                    }
                    Some(OPEN) => button(&mut scene, bx, by, OPEN, 0.5, Some(Act::Open(p.clone()))),
                    _ => {}
                }
                if removable {
                    let ry2 = by + BUTTON_H / 2.0 + 9.0;
                    centred(&mut scene.items, bx, ry2, REMOVE, SMALL, MID, 1.0);
                    let rw = width(REMOVE, SMALL) + 12.0;
                    scene.targets.push((
                        rect(bx - rw / 2.0, ry2 - 8.0, rw, 16.0),
                        Act::AskRemove(p.clone()),
                        true,
                    ));
                }
            }
        }
        y += row_h;
    }
    scene.items.push(Item::Clip(None));
    // How far the rows can scroll: the last one up to the middle of the clip.
    scene.scroll_max = (y + look.scroll - ROW_H / 2.0 - (clip.cy + 0.5 * clip.ry)).max(0.0);
    scene
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        catalog::{ORIGIN, PkgId, merge},
        pk::Step,
        scene::{Area, hit},
        store::{Act, INSTALL, NO_MATCH, OFFLINE, OPEN, Store},
    };
    use std::time::Instant;

    const W: f32 = 560.0;
    const H: f32 = 700.0;

    fn store(online: bool) -> Store {
        let f = |name: &str, summary: &str, installed: bool| {
            let data = if installed {
                format!("installed:{ORIGIN}")
            } else {
                ORIGIN.into()
            };
            (
                PkgId::parse(&format!("{name};1-1;noarch;{data}")).unwrap(),
                summary.to_string(),
                installed,
            )
        };
        let mut s = Store::new_with(|_| true);
        s.on_list(Ok((
            merge(vec![
                f("saf3d", "Saf3D: design 3D scenes", true),
                f(
                    "safyre-voice",
                    "Safyre Voice: change your voice live",
                    false,
                ),
                f("safnet", "SafNet: private web browser", true),
            ]),
            online,
        )));
        s
    }

    fn look(dir: &std::path::Path) -> Look {
        Look {
            icon_dir: dir.to_path_buf(),
            ..Look::default()
        }
    }

    fn texts(scene: &Scene) -> Vec<String> {
        scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Text { text, .. } => Some(text.clone()),
                _ => None,
            })
            .collect()
    }

    /// The middle of the area that does `act`.
    fn spot(scene: &Scene, act: &Act) -> (f32, f32) {
        let (area, _, _) = scene
            .targets
            .iter()
            .rev()
            .find(|(_, a, _)| a == act)
            .unwrap();
        match *area {
            Area::Rect { x, y, w, h } => (x + w / 2.0, y + h / 2.0),
            Area::Band { oval, .. } => (oval.cx, oval.cy),
        }
    }

    #[test]
    fn every_listed_app_has_a_row_and_button() {
        let d = tempfile::tempdir().unwrap();
        let s = store(true);
        let scene = build(&s, &look(d.path()), W, H, Instant::now());
        let t = texts(&scene);
        for name in [
            "Saf3D",
            "Safyre Voice",
            "SafNet",
            "design 3D scenes",
            TITLE,
            SEARCH_HINT,
        ] {
            assert!(t.iter().any(|x| x == name), "{name} in {t:?}");
        }
        assert_eq!(t.iter().filter(|x| *x == OPEN).count(), 2);
        assert_eq!(t.iter().filter(|x| *x == INSTALL).count(), 1);
        assert_eq!(
            t.iter().filter(|x| *x == REMOVE).count(),
            2,
            "under each Open"
        );
    }

    #[test]
    fn clicking_button_area_gives_install_act() {
        let d = tempfile::tempdir().unwrap();
        let s = store(true);
        let scene = build(&s, &look(d.path()), W, H, Instant::now());
        let act = Act::Install("safyre-voice".into());
        let (x, y) = spot(&scene, &act);
        assert_eq!(hit(&scene, x, y), Some(act));
        let open = Act::Open("saf3d".into());
        let (x, y) = spot(&scene, &open);
        assert_eq!(hit(&scene, x, y), Some(open));
    }

    #[test]
    fn clicking_row_toggles() {
        let d = tempfile::tempdir().unwrap();
        let mut s = store(true);
        let scene = build(&s, &look(d.path()), W, H, Instant::now());
        let toggle = Act::Toggle("saf3d".into());
        let (x, y) = spot(&scene, &toggle);
        assert_eq!(hit(&scene, x, y), Some(toggle.clone()));
        s.act(toggle);
        s.apps[0].description = "Build scenes with sky and water.".into();
        let scene = build(&s, &look(d.path()), W, H, Instant::now());
        assert!(texts(&scene).iter().any(|t| t.contains("Build scenes")));
    }

    #[test]
    fn no_match_line_drawn() {
        let d = tempfile::tempdir().unwrap();
        let mut s = store(true);
        s.act(Act::Type("zzz".into()));
        let t = texts(&build(&s, &look(d.path()), W, H, Instant::now()));
        assert!(t.iter().any(|x| x == NO_MATCH));
        assert!(t.iter().any(|x| x == "zzz"), "the query shows in the field");
        assert!(!t.iter().any(|x| x == SEARCH_HINT));
    }

    #[test]
    fn offline_line_drawn_and_install_dimmed() {
        let d = tempfile::tempdir().unwrap();
        let s = store(false);
        let scene = build(&s, &look(d.path()), W, H, Instant::now());
        assert!(texts(&scene).iter().any(|x| x == OFFLINE));
        let dim = scene.items.iter().any(
            |i| matches!(i, Item::Text { text, alpha, .. } if text == INSTALL && *alpha < 0.6),
        );
        assert!(dim, "Install is dimmed");
    }

    #[test]
    fn missing_icon_uses_drop() {
        let d = tempfile::tempdir().unwrap();
        std::fs::write(d.path().join("saf3d.svg"), "<svg/>").unwrap();
        let s = store(true);
        let scene = build(&s, &look(d.path()), W, H, Instant::now());
        let icons: Vec<_> = scene
            .items
            .iter()
            .filter_map(|i| match i {
                Item::Icon { name, .. } => Some(name.clone()),
                _ => None,
            })
            .collect();
        assert_eq!(icons, [d.path().join("saf3d.svg").display().to_string()]);
        // The other two rows get small drops (plus the window's drop).
        let drops = scene
            .items
            .iter()
            .filter(|i| matches!(i, Item::Drop { w, .. } if *w < 60.0))
            .count();
        assert_eq!(drops, 2);
    }

    #[test]
    fn working_row_shows_a_filling_tube() {
        let d = tempfile::tempdir().unwrap();
        let mut s = store(true);
        s.act(Act::Install("safyre-voice".into()));
        s.on_step("safyre-voice", Step::Percent(40));
        let scene = build(&s, &look(d.path()), W, H, Instant::now());
        assert!(
            scene
                .items
                .iter()
                .any(|i| matches!(i, Item::Tube { fill, .. } if (*fill - 0.4).abs() < 1e-3))
        );
        assert!(!texts(&scene).iter().any(|x| x == INSTALL));
    }

    #[test]
    fn confirm_remove_asks_on_the_row() {
        let d = tempfile::tempdir().unwrap();
        let mut s = store(true);
        s.act(Act::AskRemove("saf3d".into()));
        let scene = build(&s, &look(d.path()), W, H, Instant::now());
        let t = texts(&scene);
        assert!(t.iter().any(|x| x == "Remove Saf3D? Your files stay."));
        let yes = Act::Remove("saf3d".into());
        let (x, y) = spot(&scene, &yes);
        assert_eq!(hit(&scene, x, y), Some(yes));
        let keep = Act::Keep("saf3d".into());
        let (x, y) = spot(&scene, &keep);
        assert_eq!(hit(&scene, x, y), Some(keep));
    }
}

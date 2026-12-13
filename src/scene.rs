//! What to draw this frame, and what each spot does when clicked.
//! Logical pixels, origin top left. (Item, Area, Oval and Scene from
//! safyre-settings 06614af src/scene.rs.)

use crate::store::Act;

/// An oval, in logical px.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Oval {
    pub cx: f32,
    pub cy: f32,
    pub rx: f32,
    pub ry: f32,
}

impl Oval {
    /// Half the oval's width at `dy` from its centre (0 outside it).
    pub fn half_chord(&self, dy: f32) -> f32 {
        let t = dy / self.ry;
        if t.abs() >= 1.0 {
            0.0
        } else {
            self.rx * (1.0 - t * t).sqrt()
        }
    }

    pub fn contains(&self, x: f32, y: f32) -> bool {
        ((x - self.cx) / self.rx).powi(2) + ((y - self.cy) / self.ry).powi(2) <= 1.0
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum Item {
    /// Items after this fade out at this oval's edge (None: not).
    Clip(Option<Oval>),
    Ring {
        cx: f32,
        cy: f32,
        rx: f32,
        ry: f32,
        strength: f32,
        alpha: f32,
    },
    /// A white water drop: centre and size.
    Drop {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        glow: f32,
        alpha: f32,
    },
    /// Dark glass: centre and radius.
    Bead { x: f32, y: f32, r: f32, alpha: f32 },
    /// An icon `size` px square: a file when `name` starts with `/`, else a
    /// system icon name (symbolic ones drawn in `grey`).
    Icon {
        x: f32,
        y: f32,
        size: f32,
        name: String,
        grey: f32,
        alpha: f32,
    },
    /// Text from `x` (left), its middle at `y`.
    Text {
        x: f32,
        y: f32,
        text: String,
        size: f32,
        grey: f32,
        alpha: f32,
    },
    /// A pill: `tone` 0 white, 0.5 water (chosen), 1 dark (a button).
    Pill {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        tone: f32,
        glow: f32,
        focus: bool,
        alpha: f32,
    },
    /// A glass bead holding water to `fill` (a switch).
    Switch {
        x: f32,
        y: f32,
        r: f32,
        fill: f32,
        alpha: f32,
    },
    /// A glass tube holding water to `fill` from the left (a slider).
    Tube {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        fill: f32,
        alpha: f32,
    },
    Swatch {
        x: f32,
        y: f32,
        r: f32,
        rgb: [f32; 3],
        chosen: bool,
        alpha: f32,
    },
    /// A solid bar (the caret): centre and size.
    Bar {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
        grey: f32,
        alpha: f32,
    },
}

/// A clickable area.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Area {
    Rect {
        x: f32,
        y: f32,
        w: f32,
        h: f32,
    },
    /// The band within `width` of an oval's outline.
    Band {
        oval: Oval,
        width: f32,
    },
}

impl Area {
    pub fn contains(&self, px: f32, py: f32) -> bool {
        match *self {
            Area::Rect { x, y, w, h } => px >= x && px <= x + w && py >= y && py <= y + h,
            Area::Band { oval: o, width } => {
                let (dx, dy) = (px - o.cx, py - o.cy);
                let r = ((dx / o.rx).powi(2) + (dy / o.ry).powi(2)).sqrt();
                if r < 1e-6 {
                    return false;
                }
                let dist = (dx * dx + dy * dy).sqrt();
                (dist * (1.0 - 1.0 / r)).abs() <= width
            }
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Scene {
    pub items: Vec<Item>,
    /// Topmost last; `true`: only where it's inside `clip`.
    pub targets: Vec<(Area, Act, bool)>,
    /// Something moves: keep drawing frames.
    pub animating: bool,
    /// The page's scrolling column fades out past this.
    pub clip: Option<Oval>,
    /// The window's oval.
    pub frame: Option<Oval>,
    /// How far the rows can scroll.
    pub scroll_max: f32,
}

/// What's under (x, y): nothing outside the window's oval or on empty space.
pub fn hit(scene: &Scene, x: f32, y: f32) -> Option<Act> {
    if scene.frame.is_some_and(|f| !f.contains(x, y)) {
        return None;
    }
    for (area, target, clipped) in scene.targets.iter().rev() {
        if *clipped && scene.clip.is_some_and(|c| !c.contains(x, y)) {
            continue;
        }
        if area.contains(x, y) {
            return Some(target.clone());
        }
    }
    None
}

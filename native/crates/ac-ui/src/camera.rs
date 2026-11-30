//! Pan and zoom of the canvas. The same rules as `web/canvas.ts`:
//! screen = world * zoom + (x, y). Zoom 0.15 to 2; Fit All zooms to 1.2 at most.

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pt {
    pub x: f32,
    pub y: f32,
}

/// A box in world pixels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Box2 {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl Box2 {
    pub fn contains(&self, p: Pt) -> bool {
        p.x >= self.x && p.y >= self.y && p.x < self.x + self.w && p.y < self.y + self.h
    }
    pub fn intersects(&self, o: &Box2) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
}

pub const ZOOM_MIN: f32 = 0.15;
pub const ZOOM_MAX: f32 = 2.0;
/// Fit All does not zoom in past this value.
pub const FIT_MAX: f32 = 1.2;
const FIT_PAD: f32 = 50.;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Camera {
    pub x: f32,
    pub y: f32,
    pub zoom: f32,
}

impl Default for Camera {
    /// The start view of the web canvas.
    fn default() -> Self {
        Camera {
            x: 0.,
            y: 0.,
            zoom: 0.6,
        }
    }
}

impl Camera {
    pub fn world_to_screen(&self, p: Pt) -> Pt {
        Pt {
            x: p.x * self.zoom + self.x,
            y: p.y * self.zoom + self.y,
        }
    }

    pub fn screen_to_world(&self, p: Pt) -> Pt {
        Pt {
            x: (p.x - self.x) / self.zoom,
            y: (p.y - self.y) / self.zoom,
        }
    }

    /// Zoom by `factor` and keep the world point under `screen` in place.
    pub fn zoom_at(&mut self, screen: Pt, factor: f32) {
        let nz = (self.zoom * factor).clamp(ZOOM_MIN, ZOOM_MAX);
        let w = self.screen_to_world(screen);
        self.x = screen.x - w.x * nz;
        self.y = screen.y - w.y * nz;
        self.zoom = nz;
    }

    /// The visible part of the world for a viewport of `vw` x `vh` screen pixels.
    pub fn visible(&self, vw: f32, vh: f32) -> Box2 {
        let a = self.screen_to_world(Pt { x: 0., y: 0. });
        Box2 {
            x: a.x,
            y: a.y,
            w: vw / self.zoom,
            h: vh / self.zoom,
        }
    }

    /// The view that shows all boxes (Fit All).
    pub fn fit(boxes: &[Box2], vw: f32, vh: f32) -> Camera {
        let (mut x1, mut y1, mut x2, mut y2) = (f32::MAX, f32::MAX, f32::MIN, f32::MIN);
        for b in boxes {
            x1 = x1.min(b.x);
            y1 = y1.min(b.y);
            x2 = x2.max(b.x + b.w);
            y2 = y2.max(b.y + b.h);
        }
        if boxes.is_empty() {
            (x1, y1, x2, y2) = (0., 0., 800., 600.);
        }
        let z = ((vw - FIT_PAD * 2.) / (x2 - x1))
            .min((vh - FIT_PAD * 2.) / (y2 - y1))
            .clamp(ZOOM_MIN, FIT_MAX);
        Camera {
            zoom: z,
            x: (vw - (x2 - x1) * z) / 2. - x1 * z,
            y: (vh - (y2 - y1) * z) / 2. - y1 * z,
        }
    }
}

/// The id of the top-most box at a world point. Later boxes are on top.
pub fn hit_test(boxes: &[(String, Box2)], world: Pt) -> Option<String> {
    boxes
        .iter()
        .rev()
        .find(|(_, b)| b.contains(world))
        .map(|(id, _)| id.clone())
}

#[derive(Debug, Clone, PartialEq)]
pub struct OrthoCamera {
    /// Pan offset in screen pixels.
    pub pan_x: f64,
    pub pan_y: f64,
    pub zoom: f64,
    pub zoom_min: f64,
    pub zoom_max: f64,
    pub canvas_width: f64,
    pub canvas_height: f64,
    pub viewport_width: f64,
    pub viewport_height: f64,
    pub snap_to_grid: bool,
    pub grid_size: f64,
}

impl Default for OrthoCamera {
    fn default() -> Self {
        Self {
            pan_x: 0.0,
            pan_y: 0.0,
            zoom: 1.0,
            zoom_min: 0.25,
            zoom_max: 16.0,
            canvas_width: 550.0,
            canvas_height: 400.0,
            viewport_width: 800.0,
            viewport_height: 600.0,
            snap_to_grid: false,
            grid_size: 10.0,
        }
    }
}

impl OrthoCamera {
    pub fn screen_to_canvas(&self, sx: f64, sy: f64) -> (f64, f64) {
        (
            (sx - self.viewport_width / 2.0) / self.zoom + self.canvas_width / 2.0 - self.pan_x / self.zoom,
            (sy - self.viewport_height / 2.0) / self.zoom + self.canvas_height / 2.0 - self.pan_y / self.zoom,
        )
    }

    pub fn canvas_to_screen(&self, cx: f64, cy: f64) -> (f64, f64) {
        (
            (cx - self.canvas_width / 2.0 + self.pan_x / self.zoom) * self.zoom + self.viewport_width / 2.0,
            (cy - self.canvas_height / 2.0 + self.pan_y / self.zoom) * self.zoom + self.viewport_height / 2.0,
        )
    }

    pub fn do_zoom(&mut self, delta: f64, mouse_x: f64, mouse_y: f64) {
        let old = self.zoom;
        self.zoom = (self.zoom * 1.1f64.powf(delta)).clamp(self.zoom_min, self.zoom_max);
        let (cx, cy) = (mouse_x - self.viewport_width / 2.0, mouse_y - self.viewport_height / 2.0);
        let ratio = self.zoom / old;
        self.pan_x = cx - (cx - self.pan_x) * ratio;
        self.pan_y = cy - (cy - self.pan_y) * ratio;
    }

    pub fn do_pan(&mut self, dx: f64, dy: f64) {
        self.pan_x += dx;
        self.pan_y += dy;
    }

    pub fn fit_canvas(&mut self) {
        let zx = self.viewport_width / self.canvas_width;
        let zy = self.viewport_height / self.canvas_height;
        self.zoom = zx.min(zy) * 0.9;
        self.pan_x = 0.0;
        self.pan_y = 0.0;
    }

    pub fn snap(&self, x: f64, y: f64) -> (f64, f64) {
        if !self.snap_to_grid {
            return (x, y);
        }
        let g = self.grid_size;
        ((x / g).round_ties_even() * g, (y / g).round_ties_even() * g)
    }
}

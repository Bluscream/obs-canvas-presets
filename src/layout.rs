//! Keeping a scene's layout when the canvas size changes (opt-in per
//! preset): every item keeps its relative position, and its size follows
//! the canvas without distorting the source.
//!
//! - Position scales per axis, so an item at the right edge stays there.
//! - An item with a bounding box gets the box scaled per axis, so a
//!   full-canvas box still fills the new canvas (the source is fitted into
//!   it by its bounds type, never stretched by us).
//! - An item without bounds scales uniformly by the smaller axis factor, so
//!   it keeps its aspect ratio and still fits.

use crate::video::Resolution;

/// The parts of a scene item's transform a canvas change touches.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Placement {
    pub pos: [f32; 2],
    pub scale: [f32; 2],
    /// `None` when the item has no bounding box.
    pub bounds: Option<[f32; 2]>,
}

/// The placement for the same layout on a canvas of size `to`, given the
/// canvas it was laid out on.
pub fn rescale(placement: Placement, from: Resolution, to: Resolution) -> Placement {
    let factor = |to: u32, from: u32| to_f32(to) / to_f32(from);
    let (sx, sy) = (factor(to.width, from.width), factor(to.height, from.height));
    let uniform = sx.min(sy);
    Placement {
        pos: [placement.pos[0] * sx, placement.pos[1] * sy],
        scale: match placement.bounds {
            Some(_) => placement.scale,
            None => [placement.scale[0] * uniform, placement.scale[1] * uniform],
        },
        bounds: placement.bounds.map(|[w, h]| [w * sx, h * sy]),
    }
}

fn to_f32(pixels: u32) -> f32 {
    // Canvas sides are at most 16384 (`Resolution::new`), exactly representable.
    #[allow(clippy::cast_precision_loss)]
    let value = pixels as f32;
    value
}

#[cfg(test)]
mod tests {
    use super::*;

    fn near(a: [f32; 2], b: [f32; 2]) -> bool {
        (a[0] - b[0]).abs() < 1e-4 && (a[1] - b[1]).abs() < 1e-4
    }

    fn res(w: u32, h: u32) -> Resolution {
        Resolution::new(w, h).unwrap()
    }

    #[test]
    fn same_aspect_scales_everything_evenly() {
        let p = Placement {
            pos: [960.0, 540.0],
            scale: [1.0, 1.0],
            bounds: None,
        };
        let q = rescale(p, res(1920, 1080), res(1280, 720));
        assert!(near(q.pos, [640.0, 360.0]), "{:?}", q.pos);
        assert!((q.scale[0] - 2.0 / 3.0).abs() < 1e-6);
        assert!((q.scale[0] - q.scale[1]).abs() < 1e-6);
    }

    #[test]
    fn full_canvas_bounds_still_fill_a_portrait_canvas() {
        let p = Placement {
            pos: [0.0, 0.0],
            scale: [1.0, 1.0],
            bounds: Some([1920.0, 1080.0]),
        };
        let q = rescale(p, res(1920, 1080), res(1080, 1920));
        assert!(near(q.bounds.unwrap(), [1080.0, 1920.0]));
        assert!(
            near(q.scale, [1.0, 1.0]),
            "the bounds type does the fitting"
        );
    }

    #[test]
    fn unbounded_items_keep_their_aspect_ratio() {
        let p = Placement {
            pos: [1920.0, 0.0],
            scale: [0.5, 0.5],
            bounds: None,
        };
        let q = rescale(p, res(1920, 1080), res(1080, 1920));
        assert!(
            near(q.pos, [1080.0, 0.0]),
            "still on the right edge: {:?}",
            q.pos
        );
        assert!((q.scale[0] - q.scale[1]).abs() < 1e-6);
        assert!((q.scale[0] - 0.5 * 1080.0 / 1920.0).abs() < 1e-6);
    }

    #[test]
    fn round_trip_restores_the_layout() {
        let p = Placement {
            pos: [100.0, 200.0],
            scale: [0.8, 0.8],
            bounds: Some([400.0, 300.0]),
        };
        let back = rescale(
            rescale(p, res(1920, 1080), res(2560, 1440)),
            res(2560, 1440),
            res(1920, 1080),
        );
        assert!((back.pos[0] - p.pos[0]).abs() < 1e-3 && (back.pos[1] - p.pos[1]).abs() < 1e-3);
        let (b, o) = (back.bounds.unwrap(), p.bounds.unwrap());
        assert!((b[0] - o[0]).abs() < 1e-3 && (b[1] - o[1]).abs() < 1e-3);
    }
}

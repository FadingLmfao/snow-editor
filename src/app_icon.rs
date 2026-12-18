//! Procedural application icon: a frost snowflake on a deep ink rounded tile.
//!
//! Generated at runtime instead of shipping a binary asset, so it stays sharp
//! at taskbar sizes and keeps the repository free of opaque image blobs.

use eframe::egui::IconData;

const SIZE: u32 = 64;
const SUPERSAMPLE: u32 = 4;

/// Rasterize the SnowEditor icon as straight-alpha RGBA pixels.
pub fn app_icon() -> IconData {
    let mut rgba = vec![0u8; (SIZE * SIZE * 4) as usize];
    let total = (SUPERSAMPLE * SUPERSAMPLE) as f32;
    for y in 0..SIZE {
        for x in 0..SIZE {
            // Accumulate premultiplied samples so the rounded corners
            // antialias cleanly against transparent pixels.
            let mut accum = [0.0_f32; 4];
            for sy in 0..SUPERSAMPLE {
                for sx in 0..SUPERSAMPLE {
                    let px = x as f32 + (sx as f32 + 0.5) / SUPERSAMPLE as f32;
                    let py = y as f32 + (sy as f32 + 0.5) / SUPERSAMPLE as f32;
                    let (r, g, b, a) = sample(px, py);
                    accum[0] += r * a;
                    accum[1] += g * a;
                    accum[2] += b * a;
                    accum[3] += a;
                }
            }
            let alpha = accum[3] / total;
            let index = ((y * SIZE + x) * 4) as usize;
            if alpha > 0.0 {
                rgba[index] = ((accum[0] / accum[3]) * 255.0).round().clamp(0.0, 255.0) as u8;
                rgba[index + 1] = ((accum[1] / accum[3]) * 255.0).round().clamp(0.0, 255.0) as u8;
                rgba[index + 2] = ((accum[2] / accum[3]) * 255.0).round().clamp(0.0, 255.0) as u8;
                rgba[index + 3] = (alpha * 255.0).round().clamp(0.0, 255.0) as u8;
            }
        }
    }
    IconData {
        rgba,
        width: SIZE,
        height: SIZE,
    }
}

/// Returns non-premultiplied RGB and coverage alpha for one sample.
fn sample(x: f32, y: f32) -> (f32, f32, f32, f32) {
    if !inside_rounded_rect(x, y) {
        return (0.0, 0.0, 0.0, 0.0);
    }

    // Warm graphite tile with a subtle vertical lift; matches Nocturne's
    // canvas/chrome relationship.
    let t = (y / SIZE as f32).clamp(0.0, 1.0);
    let mut color = lerp_rgb((0x1A, 0x18, 0x1D), (0x0B, 0x0A, 0x0C), t);

    // A faint orbit ring adds depth without turning into glow.
    let center = (32.0_f32, 32.0_f32);
    let radius = ((x - center.0).powi(2) + (y - center.1).powi(2)).sqrt();
    let ring = 1.0 - ((radius - 26.2).abs() / 0.7).clamp(0.0, 1.0);
    if ring > 0.0 {
        color = mix(color, (0xFF, 0x9E, 0x6B), ring * 0.28);
    }

    // Snowflake strokes: three diameters, each with two pairs of branches.
    let frost = (0xFF, 0xD9, 0xC2);
    let mut coverage = 0.0_f32;
    let mut arm = 0;
    while arm < 3 {
        let angle = arm as f32 * std::f32::consts::FRAC_PI_3;
        for direction in [0.0_f32, std::f32::consts::PI] {
            let theta = angle + direction;
            let (sin, cos) = theta.sin_cos();
            let outer = (center.0 + cos * 19.5, center.1 + sin * 19.5);
            coverage = coverage.max(stroke_coverage(x, y, center, outer, 1.15));
            let joint = (center.0 + cos * 11.4, center.1 + sin * 11.4);
            for branch in [-1.0_f32, 1.0] {
                let branch_angle = theta + branch * 0.92;
                let (branch_sin, branch_cos) = branch_angle.sin_cos();
                let tip = (joint.0 + branch_cos * 6.2, joint.1 + branch_sin * 6.2);
                coverage = coverage.max(stroke_coverage(x, y, joint, tip, 1.0));
            }
        }
        arm += 1;
    }
    // Center jewel.
    let center_distance = ((x - center.0).powi(2) + (y - center.1).powi(2)).sqrt();
    coverage = coverage.max((1.0 - (center_distance - 2.0).max(0.0)).clamp(0.0, 1.0));
    if coverage > 0.0 {
        color = mix(color, frost, coverage);
    }
    (color.0, color.1, color.2, 1.0)
}

fn inside_rounded_rect(x: f32, y: f32) -> bool {
    let half = 30.0_f32;
    let radius = 13.0_f32;
    let qx = ((x - 32.0).abs() - (half - radius)).max(0.0);
    let qy = ((y - 32.0).abs() - (half - radius)).max(0.0);
    qx * qx + qy * qy <= radius * radius
}

fn stroke_coverage(px: f32, py: f32, a: (f32, f32), b: (f32, f32), half_width: f32) -> f32 {
    let abx = b.0 - a.0;
    let aby = b.1 - a.1;
    let length_squared = abx * abx + aby * aby;
    let t = if length_squared <= f32::EPSILON {
        0.0
    } else {
        (((px - a.0) * abx + (py - a.1) * aby) / length_squared).clamp(0.0, 1.0)
    };
    let closest_x = a.0 + abx * t;
    let closest_y = a.1 + aby * t;
    let distance = ((px - closest_x).powi(2) + (py - closest_y).powi(2)).sqrt();
    (half_width + 0.35 - distance).clamp(0.0, 1.0)
}

fn lerp_rgb(a: (u8, u8, u8), b: (u8, u8, u8), t: f32) -> (f32, f32, f32) {
    (
        (a.0 as f32 + (b.0 as f32 - a.0 as f32) * t) / 255.0,
        (a.1 as f32 + (b.1 as f32 - a.1 as f32) * t) / 255.0,
        (a.2 as f32 + (b.2 as f32 - a.2 as f32) * t) / 255.0,
    )
}

fn mix(base: (f32, f32, f32), accent: (u8, u8, u8), amount: f32) -> (f32, f32, f32) {
    let amount = amount.clamp(0.0, 1.0);
    let accent = (
        accent.0 as f32 / 255.0,
        accent.1 as f32 / 255.0,
        accent.2 as f32 / 255.0,
    );
    (
        base.0 + (accent.0 - base.0) * amount,
        base.1 + (accent.1 - base.1) * amount,
        base.2 + (accent.2 - base.2) * amount,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icon_has_expected_dimensions_and_corners_are_transparent() {
        let icon = app_icon();
        assert_eq!(icon.width, 64);
        assert_eq!(icon.height, 64);
        assert_eq!(icon.rgba.len(), 64 * 64 * 4);
        // Corner pixel is outside the rounded tile.
        assert_eq!(icon.rgba[3], 0);
        // Center pixel is opaque and frost-colored.
        let center = ((32 * 64 + 32) * 4) as usize;
        assert_eq!(icon.rgba[center + 3], 255);
        assert!(
            icon.rgba[center + 2] > 150,
            "expected a bright frost center"
        );
    }

    #[test]
    fn rounded_rect_predicate_matches_tile_geometry() {
        assert!(inside_rounded_rect(32.0, 32.0));
        assert!(inside_rounded_rect(8.0, 32.0));
        assert!(!inside_rounded_rect(0.5, 0.5));
        assert!(!inside_rounded_rect(63.0, 63.0));
    }
}

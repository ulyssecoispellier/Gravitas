//! Atmosphere lookup tables, computed once on the CPU at startup

/// Table size: columns = Sun angle (cos, -1..1), rows = height (ground..top)
pub const LUT_SIZE: usize = 256;
/// Air between a point and space towards the Sun, for every (height, Sun angle) cell.
/// Units: planet radii (planet radius = 1). `top` = outer radius ÷ planet radius (the atmosphere's w).
pub fn optical_depth_table(top: f32) -> Vec<f32> {
    let h = (top - 1.0) * 0.2; // scale height, same as the shader
    let mut table = Vec::with_capacity(LUT_SIZE * LUT_SIZE);

    for row in 0..LUT_SIZE {
        for col in 0..LUT_SIZE {
            let r = 1.0 + (row as f32 + 0.5) / LUT_SIZE as f32 * (top - 1.0);
            let mu = (col as f32 + 0.5) / LUT_SIZE as f32 * 2.0 - 1.0;
            table.push(march(r, mu, top, h));
        }
    }
    table
}

/// Air (in planet radii) from radius `r` to space, with the Sun at angle `mu` (cos from straight up).
/// 128 small steps: the exact value the shader used to approximate with 8.
fn march(r: f32, mut mu: f32, top: f32, h: f32) -> f32 {
    // 1. The ray would dive into the ground: march along the horizon instead (smooth at the shadow line)
    if mu < 0.0 && r * (1.0 - mu * mu).sqrt() < 1.0 {
        mu = -(1.0 - 1.0 / (r * r)).sqrt();
    }

    // 2. Distance along the ray until it leaves the top of the atmosphere
    let t_out = -r * mu + (r * r * mu * mu - r * r + top * top).sqrt();

    // 3. Add up the air density along the way, in 128 equal steps
    let steps = 128;
    let dt = t_out / steps as f32;
    let mut sum = 0.0;
    for k in 0..steps {
        let t = (k as f32 + 0.5) * dt;
        let rr = (r * r + 2.0 * r * mu * t + t * t).sqrt();
        sum += (-(rr - 1.0) / h).exp() * dt;
    }
    sum
}

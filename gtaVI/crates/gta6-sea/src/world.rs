//! The ground held in memory only, for statistics; nothing here writes it out.
use anyhow::{Context, Result, anyhow};
use sixng_core::export::Workspace;
use sixng_core::water::{self, HEIGHT_WEIGHTS, Layer};

pub const FINE_PX: usize = 128;
pub const COARSE: f32 = 8.0;

pub struct World {
    /// Min x, min y, max x, max y of the grid, metres.
    pub bounds: [f32; 4],
    /// Ground at 4 m, row 0 north.
    pub z: Vec<f32>,
    pub w: usize,
    pub h: usize,
    /// Grid cells (512 m) whose ground comes from a full-resolution tile.
    pub tiled: Vec<bool>,
    /// 8 m masks, half the size of `z`.
    pub sea: Vec<bool>,
    pub land: Vec<bool>,
    /// Distance to land in metres, 8 m grid.
    pub shore: Vec<f32>,
}

pub const FINE: f32 = 512.0 / FINE_PX as f32;

impl World {
    pub fn load(ws: &Workspace) -> Result<World> {
        let common = ws.resolve("common")?;
        let docs = water::xml_docs(&common.path, &ws.load_index(&common)?.entries);
        let grids = water::grids(&docs);
        let (src, grid) = grids
            .iter()
            .find(|(_, g)| g.client.eq_ignore_ascii_case("WaterSystemHeightMap"))
            .ok_or_else(|| anyhow!("no height grid"))?;
        let lv = ws.resolve("levels")?;
        let dicts = water::find_dicts(&lv.path, &ws.load_index(&lv)?.entries, &[&grid.suffix, &grid.fallback]);
        let mut layer = Layer::build("height", src, grid, &lv.path, &dicts, FINE_PX, false).context("height layer")?;
        Layer::place(&mut [&mut layer], HEIGHT_WEIGHTS);
        let (im, from) = layer.mosaic();
        let z: Vec<f32> = im.px.iter().step_by(im.ch).map(|&v| water::height_m(v)).collect();
        let (w, h) = (im.w, im.h);
        let (cw, ch) = (w / 2, h / 2);
        let mean = |x: usize, y: usize| {
            let o = 2 * y * w + 2 * x;
            (z[o] + z[o + 1] + z[o + w] + z[o + w + 1]) / 4.0
        };
        let below: Vec<bool> = (0..cw * ch).map(|i| mean(i % cw, i / cw) < -0.25).collect();
        let high: Vec<bool> = (0..cw * ch).map(|i| mean(i % cw, i / cw) > 0.25).collect();
        // The largest connected body of water below sea level is the sea.
        let sea = components(&below, cw, ch).into_iter().max_by_key(Vec::len).unwrap_or_default();
        let mut sea_mask = vec![false; cw * ch];
        sea.iter().for_each(|&i| sea_mask[i as usize] = true);
        let mut land = vec![false; cw * ch];
        for c in components(&high, cw, ch).into_iter().filter(|c| c.len() as f32 * COARSE * COARSE >= 5000.0) {
            c.iter().for_each(|&i| land[i as usize] = true);
        }
        let shore = distance(&land, cw, ch);
        Ok(World {
            bounds: grid.world_box(),
            z,
            w,
            h,
            tiled: from.iter().map(|&s| s == 2).collect(),
            sea: sea_mask,
            land,
            shore,
        })
    }

    pub fn coarse(&self) -> (usize, usize) {
        (self.w / 2, self.h / 2)
    }

    pub fn fine_at(&self, x: f32, y: f32) -> Option<usize> {
        let (c, r) = ((x - self.bounds[0]) / FINE, (self.bounds[3] - y) / FINE);
        (c >= 0.0 && r >= 0.0 && (c as usize) < self.w && (r as usize) < self.h)
            .then(|| r as usize * self.w + c as usize)
    }

    pub fn fine_pos(&self, i: usize) -> [f32; 2] {
        [
            self.bounds[0] + (i % self.w) as f32 * FINE + FINE / 2.0,
            self.bounds[3] - (i / self.w) as f32 * FINE - FINE / 2.0,
        ]
    }

    pub fn is_tiled(&self, i: usize) -> bool {
        let (c, r) = (i % self.w / FINE_PX, i / self.w / FINE_PX);
        self.tiled[r * (self.w / FINE_PX) + c]
    }

    pub fn is_sea(&self, i: usize) -> bool {
        self.sea[(i / self.w / 2) * (self.w / 2) + (i % self.w) / 2]
    }

    pub fn shore_at(&self, i: usize) -> f32 {
        self.shore[(i / self.w / 2) * (self.w / 2) + (i % self.w) / 2]
    }

    /// Slope in degrees over 2 * `step` fine cells.
    pub fn slope(&self, i: usize, step: usize) -> Option<f32> {
        let (c, r) = (i % self.w, i / self.w);
        if c < step || r < step || c + step >= self.w || r + step >= self.h {
            return None;
        }
        let run = 2.0 * step as f32 * FINE;
        let dx = (self.z[i + step] - self.z[i - step]) / run;
        let dy = (self.z[i + step * self.w] - self.z[i - step * self.w]) / run;
        Some(dx.hypot(dy).atan().to_degrees())
    }
}

/// Four-connected components of `mask`.
pub fn components(mask: &[bool], w: usize, h: usize) -> Vec<Vec<u32>> {
    let mut seen = vec![false; mask.len()];
    let mut out = Vec::new();
    for s in 0..mask.len() {
        if !mask[s] || seen[s] {
            continue;
        }
        seen[s] = true;
        let mut c = vec![s as u32];
        let mut k = 0;
        while k < c.len() {
            let i = c[k] as usize;
            k += 1;
            let (x, y) = (i % w, i / w);
            let near = [
                (x > 0).then(|| i - 1),
                (x + 1 < w).then(|| i + 1),
                (y > 0).then(|| i - w),
                (y + 1 < h).then(|| i + w),
            ];
            for j in near.into_iter().flatten() {
                if mask[j] && !seen[j] {
                    seen[j] = true;
                    c.push(j as u32);
                }
            }
        }
        out.push(c);
    }
    out
}

/// Exact distance in metres to the nearest set cell (Felzenszwalb and Huttenlocher, two passes).
fn distance(mask: &[bool], w: usize, h: usize) -> Vec<f32> {
    const FAR: f64 = 1e12;
    fn pass(f: &[f64]) -> Vec<f64> {
        let n = f.len();
        let (mut v, mut z) = (vec![0usize; n], vec![0f64; n + 1]);
        let mut k = 0;
        z[0] = f64::NEG_INFINITY;
        z[1] = f64::INFINITY;
        for q in 1..n {
            loop {
                let p = v[k];
                let s = ((f[q] + (q * q) as f64) - (f[p] + (p * p) as f64)) / (2 * (q - p)) as f64;
                if s <= z[k] {
                    k -= 1;
                } else {
                    k += 1;
                    v[k] = q;
                    z[k] = s;
                    z[k + 1] = f64::INFINITY;
                    break;
                }
            }
        }
        k = 0;
        (0..n)
            .map(|q| {
                while z[k + 1] < q as f64 {
                    k += 1;
                }
                let d = q as f64 - v[k] as f64;
                d * d + f[v[k]]
            })
            .collect()
    }
    let mut g: Vec<f64> = mask.iter().map(|&m| if m { 0.0 } else { FAR }).collect();
    for x in 0..w {
        let col: Vec<f64> = (0..h).map(|y| g[y * w + x]).collect();
        for (y, v) in pass(&col).into_iter().enumerate() {
            g[y * w + x] = v;
        }
    }
    for row in g.chunks_mut(w) {
        let r = pass(row);
        row.copy_from_slice(&r);
    }
    g.iter().map(|v| v.sqrt() as f32 * COARSE).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn distance_matches_hand_values() {
        let mut m = vec![false; 25];
        m[0] = true;
        let d = distance(&m, 5, 5);
        assert_eq!(d[4], 32.0);
        assert!((d[24] - 32.0 * 2f32.sqrt()).abs() < 1e-3);
    }

    #[test]
    fn components_split_on_gaps() {
        let m = [true, true, false, true, false, false, false, true, true];
        let mut n: Vec<usize> = components(&m, 3, 3).iter().map(Vec::len).collect();
        n.sort_unstable();
        assert_eq!(n, [2, 3]);
    }
}

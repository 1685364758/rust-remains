//! Build the low strike once from the rig, preserving outfit, eye and facing variants.
use super::{Affine, Library, Op};

// Torso travel, head pitch, elbow, wrist and hoof rotation in source coordinates.
const KEYS: [(f64, f64, i8, f64, f64, f64, f64, f64); 13] = [
    (0., 0., 0, 3.25, -5.85, 9.36, -7.21, 0.),
    (-2., 0.4, -2, 0., -6., 4., -10., -0.21),
    (-3.5, 0.7, -3, -2., -7., 1., -12., -0.36),
    (-4., 0.8, -3, -2., -8., 1., -13., -0.43),
    (-4., 0.8, -3, -2., -8., 1., -13., -0.43),
    (0., -1., -3, 5., -10., 11., -13., -0.5),
    (5., -2., -2, 16., -12., 22., -13., -0.36),
    (11., -1.2, 1, 21., -10., 29., -10., -0.16),
    (9., -1., 1, 19., -10., 27., -10., -0.18),
    (6., -0.5, 0, 16., -9., 22., -10., -0.29),
    (0., 0.4, 1, 4., -6., 10., -9., -0.17),
    (-1., 0.5, 1, 2., -5.5, 8., -7., -0.03),
    (-0.5, 0.2, 0, 3., -5.7, 9., -7.1, 0.),
];
pub(crate) fn pitch(frame: usize) -> i8 {
    KEYS[frame].2
}

impl Library {
    fn joints(&self, key: &str, expected: usize) -> Result<Vec<(u32, Affine)>, String> {
        let mut n = *self
            .roots
            .get(key)
            .ok_or_else(|| format!("missing pose {key}"))?;
        let mut t = Affine::IDENTITY;
        while let [Op::Child(id, m)] = &self.nodes[n as usize][..] {
            t *= self.matrices[*m as usize];
            n = *id
        }
        let parts: Vec<_> = self.nodes[n as usize]
            .iter()
            .filter_map(|op| {
                if let Op::Child(i, m) = op {
                    Some((*i, t * self.matrices[*m as usize]))
                } else {
                    None
                }
            })
            .collect();
        if parts.len() != expected {
            return Err(format!("unexpected pose {key}: {} joints", parts.len()));
        }
        Ok(parts)
    }
    fn joint(&mut self, node: u32, m: Affine) -> Op {
        let index = self.matrices.len() as u32;
        self.matrices.push(m);
        Op::Child(node, index)
    }
    fn pose_root(&mut self, name: String, ops: Vec<Op>) {
        self.roots.insert(name, self.nodes.len() as u32);
        self.nodes.push(ops);
    }
    pub(super) fn add_crouch_punch(&mut self) -> Result<(), String> {
        let Some(&horn) = self.roots.get("horn/crouch/1") else {
            return Ok(());
        };
        let [Op::Child(light, matrix)] = self.nodes[horn as usize][..] else {
            return Err("invalid crouch horn".into());
        };
        let base = self.matrices[matrix as usize];
        let tr = |x, y| Affine::translate((x, y));
        for (j, &(dx, dy, ..)) in KEYS.iter().enumerate() {
            let op = self.joint(light, tr(dx * 0.45, dy) * base);
            self.pose_root(format!("horn/crouch_punch/{}", j + 1), vec![op]);
        }
        for side in 0..=1 {
            // The final layer of the three contact frames is the travelling strike flash.
            // Translate the whole sequence by the peak wrist displacement so the
            // flash keeps moving forward while the hoof retracts.
            let punch = (6..=8)
                .map(|frame| self.joints(&format!("actor/punch/{side}/{frame}/1"), 19))
                .collect::<Result<Vec<_>, _>>()?;
            let hoof = punch[1][13 + side];
            let [_, _, _, _, x, y] = hoof.1.as_coeffs();
            let (_, _, _, _, _, peak_x, peak_y, _) = KEYS[7];
            let flash_offset = tr(peak_x - x, peak_y - y);
            for eye in 1..=3 {
                let mut rest = self.joints(&format!("actor/crouch/{side}/1/{eye}"), 18)?;
                // The wrist device is on the far foreleg when facing left.
                // Normalize joint indices, then draw it behind the torso.
                if side == 1 {
                    rest[6..=16].rotate_left(1);
                }
                for (j, &(dx, dy, _, ex, ey, wx, wy, angle)) in KEYS.iter().enumerate() {
                    let mut ops = Vec::with_capacity(19);
                    let link = |a: f64, b: f64, c: f64, d: f64, u: f64, v: f64, z: f64, l: f64| {
                        let rot = (l - v).atan2(z - u) - (d - b).atan2(c - a);
                        tr(u, v)
                            * Affine::rotate(rot)
                            * Affine::scale_non_uniform(
                                ((z - u).hypot(l - v) / (c - a).hypot(d - b)).clamp(0.84, 1.35),
                                1.,
                            )
                            * tr(-a, -b)
                    };
                    for idx in [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11, 9, 12, 13, 14, 15, 16, 17] {
                        let (mut n, mut m) = rest[idx];
                        let offset = match idx {
                            7 => {
                                tr(-13., -14.)
                                    * Affine::rotate(dy / 29.)
                                    * Affine::scale_non_uniform(1. + dx * 0.014, 1.)
                                    * tr(13., 14.)
                            }
                            8 | 10 | 11 => tr(dx * 0.45, dy),
                            3 => tr(dx * 0.45, dy * 0.5),
                            9 => link(
                                5.39,
                                -9.94,
                                3.25,
                                -5.85,
                                5.39 + dx * 0.75,
                                -9.94 + dy,
                                ex,
                                ey,
                            ),
                            12 => link(3.25, -5.85, 9.36, -7.21, ex, ey, wx, wy),
                            16 if side == 1 => Affine::IDENTITY,
                            13 | 16 => {
                                if idx == 13 && (5..=9).contains(&j) {
                                    n = hoof.0;
                                    m = tr(9.36, -7.21)
                                        * Affine::rotate(0.27)
                                        * tr(-26.39, 33.86)
                                        * hoof.1;
                                }
                                tr(wx, wy) * Affine::rotate(angle) * tr(-9.36, 7.21)
                            }
                            _ => Affine::IDENTITY,
                        };

                        ops.push(self.joint(n, offset * m));
                    }
                    if side == 1 {
                        ops[6..=16].rotate_right(1);
                    }
                    if (6..=8).contains(&j) {
                        let (node, transform) = punch[j - 6][18];
                        ops.push(self.joint(node, flash_offset * transform));
                    }
                    self.pose_root(format!("actor/crouch_punch/{side}/{}/{eye}", j + 1), ops);
                }
            }
        }
        Ok(())
    }
}

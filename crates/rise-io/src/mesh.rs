//! 3D meshes of the thrust chamber, and STL / glTF export.
//!
//! The wall is the contour revolved about the x axis, with a wall thickness
//! applied along the wall normal. A full revolution is a closed (watertight)
//! solid: inner surface, outer surface and the two end annuli. A partial
//! revolution (the cutaway view) adds the two cut faces.
//!
//! Coordinates: x along the axis (throat at 0), y and z radial; metres.

use std::f32::consts::TAU;
use std::fmt::Write as _;

/// Indexed triangle mesh with one scalar per vertex (for field colouring).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Mesh {
    pub positions: Vec<[f32; 3]>,
    pub normals: Vec<[f32; 3]>,
    /// Field value per vertex, normalised to 0–1; −1 where there is none.
    pub scalars: Vec<f32>,
    pub indices: Vec<u32>,
}

impl Mesh {
    pub fn triangle_count(&self) -> usize {
        self.indices.len() / 3
    }

    fn push(&mut self, p: [f32; 3], n: [f32; 3], s: f32) -> u32 {
        self.positions.push(p);
        self.normals.push(n);
        self.scalars.push(s);
        (self.positions.len() - 1) as u32
    }

    /// Signed volume (divergence theorem); positive for outward-facing triangles.
    pub fn volume(&self) -> f64 {
        self.indices
            .chunks_exact(3)
            .map(|t| {
                let [a, b, c] =
                    [t[0], t[1], t[2]].map(|i| self.positions[i as usize].map(f64::from));
                (a[0] * (b[1] * c[2] - b[2] * c[1]) - a[1] * (b[0] * c[2] - b[2] * c[0])
                    + a[2] * (b[0] * c[1] - b[1] * c[0]))
                    / 6.0
            })
            .sum()
    }
}

/// Unit outward normal of the wall in the (x, r) plane at each station.
fn wall_normals(x: &[f64], r: &[f64]) -> Vec<(f64, f64)> {
    let n = x.len();
    (0..n)
        .map(|k| {
            let (a, b) = (k.saturating_sub(1), (k + 1).min(n - 1));
            let (dx, dr) = (x[b] - x[a], r[b] - r[a]);
            let l = (dx * dx + dr * dr).sqrt().max(1e-300);
            (-dr / l, dx / l)
        })
        .collect()
}

/// Revolve the wall between angles `theta0` and `theta1` (radians) with
/// `segments` divisions around the full circle. `scalars` (one per station,
/// normalised to 0–1) colour the inner surface; every other vertex gets −1,
/// meaning "no field" (plain metal).
pub fn revolve_wall(
    x: &[f64],
    r: &[f64],
    thickness: f64,
    segments: usize,
    theta0: f32,
    theta1: f32,
    scalars: Option<&[f64]>,
) -> Mesh {
    let n = x.len();
    let full = (theta1 - theta0 - TAU).abs() < 1e-6;
    let span = theta1 - theta0;
    let m = ((segments as f32 * span / TAU).ceil() as usize).max(2);
    let nrm = wall_normals(x, r);
    let outer: Vec<(f64, f64)> = (0..n)
        .map(|k| (x[k] + thickness * nrm[k].0, r[k] + thickness * nrm[k].1))
        .collect();
    let mut mesh = Mesh::default();
    let ring = |j: usize| theta0 + span * j as f32 / m as f32;
    let cols = if full { m } else { m + 1 };
    let col = |j: usize| if full { j % m } else { j };
    let s_at = |k: usize| scalars.map_or(-1.0, |s| s[k] as f32);

    // inner surface (normals point at the axis) and outer surface
    for (layer, sign) in [(0usize, -1.0f32), (1, 1.0)] {
        let base = mesh.positions.len() as u32;
        for k in 0..n {
            let (px, pr) = if layer == 0 { (x[k], r[k]) } else { outer[k] };
            let (nx, nr) = nrm[k];
            for j in 0..cols {
                let t = ring(j);
                let (c, s) = (t.cos(), t.sin());
                mesh.push(
                    [px as f32, pr as f32 * c, pr as f32 * s],
                    [sign * nx as f32, sign * nr as f32 * c, sign * nr as f32 * s],
                    if layer == 0 { s_at(k) } else { -1.0 },
                );
            }
        }
        for k in 0..n - 1 {
            for j in 0..m {
                let a = base + (k * cols + col(j)) as u32;
                let b = base + (k * cols + col(j + 1)) as u32;
                let c = base + ((k + 1) * cols + col(j)) as u32;
                let d = base + ((k + 1) * cols + col(j + 1)) as u32;
                // outward: outer surface faces +r, inner surface faces the axis
                if layer == 1 {
                    mesh.indices.extend_from_slice(&[a, b, d, a, d, c]);
                } else {
                    mesh.indices.extend_from_slice(&[a, d, b, a, c, d]);
                }
            }
        }
    }
    // end annuli at both ends (injector face and exit)
    for (k, dir) in [(0usize, -1.0f32), (n - 1, 1.0)] {
        let base = mesh.positions.len() as u32;
        for (px, pr) in [(x[k], r[k]), outer[k]] {
            for j in 0..cols {
                let t = ring(j);
                mesh.push(
                    [px as f32, pr as f32 * t.cos(), pr as f32 * t.sin()],
                    [dir, 0.0, 0.0],
                    -1.0,
                );
            }
        }
        for j in 0..m {
            let (i0, i1) = (base + col(j) as u32, base + col(j + 1) as u32);
            let (o0, o1) = (
                base + (cols + col(j)) as u32,
                base + (cols + col(j + 1)) as u32,
            );
            if dir > 0.0 {
                mesh.indices.extend_from_slice(&[i0, o0, o1, i0, o1, i1]);
            } else {
                mesh.indices.extend_from_slice(&[i0, o1, o0, i0, i1, o1]);
            }
        }
    }
    // cut faces for a partial revolution
    if !full {
        for (t, sgn) in [(theta0, -1.0f32), (theta1, 1.0)] {
            let (c, s) = (t.cos(), t.sin());
            let normal = [0.0, -s * sgn, c * sgn];
            let base = mesh.positions.len() as u32;
            for k in 0..n {
                mesh.push(
                    [x[k] as f32, r[k] as f32 * c, r[k] as f32 * s],
                    normal,
                    -1.0,
                );
                mesh.push(
                    [
                        outer[k].0 as f32,
                        outer[k].1 as f32 * c,
                        outer[k].1 as f32 * s,
                    ],
                    normal,
                    -1.0,
                );
            }
            for k in 0..n - 1 {
                let (a, b, cc, d) = (
                    base + 2 * k as u32,
                    base + 2 * k as u32 + 1,
                    base + 2 * k as u32 + 2,
                    base + 2 * k as u32 + 3,
                );
                if sgn > 0.0 {
                    mesh.indices.extend_from_slice(&[a, cc, b, b, cc, d]);
                } else {
                    mesh.indices.extend_from_slice(&[a, b, cc, b, d, cc]);
                }
            }
        }
    }
    mesh
}

fn face_normal(a: [f32; 3], b: [f32; 3], c: [f32; 3]) -> [f32; 3] {
    let u = [b[0] - a[0], b[1] - a[1], b[2] - a[2]];
    let v = [c[0] - a[0], c[1] - a[1], c[2] - a[2]];
    let n = [
        u[1] * v[2] - u[2] * v[1],
        u[2] * v[0] - u[0] * v[2],
        u[0] * v[1] - u[1] * v[0],
    ];
    let l = (n[0] * n[0] + n[1] * n[1] + n[2] * n[2]).sqrt().max(1e-30);
    [n[0] / l, n[1] / l, n[2] / l]
}

/// Binary STL, in millimetres (what slicers and CAD tools expect).
pub fn to_stl(mesh: &Mesh, name: &str) -> Vec<u8> {
    let tris = mesh.triangle_count();
    let mut out = Vec::with_capacity(84 + tris * 50);
    let mut header = [b' '; 80];
    let h = format!("RISE {} (mm)", name);
    for (i, b) in h.bytes().take(80).enumerate() {
        header[i] = b;
    }
    out.extend_from_slice(&header);
    out.extend_from_slice(&(tris as u32).to_le_bytes());
    for t in mesh.indices.chunks_exact(3) {
        let [a, b, c] = [t[0], t[1], t[2]].map(|i| mesh.positions[i as usize].map(|v| v * 1000.0));
        for v in face_normal(a, b, c)
            .iter()
            .chain(a.iter())
            .chain(b.iter())
            .chain(c.iter())
        {
            out.extend_from_slice(&v.to_le_bytes());
        }
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out
}

const B64: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

fn base64(data: &[u8]) -> String {
    let mut s = String::with_capacity(data.len().div_ceil(3) * 4);
    for c in data.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        s.push(B64[(n >> 18) as usize & 63] as char);
        s.push(B64[(n >> 12) as usize & 63] as char);
        s.push(if c.len() > 1 {
            B64[(n >> 6) as usize & 63] as char
        } else {
            '='
        });
        s.push(if c.len() > 2 {
            B64[n as usize & 63] as char
        } else {
            '='
        });
    }
    s
}

/// glTF 2.0 (`.gltf`, buffer embedded as base64), metres, Y up: the engine
/// axis (x) is kept as glTF's x axis.
pub fn to_gltf(mesh: &Mesh, name: &str) -> String {
    let mut buf = Vec::with_capacity(mesh.positions.len() * 24 + mesh.indices.len() * 4);
    for p in &mesh.positions {
        for v in p {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    }
    let nrm_off = buf.len();
    for p in &mesh.normals {
        for v in p {
            buf.extend_from_slice(&v.to_le_bytes());
        }
    }
    let idx_off = buf.len();
    for i in &mesh.indices {
        buf.extend_from_slice(&i.to_le_bytes());
    }
    let (mut lo, mut hi) = ([f32::MAX; 3], [f32::MIN; 3]);
    for p in &mesh.positions {
        for k in 0..3 {
            lo[k] = lo[k].min(p[k]);
            hi[k] = hi[k].max(p[k]);
        }
    }
    let nv = mesh.positions.len();
    let mut s = String::new();
    let _ = write!(
        s,
        r#"{{"asset":{{"version":"2.0","generator":"RISE {ver}"}},"scene":0,"scenes":[{{"nodes":[0]}}],"nodes":[{{"mesh":0,"name":"{name}"}}],"materials":[{{"name":"wall","pbrMetallicRoughness":{{"baseColorFactor":[0.72,0.45,0.3,1.0],"metallicFactor":0.9,"roughnessFactor":0.35}},"doubleSided":true}}],"meshes":[{{"name":"{name}","primitives":[{{"attributes":{{"POSITION":0,"NORMAL":1}},"indices":2,"material":0}}]}}],"buffers":[{{"byteLength":{len},"uri":"data:application/octet-stream;base64,{data}"}}],"bufferViews":[{{"buffer":0,"byteOffset":0,"byteLength":{pl},"target":34962}},{{"buffer":0,"byteOffset":{no},"byteLength":{pl},"target":34962}},{{"buffer":0,"byteOffset":{io},"byteLength":{il},"target":34963}}],"accessors":[{{"bufferView":0,"componentType":5126,"count":{nv},"type":"VEC3","min":[{l0},{l1},{l2}],"max":[{h0},{h1},{h2}]}},{{"bufferView":1,"componentType":5126,"count":{nv},"type":"VEC3"}},{{"bufferView":2,"componentType":5125,"count":{ni},"type":"SCALAR"}}]}}"#,
        ver = env!("CARGO_PKG_VERSION"),
        name = name.replace('"', "'"),
        len = buf.len(),
        data = base64(&buf),
        pl = nrm_off,
        no = nrm_off,
        io = idx_off,
        il = buf.len() - idx_off,
        nv = nv,
        ni = mesh.indices.len(),
        l0 = lo[0],
        l1 = lo[1],
        l2 = lo[2],
        h0 = hi[0],
        h1 = hi[1],
        h2 = hi[2],
    );
    s
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn tube() -> (Vec<f64>, Vec<f64>) {
        let x: Vec<f64> = (0..50).map(|i| -0.1 + 0.2 * i as f64 / 49.0).collect();
        let r: Vec<f64> = x.iter().map(|x| 0.03 + 2.0 * x * x).collect();
        (x, r)
    }

    #[test]
    fn full_revolution_is_watertight_with_the_right_volume() {
        let (x, r) = tube();
        let t = 0.002;
        let m = revolve_wall(&x, &r, t, 64, 0.0, TAU, None);
        // every edge used by exactly two triangles, in opposite directions
        let mut edges: HashMap<(u64, u64), i32> = HashMap::new();
        let key = |i: u32| {
            let p = m.positions[i as usize];
            (
                (p[0] * 1e6).round() as i64,
                (p[1] * 1e6).round() as i64,
                (p[2] * 1e6).round() as i64,
            )
        };
        let mut ids: HashMap<(i64, i64, i64), u64> = HashMap::new();
        let mut id = |i: u32| {
            let k = key(i);
            let n = ids.len() as u64;
            *ids.entry(k).or_insert(n)
        };
        for tri in m.indices.chunks_exact(3) {
            let v = [id(tri[0]), id(tri[1]), id(tri[2])];
            for e in 0..3 {
                let (a, b) = (v[e], v[(e + 1) % 3]);
                *edges.entry((a.min(b), a.max(b))).or_default() += if a < b { 1 } else { -1 };
            }
        }
        assert!(
            edges.values().all(|&c| c == 0),
            "open or mis-oriented edges"
        );
        // thin-shell volume ≈ ∫ 2π r t ds
        let mut v = 0.0;
        for k in 1..x.len() {
            let ds = ((x[k] - x[k - 1]).powi(2) + (r[k] - r[k - 1]).powi(2)).sqrt();
            v += 2.0 * std::f64::consts::PI * 0.5 * (r[k] + r[k - 1] + t) * t * ds;
        }
        assert!((m.volume() / v - 1.0).abs() < 0.02, "{} vs {v}", m.volume());
    }

    #[test]
    fn exports_are_well_formed() {
        let (x, r) = tube();
        let m = revolve_wall(&x, &r, 0.002, 32, 0.5, TAU, None);
        let stl = to_stl(&m, "test");
        assert_eq!(stl.len(), 84 + 50 * m.triangle_count());
        assert_eq!(
            u32::from_le_bytes(stl[80..84].try_into().unwrap()) as usize,
            m.triangle_count()
        );
        let g = to_gltf(&m, "test");
        assert!(g.starts_with('{') && g.ends_with('}'));
        assert!(g.contains("\"version\":\"2.0\""));
        assert_eq!(base64(b"Man"), "TWFu");
        assert_eq!(base64(b"Ma"), "TWE=");
        assert_eq!(base64(b"M"), "TQ==");
    }
}

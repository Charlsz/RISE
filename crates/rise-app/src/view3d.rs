//! The 3D engine view: OpenGL 3.3 through egui's glow paint callback.
//!
//! - The chamber wall is the contour revolved about the axis
//!   ([`rise_io::mesh::revolve_wall`]); the inner surface is coloured by a
//!   field (Mach, pressure, temperature, wall temperature, heat flux) with a
//!   viridis colour map, the rest is lit copper.
//! - Cutaway removes a 90° wedge so the inside and the flow are visible.
//! - Tracers and glow come from [`crate::plume`]: points carried by the solved
//!   flow, and a strip along the axis, always turned to the camera, with the
//!   light of the exhaust integrated along each line of sight.
//!
//! GPU work per frame: one indexed draw for the wall (~40 k triangles), one for
//! the glow (~18 k, uploaded once per solution) and one point draw (≤ 2 400
//! points, 75 KB re-uploaded each frame).

#![allow(unsafe_code)] // glow (OpenGL) calls are `unsafe`; they're confined to this module.

use crate::plume::Solved;
use eframe::egui_glow;
use eframe::glow::{self, HasContext};
use rise_io::mesh::Mesh;
use std::sync::{Arc, Mutex};

pub type Mat4 = [f32; 16]; // column-major

pub fn mul(a: &Mat4, b: &Mat4) -> Mat4 {
    let mut r = [0.0; 16];
    for c in 0..4 {
        for row in 0..4 {
            r[c * 4 + row] = (0..4).map(|k| a[k * 4 + row] * b[c * 4 + k]).sum();
        }
    }
    r
}

pub fn perspective(fovy: f32, aspect: f32, near: f32, far: f32) -> Mat4 {
    let f = 1.0 / (fovy / 2.0).tan();
    let mut m = [0.0; 16];
    m[0] = f / aspect;
    m[5] = f;
    m[10] = (far + near) / (near - far);
    m[11] = -1.0;
    m[14] = 2.0 * far * near / (near - far);
    m
}

pub fn look_at(eye: [f32; 3], target: [f32; 3], up: [f32; 3]) -> Mat4 {
    let sub = |a: [f32; 3], b: [f32; 3]| [a[0] - b[0], a[1] - b[1], a[2] - b[2]];
    let norm = |a: [f32; 3]| {
        let l = (a[0] * a[0] + a[1] * a[1] + a[2] * a[2]).sqrt().max(1e-12);
        [a[0] / l, a[1] / l, a[2] / l]
    };
    let cross = |a: [f32; 3], b: [f32; 3]| {
        [
            a[1] * b[2] - a[2] * b[1],
            a[2] * b[0] - a[0] * b[2],
            a[0] * b[1] - a[1] * b[0],
        ]
    };
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let f = norm(sub(target, eye));
    let s = norm(cross(f, up));
    let u = cross(s, f);
    [
        s[0],
        u[0],
        -f[0],
        0.0,
        s[1],
        u[1],
        -f[1],
        0.0,
        s[2],
        u[2],
        -f[2],
        0.0,
        -dot(s, eye),
        -dot(u, eye),
        dot(f, eye),
        1.0,
    ]
}

/// Viridis, 9 stops (also used for the on-screen legend).
#[allow(clippy::approx_constant)] // 0.318 is a colour value, not 1/π
pub const VIRIDIS: [[f32; 3]; 9] = [
    [0.267, 0.005, 0.329],
    [0.283, 0.141, 0.458],
    [0.254, 0.265, 0.530],
    [0.207, 0.372, 0.553],
    [0.164, 0.471, 0.558],
    [0.128, 0.567, 0.551],
    [0.135, 0.659, 0.518],
    [0.478, 0.821, 0.318],
    [0.993, 0.906, 0.144],
];

pub fn viridis(t: f32) -> [f32; 3] {
    let t = t.clamp(0.0, 1.0) * 8.0;
    let i = (t.floor() as usize).min(7);
    let f = t - i as f32;
    let (a, b) = (VIRIDIS[i], VIRIDIS[i + 1]);
    [
        a[0] + (b[0] - a[0]) * f,
        a[1] + (b[1] - a[1]) * f,
        a[2] + (b[2] - a[2]) * f,
    ]
}

const MESH_VS: &str = r#"
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec3 a_nrm;
layout(location = 2) in float a_s;
uniform mat4 u_mvp;
uniform mat4 u_view;
out vec3 v_nrm;
out vec3 v_pos;
out float v_s;
void main() {
    gl_Position = u_mvp * vec4(a_pos, 1.0);
    v_nrm = mat3(u_view) * a_nrm;
    v_pos = (u_view * vec4(a_pos, 1.0)).xyz;
    v_s = a_s;
}
"#;

const MESH_FS: &str = r#"
in vec3 v_nrm;
in vec3 v_pos;
in float v_s;
uniform vec3 u_stops[9];
out vec4 o_col;
vec3 cmap(float t) {
    t = clamp(t, 0.0, 1.0) * 8.0;
    int i = min(int(floor(t)), 7);
    return mix(u_stops[i], u_stops[i + 1], t - float(i));
}
void main() {
    vec3 n = normalize(v_nrm);
    if (!gl_FrontFacing) n = -n;
    vec3 v = normalize(-v_pos);
    vec3 l1 = normalize(vec3(0.4, 0.7, 0.6));
    vec3 l2 = normalize(vec3(-0.6, -0.2, 0.3));
    vec3 base;
    float spec_k;
    if (v_s < 0.0) { base = vec3(0.72, 0.45, 0.30); spec_k = 0.55; }
    else { base = cmap(v_s); spec_k = 0.12; }
    float d = max(dot(n, l1), 0.0) * 0.75 + max(dot(n, l2), 0.0) * 0.25 + max(dot(n, v), 0.0) * 0.25;
    float s = pow(max(dot(n, normalize(l1 + v)), 0.0), 48.0) * spec_k;
    vec3 c = base * (0.18 + d) + vec3(s);
    o_col = vec4(pow(c, vec3(1.0 / 1.1)), 1.0);
}
"#;

const PT_VS: &str = r#"
layout(location = 0) in vec3 a_pos;
layout(location = 1) in vec4 a_col;
layout(location = 2) in float a_size;
uniform mat4 u_mvp;
uniform float u_px;
out vec4 v_col;
void main() {
    gl_Position = u_mvp * vec4(a_pos, 1.0);
    gl_PointSize = clamp(a_size * u_px / gl_Position.w, 1.0, 64.0);
    v_col = a_col;
}
"#;

const PT_FS: &str = r#"
in vec4 v_col;
out vec4 o_col;
void main() {
    vec2 d = gl_PointCoord - vec2(0.5);
    float a = smoothstep(0.25, 0.0, dot(d, d));
    o_col = vec4(v_col.rgb, v_col.a * a);
}
"#;

// The strip spans the axis and the direction across it that faces the camera.
// Seen at an angle, a line of sight is longer by 1/sin(angle to the axis).
const GLOW_VS: &str = r#"
layout(location = 0) in vec2 a_xs;
layout(location = 1) in vec3 a_col;
uniform mat4 u_mvp;
uniform vec3 u_side;
uniform float u_gain;
out vec3 v_col;
void main() {
    gl_Position = u_mvp * vec4(vec3(a_xs.x, 0.0, 0.0) + a_xs.y * u_side, 1.0);
    v_col = a_col * u_gain;
}
"#;

const GLOW_FS: &str = r#"
in vec3 v_col;
out vec4 o_col;
void main() { o_col = vec4(v_col, 1.0); }
"#;

/// GPU resources; lives behind a mutex shared with the paint callback.
pub struct Renderer {
    mesh_prog: glow::Program,
    pt_prog: glow::Program,
    mesh_vao: glow::VertexArray,
    mesh_vbo: glow::Buffer,
    mesh_ibo: glow::Buffer,
    mesh_count: i32,
    mesh_generation: u64,
    pt_vao: glow::VertexArray,
    pt_vbo: glow::Buffer,
    glow_prog: glow::Program,
    glow_vao: glow::VertexArray,
    glow_vbo: glow::Buffer,
    glow_ibo: glow::Buffer,
    glow_serial: u64,
}

fn compile(gl: &glow::Context, header: &str, vs: &str, fs: &str) -> Result<glow::Program, String> {
    unsafe {
        let prog = gl.create_program()?;
        let mut shaders = Vec::new();
        for (kind, src) in [(glow::VERTEX_SHADER, vs), (glow::FRAGMENT_SHADER, fs)] {
            let sh = gl.create_shader(kind)?;
            gl.shader_source(sh, &format!("{header}\n{src}"));
            gl.compile_shader(sh);
            if !gl.get_shader_compile_status(sh) {
                return Err(gl.get_shader_info_log(sh));
            }
            gl.attach_shader(prog, sh);
            shaders.push(sh);
        }
        gl.link_program(prog);
        if !gl.get_program_link_status(prog) {
            return Err(gl.get_program_info_log(prog));
        }
        for sh in shaders {
            gl.detach_shader(prog, sh);
            gl.delete_shader(sh);
        }
        Ok(prog)
    }
}

impl Renderer {
    pub fn new(gl: &glow::Context) -> Result<Self, String> {
        let header = "#version 330 core";
        let mesh_prog = compile(gl, header, MESH_VS, MESH_FS)?;
        let pt_prog = compile(gl, header, PT_VS, PT_FS)?;
        let glow_prog = compile(gl, header, GLOW_VS, GLOW_FS)?;
        unsafe {
            let mesh_vao = gl.create_vertex_array()?;
            let mesh_vbo = gl.create_buffer()?;
            let mesh_ibo = gl.create_buffer()?;
            gl.bind_vertex_array(Some(mesh_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(mesh_vbo));
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(mesh_ibo));
            let stride = 7 * 4;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, stride, 12);
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_f32(2, 1, glow::FLOAT, false, stride, 24);
            let pt_vao = gl.create_vertex_array()?;
            let pt_vbo = gl.create_buffer()?;
            gl.bind_vertex_array(Some(pt_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(pt_vbo));
            let stride = 8 * 4;
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 3, glow::FLOAT, false, stride, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 4, glow::FLOAT, false, stride, 12);
            gl.enable_vertex_attrib_array(2);
            gl.vertex_attrib_pointer_f32(2, 1, glow::FLOAT, false, stride, 28);
            let glow_vao = gl.create_vertex_array()?;
            let glow_vbo = gl.create_buffer()?;
            let glow_ibo = gl.create_buffer()?;
            gl.bind_vertex_array(Some(glow_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(glow_vbo));
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(glow_ibo));
            gl.enable_vertex_attrib_array(0);
            gl.vertex_attrib_pointer_f32(0, 2, glow::FLOAT, false, 5 * 4, 0);
            gl.enable_vertex_attrib_array(1);
            gl.vertex_attrib_pointer_f32(1, 3, glow::FLOAT, false, 5 * 4, 8);
            gl.bind_vertex_array(None);
            Ok(Self {
                mesh_prog,
                pt_prog,
                mesh_vao,
                mesh_vbo,
                mesh_ibo,
                mesh_count: 0,
                mesh_generation: u64::MAX,
                pt_vao,
                pt_vbo,
                glow_prog,
                glow_vao,
                glow_vbo,
                glow_ibo,
                glow_serial: 0,
            })
        }
    }

    fn upload_mesh(&mut self, gl: &glow::Context, mesh: &Mesh, generation: u64) {
        let mut v: Vec<f32> = Vec::with_capacity(mesh.positions.len() * 7);
        for i in 0..mesh.positions.len() {
            v.extend_from_slice(&mesh.positions[i]);
            v.extend_from_slice(&mesh.normals[i]);
            v.push(mesh.scalars[i]);
        }
        unsafe {
            gl.bind_vertex_array(Some(self.mesh_vao));
            gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.mesh_vbo));
            gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&v), glow::STATIC_DRAW);
            gl.bind_buffer(glow::ELEMENT_ARRAY_BUFFER, Some(self.mesh_ibo));
            gl.buffer_data_u8_slice(
                glow::ELEMENT_ARRAY_BUFFER,
                bytes_u32(&mesh.indices),
                glow::STATIC_DRAW,
            );
            gl.bind_vertex_array(None);
        }
        self.mesh_count = mesh.indices.len() as i32;
        self.mesh_generation = generation;
    }

    pub fn paint(&mut self, gl: &glow::Context, f: &Frame, viewport_px: [i32; 4]) {
        if f.mesh_generation != self.mesh_generation {
            self.upload_mesh(gl, &f.mesh, f.mesh_generation);
        }
        unsafe {
            gl.enable(glow::SCISSOR_TEST);
            gl.scissor(
                viewport_px[0],
                viewport_px[1],
                viewport_px[2],
                viewport_px[3],
            );
            gl.clear_color(0.075, 0.085, 0.10, 1.0);
            gl.clear_depth_f32(1.0);
            gl.clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
            gl.enable(glow::DEPTH_TEST);
            gl.depth_func(glow::LEQUAL);
            gl.depth_mask(true);
            gl.disable(glow::CULL_FACE);
            gl.disable(glow::BLEND);

            gl.use_program(Some(self.mesh_prog));
            gl.uniform_matrix_4_f32_slice(
                gl.get_uniform_location(self.mesh_prog, "u_mvp").as_ref(),
                false,
                &f.mvp,
            );
            gl.uniform_matrix_4_f32_slice(
                gl.get_uniform_location(self.mesh_prog, "u_view").as_ref(),
                false,
                &f.view,
            );
            let stops: Vec<f32> = VIRIDIS.iter().flatten().copied().collect();
            gl.uniform_3_f32_slice(
                gl.get_uniform_location(self.mesh_prog, "u_stops").as_ref(),
                &stops,
            );
            gl.bind_vertex_array(Some(self.mesh_vao));
            gl.draw_elements(glow::TRIANGLES, self.mesh_count, glow::UNSIGNED_INT, 0);

            if let Some((plume, gain)) = &f.plume {
                gl.bind_vertex_array(Some(self.glow_vao));
                if self.glow_serial != plume.serial {
                    gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.glow_vbo));
                    let (v, i) = (&plume.glow.vertices, &plume.glow.indices);
                    gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(v), glow::STATIC_DRAW);
                    gl.buffer_data_u8_slice(
                        glow::ELEMENT_ARRAY_BUFFER,
                        bytes_u32(i),
                        glow::STATIC_DRAW,
                    );
                    self.glow_serial = plume.serial;
                }
                // across the axis, facing the camera
                let (y, z) = (f.eye[1], f.eye[2]);
                let across = (y * y + z * z).sqrt().max(1e-6);
                let distance = ((f.eye[0] - f.target_x).powi(2) + across * across).sqrt();
                let gain = gain * (distance / across).min(2.0);
                gl.enable(glow::BLEND);
                gl.blend_func(glow::ONE, glow::ONE_MINUS_SRC_COLOR);
                gl.depth_mask(false);
                gl.use_program(Some(self.glow_prog));
                gl.uniform_matrix_4_f32_slice(
                    gl.get_uniform_location(self.glow_prog, "u_mvp").as_ref(),
                    false,
                    &f.mvp,
                );
                gl.uniform_3_f32(
                    gl.get_uniform_location(self.glow_prog, "u_side").as_ref(),
                    0.0,
                    z / across,
                    -y / across,
                );
                gl.uniform_1_f32(
                    gl.get_uniform_location(self.glow_prog, "u_gain").as_ref(),
                    gain,
                );
                gl.draw_elements(
                    glow::TRIANGLES,
                    plume.glow.indices.len() as i32,
                    glow::UNSIGNED_INT,
                    0,
                );
                gl.depth_mask(true);
            }

            if !f.particles.is_empty() {
                gl.enable(glow::PROGRAM_POINT_SIZE);
                gl.enable(glow::BLEND);
                gl.blend_func(glow::SRC_ALPHA, glow::ONE);
                gl.depth_mask(false);
                gl.use_program(Some(self.pt_prog));
                gl.uniform_matrix_4_f32_slice(
                    gl.get_uniform_location(self.pt_prog, "u_mvp").as_ref(),
                    false,
                    &f.mvp,
                );
                gl.uniform_1_f32(
                    gl.get_uniform_location(self.pt_prog, "u_px").as_ref(),
                    f.point_px,
                );
                gl.bind_vertex_array(Some(self.pt_vao));
                gl.bind_buffer(glow::ARRAY_BUFFER, Some(self.pt_vbo));
                gl.buffer_data_u8_slice(glow::ARRAY_BUFFER, bytes(&f.particles), glow::STREAM_DRAW);
                gl.draw_arrays(glow::POINTS, 0, (f.particles.len() / 8) as i32);
                gl.depth_mask(true);
                gl.disable(glow::PROGRAM_POINT_SIZE);
            }
            gl.bind_vertex_array(None);
            gl.disable(glow::DEPTH_TEST);
            gl.disable(glow::SCISSOR_TEST);
        }
    }

    pub fn destroy(&self, gl: &glow::Context) {
        unsafe {
            gl.delete_program(self.mesh_prog);
            gl.delete_program(self.pt_prog);
            gl.delete_vertex_array(self.mesh_vao);
            gl.delete_vertex_array(self.pt_vao);
            gl.delete_buffer(self.mesh_vbo);
            gl.delete_buffer(self.mesh_ibo);
            gl.delete_buffer(self.pt_vbo);
            gl.delete_program(self.glow_prog);
            gl.delete_vertex_array(self.glow_vao);
            gl.delete_buffer(self.glow_vbo);
            gl.delete_buffer(self.glow_ibo);
        }
    }
}

fn bytes(v: &[f32]) -> &[u8] {
    // SAFETY: f32 has no padding or invalid bit patterns; the slice is reinterpreted read-only.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast::<u8>(), std::mem::size_of_val(v)) }
}

fn bytes_u32(v: &[u32]) -> &[u8] {
    // SAFETY: as above, for u32.
    unsafe { std::slice::from_raw_parts(v.as_ptr().cast::<u8>(), std::mem::size_of_val(v)) }
}

/// Everything one frame needs (moved into the paint callback).
pub struct Frame {
    pub mesh: Arc<Mesh>,
    pub mesh_generation: u64,
    pub mvp: Mat4,
    pub view: Mat4,
    /// x y z r g b a size, per particle.
    pub particles: Vec<f32>,
    pub point_px: f32,
    /// The exhaust and its brightness (chamber pressure over design).
    pub plume: Option<(Arc<Solved>, f32)>,
    /// Camera position and the axial position it looks at.
    pub eye: [f32; 3],
    pub target_x: f32,
}

/// Build the egui paint callback for one frame.
pub fn callback(
    rect: eframe::egui::Rect,
    renderer: Arc<Mutex<Option<Renderer>>>,
    frame: Frame,
) -> eframe::egui::PaintCallback {
    eframe::egui::PaintCallback {
        rect,
        callback: Arc::new(egui_glow::CallbackFn::new(move |info, painter| {
            let vp = info.viewport_in_pixels();
            let gl = painter.gl();
            let mut guard = match renderer.lock() {
                Ok(g) => g,
                Err(p) => p.into_inner(),
            };
            if guard.is_none() {
                match Renderer::new(gl) {
                    Ok(r) => *guard = Some(r),
                    Err(e) => {
                        eprintln!("rise-app: 3D view unavailable: {e}");
                        return;
                    }
                }
            }
            if let Some(r) = guard.as_mut() {
                r.paint(
                    gl,
                    &frame,
                    [vp.left_px, vp.from_bottom_px, vp.width_px, vp.height_px],
                );
            }
        })),
    }
}

/// Orbit camera around the engine axis.
#[derive(Debug, Clone, Copy)]
pub struct Camera {
    pub yaw: f32,
    pub pitch: f32,
    /// Distance as a multiple of the scene size.
    pub zoom: f32,
    pub target: [f32; 3],
    pub size: f32,
}

impl Camera {
    /// Frame the engine from x0 to x1 (max radius r) plus `extra` metres of plume.
    pub fn fit(x0: f32, x1: f32, r: f32, extra: f32) -> Self {
        let x1 = x1 + extra;
        Self {
            yaw: 0.75,
            pitch: 0.35,
            zoom: 0.95,
            target: [0.5 * (x0 + x1), 0.0, 0.0],
            size: (x1 - x0).max(2.0 * r),
        }
    }

    pub fn eye(&self) -> [f32; 3] {
        let d = self.zoom * self.size;
        [
            self.target[0] + d * self.pitch.cos() * self.yaw.sin(),
            self.target[1] + d * self.pitch.sin(),
            self.target[2] + d * self.pitch.cos() * self.yaw.cos(),
        ]
    }

    pub fn matrices(&self, aspect: f32) -> (Mat4, Mat4) {
        let d = self.zoom * self.size;
        let eye = self.eye();
        let view = look_at(eye, self.target, [0.0, 1.0, 0.0]);
        let proj = perspective(0.75, aspect.max(0.1), d * 0.02, d * 20.0);
        (mul(&proj, &view), view)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn camera_looks_at_target() {
        let c = Camera {
            yaw: 0.0,
            pitch: 0.0,
            zoom: 1.0,
            target: [0.0, 0.0, 0.0],
            size: 2.0,
        };
        let f = Camera::fit(-1.0, 1.0, 0.2, 2.0);
        assert_eq!(f.target[0], 1.0);
        let (mvp, _) = c.matrices(1.0);
        // target projects to the centre of the screen
        let w = mvp[15];
        assert!((mvp[12] / w).abs() < 1e-6 && (mvp[13] / w).abs() < 1e-6);
        assert_eq!(viridis(0.0), VIRIDIS[0]);
        assert_eq!(viridis(1.0), VIRIDIS[8]);
    }
}

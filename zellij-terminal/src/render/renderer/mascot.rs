use std::time::Instant;

use anyhow::{anyhow, bail, Result};
use glow::HasContext;

use super::{
    attribute, bytemuck_cast, draw_pass, link, quad_corners, Pass, Renderer, GLYPH_STRIDE,
};
use crate::render::graphics::ShaderDialect;

const MODEL_VERTEX: &str = r#"
in vec3 a_position;
in vec3 a_normal;
in vec3 a_color;
uniform float u_angle;
uniform float u_pitch;
out vec3 v_color;
void main() {
    float c = cos(u_angle), s = sin(u_angle);
    vec3 p = vec3(c*a_position.x + s*a_position.z, a_position.y,
                  -s*a_position.x + c*a_position.z);
    vec3 n = normalize(vec3(c*a_normal.x + s*a_normal.z, a_normal.y,
                            -s*a_normal.x + c*a_normal.z));
    float cp = cos(u_pitch), sp = sin(u_pitch);
    p = vec3(p.x, cp*p.y - sp*p.z, sp*p.y + cp*p.z);
    n = vec3(n.x, cp*n.y - sp*n.z, sp*n.y + cp*n.z);
    float light = 0.65 + 0.35 * max(dot(n, normalize(vec3(-0.3, 0.6, 1.0))), 0.0);
    v_color = pow(max(a_color * light, vec3(0.0)), vec3(1.0 / 2.2));
    gl_Position = vec4(p.xy, -p.z * 0.4, 1.0);
}
"#;

const MODEL_FRAGMENT: &str = r#"
in vec3 v_color;
out vec4 o_color;
void main() { o_color = vec4(v_color, 1.0); }
"#;

const TARGET_SIZE: i32 = 256;
const MODEL_STRIDE: i32 = 9 * 4;

#[derive(Default)]
struct PendingResources<'a> {
    gl: Option<&'a glow::Context>,
    program: Option<glow::Program>,
    vao: Option<glow::VertexArray>,
    buffer: Option<glow::Buffer>,
    texture: Option<glow::Texture>,
    depth: Option<glow::Renderbuffer>,
    framebuffer: Option<glow::Framebuffer>,
    composite_vao: Option<glow::VertexArray>,
    composite_buffer: Option<glow::Buffer>,
}

impl Drop for PendingResources<'_> {
    fn drop(&mut self) {
        let Some(gl) = self.gl else { return };
        unsafe {
            if let Some(value) = self.framebuffer {
                gl.delete_framebuffer(value);
            }
            if let Some(value) = self.depth {
                gl.delete_renderbuffer(value);
            }
            if let Some(value) = self.texture {
                gl.delete_texture(value);
            }
            if let Some(value) = self.buffer {
                gl.delete_buffer(value);
            }
            if let Some(value) = self.vao {
                gl.delete_vertex_array(value);
            }
            if let Some(value) = self.program {
                gl.delete_program(value);
            }
            if let Some(value) = self.composite_buffer {
                gl.delete_buffer(value);
            }
            if let Some(value) = self.composite_vao {
                gl.delete_vertex_array(value);
            }
        }
    }
}

pub(super) struct Mascot {
    program: glow::Program,
    vao: glow::VertexArray,
    buffer: glow::Buffer,
    framebuffer: glow::Framebuffer,
    depth: glow::Renderbuffer,
    texture: glow::Texture,
    composite: Pass,
    angle: Option<glow::UniformLocation>,
    pitch: Option<glow::UniformLocation>,
    count: i32,
    started: Instant,
    last_frame: Instant,
    motion: crate::render::mascot::Motion,
}

impl Mascot {
    unsafe fn new(gl: &glow::Context, path: &str, image_program: glow::Program) -> Result<Self> {
        let model = crate::render::mascot::Model::load(path)?;
        let version = gl.version();
        let dialect =
            ShaderDialect::for_context(version.is_embedded, version.major, version.minor)?;
        let mut pending = PendingResources {
            gl: Some(gl),
            ..Default::default()
        };
        let program = link(gl, dialect, MODEL_VERTEX, MODEL_FRAGMENT)?;
        pending.program = Some(program);
        let vao = gl.create_vertex_array().map_err(|e| anyhow!(e))?;
        pending.vao = Some(vao);
        let buffer = gl.create_buffer().map_err(|e| anyhow!(e))?;
        pending.buffer = Some(buffer);
        gl.bind_vertex_array(Some(vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(buffer));
        gl.buffer_data_u8_slice(
            glow::ARRAY_BUFFER,
            bytemuck_cast(&model.vertices),
            glow::STATIC_DRAW,
        );
        attribute(gl, program, "a_position", 3, MODEL_STRIDE, 0);
        attribute(gl, program, "a_normal", 3, MODEL_STRIDE, 12);
        attribute(gl, program, "a_color", 3, MODEL_STRIDE, 24);
        let texture = gl.create_texture().map_err(|e| anyhow!(e))?;
        pending.texture = Some(texture);
        gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        gl.tex_image_2d(
            glow::TEXTURE_2D,
            0,
            glow::RGBA8 as i32,
            TARGET_SIZE,
            TARGET_SIZE,
            0,
            glow::RGBA,
            glow::UNSIGNED_BYTE,
            glow::PixelUnpackData::Slice(None),
        );
        for (parameter, value) in [
            (glow::TEXTURE_MIN_FILTER, glow::LINEAR),
            (glow::TEXTURE_MAG_FILTER, glow::LINEAR),
            (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE),
            (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE),
        ] {
            gl.tex_parameter_i32(glow::TEXTURE_2D, parameter, value as i32);
        }
        let depth = gl.create_renderbuffer().map_err(|e| anyhow!(e))?;
        pending.depth = Some(depth);
        gl.bind_renderbuffer(glow::RENDERBUFFER, Some(depth));
        gl.renderbuffer_storage(
            glow::RENDERBUFFER,
            glow::DEPTH_COMPONENT16,
            TARGET_SIZE,
            TARGET_SIZE,
        );
        let previous = gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
        let framebuffer = gl.create_framebuffer().map_err(|e| anyhow!(e))?;
        pending.framebuffer = Some(framebuffer);
        gl.bind_framebuffer(glow::FRAMEBUFFER, Some(framebuffer));
        gl.framebuffer_texture_2d(
            glow::FRAMEBUFFER,
            glow::COLOR_ATTACHMENT0,
            glow::TEXTURE_2D,
            Some(texture),
            0,
        );
        gl.framebuffer_renderbuffer(
            glow::FRAMEBUFFER,
            glow::DEPTH_ATTACHMENT,
            glow::RENDERBUFFER,
            Some(depth),
        );
        let status = gl.check_framebuffer_status(glow::FRAMEBUFFER);
        gl.bind_framebuffer(glow::FRAMEBUFFER, previous);
        if status != glow::FRAMEBUFFER_COMPLETE {
            bail!("mascot framebuffer is incomplete: {status:#x}");
        }
        let composite_vao = gl.create_vertex_array().map_err(|e| anyhow!(e))?;
        pending.composite_vao = Some(composite_vao);
        let composite_buffer = gl.create_buffer().map_err(|e| anyhow!(e))?;
        pending.composite_buffer = Some(composite_buffer);
        gl.bind_vertex_array(Some(composite_vao));
        gl.bind_buffer(glow::ARRAY_BUFFER, Some(composite_buffer));
        attribute(gl, image_program, "a_position", 2, GLYPH_STRIDE, 0);
        attribute(gl, image_program, "a_texcoord", 2, GLYPH_STRIDE, 8);
        attribute(gl, image_program, "a_color", 3, GLYPH_STRIDE, 16);
        let error = gl.get_error();
        if error != glow::NO_ERROR {
            bail!("mascot initialization failed: OpenGL error {error:#x}");
        }
        let composite = Pass {
            program: image_program,
            vertex_array: composite_vao,
            buffer: composite_buffer,
            viewport: gl.get_uniform_location(image_program, "u_viewport"),
            origin: gl.get_uniform_location(image_program, "u_origin"),
        };
        pending.gl = None;
        Ok(Self {
            program,
            vao,
            buffer,
            framebuffer,
            depth,
            texture,
            composite,
            angle: gl.get_uniform_location(program, "u_angle"),
            pitch: gl.get_uniform_location(program, "u_pitch"),
            count: (model.vertices.len() / 9) as i32,
            started: Instant::now(),
            last_frame: Instant::now(),
            motion: crate::render::mascot::Motion::new(),
        })
    }

    unsafe fn delete(self, gl: &glow::Context) {
        gl.delete_buffer(self.composite.buffer);
        gl.delete_vertex_array(self.composite.vertex_array);
        gl.delete_framebuffer(self.framebuffer);
        gl.delete_renderbuffer(self.depth);
        gl.delete_texture(self.texture);
        gl.delete_buffer(self.buffer);
        gl.delete_vertex_array(self.vao);
        gl.delete_program(self.program);
    }
}

impl Renderer {
    pub fn set_mascot(&mut self, path: Option<&str>) -> bool {
        if self.mascot_path.as_deref() != path {
            self.mascot_path = path.map(str::to_owned);
            if let Some(old) = self.mascot.take() {
                unsafe { old.delete(&self.gl) };
            }
            if let Some(path) = path {
                match unsafe { Mascot::new(&self.gl, path, self.image.program) } {
                    Ok(mascot) => self.mascot = Some(mascot),
                    Err(error) => {
                        report!("failed to load background mascot {:?}: {:#}", path, error)
                    },
                }
            }
        }
        self.mascot.is_some()
    }

    pub fn mascot_active(&self) -> bool {
        self.mascot.is_some()
    }

    pub(super) unsafe fn draw_mascot(&mut self, target: (u32, u32)) {
        let Some(mascot) = &mut self.mascot else {
            return;
        };
        let now = Instant::now();
        mascot.motion.advance(
            now.duration_since(mascot.last_frame)
                .as_secs_f32()
                .min(0.25),
        );
        mascot.last_frame = now;
        let (x, y, size, angle, roll, pitch) = mascot
            .motion
            .pose(now.duration_since(mascot.started).as_secs_f32(), target);
        let previous = self.gl.get_parameter_framebuffer(glow::FRAMEBUFFER_BINDING);
        self.gl
            .bind_framebuffer(glow::FRAMEBUFFER, Some(mascot.framebuffer));
        self.gl.viewport(0, 0, TARGET_SIZE, TARGET_SIZE);
        self.gl.clear_color(0.0, 0.0, 0.0, 0.0);
        self.gl
            .clear(glow::COLOR_BUFFER_BIT | glow::DEPTH_BUFFER_BIT);
        self.gl.enable(glow::DEPTH_TEST);
        self.gl.disable(glow::BLEND);
        self.gl.use_program(Some(mascot.program));
        self.gl.uniform_1_f32(mascot.angle.as_ref(), angle);
        self.gl.uniform_1_f32(mascot.pitch.as_ref(), pitch);
        self.gl.bind_vertex_array(Some(mascot.vao));
        self.gl.draw_arrays(glow::TRIANGLES, 0, mascot.count);
        self.gl.disable(glow::DEPTH_TEST);
        self.gl.enable(glow::BLEND);
        self.gl.bind_framebuffer(glow::FRAMEBUFFER, previous);
        self.gl.viewport(0, 0, target.0 as i32, target.1 as i32);
        let mut vertices = Vec::with_capacity(42);
        let center = (x + size * 0.5, y + size * 0.5);
        let brightness = self
            .background_config
            .as_ref()
            .map_or(1.0, |config| config.brightness);
        for ((px, py), (u, v)) in quad_corners(x, y, x + size, y + size)
            .into_iter()
            .zip(quad_corners(0.0, 1.0, 1.0, 0.0))
        {
            let (px, py) = rotate_clockwise((px, py), center, roll);
            vertices.extend_from_slice(&[px, py, u, v, brightness, brightness, brightness]);
        }
        self.gl.active_texture(glow::TEXTURE0);
        self.gl.bind_texture(glow::TEXTURE_2D, Some(mascot.texture));
        draw_pass(
            &self.gl,
            &mascot.composite,
            &vertices,
            GLYPH_STRIDE,
            (target.0 as f32, target.1 as f32),
            (0.0, 0.0),
        );
    }
}

fn rotate_clockwise(point: (f32, f32), center: (f32, f32), angle: f32) -> (f32, f32) {
    let (sin, cos) = angle.sin_cos();
    let dx = point.0 - center.0;
    let dy = point.1 - center.1;
    (
        center.0 + cos * dx - sin * dy,
        center.1 + sin * dx + cos * dy,
    )
}

#[cfg(test)]
mod tests {
    #[test]
    fn quarter_turn_rotates_top_to_right() {
        let (x, y) = super::rotate_clockwise((0.0, -1.0), (0.0, 0.0), std::f32::consts::FRAC_PI_2);
        assert!((x - 1.0).abs() < 0.0001);
        assert!(y.abs() < 0.0001);
    }
}

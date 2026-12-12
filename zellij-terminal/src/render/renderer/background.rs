use anyhow::{anyhow, Result};
use glow::HasContext;
use zellij_utils::input::terminal::BackgroundImage;

use super::{draw_pass, quad_corners, Renderer, GLYPH_STRIDE, VERTICES_PER_QUAD};
use crate::render::image_io::Image;

impl Renderer {
    pub fn set_background(&mut self, config: Option<&BackgroundImage>) -> bool {
        if self.background_config.as_ref() == config {
            return self.background_texture.is_some();
        }
        self.background_config = config.cloned();
        if let Some((texture, _, _)) = self.background_texture.take() {
            unsafe { self.gl.delete_texture(texture) };
        }
        let Some(config) = config else {
            return false;
        };
        if config.path.is_empty() {
            return false;
        }
        let result = crate::render::background::load(&config.path)
            .and_then(|image| self.upload_background(&image));
        match result {
            Ok(texture) => self.background_texture = Some(texture),
            Err(error) => report!(
                "failed to load background image {:?}: {:#}",
                config.path,
                error
            ),
        }
        self.background_texture.is_some()
    }

    fn upload_background(&self, image: &Image) -> Result<(glow::Texture, u32, u32)> {
        unsafe {
            let max = self.gl.get_parameter_i32(glow::MAX_TEXTURE_SIZE);
            if image.width > max as u32 || image.height > max as u32 {
                return Err(anyhow!(
                    "background image exceeds the GPU texture size limit {}",
                    max
                ));
            }
            let texture = self.gl.create_texture().map_err(|e| anyhow!(e))?;
            self.gl.bind_texture(glow::TEXTURE_2D, Some(texture));
            for (parameter, value) in [
                (glow::TEXTURE_MIN_FILTER, glow::LINEAR as i32),
                (glow::TEXTURE_MAG_FILTER, glow::LINEAR as i32),
                (glow::TEXTURE_WRAP_S, glow::CLAMP_TO_EDGE as i32),
                (glow::TEXTURE_WRAP_T, glow::CLAMP_TO_EDGE as i32),
            ] {
                self.gl
                    .tex_parameter_i32(glow::TEXTURE_2D, parameter, value);
            }
            self.gl.tex_image_2d(
                glow::TEXTURE_2D,
                0,
                glow::RGBA8 as i32,
                image.width as i32,
                image.height as i32,
                0,
                glow::RGBA,
                glow::UNSIGNED_BYTE,
                glow::PixelUnpackData::Slice(Some(&image.pixels)),
            );
            let error = self.gl.get_error();
            if error != glow::NO_ERROR {
                self.gl.delete_texture(texture);
                return Err(anyhow!(
                    "background texture upload failed: OpenGL error {:#x}",
                    error
                ));
            }
            Ok((texture, image.width, image.height))
        }
    }

    pub(super) unsafe fn draw_background(&self, target: (u32, u32), clear: [u8; 3], alpha: f32) {
        let (Some(config), Some((texture, width, height))) =
            (&self.background_config, self.background_texture)
        else {
            return;
        };
        let [x0, y0, x1, y1] = crate::render::background::bounds((width, height), target, config);
        let mut vertices = Vec::with_capacity(VERTICES_PER_QUAD * 7);
        for ((x, y), (u, v)) in quad_corners(x0, y0, x1, y1)
            .into_iter()
            .zip(quad_corners(0.0, 0.0, 1.0, 1.0))
        {
            vertices.extend_from_slice(&[
                x,
                y,
                u,
                v,
                config.brightness,
                config.brightness,
                config.brightness,
            ]);
        }
        self.gl.active_texture(glow::TEXTURE0);
        self.gl.bind_texture(glow::TEXTURE_2D, Some(texture));
        self.gl.use_program(Some(self.background_pass.program));
        self.gl
            .uniform_1_f32(self.background_opacity.as_ref(), config.opacity);
        self.gl
            .uniform_1_f32(self.background_window_alpha.as_ref(), alpha);
        self.gl.uniform_3_f32(
            self.background_color.as_ref(),
            clear[0] as f32 / 255.0,
            clear[1] as f32 / 255.0,
            clear[2] as f32 / 255.0,
        );
        self.gl.disable(glow::BLEND);
        draw_pass(
            &self.gl,
            &self.background_pass,
            &vertices,
            GLYPH_STRIDE,
            (target.0 as f32, target.1 as f32),
            (0.0, 0.0),
        );
        self.gl.enable(glow::BLEND);
    }
}

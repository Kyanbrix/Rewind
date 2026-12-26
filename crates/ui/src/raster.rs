//! Draws egui's triangles with the processor, so the window needs no graphics driver.

use egui::{
    Color32, TextureId, TexturesDelta,
    epaint::{ClippedPrimitive, ImageData, Mesh, Primitive, Vertex},
};
use std::collections::HashMap;

struct Texture {
    width: usize,
    height: usize,
    pixels: Vec<Color32>,
}

#[derive(Default)]
pub struct Raster {
    textures: HashMap<TextureId, Texture>,
}

/// Pixels as `0x00RRGGBB`.
pub struct Target<'a> {
    pub width: usize,
    pub height: usize,
    pub pixels: &'a mut [u32],
}

/// In pixels: left, top, right, bottom.
type Clip = [i32; 4];

impl Raster {
    pub fn paint(
        &mut self,
        target: &mut Target,
        primitives: &[ClippedPrimitive],
        pixels_per_point: f32,
    ) {
        target.pixels.fill(0x00FF_FFFF);
        for ClippedPrimitive {
            clip_rect,
            primitive,
        } in primitives
        {
            let edge =
                |v: f32, max: usize| ((v * pixels_per_point).round() as i32).clamp(0, max as i32);
            let clip = [
                edge(clip_rect.min.x, target.width),
                edge(clip_rect.min.y, target.height),
                edge(clip_rect.max.x, target.width),
                edge(clip_rect.max.y, target.height),
            ];
            if let Primitive::Mesh(mesh) = primitive {
                self.mesh(target, mesh, clip, pixels_per_point);
            }
        }
    }

    pub fn update_textures(&mut self, delta: &mut TexturesDelta) {
        for (id, changes) in delta.set.drain() {
            for change in changes {
                let ImageData::Color(image) = &change.image;
                let [width, height] = image.resolution();
                match (change.pos, self.textures.get_mut(&id)) {
                    (Some([x, y]), Some(texture)) => {
                        for (row, line) in image.pixels().chunks_exact(width).enumerate() {
                            let at = (y + row) * texture.width + x;
                            texture.pixels[at..at + width].copy_from_slice(line);
                        }
                    }
                    _ => {
                        let pixels = image.pixels().to_vec();
                        self.textures.insert(
                            id,
                            Texture {
                                width,
                                height,
                                pixels,
                            },
                        );
                    }
                }
            }
        }
    }

    /// Call after painting.
    pub fn free_textures(&mut self, delta: &mut TexturesDelta) {
        for id in delta.free.drain() {
            self.textures.remove(&id);
        }
    }

    fn mesh(&self, target: &mut Target, mesh: &Mesh, clip: Clip, scale: f32) {
        let Some(texture) = self.textures.get(&mesh.texture_id) else {
            return;
        };
        for corners in mesh.indices.as_chunks::<3>().0 {
            let corners = [0, 1, 2].map(|i| {
                let mut vertex = mesh.vertices[corners[i] as usize];
                vertex.pos = (vertex.pos.to_vec2() * scale).to_pos2();
                vertex
            });
            triangle(target, texture, &corners, clip);
        }
    }
}

fn triangle(target: &mut Target, texture: &Texture, v: &[Vertex; 3], clip: Clip) {
    let [a, b, c] = [v[0].pos, v[1].pos, v[2].pos];
    let area = (b.x - a.x) * (c.y - a.y) - (c.x - a.x) * (b.y - a.y);
    if area == 0.0 || !area.is_finite() {
        return;
    }
    let first_centre = |v: f32| (v - 0.5).ceil() as i32;
    let top = first_centre(a.y.min(b.y).min(c.y)).max(clip[1]);
    let bottom = first_centre(a.y.max(b.y).max(c.y)).min(clip[3]);

    // Color (4) and texture position (2), each a flat slope over the triangle.
    let values = v.map(|v| {
        let [r, g, b, a] = v.color.to_array().map(f32::from);
        [
            r,
            g,
            b,
            a,
            v.uv.x * texture.width as f32,
            v.uv.y * texture.height as f32,
        ]
    });
    let slopes: [(f32, f32); 6] = std::array::from_fn(|i| {
        let (ab, ac) = (values[1][i] - values[0][i], values[2][i] - values[0][i]);
        (
            (ab * (c.y - a.y) - ac * (b.y - a.y)) / area,
            (ac * (b.x - a.x) - ab * (c.x - a.x)) / area,
        )
    });
    let flat = values[0] == values[1] && values[0] == values[2];
    let flat_color = shade(texture, &values[0]);
    if flat && flat_color == Color32::TRANSPARENT {
        return;
    }

    for y in top..bottom {
        let centre = y as f32 + 0.5;
        // Two triangles that share an edge compute it the same way, so no pixel between them is
        // drawn twice or left out.
        let (mut left, mut right) = (f32::MAX, f32::MIN);
        for (p, q) in [(a, b), (b, c), (c, a)] {
            let (p, q) = if (p.y, p.x) <= (q.y, q.x) {
                (p, q)
            } else {
                (q, p)
            };
            if (p.y..q.y).contains(&centre) {
                let x = p.x + (centre - p.y) * (q.x - p.x) / (q.y - p.y);
                left = left.min(x);
                right = right.max(x);
            }
        }
        if left >= right {
            continue;
        }
        let from = first_centre(left).max(clip[0]);
        let to = first_centre(right).min(clip[2]);
        if from >= to {
            continue;
        }
        let row = y as usize * target.width;
        let pixels = &mut target.pixels[row + from as usize..row + to as usize];
        if flat {
            if flat_color.is_opaque() {
                pixels.fill(blend(0, flat_color));
            } else {
                pixels.iter_mut().for_each(|p| *p = blend(*p, flat_color));
            }
            continue;
        }
        let (dx, dy) = (from as f32 + 0.5 - a.x, centre - a.y);
        let mut at: [f32; 6] =
            std::array::from_fn(|i| values[0][i] + slopes[i].0 * dx + slopes[i].1 * dy);
        for pixel in pixels {
            *pixel = blend(*pixel, shade(texture, &at));
            for (value, slope) in at.iter_mut().zip(&slopes) {
                *value += slope.0;
            }
        }
    }
}

/// egui places text on whole pixels, so the nearest texel is the exact one.
fn shade(texture: &Texture, at: &[f32; 6]) -> Color32 {
    let x = (at[4].max(0.0) as usize).min(texture.width - 1);
    let y = (at[5].max(0.0) as usize).min(texture.height - 1);
    let texel = texture.pixels[y * texture.width + x];
    let [r, g, b, a] = [at[0], at[1], at[2], at[3]].map(|c| (c + 0.5).clamp(0.0, 255.0) as u8);
    if texel == Color32::WHITE {
        return Color32::from_rgba_premultiplied(r, g, b, a);
    }
    let times = |x: u8, y: u8| ((u32::from(x) * u32::from(y) + 127) / 255) as u8;
    Color32::from_rgba_premultiplied(
        times(r, texel.r()),
        times(g, texel.g()),
        times(b, texel.b()),
        times(a, texel.a()),
    )
}

fn blend(under: u32, over: Color32) -> u32 {
    let keep = 255 - u32::from(over.a());
    let channel = |shift: u32, c: u8| {
        let below = (under >> shift) & 0xFF;
        (u32::from(c) + (below * keep + 127) / 255).min(255) << shift
    };
    channel(16, over.r()) | channel(8, over.g()) | channel(0, over.b())
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Rect, pos2, vec2};

    fn draw(scale: f32, build: impl Fn(&mut Mesh)) -> Vec<u32> {
        let mut raster = Raster::default();
        let white = Texture {
            width: 1,
            height: 1,
            pixels: vec![Color32::WHITE],
        };
        raster.textures.insert(TextureId::default(), white);
        let mut mesh = Mesh::default();
        build(&mut mesh);
        let clip_rect = Rect::from_min_size(pos2(0.0, 0.0), vec2(20.0, 20.0));
        let mut pixels = vec![0; 100];
        let mut target = Target {
            width: 10,
            height: 10,
            pixels: &mut pixels,
        };
        let primitive = Primitive::Mesh(mesh);
        raster.paint(
            &mut target,
            &[ClippedPrimitive {
                clip_rect,
                primitive,
            }],
            scale,
        );
        pixels
    }

    #[test]
    fn a_rectangle_covers_exactly_its_pixels() {
        let rect = Rect::from_min_max(pos2(1.0, 1.0), pos2(3.0, 2.0));
        let pixels = draw(2.0, |mesh| {
            mesh.add_colored_rect(rect, Color32::from_rgb(10, 20, 30))
        });
        for (i, pixel) in pixels.into_iter().enumerate() {
            let inside = (2..6).contains(&(i % 10)) && (2..4).contains(&(i / 10));
            assert_eq!(
                pixel,
                if inside { 0x000A_141E } else { 0x00FF_FFFF },
                "pixel {i}"
            );
        }
    }

    #[test]
    fn shared_edges_are_drawn_once() {
        let half = Color32::from_black_alpha(128);
        let rect = Rect::from_min_max(pos2(0.3, 0.2), pos2(9.6, 9.7));
        let pixels = draw(1.0, |mesh| mesh.add_colored_rect(rect, half));
        let once = blend(0x00FF_FFFF, half);
        assert!(
            pixels.iter().all(|&p| p == once || p == 0x00FF_FFFF),
            "a pixel was drawn twice"
        );
        assert_eq!(pixels.iter().filter(|&&p| p == once).count(), 100);
    }

    #[test]
    fn shapes_outside_the_window_are_safe() {
        let rect = Rect::from_min_max(pos2(-500.0, -500.0), pos2(500.0, 500.0));
        let pixels = draw(1.0, |mesh| mesh.add_colored_rect(rect, Color32::BLACK));
        assert!(pixels.iter().all(|&p| p == 0));
    }
}

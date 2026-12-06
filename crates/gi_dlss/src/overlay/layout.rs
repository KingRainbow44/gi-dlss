//! Turns overlay lines into pixel-space quads: one dark panel, then a shadow and a glyph per character.

use super::font::{self, GLYPH_SIZE};

pub const PANEL: [f32; 4] = [0.0, 0.0, 0.0, 0.6];
const SHADOW: [f32; 4] = [0.0, 0.0, 0.0, 1.0];
/// Glyph cells per line, 8 glyph rows plus 2 of spacing.
const LINE_ROWS: u32 = 10;
const PADDING: u32 = 4;
const MARGIN: u32 = 8;

pub struct Line {
    pub text: String,
    pub colour: [f32; 4],
}

impl Line {
    pub fn new(text: impl Into<String>, colour: [f32; 4]) -> Self {
        Line { text: text.into(), colour }
    }
}

/// `texel` is the atlas corner at (x, y); None draws a solid quad.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Quad {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
    pub texel: Option<[f32; 2]>,
    pub colour: [f32; 4],
}

#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Vertex {
    pub position: [f32; 2],
    pub texel: [f32; 2],
    pub colour: [f32; 4],
}

/// Whole-pixel glyph scale from the output height: 2 from 600 to 1080p, 3 at 1440p, 4 at 4K.
pub fn scale_for_height(height: u32) -> u32 {
    let minimum = if height >= 600 { 2 } else { 1 };
    ((height + 270) / 540).clamp(minimum, 8)
}

/// Characters per line that fit beside the margins and padding at `scale`.
pub fn columns_for_width(width: u32, scale: u32) -> usize {
    let scale = scale.max(1);
    (width.saturating_sub(2 * (MARGIN + PADDING) * scale) / (GLYPH_SIZE * scale)) as usize
}

/// One line per `\n`, each cut to `columns` with a trailing `~` so long errors stay on screen.
pub fn fit(lines: Vec<Line>, columns: usize) -> Vec<Line> {
    let columns = columns.max(2);
    let mut fitted = Vec::with_capacity(lines.len());
    for line in lines {
        for part in line.text.split('\n') {
            let part = part.trim_end_matches('\r');
            let text = if part.chars().count() > columns {
                part.chars().take(columns - 1).chain(['~']).collect()
            } else {
                part.to_string()
            };
            fitted.push(Line::new(text, line.colour));
        }
    }
    fitted
}

/// Panel first so the text lands on top; spaces add no quads.
pub fn layout(lines: &[Line], scale: u32) -> Vec<Quad> {
    let scale = scale.max(1);
    let cell = (GLYPH_SIZE * scale) as f32;
    let columns = lines.iter().map(|line| line.text.chars().count()).max().unwrap_or(0) as u32;
    if lines.is_empty() || columns == 0 {
        return Vec::new();
    }
    let (margin, padding, line_height) = ((MARGIN * scale) as f32, (PADDING * scale) as f32, (LINE_ROWS * scale) as f32);
    let text_height = line_height * (lines.len() - 1) as f32 + cell;
    let mut quads = vec![Quad {
        x: margin,
        y: margin,
        width: cell * columns as f32 + 2.0 * padding,
        height: text_height + 2.0 * padding,
        texel: None,
        colour: PANEL,
    }];
    let shadow = scale as f32;
    for (row, line) in lines.iter().enumerate() {
        let y = margin + padding + line_height * row as f32;
        for (column, c) in line.text.chars().enumerate() {
            if c == ' ' {
                continue;
            }
            let x = margin + padding + cell * column as f32;
            let texel = Some([(font::glyph_index(c) as u32 * GLYPH_SIZE) as f32, 0.0]);
            quads.push(Quad { x: x + shadow, y: y + shadow, width: cell, height: cell, texel, colour: SHADOW });
            quads.push(Quad { x, y, width: cell, height: cell, texel, colour: line.colour });
        }
    }
    quads
}

/// Two triangles per quad; solid quads carry texel -1 for the pixel shader.
pub fn vertices(quads: &[Quad]) -> Vec<Vertex> {
    let mut vertices = Vec::with_capacity(quads.len() * 6);
    let glyph = GLYPH_SIZE as f32;
    for quad in quads {
        let (left, top, right, bottom) = (quad.x, quad.y, quad.x + quad.width, quad.y + quad.height);
        let corner = |x: f32, y: f32, u: f32, v: f32| {
            let texel = match quad.texel {
                Some([u0, v0]) => [u0 + u * glyph, v0 + v * glyph],
                None => [-1.0, -1.0],
            };
            Vertex { position: [x, y], texel, colour: quad.colour }
        };
        let (top_left, top_right) = (corner(left, top, 0.0, 0.0), corner(right, top, 1.0, 0.0));
        let (bottom_left, bottom_right) = (corner(left, bottom, 0.0, 1.0), corner(right, bottom, 1.0, 1.0));
        vertices.extend([top_left, top_right, bottom_left, bottom_left, top_right, bottom_right]);
    }
    vertices
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: [f32; 4] = [1.0; 4];

    #[test]
    fn scale_follows_output_height() {
        assert_eq!(scale_for_height(0), 1);
        assert_eq!(scale_for_height(480), 1);
        assert_eq!(scale_for_height(720), 2);
        assert_eq!(scale_for_height(1080), 2);
        assert_eq!(scale_for_height(1440), 3);
        assert_eq!(scale_for_height(2160), 4);
        assert_eq!(scale_for_height(100_000), 8);
    }

    #[test]
    fn panel_wraps_the_longest_line() {
        let lines = [Line::new("ab", WHITE), Line::new("abcd", WHITE)];
        let quads = layout(&lines, 2);
        let panel = quads[0];
        assert_eq!(panel.texel, None);
        assert_eq!(panel.colour, PANEL);
        assert_eq!((panel.x, panel.y), (16.0, 16.0));
        // 4 columns of 16 px plus 8 px padding each side; one 20 px line step plus a 16 px glyph.
        assert_eq!((panel.width, panel.height), (80.0, 52.0));
        assert_eq!(quads.len(), 1 + 2 * 6);
    }

    #[test]
    fn glyphs_step_by_cell_and_line_and_skip_spaces() {
        let lines = [Line::new("a b", WHITE), Line::new("~", [1.0, 0.0, 0.0, 1.0])];
        let quads = layout(&lines, 1);
        assert_eq!(quads.len(), 1 + 2 * 3);
        let glyphs: Vec<Quad> = quads[1..].iter().copied().filter(|q| q.colour != SHADOW).collect();
        assert_eq!((glyphs[0].x, glyphs[0].y), (12.0, 12.0));
        assert_eq!((glyphs[1].x, glyphs[1].y), (28.0, 12.0));
        assert_eq!((glyphs[2].x, glyphs[2].y), (12.0, 22.0));
        assert_eq!(glyphs[1].texel, Some([(font::glyph_index('b') * 8) as f32, 0.0]));
        assert_eq!(glyphs[2].colour, [1.0, 0.0, 0.0, 1.0]);
        let shadow = quads[1];
        assert_eq!((shadow.x, shadow.y, shadow.colour), (13.0, 13.0, SHADOW));
    }

    #[test]
    fn long_and_multi_line_text_fits_the_output() {
        // 1920 px at scale 2: 24 px margin and padding each side, 16 px cells.
        assert_eq!(columns_for_width(1920, 2), 117);
        assert_eq!(columns_for_width(10, 4), 0);
        let error = format!("DLSS idle: {}\r\nsecond", "x".repeat(200));
        let fitted = fit(vec![Line::new(error, WHITE), Line::new("short", WHITE)], 20);
        let texts: Vec<&str> = fitted.iter().map(|line| line.text.as_str()).collect();
        assert_eq!(texts, ["DLSS idle: xxxxxxxx~", "second", "short"]);
        let panel = layout(&fitted, 2)[0];
        assert!(panel.x + panel.width <= 2.0 * (MARGIN + PADDING) as f32 * 2.0 + 20.0 * 16.0);
    }

    #[test]
    fn nothing_to_draw_without_text() {
        assert!(layout(&[], 2).is_empty());
        assert!(layout(&[Line::new("", WHITE)], 2).is_empty());
    }

    #[test]
    fn vertices_map_corners_to_the_glyph_cell() {
        let quad = Quad { x: 10.0, y: 20.0, width: 16.0, height: 16.0, texel: Some([264.0, 0.0]), colour: WHITE };
        let vertices = vertices(&[quad]);
        assert_eq!(vertices.len(), 6);
        assert_eq!(vertices[0].position, [10.0, 20.0]);
        assert_eq!(vertices[0].texel, [264.0, 0.0]);
        assert_eq!(vertices[5].position, [26.0, 36.0]);
        assert_eq!(vertices[5].texel, [272.0, 8.0]);
        let solid = Quad { texel: None, ..quad };
        assert!(super::vertices(&[solid]).iter().all(|v| v.texel == [-1.0, -1.0]));
        assert_eq!(size_of::<Vertex>(), 32);
    }
}

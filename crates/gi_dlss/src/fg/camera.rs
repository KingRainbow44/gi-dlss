use crate::ffi::sl::{Boolean, Constants, float2, float3, float4, float4x4};

use super::CameraConstants;

/// Column-vector convention, `m[row][col]`.
type Matrix = [[f64; 4]; 4];

fn from_unity_registers(registers: &[f32; 16]) -> Matrix {
    let mut m = [[0.0; 4]; 4];
    for (column, chunk) in registers.chunks_exact(4).enumerate() {
        for (row, value) in chunk.iter().enumerate() {
            m[row][column] = *value as f64;
        }
    }
    m
}

fn multiply(a: &Matrix, b: &Matrix) -> Matrix {
    let mut out = [[0.0; 4]; 4];
    for row in 0..4 {
        for column in 0..4 {
            out[row][column] = (0..4).map(|k| a[row][k] * b[k][column]).sum();
        }
    }
    out
}

fn invert(m: &Matrix) -> Option<Matrix> {
    let mut a = *m;
    let mut inverse = [[0.0; 4]; 4];
    for (i, row) in inverse.iter_mut().enumerate() {
        row[i] = 1.0;
    }
    for column in 0..4 {
        let pivot = (column..4).max_by(|&x, &y| a[x][column].abs().total_cmp(&a[y][column].abs()))?;
        if a[pivot][column].abs() < 1e-12 {
            return None;
        }
        a.swap(column, pivot);
        inverse.swap(column, pivot);
        let scale = 1.0 / a[column][column];
        for k in 0..4 {
            a[column][k] *= scale;
            inverse[column][k] *= scale;
        }
        for row in 0..4 {
            if row != column {
                let factor = a[row][column];
                for k in 0..4 {
                    a[row][k] -= factor * a[column][k];
                    inverse[row][k] -= factor * inverse[column][k];
                }
            }
        }
    }
    Some(inverse)
}

/// Streamline matrices are row-major with row vectors, i.e. the transpose of ours.
fn to_streamline(m: &Matrix) -> float4x4 {
    let column = |i: usize| float4::new(m[0][i] as f32, m[1][i] as f32, m[2][i] as f32, m[3][i] as f32);
    float4x4 { row: [column(0), column(1), column(2), column(3)] }
}

fn length(v: [f64; 3]) -> f64 {
    (v[0] * v[0] + v[1] * v[1] + v[2] * v[2]).sqrt()
}

fn cross(a: [f64; 3], b: [f64; 3]) -> [f64; 3] {
    [a[1] * b[2] - a[2] * b[1], a[2] * b[0] - a[0] * b[2], a[0] * b[1] - a[1] * b[0]]
}

/// Unity flips clip y when rendering into a texture; then row 1 opposes fwd x right.
fn is_y_flipped(m: &Matrix) -> bool {
    let row = |r: usize| [m[r][0], m[r][1], m[r][2]];
    let up = cross(row(3), row(0));
    (0..3).map(|i| up[i] * m[1][i]).sum::<f64>() < 0.0
}

/// Whether the game stores depth and motion bottom-up for this view-projection.
pub fn y_flipped(view_proj: &[f32; 16]) -> bool {
    is_y_flipped(&from_unity_registers(view_proj))
}

fn unflip_y(m: &Matrix) -> Matrix {
    let mut out = *m;
    out[1] = m[1].map(|value| -value);
    out
}

fn scaled(v: [f64; 3], factor: f64) -> float3 {
    float3::new((v[0] * factor) as f32, (v[1] * factor) as f32, (v[2] * factor) as f32)
}

/// Builds Streamline's common constants; None when the matrices are degenerate.
pub fn build_constants(
    camera: &CameraConstants,
    jitter_pixels: [f32; 2],
    render_width: u32,
    render_height: u32,
    reset: bool,
) -> Option<Constants> {
    let view_proj = from_unity_registers(&camera.view_proj);
    // The bridge flips depth and motion upright exactly when this holds; jitter y follows.
    let flipped = is_y_flipped(&view_proj);
    let upright = |m: Matrix| if is_y_flipped(&m) { unflip_y(&m) } else { m };
    let view_proj = upright(view_proj);
    let prev_view_proj = upright(from_unity_registers(&camera.prev_view_proj));

    let xyz = |row: usize| [view_proj[row][0], view_proj[row][1], view_proj[row][2]];
    let p00 = length(xyz(0));
    let p11 = length(xyz(1));
    let forward_length = length(xyz(3));
    let (near, far) = (camera.near as f64, camera.far as f64);
    if p00 < 1e-6 || p11 < 1e-6 || forward_length < 1e-6 || !(near > 0.0 && far > near) {
        return None;
    }

    let depth_range = near - far;
    let view_to_clip: Matrix = [
        [p00, 0.0, 0.0, 0.0],
        [0.0, p11, 0.0, 0.0],
        [0.0, 0.0, near / depth_range, -far * near / depth_range],
        [0.0, 0.0, 1.0, 0.0],
    ];
    let clip_to_view = invert(&view_to_clip)?;

    let clip_to_prev_clip = multiply(&prev_view_proj, &invert(&view_proj)?);
    let prev_clip_to_clip = multiply(&view_proj, &invert(&prev_view_proj)?);

    let mut constants = Constants::default();
    constants.cameraViewToClip = to_streamline(&view_to_clip);
    constants.clipToCameraView = to_streamline(&clip_to_view);
    constants.clipToLensClip = to_streamline(&[[1.0, 0.0, 0.0, 0.0], [0.0, 1.0, 0.0, 0.0], [0.0, 0.0, 1.0, 0.0], [0.0, 0.0, 0.0, 1.0]]);
    constants.clipToPrevClip = to_streamline(&clip_to_prev_clip);
    constants.prevClipToClip = to_streamline(&prev_clip_to_clip);
    constants.jitterOffset = float2::new(jitter_pixels[0], if flipped { -jitter_pixels[1] } else { jitter_pixels[1] });
    constants.mvecScale = float2::new(1.0 / render_width.max(1) as f32, 1.0 / render_height.max(1) as f32);
    constants.cameraPinholeOffset = float2::new(0.0, 0.0);
    constants.cameraPos = float3::new(camera.camera_pos[0], camera.camera_pos[1], camera.camera_pos[2]);
    constants.cameraRight = scaled(xyz(0), 1.0 / p00);
    constants.cameraUp = scaled(xyz(1), 1.0 / p11);
    // Clip w is the distance along the view direction, so row 3 points forward.
    constants.cameraFwd = scaled(xyz(3), 1.0 / forward_length);
    constants.cameraNear = camera.near;
    constants.cameraFar = camera.far;
    constants.cameraFOV = (2.0 * (1.0 / p11).atan()) as f32;
    constants.cameraAspectRatio = (p11 / p00) as f32;
    constants.depthInverted = Boolean::eTrue;
    constants.cameraMotionIncluded = Boolean::eTrue;
    constants.motionVectors3D = Boolean::eFalse;
    constants.reset = if reset { Boolean::eTrue } else { Boolean::eFalse };
    constants.orthographicProjection = Boolean::eFalse;
    constants.motionVectorsDilated = Boolean::eFalse;
    constants.motionVectorsJittered = Boolean::eFalse;
    Some(constants)
}

#[cfg(test)]
mod tests {
    use super::*;

    // Trace-1 frame 484, camera-motion pass cb0 c2..c5 and c6..c9.
    const VIEW_PROJ: [f32; 16] = [
        1.3532783, -0.022758624, -0.0000034472132, 0.082739115,
        0.0, -2.3986945, 0.000004716459, -0.11320322,
        -0.11308623, -0.27234748, -0.000041252046, 0.9901208,
        0.00013173443, 478.66696, 0.24921432, 19.108137,
    ];
    const PREV_VIEW_PROJ: [f32; 16] = [
        1.3532784, -0.022758165, -0.000003447144, 0.08273745,
        0.0, -2.3986945, 0.0000047164585, -0.11320321,
        -0.11308398, -0.27234748, -0.000041252053, 0.990121,
        0.00012991321, 478.64352, 0.24921037, 19.202627,
    ];

    fn camera(view_proj: [f32; 16], prev_view_proj: [f32; 16]) -> CameraConstants {
        CameraConstants { view_proj, prev_view_proj, camera_pos: [0.0; 3], near: 0.25, far: 6000.0 }
    }

    fn apply(m: &Matrix, v: [f64; 4]) -> [f64; 4] {
        std::array::from_fn(|row| (0..4).map(|k| m[row][k] * v[k]).sum())
    }

    fn apply_streamline(m: &float4x4, v: [f64; 4]) -> [f64; 4] {
        let rows = m.row.map(|r| [r.x as f64, r.y as f64, r.z as f64, r.w as f64]);
        std::array::from_fn(|column| (0..4).map(|k| v[k] * rows[k][column]).sum())
    }

    fn divide(v: [f64; 4]) -> [f64; 3] {
        [v[0] / v[3], v[1] / v[3], v[2] / v[3]]
    }

    fn normalized(v: [f64; 3]) -> [f64; 3] {
        let l = length(v);
        [v[0] / l, v[1] / l, v[2] / l]
    }

    #[test]
    fn clip_to_prev_clip_reprojects_a_static_point() {
        let constants = build_constants(&camera(VIEW_PROJ, PREV_VIEW_PROJ), [0.0; 2], 1600, 900, false).unwrap();
        let current = unflip_y(&from_unity_registers(&VIEW_PROJ));
        let previous = unflip_y(&from_unity_registers(&PREV_VIEW_PROJ));
        assert!(constants.cameraUp.y > 0.9, "{:?}", constants.cameraUp.y);
        // About 20 m out, off centre.
        let world = apply(&invert(&current).unwrap(), [0.3, -0.2, 0.0125, 1.0]);
        let expected = divide(apply(&previous, world));
        let got = divide(apply_streamline(&constants.clipToPrevClip, apply(&current, world)));
        assert!(expected[2] > 0.0 && expected[2] < 1.0, "{expected:?}");
        for i in 0..3 {
            assert!((got[i] - expected[i]).abs() < 1e-4 * expected[i].abs().max(1.0), "{got:?} vs {expected:?}");
        }
        let back = divide(apply_streamline(&constants.prevClipToClip, apply(&previous, world)));
        let clip = divide(apply(&current, world));
        for i in 0..3 {
            assert!((back[i] - clip[i]).abs() < 1e-4 * clip[i].abs().max(1.0), "{back:?} vs {clip:?}");
        }
    }

    #[test]
    fn unchanged_camera_keeps_depth() {
        let constants = build_constants(&camera(VIEW_PROJ, VIEW_PROJ), [0.0; 2], 1600, 900, false).unwrap();
        for b in [0.0, 0.0125, 0.5, 1.0] {
            for m in [&constants.clipToPrevClip, &constants.prevClipToClip] {
                let got = divide(apply_streamline(m, [0.1, -0.4, b, 1.0]));
                assert!((got[2] - b).abs() < 1e-5, "{b} -> {got:?}");
            }
        }
    }

    #[test]
    fn flipped_texture_rows_match_the_unflipped_matrices() {
        let height = 900.0;
        let constants = build_constants(&camera(VIEW_PROJ, PREV_VIEW_PROJ), [0.0; 2], 1600, height as u32, false).unwrap();
        let current = from_unity_registers(&VIEW_PROJ);
        let previous = from_unity_registers(&PREV_VIEW_PROJ);
        let world = apply(&invert(&current).unwrap(), [0.3, -0.2, 0.0125, 1.0]);
        let row_of = |m: &Matrix| (1.0 - divide(apply(m, world))[1]) * 0.5 * height;
        // The game writes row_of(flipped); fg_flip.hlsl moves pixel row y to H-1-y.
        let upright_row = height - row_of(&current);
        assert!((row_of(&unflip_y(&current)) - upright_row).abs() < 1e-6, "{upright_row}");
        let clip = divide(apply(&current, world));
        let upright_clip = [clip[0], 1.0 - 2.0 * upright_row / height, clip[2], 1.0];
        let reprojected = divide(apply_streamline(&constants.clipToPrevClip, upright_clip));
        let previous_row = (1.0 - reprojected[1]) * 0.5 * height;
        assert!((previous_row - (height - row_of(&previous))).abs() < 0.05, "{previous_row}");
        // Game motion is prev - cur in flipped rows; the shader negates it.
        let flipped_motion = row_of(&previous) - row_of(&current);
        assert!(flipped_motion.abs() > 0.01 && (upright_row - flipped_motion - previous_row).abs() < 0.05, "{flipped_motion}");
    }

    #[test]
    fn jitter_y_follows_the_flip() {
        let unflip = |mut registers: [f32; 16]| {
            for i in [1, 5, 9, 13] {
                registers[i] = -registers[i];
            }
            registers
        };
        let jitter = [0.25, 0.4];
        let flipped = build_constants(&camera(VIEW_PROJ, PREV_VIEW_PROJ), jitter, 1600, 900, false).unwrap();
        let upright = build_constants(&camera(unflip(VIEW_PROJ), unflip(PREV_VIEW_PROJ)), jitter, 1600, 900, false).unwrap();
        assert!(y_flipped(&VIEW_PROJ) && !y_flipped(&unflip(VIEW_PROJ)));
        assert_eq!((flipped.jitterOffset.x, flipped.jitterOffset.y), (0.25, -0.4));
        assert_eq!((upright.jitterOffset.x, upright.jitterOffset.y), (0.25, 0.4));
        assert_eq!(flipped.clipToPrevClip, upright.clipToPrevClip);
    }

    #[test]
    fn trace_matrices_are_y_flipped_until_unflipped() {
        let current = from_unity_registers(&VIEW_PROJ);
        assert!(is_y_flipped(&current) && is_y_flipped(&from_unity_registers(&PREV_VIEW_PROJ)));
        let fixed = unflip_y(&current);
        assert!(!is_y_flipped(&fixed));
        let row = |r: usize| [fixed[r][0], fixed[r][1], fixed[r][2]];
        let up = normalized(row(1));
        let expected = normalized(cross(row(3), row(0)));
        assert!(up[1] > 0.9, "{up:?}");
        for i in 0..3 {
            assert!((up[i] - expected[i]).abs() < 1e-3, "{up:?} vs {expected:?}");
        }
    }
}

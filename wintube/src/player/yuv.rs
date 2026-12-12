use slint::{Rgb8Pixel, SharedPixelBuffer};

/// Pure-Rust BT.709 YUV 4:2:0 (I420) -> packed RGB8 converter written from scratch.
/// Uses fixed-point integer math for high throughput without external libraries.
pub fn i420_to_rgb8_buffer(
    width: usize,
    height: usize,
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
) -> SharedPixelBuffer<Rgb8Pixel> {
    let mut buffer = SharedPixelBuffer::<Rgb8Pixel>::new(width as u32, height as u32);
    let dst = buffer.make_mut_bytes();
    let chroma_w = (width + 1) / 2;

    for row in 0..height {
        let y_row_off = row * width;
        let c_row_off = (row >> 1) * chroma_w;
        let dst_row_off = row * width * 3;

        for col in 0..width {
            let y_idx = y_row_off + col;
            let c_idx = c_row_off + (col >> 1);
            if y_idx >= y_plane.len() || c_idx >= u_plane.len() || c_idx >= v_plane.len() {
                continue;
            }

            let y = (y_plane[y_idx] as i32 - 16).max(0);
            let u = u_plane[c_idx] as i32 - 128;
            let v = v_plane[c_idx] as i32 - 128;

            // BT.709 integer coefficients (scaled by 256)
            let c = 298 * y;
            let r = (c + 459 * v + 128) >> 8;
            let g = (c - 55 * u - 136 * v + 128) >> 8;
            let b = (c + 541 * u + 128) >> 8;

            let px = dst_row_off + col * 3;
            dst[px] = r.clamp(0, 255) as u8;
            dst[px + 1] = g.clamp(0, 255) as u8;
            dst[px + 2] = b.clamp(0, 255) as u8;
        }
    }

    buffer
}

/// Ultra-fast 8x8 grid sampler computing dominant ambient RGB color directly from raw YUV frame.
pub fn sample_ambient_rgb(
    width: usize,
    height: usize,
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
) -> (u8, u8, u8) {
    if width < 8 || height < 8 {
        return (225, 29, 72);
    }
    let chroma_w = (width + 1) / 2;
    let step_x = (width / 8).max(1);
    let step_y = (height / 8).max(1);

    let mut sum_r: i64 = 0;
    let mut sum_g: i64 = 0;
    let mut sum_b: i64 = 0;
    let mut count: i64 = 0;

    let mut row = step_y / 2;
    while row < height {
        let mut col = step_x / 2;
        while col < width {
            let y_idx = row * width + col;
            let c_idx = (row >> 1) * chroma_w + (col >> 1);
            if y_idx < y_plane.len() && c_idx < u_plane.len() && c_idx < v_plane.len() {
                let y = (y_plane[y_idx] as i32 - 16).max(0);
                let u = u_plane[c_idx] as i32 - 128;
                let v = v_plane[c_idx] as i32 - 128;
                let c = 298 * y;
                sum_r += ((c + 459 * v + 128) >> 8).clamp(0, 255) as i64;
                sum_g += ((c - 55 * u - 136 * v + 128) >> 8).clamp(0, 255) as i64;
                sum_b += ((c + 541 * u + 128) >> 8).clamp(0, 255) as i64;
                count += 1;
            }
            col += step_x;
        }
        row += step_y;
    }

    if count == 0 {
        return (225, 29, 72);
    }
    // Gently lift luminance floor so dark scenes still emit a subtle cinematic halo
    let r = ((sum_r / count) as u8).max(28);
    let g = ((sum_g / count) as u8).max(28);
    let b = ((sum_b / count) as u8).max(36);
    (r, g, b)
}

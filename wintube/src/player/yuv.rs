use slint::{Rgba8Pixel, SharedPixelBuffer};

const fn build_y_lut() -> [i32; 256] {
    let mut lut = [0i32; 256];
    let mut i = 0usize;
    while i < 256 {
        let y = (i as i32) - 16;
        lut[i] = if y > 0 { 298 * y + 128 } else { 128 };
        i += 1;
    }
    lut
}

const fn build_scaled_chroma_lut(coeff: i32) -> [i32; 256] {
    let mut lut = [0i32; 256];
    let mut i = 0usize;
    while i < 256 {
        lut[i] = coeff * ((i as i32) - 128);
        i += 1;
    }
    lut
}

// Precomputed BT.709 integer lookup tables (scaled by 256)
static Y_LUT: [i32; 256] = build_y_lut();
static RV_LUT: [i32; 256] = build_scaled_chroma_lut(459);
static GU_LUT: [i32; 256] = build_scaled_chroma_lut(-55);
static GV_LUT: [i32; 256] = build_scaled_chroma_lut(-136);
static BU_LUT: [i32; 256] = build_scaled_chroma_lut(541);

#[inline(always)]
fn clamp_u8(v: i32) -> u8 {
    if v <= 0 {
        0
    } else if v >= 255 {
        255
    } else {
        v as u8
    }
}

/// High-speed pure-Rust BT.709 YUV 4:2:0 (I420) -> packed RGBA8 converter.
/// - Outputs RGBA8 directly so Slint/FemtoVG uploads to OpenGL with zero UI-thread RGB->RGBA expansion
/// - Processes 2x2 pixel blocks sharing a single (U, V) lookup with pre-sliced rows (zero inner bounds checks)
/// - Automatically 2x2 downscales frames taller than 720px to match the player viewport at 4x higher throughput
pub fn i420_to_rgba8_buffer(
    width: usize,
    height: usize,
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
) -> SharedPixelBuffer<Rgba8Pixel> {
    if width < 2 || height < 2 {
        return SharedPixelBuffer::<Rgba8Pixel>::new(1, 1);
    }

    let chroma_w = (width + 1) / 2;
    let chroma_h = (height + 1) / 2;
    if y_plane.len() < width * height
        || u_plane.len() < chroma_w * chroma_h
        || v_plane.len() < chroma_w * chroma_h
    {
        return i420_to_rgba8_fallback(width, height, y_plane, u_plane, v_plane);
    }

    // For >720p streams (e.g., 1080p), 2x2 downsample during conversion (960x540 > 480px viewport)
    // to cut CPU conversion + OpenGL texture upload bandwidth by 4x.
    if height > 720 {
        let out_w = width / 2;
        let out_h = height / 2;
        let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(out_w as u32, out_h as u32);
        let dst = buffer.make_mut_bytes();

        for cy in 0..out_h {
            let y_row = &y_plane[(cy * 2) * width..(cy * 2 + 1) * width];
            let u_row = &u_plane[cy * chroma_w..cy * chroma_w + out_w];
            let v_row = &v_plane[cy * chroma_w..cy * chroma_w + out_w];
            let dst_row = &mut dst[cy * out_w * 4..(cy + 1) * out_w * 4];

            for cx in 0..out_w {
                let c = Y_LUT[y_row[cx * 2] as usize];
                let u = u_row[cx] as usize;
                let v = v_row[cx] as usize;

                let rv = RV_LUT[v];
                let g_uv = GU_LUT[u] + GV_LUT[v];
                let bu = BU_LUT[u];

                let px = cx * 4;
                dst_row[px] = clamp_u8((c + rv) >> 8);
                dst_row[px + 1] = clamp_u8((c + g_uv) >> 8);
                dst_row[px + 2] = clamp_u8((c + bu) >> 8);
                dst_row[px + 3] = 255;
            }
        }
        return buffer;
    }

    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width as u32, height as u32);
    let dst = buffer.make_mut_bytes();
    let pairs_x = width / 2;
    let pairs_y = height / 2;
    let stride = width * 4;

    for cy in 0..pairs_y {
        let y0_row = &y_plane[(cy * 2) * width..(cy * 2 + 1) * width];
        let y1_row = &y_plane[(cy * 2 + 1) * width..(cy * 2 + 2) * width];
        let u_row = &u_plane[cy * chroma_w..cy * chroma_w + pairs_x];
        let v_row = &v_plane[cy * chroma_w..cy * chroma_w + pairs_x];

        let (top_half, bot_half) =
            dst[(cy * 2) * stride..(cy * 2 + 2) * stride].split_at_mut(stride);

        for cx in 0..pairs_x {
            let u = u_row[cx] as usize;
            let v = v_row[cx] as usize;
            let rv = RV_LUT[v];
            let g_uv = GU_LUT[u] + GV_LUT[v];
            let bu = BU_LUT[u];

            let x0 = cx * 2;
            let px0 = x0 * 4;

            let c00 = Y_LUT[y0_row[x0] as usize];
            top_half[px0] = clamp_u8((c00 + rv) >> 8);
            top_half[px0 + 1] = clamp_u8((c00 + g_uv) >> 8);
            top_half[px0 + 2] = clamp_u8((c00 + bu) >> 8);
            top_half[px0 + 3] = 255;

            let c01 = Y_LUT[y0_row[x0 + 1] as usize];
            top_half[px0 + 4] = clamp_u8((c01 + rv) >> 8);
            top_half[px0 + 5] = clamp_u8((c01 + g_uv) >> 8);
            top_half[px0 + 6] = clamp_u8((c01 + bu) >> 8);
            top_half[px0 + 7] = 255;

            let c10 = Y_LUT[y1_row[x0] as usize];
            bot_half[px0] = clamp_u8((c10 + rv) >> 8);
            bot_half[px0 + 1] = clamp_u8((c10 + g_uv) >> 8);
            bot_half[px0 + 2] = clamp_u8((c10 + bu) >> 8);
            bot_half[px0 + 3] = 255;

            let c11 = Y_LUT[y1_row[x0 + 1] as usize];
            bot_half[px0 + 4] = clamp_u8((c11 + rv) >> 8);
            bot_half[px0 + 5] = clamp_u8((c11 + g_uv) >> 8);
            bot_half[px0 + 6] = clamp_u8((c11 + bu) >> 8);
            bot_half[px0 + 7] = 255;
        }
    }

    buffer
}

fn i420_to_rgba8_fallback(
    width: usize,
    height: usize,
    y_plane: &[u8],
    u_plane: &[u8],
    v_plane: &[u8],
) -> SharedPixelBuffer<Rgba8Pixel> {
    let mut buffer = SharedPixelBuffer::<Rgba8Pixel>::new(width as u32, height as u32);
    let dst = buffer.make_mut_bytes();
    let chroma_w = (width + 1) / 2;

    for row in 0..height {
        let y_row_off = row * width;
        let c_row_off = (row >> 1) * chroma_w;
        let dst_row_off = row * width * 4;

        for col in 0..width {
            let y_idx = y_row_off + col;
            let c_idx = c_row_off + (col >> 1);
            if y_idx >= y_plane.len() || c_idx >= u_plane.len() || c_idx >= v_plane.len() {
                continue;
            }
            let c = Y_LUT[y_plane[y_idx] as usize];
            let u = u_plane[c_idx] as usize;
            let v = v_plane[c_idx] as usize;
            let px = dst_row_off + col * 4;
            dst[px] = clamp_u8((c + RV_LUT[v]) >> 8);
            dst[px + 1] = clamp_u8((c + GU_LUT[u] + GV_LUT[v]) >> 8);
            dst[px + 2] = clamp_u8((c + BU_LUT[u]) >> 8);
            dst[px + 3] = 255;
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
                let c = Y_LUT[y_plane[y_idx] as usize];
                let u = u_plane[c_idx] as usize;
                let v = v_plane[c_idx] as usize;
                sum_r += clamp_u8((c + RV_LUT[v]) >> 8) as i64;
                sum_g += clamp_u8((c + GU_LUT[u] + GV_LUT[v]) >> 8) as i64;
                sum_b += clamp_u8((c + BU_LUT[u]) >> 8) as i64;
                count += 1;
            }
            col += step_x;
        }
        row += step_y;
    }

    if count == 0 {
        return (225, 29, 72);
    }
    let r = ((sum_r / count) as u8).max(28);
    let g = ((sum_g / count) as u8).max(28);
    let b = ((sum_b / count) as u8).max(36);
    (r, g, b)
}

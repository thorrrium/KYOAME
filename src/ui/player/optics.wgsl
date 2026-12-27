@group(0) @binding(0) var<uniform> data: array<vec4<f32>, 28>;
@group(0) @binding(1) var atlas: texture_2d<f32>;

struct Vertex {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
}

@vertex
fn vertex(@builtin(vertex_index) index: u32) -> Vertex {
    let corners = array<vec2<f32>, 3>(vec2(0.0, 0.0), vec2(2.0, 0.0), vec2(0.0, 2.0));
    let uv = corners[index];
    return Vertex(vec4(2.0 * uv.x - 1.0, 1.0 - 2.0 * uv.y, 0.0, 1.0), uv);
}

fn hash(seed: u32) -> u32 {
    var n = seed;
    n = (n ^ (n >> 16u)) * 0x7feb352du;
    n = (n ^ (n >> 15u)) * 0x846ca68bu;
    return n ^ (n >> 16u);
}

fn noise(seed: u32) -> f32 {
    return f32(hash(seed) & 65535u) / 65536.0;
}

fn glyph(index: u32, uv: vec2<f32>) -> f32 {
    if any(uv < vec2(0.0)) || any(uv >= vec2(1.0)) {
        return 0.0;
    }
    let origin = vec2<u32>(index % 16u, index / 16u) * 18u;
    return textureLoad(atlas, vec2<i32>(origin + vec2<u32>(uv * 18.0)), 0).r;
}

fn pooled(index: u32) -> u32 {
    return u32(data[11].z) + index % max(1u, u32(data[11].w));
}

fn engineering_grid(color: vec3<f32>, pixel: vec2<f32>) -> vec3<f32> {
    let pitch = max(16.0, data[7].y);
    let sub = pitch * 0.25;
    let g_alpha = data[7].z * 0.48;
    let mono = data[7].w > 0.5;
    let ink = data[2].rgb;
    let accent = data[3].rgb;
    let major_color = select(accent, ink, mono);

    var out = color;

    let sub_mod = min(pixel.x % sub, pixel.y % sub);
    if sub_mod < 1.0 {
        out = mix(out, ink, clamp(g_alpha * 0.24, 0.0, 0.95));
    }

    let major_mod = min(pixel.x % pitch, pixel.y % pitch);
    if major_mod < 1.0 {
        out = mix(out, major_color, clamp(g_alpha * 0.52, 0.0, 0.95));
    }

    let nearest = round(pixel / pitch) * pitch;
    let cursor = data[8].xy;
    let dist_cursor = length(nearest - cursor);
    let near = clamp(1.0 - dist_cursor / 210.0, 0.0, 1.0);
    let tick = select(2.5, 3.0 + near * 3.2, near > 0.12);
    let delta = abs(pixel - nearest);
    let on_cross = (delta.x <= tick && delta.y < 0.8) || (delta.y <= tick && delta.x < 0.8);
    if on_cross {
        let cross_color = select(ink, accent, near > 0.12);
        let cross_alpha = select(g_alpha * 0.85, min(0.95, g_alpha + near * 0.68), near > 0.12);
        out = mix(out, cross_color, clamp(cross_alpha, 0.0, 0.95));
    }
    return out;
}

fn spectrum(color: vec3<f32>, pixel: vec2<f32>, uv: vec2<f32>) -> vec3<f32> {
    let depth = data[0].y * data[8].z;
    let count = u32(data[9].x);
    let y = data[0].y - pixel.y;
    if count == 0u || y >= depth || depth <= 0.0 {
        return color;
    }
    let x = uv.x * f32(count);
    let index = min(u32(x), count - 1u);
    let level = data[12u + index / 4u][index % 4u];
    let cell = floor(y / 18.0);
    let cells = round(level * max(1.0, floor(depth / 18.0)));
    if cell >= cells {
        return color;
    }
    let ratio = y / depth;
    let tint = select(select(data[3].rgb, data[4].rgb, ratio > 0.6), data[6].rgb, ratio > 0.82);
    if data[9].y > 0.5 {
        let sample = glyph(pooled(hash(index * 19u + u32(cell) * 3u + u32(data[0].w * 11.0))),
            vec2((fract(x) - 0.5) * max(1.0, data[0].x / f32(count) / 18.0) + 0.5,
                1.0 - fract(y / 18.0)));
        return mix(color, tint, sample * 0.5);
    }
    if abs(fract(x) - 0.5) > 0.41 || fract(y / 18.0) > 0.83 {
        return color;
    }
    return mix(color, select(tint, data[5].rgb, cell + 1.0 == cells), 0.5);
}

fn cloud_sample(point: vec2<f32>) -> f32 {
    let cell = vec2<i32>(floor(point));
    let f = fract(point);
    let fade = f * f * (3.0 - 2.0 * f);
    let seed = bitcast<u32>(cell.x) * 1999u + bitcast<u32>(cell.y) * 6823u;
    return mix(
        mix(noise(seed), noise(seed + 1999u), fade.x),
        mix(noise(seed + 6823u), noise(seed + 8822u), fade.x),
        fade.y);
}

fn focus_fog(uv: vec2<f32>) -> vec3<f32> {
    let time = data[0].w;
    let bass = data[7].z;
    let aspect = max(0.7, data[0].x / max(data[0].y, 1.0));
    let q = uv * vec2(aspect, 1.0);
    let p = vec2(q.x - time * 0.025, q.y + time * 0.014);
    let cloud = cloud_sample(p * 2.3) * 0.61
        + cloud_sample(p * 5.05 + vec2(6.1, 2.6)) * 0.27
        + cloud_sample(p * 10.7 - vec2(time * 0.013, 1.2)) * 0.12;
    let vignette = 1.0 - smoothstep(0.23, 0.86, length((uv - 0.5) * vec2(0.88, 1.0)));
    let drift = smoothstep(0.22, 0.83, cloud + 0.16 * bass);
    return vec3(0.028, 0.032, 0.056)
        + data[3].rgb * drift * vignette * data[7].y * (0.27 + 0.19 * bass);
}

fn light_rays(uv: vec2<f32>, time: f32) -> f32 {
    let origin = vec2(0.16, -0.18);
    let delta = uv - origin;
    let angle = atan2(delta.y, delta.x);
    let dist = length(delta);
    let wave = 0.5 + 0.5 * sin(angle * 11.0 + time * 0.18);
    let wave2 = 0.5 + 0.5 * sin(angle * 5.0 - time * 0.09);
    let beam = pow(wave * 0.65 + wave2 * 0.35, 2.6);
    let falloff = (1.0 - smoothstep(0.08, 1.25, dist)) * (1.0 - smoothstep(0.0, 0.94, uv.y));
    return beam * falloff * 0.14;
}

fn paper_creases(color: vec3<f32>, uv: vec2<f32>, pixel: vec2<f32>) -> vec3<f32> {
    var out = color;
    let vx = abs(pixel.x - data[0].x * 0.50);
    let vx2 = abs(pixel.x - data[0].x * 0.22);
    let hy = abs(pixel.y - data[0].y * 0.44);
    let fold_v = exp(-vx * 0.28) * 0.085;
    let fold_v2 = exp(-vx2 * 0.36) * 0.045;
    let fold_h = exp(-hy * 0.26) * 0.075;
    let ridge_v = select(0.0, 0.058, pixel.x > data[0].x * 0.50 && vx < 1.5);
    let ridge_h = select(0.0, 0.050, pixel.y > data[0].y * 0.44 && hy < 1.5);
    let shade = fold_v + fold_v2 + fold_h;
    out = out * (1.0 - shade) + vec3(ridge_v + ridge_h);
    let edge = smoothstep(0.45, 1.05, length((uv - 0.5) * 1.65));
    return out * (1.0 - edge * 0.065);
}

@fragment
fn background(input: Vertex) -> @location(0) vec4<f32> {
    if data[7].x < 0.0 {
        return vec4(focus_fog(input.uv), 1.0);
    }
    let pixel = input.uv * data[0].xy;
    let is_light = data[10].w > 0.5;
    let rays_on = data[11].x > 0.5;
    let creases_on = data[11].y > 0.5;
    var color = data[1].rgb;

    // Subtle atmospheric horizon depth veil matching ARISETSU-G.
    let horizon = smoothstep(0.55, 1.0, input.uv.y);
    let veil_tint = select(vec3(0.0), vec3(0.059, 0.094, 0.149), is_light);
    color = mix(color, veil_tint, horizon * select(0.26, 0.05, is_light));

    // Volumetric diagonal light shafts (dark mode) + cursor-following overhead ambient spotlight.
    if !is_light && rays_on {
        color = color + data[3].rgb * light_rays(input.uv, data[0].w);
    }
    let spot_dist = length(pixel - data[8].xy);
    let spot = pow(clamp(1.0 - spot_dist / 440.0, 0.0, 1.0), 1.8);
    color = color + data[3].rgb * spot * select(0.09, 0.03, is_light);

    // Calibrated engineering drafting grid with cursor-lit registration crosshairs.
    if data[7].x > 0.5 && data[7].z > 0.0 {
        color = engineering_grid(color, pixel);
    }

    if is_light && creases_on {
        color = paper_creases(color, input.uv, pixel);
    }

    color = spectrum(color, pixel, input.uv);
    return vec4(color, 1.0);
}

fn over(under: vec4<f32>, color: vec3<f32>, opacity: f32) -> vec4<f32> {
    let alpha = clamp(opacity, 0.0, 1.0);
    return vec4(color * alpha, alpha) + under * (1.0 - alpha);
}

@fragment
fn overlay(input: Vertex) -> @location(0) vec4<f32> {
    let px = vec2<u32>(input.uv * data[0].xy * data[0].z);
    let time = data[0].w;
    let is_light = data[10].w > 0.5;
    let noir = vec3(0.0);
    var result = vec4(0.0);

    // Theme-tinted subtle scanlines matching ARISETSU-G (~5.5% dark, ~4% light at scan=1.0).
    let scan = data[9].z;
    if scan > 0.0 && px.y % 3u == 0u {
        let scan_tint = select(mix(noir, data[3].rgb, 0.20), noir, is_light);
        let scan_alpha = scan * select(0.55, 0.40, is_light);
        result = over(result, scan_tint, scan_alpha);
    }

    // Reworked ARISETSU-G noise system: 0=Off, 1=Snow, 2=Film, 3=Both.
    let mode = u32(round(data[9].w));
    let intensity = data[10].y;
    if mode > 0u && intensity > 0.0 {
        let aspect = max(0.5, data[0].x / max(data[0].y, 1.0));
        let grid_h = 180.0;
        let grid_w = round(grid_h * aspect);
        let cell = vec2<u32>(input.uv * vec2(grid_w, grid_h));
        let frame = u32(time * 10.5);

        if mode == 2u || mode == 3u {
            let v = noise(cell.x * 181u + cell.y * 2399u + frame * 4099u);
            if is_light {
                let dark_v = max(0.0, (v - 0.52) * 2.08);
                let k = select(1.25, 0.90, mode == 3u);
                result = over(result, vec3(0.08, 0.09, 0.12), intensity * k * dark_v);
            } else {
                let k = select(1.15, 0.85, mode == 3u);
                result = over(result, vec3(v), intensity * k * (0.45 + 0.55 * v));
            }
            // Occasional 1px vertical analog micro-scratch.
            if noise(frame * 313u + 7u) > 0.82 {
                let scratch_x = hash(frame * 97u + 13u) % u32(max(grid_w, 1.0));
                if cell.x == scratch_x {
                    let scratch_col = select(vec3(1.0), vec3(0.08), is_light);
                    result = over(result, scratch_col, intensity * 1.4);
                }
            }
        }

        if mode == 1u {
            let r = noise(cell.x * 353u + cell.y * 4127u + frame * 7919u);
            if r > 0.89 {
                let fleck = select(vec3(0.96), vec3(0.14), is_light);
                result = over(result, fleck, intensity * 1.65);
            } else if r < 0.06 {
                let fleck = select(vec3(0.05), vec3(0.47), is_light);
                result = over(result, fleck, intensity * 1.15);
            }
        }

        if mode == 1u || mode == 3u {
            // Drifting CRT snow particles in 24x24 virtual tiles.
            let tile = cell / 24u;
            let local = cell % 24u;
            let tseed = tile.x * 743u + tile.y * 37897u + 19u;
            let speed = max(0.2, data[8].w);
            let drift_y = u32(f32(hash(tseed) % 24u) + time * (4.0 + noise(tseed + 1u) * 8.0) * speed) % 24u;
            let sway = i32(round(sin(time * 0.9 + noise(tseed + 2u) * 6.2831853) * 2.0));
            let base_x = i32(hash(tseed + 3u) % 24u);
            let drift_x = u32(((base_x + sway) % 24 + 24) % 24);
            let large = noise(tseed + 4u) > 0.72;
            let dx = i32(local.x) - i32(drift_x);
            let dy = i32(local.y) - i32(drift_y);
            let hit = (dx == 0 && dy == 0) || (large && dx >= 0 && dx <= 1 && dy >= 0 && dy <= 1);
            if hit {
                let snow_col = select(vec3(0.95, 0.97, 1.0), vec3(0.08, 0.09, 0.11), is_light);
                result = over(result, snow_col, intensity * 1.85);
            }
        }
    }

    // Soft radial vignette.
    if data[10].x > 0.5 {
        let radius = length((input.uv - 0.5) * 2.0);
        let vig_strength = select(0.38, 0.15, is_light);
        result = over(result, noir, vig_strength * smoothstep(0.55, 1.25, radius));
    }

    // Transition glitch burst.
    let glitch = data[10].z;
    if glitch > 0.0 {
        let stripe = px.y / 7u;
        let seed = stripe * 1499u + u32(time * 42.0) * 811u;
        let flicker = noise(seed);
        let tint = mix(data[3].rgb, data[4].rgb, noise(seed + 2u));
        let sweep = step(noise(seed + 1u), input.uv.x);
        result = over(result, tint, glitch * (0.035 + step(0.84, flicker) * sweep * 0.19));
    }
    return result;
}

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
    return u32(data[8].y) + index % max(1u, u32(data[8].z));
}

fn grid(pixel: vec2<f32>, uv: vec2<f32>) -> f32 {
    let major = min(pixel.x % 120.0, pixel.y % 120.0);
    let minor = min(pixel.x % 24.0, pixel.y % 24.0);
    let offset = abs((pixel + 60.0) % 120.0 - 60.0);
    let marker = max(offset.x, offset.y) < 4.0 && min(offset.x, offset.y) < 0.7;
    let mask = 0.35 + 0.65 * min(1.0, length(uv - 0.5) * 1.5);
    return max(select(0.0, 0.12, minor < 0.75),
        max(select(0.0, 0.43, major < 0.9), select(0.0, 0.85, marker))) * mask;
}

fn rain(color: vec3<f32>, pixel: vec2<f32>, uv: vec2<f32>) -> vec3<f32> {
    let column = u32(pixel.x / 19.0);
    let seed = column * 19u + 67u;
    if noise(seed) > data[7].y {
        return color;
    }
    let time = data[0].w;
    let depth = noise(seed + 11u);
    let cell = mix(15.0, 20.0, depth);
    let trail = data[7].w;
    let route = data[0].y + trail * cell + 32.0;
    let rate = data[8].x * mix(12.0, 37.0, depth);
    let head = (noise(seed + 27u) * route + rate * time) % route;
    let along = (head - pixel.y) / cell;
    if along < 0.0 || along >= trail {
        return color;
    }
    let drift = sin(time * 0.27 + noise(seed + 5u) * 7.0) * 4.0;
    let x = (pixel.x % 19.0 - drift - 9.5) / 16.0 + 0.5;
    let sample = glyph(pooled(hash(seed + 3u * u32(along) + u32(head / cell))),
        vec2(x, 1.0 - fract(along)));
    let hue = noise(seed + 108u);
    let tint = select(select(data[3].rgb, data[4].rgb, hue < 0.27), data[6].rgb, hue < 0.07);
    let head_cell = along < 1.0;
    let edge = 0.42 + abs(uv.x - 0.5) * 1.16;
    let strength = select(0.40, 0.90, head_cell) * pow(1.0 - along / trail, 0.78)
        * edge * mix(0.4, 1.0, depth) * data[7].z;
    return mix(color, select(tint, data[5].rgb, head_cell), sample * strength);
}

fn spectrum(color: vec3<f32>, pixel: vec2<f32>, uv: vec2<f32>) -> vec3<f32> {
    let depth = data[0].y * data[8].w;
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
    let origin = vec2(0.76, -0.18);
    let delta = uv - origin;
    let angle = atan2(delta.y, delta.x);
    let dist = length(delta);
    let wave = 0.5 + 0.5 * sin(angle * 11.0 + time * 0.22);
    let wave2 = 0.5 + 0.5 * sin(angle * 5.0 - time * 0.11);
    let beam = pow(wave * 0.65 + wave2 * 0.35, 2.6);
    let falloff = (1.0 - smoothstep(0.10, 1.15, dist)) * (1.0 - smoothstep(0.0, 0.92, uv.y));
    return beam * falloff * 0.13;
}

fn paper_creases(color: vec3<f32>, uv: vec2<f32>, pixel: vec2<f32>) -> vec3<f32> {
    var out = color;
    let vx = abs(pixel.x - data[0].x * 0.50);
    let vx2 = abs(pixel.x - data[0].x * 0.22);
    let hy = abs(pixel.y - data[0].y * 0.44);
    let fold_v = exp(-vx * 0.28) * 0.085;
    let fold_v2 = exp(-vx2 * 0.36) * 0.045;
    let fold_h = exp(-hy * 0.26) * 0.075;
    let ridge_v = select(0.0, 0.055, pixel.x > data[0].x * 0.50 && vx < 1.5);
    let ridge_h = select(0.0, 0.050, pixel.y > data[0].y * 0.44 && hy < 1.5);
    let shade = (fold_v + fold_v2 + fold_h);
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
    let is_light = data[11].x > 0.5;
    let rays_on = data[11].y > 0.5;
    let creases_on = data[11].z > 0.5;
    var color = data[1].rgb;
    if !is_light && rays_on {
        color = color + data[3].rgb * light_rays(input.uv, data[0].w);
    }
    if data[7].x > 0.5 {
        let grid_alpha = select(1.0, 0.55, is_light);
        color = mix(color, data[2].rgb, grid(pixel, input.uv) * grid_alpha);
    }
    if is_light && creases_on {
        color = paper_creases(color, input.uv, pixel);
    }
    if data[7].z > 0.0 {
        color = rain(color, pixel, input.uv);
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
    let noir = vec3(0.0);
    let white = vec3(1.0);
    var result = vec4(0.0);
    if data[9].z > 0.0 && px.y % 3u == 0u {
        result = over(result, noir, data[9].z);
    }
    if data[9].w > 0.0 {
        let grain = noise(px.x * 181u + px.y * 2399u + u32(time * 12.0) * 4099u);
        result = over(result, vec3(grain), data[9].w);
    }
    if data[10].x > 0.5 {
        let radius = length((input.uv - 0.5) * 2.0);
        let vig_strength = select(0.40, 0.16, data[11].x > 0.5);
        result = over(result, noir, vig_strength * smoothstep(0.55, 1.25, radius));
    }
    if data[10].y > 0.5 {
        let y = fract(time / 13.0) * 1.45 - 0.20;
        let stripe = 1.0 - smoothstep(0.0, 0.06, abs(input.uv.y - y));
        result = over(result, white, 0.10 * stripe);
    }
    let film = data[10].z;
    if film > 0.0 {
        let frame = u32(time * 24.0);
        result = over(result, noir, film * 0.04 * (0.4 + noise(frame + 91u)));
        let width = data[0].x * data[0].z;
        for (var i = 0u; i < 3u; i++) {
            let travel = fract(noise(81u + i) + time * (0.004 + f32(i) * 0.007));
            if abs(f32(px.x) - travel * width) < 0.75 {
                result = over(result, mix(noir, vec3(1.0, 0.95, 0.85), f32(i % 2u)),
                    film * (0.16 + noise(frame + 82u + i) * 0.51));
            }
        }
        let tile = px / 48u;
        let seed = tile.x * 743u + tile.y * 37897u + frame * 821u;
        if noise(seed) < 0.02 + film * 0.07 {
            let point = vec2<u32>(hash(seed + 1u) % 47u, hash(seed + 2u) % 47u);
            let position = vec2<i32>(px % 48u) - vec2<i32>(point);
            if all(abs(position) <= vec2(1)) {
                result = over(result, select(noir, white, noise(seed + 3u) > 0.4), 0.65 * film);
            }
        }
    }
    let glitch = data[10].w;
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

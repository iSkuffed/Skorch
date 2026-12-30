// Drifting clouds from a tiling noise texture (256 lattice cells a side). Every offset arrives
// already wrapped to one tile, so nothing jumps however long the song plays.
//
// In a loop there are two fields of cloud, far apart on the tile, each living for one loop and
// half a loop after the other. Both drift at the true speed, one fades in as the other fades out,
// and each starts over while it cannot be seen. The weights are a sine and a cosine, so the two
// together have the contrast of one: it does not look like a crossfade. Fog set to hardly move
// would be all change then, so most of it is a third field that stays where it is.
uniform sampler2D u_noise;
uniform sampler2D u_mask;
uniform vec2 u_res;
#ifdef SHAPED
uniform vec2 u_extent; // the picture in shorter sides: 1 on the short one
#else
const vec2 u_extent = vec2(1.0); // a square: folded away, so it draws as it always did
#endif
uniform float u_freq;    // lattice cells across the shorter side, first octave
#ifdef LOOPED
uniform vec2 u_off[33];  // drift of each octave, in tiles: 5 of the cloud, 3 and 3 of its warp;
                         // then the same for the second field and the still one
uniform vec3 u_mix;      // the weights of the two fields and the still one; their squares make 1
#else
uniform vec2 u_off[11];  // drift of each octave, in tiles: 5 of the cloud, 3 and 3 of its warp
#endif
uniform float u_turb;
uniform vec2 u_cover;    // the two ends of the cloud's edge
uniform vec4 u_color;    // rgb, opacity
out vec4 o;

// smooth value noise, one fetch
float noise(vec2 tile) {
    vec2 p = tile * 256.0;
    vec2 i = floor(p);
    vec2 f = fract(p);
    f = f * f * (3.0 - 2.0 * f);
    return textureLod(u_noise, (i + f + 0.5) / 256.0, 0.0).r;
}

float fbm(vec2 p, int layer, int first, int octaves) {
    float sum = 0.0, amp = 0.5, total = 0.0, scale = 1.0;
    // turned a little each octave, so the lattice never shows
    mat2 turn = mat2(0.8, 0.6, -0.6, 0.8);
    mat2 r = mat2(1.0);
    for (int i = 0; i < octaves; i++) {
        sum += amp * noise(r * p * scale + u_off[layer + first + i] + float(first + i) * 0.137);
        total += amp;
        amp *= 0.55;
        scale *= 2.0;
        r = turn * r;
    }
    return sum / total;
}

float field(vec2 p, int layer) {
    vec2 warp = vec2(fbm(p, layer, 5, 3), fbm(p, layer, 8, 3)) - 0.5;
    return fbm(p + warp * (0.4 + 1.4 * u_turb) / 256.0, layer, 0, 5);
}

float ign(vec2 p) {
    return fract(52.9829189 * fract(dot(p, vec2(0.06711056, 0.00583715))));
}

void main() {
    vec2 uv = gl_FragCoord.xy / u_res;
    float mask = texture(u_mask, uv).r;
    if (mask <= 0.0) discard;
    // wider than tall, as fog and smoke lie
    vec2 p = uv * u_extent * vec2(1.0, 1.7) * u_freq / 256.0;
    float f = field(p, 0);
#ifdef LOOPED
    f = 0.5 + u_mix.x * (f - 0.5) + u_mix.y * (field(p, 11) - 0.5);
    if (u_mix.z > 0.0) f += u_mix.z * (field(p, 22) - 0.5);
#endif
    float a = smoothstep(u_cover.x, u_cover.y, f) * u_color.a * mask;
    float n = (ign(gl_FragCoord.xy) - 0.5) * step(0.0005, a) / 255.0;
    o = vec4(u_color.rgb * a + n, a);
}

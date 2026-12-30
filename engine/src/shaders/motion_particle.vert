// Every particle is a quad whose place is worked out from its number and the time alone.
// `u_u` is the time wrapped to one period of u_period seconds, 0 to 1, and every rate is a whole
// number of cycles per period, so the wrap cannot be seen and no precision is lost after hours.
//
// The period is 1024 seconds, or the loop (`u_loop`). A loop is short: rounding a slow rate to
// whole cycles of it would stop it or make it race. So in a loop, what rounding would change by
// more than 15% keeps its true speed, lives for one loop from its own moment, and fades at both
// ends; and a wobble gets smaller or larger instead, so that it moves as fast as before.
//
// Places are in shorter sides of the picture, so the picture is `u_extent` of them.
uniform int u_kind; // 0 particles, 1 rain, 2 snow, 3 embers, 4 dust
uniform float u_u;
uniform float u_period;
#ifdef LOOPED
const bool u_loop = true;
#else
const bool u_loop = false;
#endif
uniform float u_side;  // the picture's shorter side, in pixels
#ifdef SHAPED
uniform vec2 u_extent; // the picture in shorter sides: 1 on the short one
#else
const vec2 u_extent = vec2(1.0); // a square: folded away, so it draws as it always did
#endif
uniform float u_size;
uniform float u_speed;
uniform vec2 u_dir;    // particles: direction. rain: (tan of the angle, unused). snow: (wind, 0)
uniform vec4 u_p;      // particles: variation, turbulence, lifetime. rain: streak, depth.
                       // snow: drift. embers: turbulence, lifetime, flicker, brightness
uniform vec4 u_color;  // rgb, opacity

out vec2 v_q;          // place in the quad, in radii
out vec4 v_color;      // premultiplied
out vec3 v_shape;      // x: half length of a streak in radii; y: softness; z: halo

const float TAU = 6.2831853;

uint hash(uint x) {
    x ^= x >> 16u;
    x *= 0x7feb352du;
    x ^= x >> 15u;
    x *= 0x846ca68bu;
    x ^= x >> 16u;
    return x;
}

// numbers 0 to 1 for particle `i`, round `c`
float rnd(uint c, uint salt) {
    return float(hash(uint(gl_InstanceID) * 2749u + c * 92821u + salt * 68917u) >> 8u) / 16777216.0;
}

// the phase of something that comes round `rate` times a second, and which round it is
float cycle(float rate, float start, out uint round_no) {
    float k = max(1.0, floor(rate * u_period + 0.5));
    float x = u_u * k + start;
    float n = floor(x);
    round_no = uint(n) % uint(k);
    return x - n;
}

// a wave that comes round about `rate` times a second
float wave(float rate, float start) {
    float n = rate * u_period;
    float k = floor(n + 0.5);
    float gain = 1.0;
    if (u_loop) {
        k = max(1.0, k);
        gain = min(n / k, 1.25);
    }
    return gain * sin(TAU * fract(u_u * k + start));
}

// whole cycles of a period that a drift of `v` sides a second makes over a span of `span`
float drift(float v, float span) {
    return floor(v * u_period / span + 0.5);
}

// in a loop, whether `rate` times a second survives being rounded to whole cycles of it
bool fits(float rate) {
    float k = max(1.0, floor(rate * u_period + 0.5));
    return abs(k - rate * u_period) <= 0.15 * rate * u_period;
}

// A particle that lives one loop from the moment `start` of it: the seconds since the middle of
// its life. It fades at both ends.
float lived(float start, inout float alpha) {
    float s = fract(u_u + start);
    alpha *= smoothstep(0.0, 0.25, s) * (1.0 - smoothstep(0.75, 1.0, s));
    return (s - 0.5) * u_period;
}

void main() {
    vec2 corner = vec2(float(gl_VertexID & 1), float(gl_VertexID >> 1)) * 2.0 - 1.0;
    vec2 pos = vec2(0.0);
    vec2 axis = vec2(0.0, 1.0); // along the quad's length
    float radius = u_size;
    float alpha = u_color.a;
    vec3 rgb = u_color.rgb;
    float len = 0.0, soft = 0.7, halo = 0.0;
    uint c = 0u;
    vec2 more = u_extent - 1.0; // nothing for a square, which is drawn exactly as it always was

    if (u_kind == 0) {
        float life = u_p.z * (0.7 + 0.6 * rnd(0u, 1u));
        // a whole number of lives to the loop: the speed stays, the life changes
        if (u_loop) life = u_period / max(1.0, floor(u_period / life + 0.5));
        float t = cycle(1.0 / life, rnd(0u, 2u), c);
        float age = t * life;
        float speed = u_speed * (0.6 + 0.8 * rnd(c, 3u));
        vec2 born = vec2(rnd(c, 4u), rnd(c, 5u)) * (1.1 + more) - 0.05;
        // born so that halfway through its life it is anywhere in the picture
        born -= u_dir * u_speed * life * 0.5;
        pos = born + u_dir * speed * age;
        vec2 wobble = vec2(wave(0.11 + 0.1 * rnd(0u, 6u), rnd(0u, 7u)),
                           wave(0.09 + 0.1 * rnd(0u, 8u), rnd(0u, 9u)));
        pos += wobble * u_p.y * 0.03;
        float z = rnd(c, 10u);
        radius *= max(0.15, 1.0 + u_p.x * (z * z * 2.2 - 0.8));
        alpha *= smoothstep(0.0, 0.2, t) * (1.0 - smoothstep(0.65, 1.0, t));
        alpha *= 0.65 + 0.35 * rnd(c, 11u);
    } else if (u_kind == 1) {
        float z = rnd(0u, 1u); // 0 far, 1 near
        float near = mix(1.0, 0.45 + 1.1 * z, u_p.y);
        float streak = u_p.x * near;
        float margin = 0.08;
        float span = 1.0 + 2.0 * margin + u_p.x * 1.6 + more.y;
        float t;
        if (!u_loop || fits(u_speed * near / span)) {
            t = cycle(u_speed * near / span, rnd(0u, 2u), c);
        } else {
            float a = lived(rnd(0u, 2u), alpha);
            t = fract(rnd(0u, 12u) + u_speed * near / span * a);
        }
        float slope = u_dir.x;
        float y = -margin - u_p.x * 1.6 * 0.5 + t * span;
        float reach = abs(slope) * (0.8 + 0.5 * more.y) + 0.05;
        float x = rnd(c, 3u) * (1.0 + 2.0 * reach + more.x) - reach + slope * (y - 0.5 - 0.5 * more.y);
        pos = vec2(x, y);
        axis = normalize(vec2(slope, 1.0));
        radius = 0.0012 * mix(1.0, 0.5 + z, u_p.y);
        len = streak * 0.5;
        alpha *= mix(1.0, 0.35 + 0.85 * z, u_p.y) * (0.75 + 0.25 * rnd(c, 4u));
        soft = 1.0;
    } else if (u_kind == 2) {
        float z = rnd(0u, 1u);
        z *= z; // many far, few near
        float near = 0.55 + 1.2 * z;
        // wider than the largest flake and its wandering, so wrapping is never seen
        float margin = 0.15;
        vec2 span = (1.0 + 2.0 * margin) + more;
        float rate = u_speed * near / span.y * (0.8 + 0.4 * rnd(0u, 2u));
        float wind = u_dir.x * near;
        // where the loop's whole cycles would take it, a second, against where it should go
        vec2 got = vec2(drift(wind, span.x) * span.x,
                        max(1.0, floor(rate * u_period + 0.5)) * span.y) / u_period;
        vec2 want = vec2(wind, rate * span.y);
        float x, y;
        if (!u_loop || length(got - want) <= 0.15 * length(want)) {
            float t = cycle(rate, rnd(0u, 3u), c);
            x = rnd(c, 4u) * span.x + u_u * drift(wind, span.x) * span.x;
            x = fract(x / span.x) * span.x - margin;
            y = -margin + t * span.y;
        } else {
            float a = lived(rnd(0u, 3u), alpha);
            x = fract(rnd(0u, 4u) + wind * a / span.x) * span.x - margin;
            y = fract(rnd(0u, 12u) + rate * a) * span.y - margin;
        }
        float d = u_p.x;
        x += d * (0.028 * wave(0.07 + 0.12 * rnd(0u, 5u), rnd(0u, 6u))
                  + 0.010 * wave(0.3 + 0.2 * rnd(0u, 7u), rnd(0u, 8u)));
        y += d * 0.008 * wave(0.15 + 0.15 * rnd(0u, 9u), rnd(0u, 10u));
        pos = vec2(x, y);
        radius *= 0.6 + 1.7 * z + 0.3 * rnd(0u, 11u);
        // every flake soft-edged, the nearest out of focus
        soft = 0.75 + 0.25 * smoothstep(0.2, 0.8, z);
        alpha *= (0.55 + 0.45 * min(1.0, z * 3.0)) * (1.0 - 0.35 * smoothstep(0.6, 1.0, z));
    } else if (u_kind == 3) {
        float natural = u_p.y * (0.55 + 0.9 * rnd(0u, 1u));
        float life = natural;
        if (u_loop) life = u_period / max(1.0, floor(u_period / natural + 0.5));
        float t = cycle(1.0 / life, rnd(0u, 2u), c);
        float age = t * life;
        float tc = t; // how far through its own life, for its size and colour
        if (u_loop) {
            // one that lives shorter than it would is caught somewhere along its way up, so the
            // loop does not keep them all near where they start
            age += rnd(c, 14u) * max(natural - life, 0.0);
            tc = age / max(natural, life);
        }
        float speed = u_speed * (0.55 + 0.9 * rnd(c, 3u));
        // most start low, some anywhere
        float low = rnd(c, 4u);
        pos = vec2(rnd(c, 5u) * (1.2 + more.x) - 0.1, 1.12 + more.y - low * low * (1.0 + more.y));
        pos.y -= speed * age;
        float k1 = 0.18 + 0.2 * rnd(0u, 6u), k2 = 0.45 + 0.35 * rnd(0u, 7u);
        float sway = (wave(k1, rnd(c, 8u)) * 0.045 + wave(k2, rnd(c, 9u)) * 0.016) * u_p.x;
        pos.x += sway * min(1.0, age * 0.8);
        float turns = floor(k1 * u_period + 0.5);
        if (u_loop) turns = max(1.0, turns);
        float slope = (cos(TAU * fract(u_u * turns + rnd(c, 8u))) * 0.045 * TAU * k1) * u_p.x;
        axis = normalize(vec2(slope, -max(speed, 0.01)));
        radius *= (0.8 + 1.0 * rnd(c, 10u)) * (1.0 - 0.45 * tc);
        len = radius * 0.6 * min(1.0, speed * 8.0);
        float fk = 1.3 + 2.2 * rnd(0u, 11u);
        float f = 0.5 + 0.3 * wave(fk, rnd(c, 12u)) + 0.2 * wave(fk * 2.3, rnd(c, 13u));
        float shine = u_p.w * (1.0 - u_p.z * 0.75 * f);
        // white-hot at first, then its colour, then a dull red
        rgb = mix(mix(rgb, vec3(1.0, 0.96, 0.85), 0.65), rgb, smoothstep(0.0, 0.35, tc));
        rgb = mix(rgb, rgb * vec3(0.75, 0.28, 0.18), smoothstep(0.45, 1.0, tc));
        alpha = shine * smoothstep(0.0, 0.08, t) * (1.0 - smoothstep(0.55, 1.0, t));
        halo = 1.0;
        soft = 0.8;
    } else {
        float margin = 0.1;
        vec2 span = (1.0 + 2.0 * margin) + more;
        float heading = TAU * rnd(0u, 1u);
        float v = u_speed * (0.3 + 1.2 * rnd(0u, 2u));
        vec2 k = vec2(drift(cos(heading) * v, span.x), drift(sin(heading) * v, span.y));
        vec2 from = vec2(rnd(0u, 3u), rnd(0u, 4u));
        vec2 want = vec2(cos(heading), sin(heading)) * v;
        if (!u_loop || length(k * span / u_period - want) <= 0.15 * v) {
            pos = fract(from + fract(u_u * k)) * span - margin;
        } else {
            pos = fract(from + want * lived(rnd(0u, 12u), alpha) / span) * span - margin;
        }
        pos += 0.012 * vec2(wave(0.05 + 0.07 * rnd(0u, 5u), rnd(0u, 6u)),
                            wave(0.05 + 0.07 * rnd(0u, 7u), rnd(0u, 8u)));
        float z = rnd(0u, 9u);
        z = z * z * z;
        radius *= 1.5 + 4.0 * z;
        soft = 0.75 + 0.25 * z;
        float turn = wave(0.06 + 0.14 * rnd(0u, 10u), rnd(0u, 11u));
        alpha *= (0.4 + 0.6 * smoothstep(-0.6, 0.9, turn)) * (1.6 - 1.1 * z);
    }

    // smaller than a pixel and a bit is drawn that big but fainter, so nothing shimmers
    float px = 1.0 / u_side;
    float shown = max(radius, 1.1 * px);
    alpha *= radius / shown;
    if (u_kind != 1) alpha *= radius / shown;

    float reach = halo > 0.0 ? 4.0 : 1.0;
    float half_len = len / shown;
    vec2 q = corner * vec2(reach, reach + half_len);
    vec2 side = vec2(axis.y, -axis.x);
    vec2 p = pos + (side * q.x + axis * q.y) * shown;
    v_q = q;
    v_shape = vec3(half_len, soft, halo);
    alpha = clamp(alpha, 0.0, 1.0);
    v_color = vec4(rgb * alpha, alpha);
    gl_Position = vec4(p / u_extent * 2.0 - 1.0, 0.0, 1.0);
}

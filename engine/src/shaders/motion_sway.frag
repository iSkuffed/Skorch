// Bends the picture so far: two waves travelling along `u_dir`, only inside the mask.
uniform sampler2D u_tex;
uniform sampler2D u_mask;
uniform vec2 u_res;
#ifdef SHAPED
uniform vec2 u_extent; // the picture in shorter sides: 1 on the short one
#else
const vec2 u_extent = vec2(1.0); // a square: folded away, so it draws as it always did
#endif
uniform vec2 u_dir;
uniform float u_amount;
uniform float u_length;
uniform vec3 u_phase; // where each wave is, already wrapped to one turn
uniform vec3 u_gain;  // 1, but in a loop: keeps how fast a wave moves when its rate was rounded
out vec4 o;
const float TAU = 6.2831853;
void main() {
    vec2 uv = gl_FragCoord.xy / u_res;
    float mask = texture(u_mask, uv).r;
    vec2 across = vec2(-u_dir.y, u_dir.x);
    vec2 at = uv * u_extent;
    float a = dot(at, u_dir) / u_length;
    float b = dot(at, across) / u_length;
    float w1 = u_gain.x * sin(TAU * (a - u_phase.x + 0.3 * u_gain.y * sin(TAU * (b * 0.53 + u_phase.y))));
    float w2 = u_gain.z * sin(TAU * (a * 1.73 + b * 0.89 - u_phase.z));
    float w3 = u_gain.y * sin(TAU * (a * 0.61 - b * 1.31 - u_phase.y + 0.25));
    vec2 off = across * (0.65 * w1 + 0.35 * w2) + u_dir * 0.35 * w3;
    o = vec4(texture(u_tex, uv + off * u_amount * mask / u_extent).rgb, 1.0);
}

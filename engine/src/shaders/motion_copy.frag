// The cover, opaque. Row 0 of every target is the top of the picture.
uniform sampler2D u_tex;
uniform vec2 u_res;     // the target in pixels
out vec4 o;
void main() {
    o = vec4(texture(u_tex, gl_FragCoord.xy / u_res).rgb, 1.0);
}

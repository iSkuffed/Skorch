#!/bin/sh
# Makes the reference frames for the `same_as_skratch` test: Skratch 0.6.0's own drawing code,
# built as a throwaway crate and run over the cases in ../src/golden.rs.
#
#   make_golden.sh [skratch-source] [out]
#   SKORCH_GOLDEN=<out> cargo test -p skorch-engine same_as_skratch -- --ignored
set -eu
engine=$(cd "$(dirname "$0")/.." && pwd)
skratch=${1:-$HOME/tmp-overflow/skorch-ref}
out=${2:-$HOME/tmp-overflow/skorch-engine/golden}
mkdir -p "$out" "$out.build/src/shaders"
out=$(cd "$out" && pwd)
work=$out.build
cp "$skratch/src/motion.rs" "$skratch/src/app/motion_gl.rs" "$work/src/"
cp "$skratch"/src/app/shaders/motion_* "$work/src/shaders/"
cp "$engine/../Cargo.lock" "$work/"
cat > "$work/Cargo.toml" <<'EOF'
[package]
name = "skratch"
version = "0.0.0"
edition = "2024"
[dependencies]
anyhow = "1"
eframe = { version = "0.33", default-features = false, features = ["default_fonts", "glow", "wayland", "x11"] }
image = { version = "0.25", default-features = false, features = ["png", "jpeg", "webp"] }
serde = { version = "1", features = ["derive"] }
serde_json = "1"
tar = "0.4"
tempfile = "3"
[workspace]
EOF
cat > "$work/src/lib.rs" <<'EOF'
extern crate self as skratch;
#[allow(dead_code)]
pub mod motion;
#[allow(dead_code)]
mod motion_gl;
pub mod moving {
    pub fn folder(p: &std::path::Path) -> std::path::PathBuf {
        p.join("moving")
    }
}
EOF
# one more test inside Skratch's test module, whose closing brace is the file's last line
sed -i '$d' "$work/src/motion_gl.rs"
cat >> "$work/src/motion_gl.rs" <<EOF

    include!("$engine/src/golden.rs");

    #[test]
    fn golden() {
        let out = std::env::var("SKORCH_GOLDEN").unwrap();
        for es in [false, true] {
            let mut core = Core::new(context(es)).unwrap();
            for (name, cover, motion, side, time, beat) in golden_cases() {
                core.render(&cover, &motion, side, time, beat);
                std::fs::write(format!("{out}/{es}-{name}"), pixels(&core)).unwrap();
            }
            core.destroy();
        }
    }
}
EOF
cd "$work"
# the shared CPU/GPU queue, where there is one
run() { if command -v "$1" >/dev/null; then "$@"; else shift && "$@"; fi; }
run cpu cargo test -q --no-run
SKORCH_GOLDEN=$out run gpu cargo test -q golden
echo "$(ls "$out" | wc -l) frames in $out"

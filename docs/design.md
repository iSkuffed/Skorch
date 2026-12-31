# Skorch: how it is put together

The app grew out of Skratch's "Animate Cover" editor.
Source it came from: Skratch v0.6.0. `engine/tests/make_golden.sh` needs a copy of it to compare against.

Three crates. `engine` knows nothing about the editor; `player` uses only `engine`; `app` is the editor.
`engine` and `player` must also build with plain crates.io winit (no vendor patch).

## The contract (sizes are always [width, height])

engine/src/recipe.rs (was Skratch `motion.rs`): `Motion`, `Mask`, `Effect`, `Filter`, `Kind`, presets, selection tools.
- `pub const MASK_LONG: usize = 1024;` `pub fn mask_size(picture: [usize; 2]) -> [usize; 2]`: 1024 on the long side,
  at the picture's shape, at least 1. A square picture gives exactly Skratch's 1024x1024.
- `Motion.mask_size: [usize; 2]` (serde default [1024, 1024]). Every mask has that many bytes.
- Selection tools take the size first: `everything(size)`, `rectangle(size, a, b)`, `ellipse(size, a, b)`, `lasso(size, points)`,
  `brush(size, points, width, hardness, opacity)`. Points are 0..1 across and down the picture. Brush width is a share of the
  SHORTER side, and the brush is round on any shape. `Palette::new(rgba, size)`, rest as before.
- Lengths are shares of the SHORTER side; speeds are shorter sides a second; particle counts grow with area,
  so density stays the same.

engine/src/draw.rs (was `motion_gl.rs`):
- `pub struct Moment { pub time: f64, pub beat: f32, pub loop_secs: Option<f64> }`. With `loop_secs: Some(l)`, the picture at
  `t` and `t + l` is identical for every effect, and there is no visible jump, pop or stall.
- `Renderer::new(&mut eframe::Frame) -> Result<Self, String>`,
  `render(&mut self, &mut eframe::Frame, &Arc<egui::ColorImage>, &Motion, size: [u32; 2], Moment) -> egui::TextureId`, `id()`, `destroy()`
- `Offscreen::new(&eframe::Frame)`, `render(&mut self, &Arc<ColorImage>, &Motion, [u32; 2], Moment, &mut Vec<u8>)`: RGBA rows from the top.
- Nothing is simulated: any moment can be drawn directly, in any order.
- Colour filters are resolved by `recipe::Filters::apply` before drawing, as in Skratch.

engine/src/project.rs: the `.skorch` file, a tar: `skorch.json` (`version: 1`, recipe, loop, song path), `picture.png|jpg|webp`
(the ORIGINAL bytes), one PNG per mask. Strict reading, as `motion::load` was.
- `pub struct Project { pub picture: Option<Picture>, pub motion: Motion, pub loop_secs: f64, pub song: Option<PathBuf> }`
  (loop_secs is bounded to `LOOP_RANGE` 1..=60, default 6). The song is a path only, never embedded.
- `pub struct Picture { pub bytes: Arc<Vec<u8>>, pub image: Arc<egui::ColorImage> }`,
  `Picture::from_bytes(Vec<u8>) -> Result<Self>` / `Picture::open(&Path)`: png, jpeg, webp, EXIF rotation applied,
  hard limits on file size and pixels.
- `Project::save(&self, &Path) -> Result<()>` (temporary file then rename, so a failed save never harms the old one),
  `Project::load(&Path) -> Result<Self>`. Also opens Skratch `.motion` files; those come back with `picture: None`.

app/src: `main.rs`, `style.rs` (liquid glass look), `editor/` (editor), `audio.rs`, `export.rs` (no egui), `mcp.rs` (no egui), `remote.rs`.

app/src/audio.rs (was `analysis.rs`): `analyse(&Path) -> Result<Song>`, `Song { bass: Vec<f32>, secs: f64 }`,
`beats(&bass, start, fps, count)`, `follow` for live playback, and `Playback` (play from a second, stop, where it is)
driven by ffmpeg/ffplay the way Skratch's `player.rs` does.

app/src/export.rs: ffmpeg writer fed RGBA frames over a bounded channel, as Skratch's `Writer`.
- `enum Format { Mp4, WebM, Gif }`; `Job { format, size: [u32; 2], fps: u32, frames: u32, song: Option<(PathBuf, f64 /*start*/)>, out: PathBuf }`
- `Writer::start(job, wake)`, `buffer()`, `push(frame)`, `end()`, `done() -> Option<Result<()>>`; dropping it cancels and leaves no file.
- `fn legal_size(format, [u32; 2]) -> [u32; 2]`: even sides for MP4 and WebM.

app/src/mcp.rs: `skorch mcp` is a stdio MCP server that passes calls to the open window over a Unix socket in
`$XDG_RUNTIME_DIR` (folder 0700, socket 0600), or in `%LOCALAPPDATA%\skorch` on Windows. With no window open, tools/list still works and calls answer "Skorch isn't open".
- `struct Call { tool: String, args: serde_json::Value, reply: mpsc::Sender<Reply> }`
- `enum Content { Text(String), Png(Vec<u8>) }`; `type Reply = Result<Vec<Content>, String>`
- `struct Server`: `Server::start(wake: Arc<dyn Fn() + Send + Sync>) -> io::Result<(Server, Receiver<Call>)>`; dropping it closes
  the socket. `clients() -> usize`. The UI thread answers calls in `remote.rs`.

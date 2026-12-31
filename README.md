<img src="docs/img/icon.png" width="96" align="right" alt="">

# Skorch

Skorch brings a still picture to life. Open a picture, select a part of it, and add fire glow, embers, fog, snow, rain or a slow sway. Then save it as a video or GIF that loops.

It's one native program for Windows and Linux, written in Rust. It is early: version 0.2.0, used by one person so far.

<img src="docs/img/burning-city.gif" width="100%" alt="A painting of Napoleon in front of a burning city, with moving smoke, fire and embers">

![The Skorch window: tools on the left, the picture in the middle, the effects on the right](docs/img/editor.png)

## What it does

- **Any picture:** PNG, JPEG or WebP, in any shape.
- **Nine effects:** Bloom, Glow, Particles, Rain, Snow, Embers, Dust, Fog and Sway. Every setting has a control, and you see changes at once.
- **Effects where you want them:** keep an effect inside an area, on one color, or on everything but that color. Select with a wand, color picker, brush, eraser, lasso, rectangle or ellipse, and soften the edge.
- **Presets:** eight ready-made looks to start from, such as Warm Pulse, Low Fog and Embers.
- **Loops:** pick a length from 1 to 60 seconds. The effects end exactly where they began.
- **Songs:** add a song and the effects can move with its bass. The video is as long as the song, or the part of it you choose.
- **Export:** MP4, WebM or GIF, at the size and frame rate you set.
- **`.skorch` files:** one file with the original picture, your areas and the effects. The song is not inside, only where it was on your disk. Skratch's `.motion` files open too.
- **AI control:** an AI such as Claude can work in the open window while you watch. It's off until you switch it on.

## Install

**Windows:** download `skorch.exe` from the [latest release](https://github.com/iSkuffed/Skorch/releases/latest) and open it. There is no installer. It needs Windows 10 (1803) or newer. When a newer version is out, Skorch offers to install it. The file isn't signed, so Windows may warn you the first time.

**Linux:** build it. You need Rust 1.89 or newer and a C compiler for linking.

```sh
git clone https://github.com/iSkuffed/Skorch
cd Skorch
cargo build --release
./target/release/skorch
```

Songs and exports need [ffmpeg](https://ffmpeg.org). If it's missing, Skorch offers to install it for you.

You can also pass a file: `skorch picture.png` or `skorch scene.skorch`.

## Tips

- Sway bends the picture. It suits flags, flames and water; on clouds it looks like jelly.
- MP4 loops are saved at high quality, so they are big. For a small file, use WebM.

| Keys | |
|---|---|
| `Space` | play or pause |
| `Ctrl+Z`, `Ctrl+Shift+Z` | undo, redo |
| `Ctrl+O`, `Ctrl+S`, `Ctrl+Shift+S` | open, save, save as |
| `W` `C` `B` `E` | wand, color, brush, eraser |
| `L` `R` `O` `A` | lasso, rectangle, ellipse, entire picture |
| `[` `]` | brush size |
| `Ctrl++`, `Ctrl+-`, `Ctrl+0` | zoom |

## Let an AI drive it

Skorch has a built-in [MCP](https://modelcontextprotocol.io) server with 21 tools: open, select, add and change effects, look at the result, save and export.

1. Press **AI** at the top of the window and switch it on.
2. Copy the command it shows and run it once in a terminal. It looks like `claude mcp add skorch -- /path/to/skorch mcp`.
3. Ask for what you want while Skorch is open.

It works over a private socket on your own computer. Everything the AI does shows in the window, and you can undo its changes to the picture. Adding a song is the exception: remove it instead.

## Play a scene in another program

`skorch-player` shows a `.skorch` file live, without the editor. If the graphics card can't draw the effects, it shows the still picture. It doesn't play the song.

```sh
cargo run --release -p skorch-player -- scene.skorch
```

It's also a library for [egui](https://github.com/emilk/egui) programs:

```rust
let mut player = Player::open(Path::new("background.skorch"))?;
// every frame, before anything that goes on top of it:
player.show(ui, frame, ui.max_rect());
// and in eframe::App::on_exit:
player.destroy();
```

## Known limits

- The Windows version is new. It has been tried under Wine, not on a real Windows PC yet, and AI control is the least tested part.
- On Fedora, the ffmpeg install button only works with [RPM Fusion](https://rpmfusion.org) switched on.
- With two windows open, an AI can only drive the first.
- Exporting in a shape other than the picture's stretches it.

## Development

| Folder | |
|---|---|
| `engine/` | the effects, the areas and the `.skorch` format |
| `player/` | shows a `.skorch` file, for use in other programs |
| `app/` | the editor, export and AI control |
| `examples/` | a script that builds a whole scene through the AI tools |
| `vendor/winit` | winit with file drops on Wayland |

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
python3 app/tests/mcp_drive.py   # every AI tool against the real window, on a private display
```

The last one needs a debug build, `xvfb-run`, `xdotool`, ImageMagick and ffmpeg. [docs/design.md](docs/design.md) explains how the parts fit together.

## License

GPL-3.0-or-later, see [LICENSE](LICENSE). The effects come from [Skratch](https://github.com/iSkuffed/Skratch). The font is [Inter](https://rsms.me/inter/) (SIL Open Font License), and `vendor/winit` is Apache-2.0.

Made by [iSkuffed](https://github.com/iSkuffed).

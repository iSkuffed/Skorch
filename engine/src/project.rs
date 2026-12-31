//! The `.skorch` file: a tar with `skorch.json`, the picture as it was, and one PNG per mask.
//! These files are passed between people, so reading is strict: known names, known sizes, plain
//! files, and nothing after the end.
use crate::recipe::{MASK_LONG, Motion, Palette, is_mask_size};
use anyhow::{Context, Result, bail, ensure};
use eframe::egui;
use image::{
    ColorType, DynamicImage, ImageDecoder, ImageEncoder, ImageFormat, ImageReader, Limits,
    codecs::png::{PngDecoder, PngEncoder},
    imageops::FilterType,
};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashMap,
    fs::{self, File},
    io::{self, Cursor, Read, Write},
    ops::RangeInclusive,
    path::{Path, PathBuf},
    sync::Arc,
};

/// Seconds a loop may last.
pub const LOOP_RANGE: RangeInclusive<f64> = 1.0..=60.0;
const LOOP_DEFAULT: f64 = 6.0;
const VERSION: u32 = 1;

/// The most bytes a picture's file may have.
pub const MAX_PICTURE_BYTES: usize = 48 * 1024 * 1024;
/// The longest side and the most pixels a picture may have.
pub const MAX_PICTURE_SIDE: u32 = 16384;
pub const MAX_PICTURE_PIXELS: u64 = 50_000_000;

/// A recipe, the picture it is for, and how long it loops.
#[derive(Debug, Clone)]
pub struct Project {
    pub picture: Option<Picture>,
    pub motion: Motion,
    /// Kept within `LOOP_RANGE`.
    pub loop_secs: f64,
    /// Where the song is. Never part of the file.
    pub song: Option<PathBuf>,
}

impl Default for Project {
    fn default() -> Self {
        Self {
            picture: None,
            motion: Motion::default(),
            loop_secs: LOOP_DEFAULT,
            song: None,
        }
    }
}

#[derive(Clone)]
pub struct Picture {
    /// The file as it was.
    pub bytes: Arc<Vec<u8>>,
    /// Its pixels, turned as the camera held it.
    pub image: Arc<egui::ColorImage>,
}

impl std::fmt::Debug for Picture {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let [w, h] = self.image.size;
        write!(f, "Picture({w}x{h}, {} bytes)", self.bytes.len())
    }
}

/// The name the picture has in the archive, by what it is.
fn picture_name(format: ImageFormat) -> Option<&'static str> {
    match format {
        ImageFormat::Png => Some("picture.png"),
        ImageFormat::Jpeg => Some("picture.jpg"),
        ImageFormat::WebP => Some("picture.webp"),
        _ => None,
    }
}

impl Picture {
    /// A PNG, JPEG or WebP file.
    pub fn from_bytes(bytes: Vec<u8>) -> Result<Self> {
        ensure!(
            bytes.len() <= MAX_PICTURE_BYTES,
            "picture file is too large"
        );
        let mut reader = ImageReader::new(Cursor::new(&bytes))
            .with_guessed_format()
            .context("read the picture")?;
        reader
            .format()
            .and_then(picture_name)
            .context("not a PNG, JPEG or WebP picture")?;
        let mut limits = Limits::default();
        limits.max_image_width = Some(MAX_PICTURE_SIDE);
        limits.max_image_height = Some(MAX_PICTURE_SIDE);
        limits.max_alloc = Some(MAX_PICTURE_PIXELS * 8);
        reader.limits(limits);
        let mut decoder = reader.into_decoder().context("read the picture")?;
        let (w, h) = decoder.dimensions();
        ensure!(
            w > 0 && h > 0 && u64::from(w) * u64::from(h) <= MAX_PICTURE_PIXELS,
            "picture has too many pixels"
        );
        ensure!(
            decoder.total_bytes() <= MAX_PICTURE_PIXELS * 8,
            "picture is too large to open"
        );
        // a damaged turn is no reason to refuse the picture
        let turn = decoder.orientation().ok();
        let mut image = DynamicImage::from_decoder(decoder).context("decode the picture")?;
        if let Some(turn) = turn {
            image.apply_orientation(turn);
        }
        let rgba = image.into_rgba8();
        let size = [rgba.width() as usize, rgba.height() as usize];
        Ok(Self {
            image: Arc::new(egui::ColorImage::from_rgba_unmultiplied(size, &rgba)),
            bytes: Arc::new(bytes),
        })
    }

    pub fn open(path: &Path) -> Result<Self> {
        Self::from_bytes(read_file(path, MAX_PICTURE_BYTES, "picture file")?)
    }

    /// The picture's colours at the size of its masks, for the selection tools and filters.
    /// What is see-through counts as black, as it is drawn.
    pub fn palette(&self, size: [usize; 2]) -> Palette {
        let [w, h] = self.image.size;
        let bytes: Vec<u8> = self
            .image
            .pixels
            .iter()
            .flat_map(|c| c.to_array())
            .collect();
        let (Some(full), true) = (
            image::RgbaImage::from_raw(w as u32, h as u32, bytes),
            is_mask_size(size),
        ) else {
            return Palette::default();
        };
        let mut small =
            image::imageops::resize(&full, size[0] as u32, size[1] as u32, FilterType::Triangle);
        for pixel in small.pixels_mut() {
            pixel.0[3] = 255;
        }
        Palette::new(small.into_raw(), size)
    }
}

/// A whole file, if it is one and no longer than `most`.
fn read_file(path: &Path, most: usize, what: &str) -> Result<Vec<u8>> {
    // asked before opening, as opening a pipe would wait for ever
    ensure!(
        fs::metadata(path)
            .with_context(|| format!("open the {what}"))?
            .is_file(),
        "{what} must be a regular file"
    );
    let input = File::open(path).with_context(|| format!("open the {what}"))?;
    ensure!(
        input.metadata()?.len() <= most as u64,
        "{what} is too large"
    );
    let mut bytes = Vec::new();
    input.take(most as u64 + 1).read_to_end(&mut bytes)?;
    ensure!(bytes.len() <= most, "{what} is too large");
    Ok(bytes)
}

#[derive(Serialize, Deserialize)]
struct Header {
    version: u32,
    recipe: Motion,
    loop_secs: f64,
    #[serde(default)]
    song: Option<PathBuf>,
}

fn bounded_loop(secs: f64) -> f64 {
    if secs.is_finite() {
        secs.clamp(*LOOP_RANGE.start(), *LOOP_RANGE.end())
    } else {
        LOOP_DEFAULT
    }
}

const JSON_NAME: &str = "skorch.json";
/// What Skratch calls the recipe in its `.motion` files.
const MOTION_NAME: &str = "motion.json";
const MAX_JSON: usize = 256 * 1024;
const MAX_PNG: usize = 1536 * 1024;
// Leave room to load and trim a recipe with more masks than the editor allows.
const MAX_ARCHIVED_MASKS: usize = 2 * crate::recipe::MAX_MASKS;
const TAR_BLOCK: usize = 512;
const MAX_FILE: usize = MAX_PICTURE_BYTES
    + MAX_JSON
    + MAX_ARCHIVED_MASKS * MAX_PNG
    + (2 * (MAX_ARCHIVED_MASKS + 2) + 2) * TAR_BLOCK;

fn append_entry(tar: &mut tar::Builder<impl Write>, name: &str, bytes: &[u8]) -> io::Result<()> {
    let mut header = tar::Header::new_ustar();
    header.set_mode(0o600);
    header.set_size(bytes.len() as u64);
    tar.append_data(&mut header, name, bytes)
}

impl Project {
    /// Write the file whole beside `path`, then put it there: a failed save harms nothing.
    pub fn save(&self, path: &Path) -> Result<()> {
        let mut motion = self.motion.clone();
        ensure!(is_mask_size(motion.mask_size), "invalid mask size");
        for (index, mask) in motion.masks.iter().enumerate() {
            ensure!(
                mask.drawn.len() == mask.size[0] * mask.size[1],
                "invalid mask size"
            );
            ensure!(
                !motion.masks[..index].iter().any(|m| m.id == mask.id),
                "duplicate mask id"
            );
        }
        motion.tidy_values();
        ensure!(
            motion.next_mask_id <= u64::from(u32::MAX) + 1,
            "invalid mask counter"
        );
        let header = Header {
            version: VERSION,
            recipe: motion,
            loop_secs: bounded_loop(self.loop_secs),
            song: self.song.clone(),
        };
        let json = serde_json::to_vec(&header).context("encode the recipe")?;
        ensure!(json.len() <= MAX_JSON, "recipe is too large");
        let motion = header.recipe;

        let dir = match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir,
            _ => Path::new("."),
        };
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut builder = tempfile::Builder::new();
        // as any new file would be: a temporary one is for its owner only
        #[cfg(unix)]
        let permissions = {
            use std::os::unix::fs::PermissionsExt as _;
            fs::Permissions::from_mode(0o666)
        };
        #[cfg(unix)]
        builder.permissions(permissions);
        let mut part = builder
            .tempfile_in(dir)
            .context("create a temporary file")?;
        {
            let mut tar = tar::Builder::new(part.as_file_mut());
            append_entry(&mut tar, JSON_NAME, &json)?;
            if let Some(picture) = &self.picture {
                ensure!(
                    picture.bytes.len() <= MAX_PICTURE_BYTES,
                    "picture file is too large"
                );
                let name = image::guess_format(&picture.bytes)
                    .ok()
                    .and_then(picture_name)
                    .context("not a PNG, JPEG or WebP picture")?;
                append_entry(&mut tar, name, &picture.bytes)?;
            }
            let mut png = Vec::new();
            let [w, h] = motion.mask_size.map(|v| v as u32);
            for mask in &motion.masks {
                png.clear();
                PngEncoder::new(&mut png).write_image(&mask.drawn, w, h, ColorType::L8.into())?;
                ensure!(png.len() <= MAX_PNG, "mask PNG is too large");
                append_entry(&mut tar, &format!("{}.png", mask.id), &png)?;
            }
            tar.finish()?;
        }
        part.as_file().sync_all()?;
        part.persist(path).context("keep the file")?;
        Ok(())
    }

    /// Read a `.skorch` file, or a Skratch `.motion` file, which has no picture.
    pub fn load(path: &Path) -> Result<Self> {
        let bytes = read_file(path, MAX_FILE, "file")?;

        let mut tar = tar::Archive::new(Cursor::new(&bytes));
        let mut json = None;
        let mut picture = None;
        let mut pngs = HashMap::new();
        let mut end = 0;
        for (index, entry) in tar.entries()?.raw(true).enumerate() {
            ensure!(
                index <= MAX_ARCHIVED_MASKS + 1,
                "too many files in the archive"
            );
            let entry = entry?;
            ensure!(
                entry.header().entry_type().is_file(),
                "invalid archive entry type"
            );
            let path = entry.path_bytes();
            let name = std::str::from_utf8(&path)?;
            ensure!(!name.contains(['/', '\\']), "invalid archive entry name");

            let pictured = matches!(name, "picture.png" | "picture.jpg" | "picture.webp");
            let recipe = name == JSON_NAME || name == MOTION_NAME;
            let limit = if recipe {
                MAX_JSON
            } else if pictured {
                MAX_PICTURE_BYTES
            } else {
                MAX_PNG
            };
            ensure!(entry.size() <= limit as u64, "archive entry is too large");
            let start = entry.raw_file_position() as usize;
            let size = entry.size() as usize;
            let body = bytes
                .get(start..start + size)
                .context("truncated archive entry")?;
            end = start + size.next_multiple_of(TAR_BLOCK);
            if recipe {
                ensure!(
                    json.replace((name == MOTION_NAME, body)).is_none(),
                    "duplicate recipe"
                );
            } else if pictured {
                ensure!(
                    picture.replace((name.to_owned(), body)).is_none(),
                    "duplicate picture"
                );
            } else {
                let stem = name
                    .strip_suffix(".png")
                    .context("unexpected archive entry")?;
                let id: u32 = stem.parse().context("invalid mask name")?;
                ensure!(stem == id.to_string(), "invalid mask name");
                ensure!(pngs.insert(id, body).is_none(), "duplicate mask PNG");
            }
        }
        let trailer = bytes.get(end..).context("truncated archive")?;
        ensure!(
            trailer.len() >= 2 * TAR_BLOCK && trailer.iter().all(|&b| b == 0),
            "invalid end of archive"
        );

        let (skratch, json) = json.context("missing recipe")?;
        let (mut motion, loop_secs, song) = if skratch {
            ensure!(picture.is_none(), "unexpected picture");
            let motion: Motion = serde_json::from_slice(json).context("decode the recipe")?;
            ensure!(motion.mask_size == [MASK_LONG; 2], "invalid mask size");
            (motion, LOOP_DEFAULT, None)
        } else {
            let header: Header = serde_json::from_slice(json).context("decode the recipe")?;
            if header.version != VERSION {
                bail!("this file is from another version ({})", header.version);
            }
            (header.recipe, header.loop_secs, header.song)
        };
        ensure!(is_mask_size(motion.mask_size), "invalid mask size");
        ensure!(
            motion.next_mask_id <= u64::from(u32::MAX) + 1,
            "invalid mask counter"
        );
        ensure!(
            motion.masks.len() <= MAX_ARCHIVED_MASKS,
            "too many masks in the recipe"
        );
        let size = motion.mask_size;
        for mask in &mut motion.masks {
            let png = pngs
                .remove(&mask.id)
                .context("missing or duplicate mask id")?;
            let (drawn, scale) = decode_mask(png, size, skratch)?;
            mask.drawn = Arc::new(drawn);
            mask.size = size;
            mask.feather *= scale as f32;
        }
        ensure!(pngs.is_empty(), "unexpected mask PNG");
        motion.tidy_values();

        let picture = match picture {
            Some((name, bytes)) => {
                let picture = Picture::from_bytes(bytes.to_vec())?;
                ensure!(
                    image::guess_format(bytes).ok().and_then(picture_name) == Some(name.as_str()),
                    "picture is not what its name says"
                );
                Some(picture)
            }
            None => None,
        };
        Ok(Self {
            picture,
            motion,
            loop_secs: bounded_loop(loop_secs),
            song,
        })
    }
}

/// A mask's coverage, and how many times it was enlarged: Skratch's first builds saved masks of
/// half the size.
fn decode_mask(png: &[u8], [w, h]: [usize; 2], skratch: bool) -> Result<(Vec<u8>, usize)> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(w as u32);
    limits.max_image_height = Some(h as u32);
    limits.max_alloc = Some(8 * 1024 * 1024);
    let decoder = PngDecoder::with_limits(Cursor::new(png), limits).context("read the mask PNG")?;
    let (width, height) = decoder.dimensions();
    let scale = if skratch && width as usize != w { 2 } else { 1 };
    let small = [w / scale, h / scale];
    ensure!(
        [width as usize, height as usize] == small,
        "invalid mask PNG dimensions"
    );
    ensure!(
        decoder.color_type() == ColorType::L8,
        "mask PNG must be greyscale"
    );
    let mut drawn = vec![0; small[0] * small[1]];
    decoder
        .read_image(&mut drawn)
        .context("decode the mask PNG")?;
    if scale > 1 {
        drawn = (0..w * h)
            .map(|i| drawn[i / w / scale * small[0] + i % w / scale])
            .collect();
    }
    Ok((drawn, scale))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::recipe::{self, Filter, dreamy, rectangle};

    fn png(w: u32, h: u32, pixel: impl Fn(u32, u32) -> [u8; 4]) -> Vec<u8> {
        let image = image::RgbaImage::from_fn(w, h, |x, y| image::Rgba(pixel(x, y)));
        let mut bytes = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut bytes), ImageFormat::Png)
            .unwrap();
        bytes
    }

    fn grey(w: u32, h: u32, value: u8) -> Vec<u8> {
        let mut bytes = Vec::new();
        PngEncoder::new(&mut bytes)
            .write_image(&vec![value; (w * h) as usize], w, h, ColorType::L8.into())
            .unwrap();
        bytes
    }

    fn archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
        let mut tar = tar::Builder::new(Vec::new());
        for (name, bytes) in entries {
            append_entry(&mut tar, name, bytes).unwrap();
        }
        tar.into_inner().unwrap()
    }

    fn sample() -> Project {
        let picture = Picture::from_bytes(png(192, 108, |x, y| [x as u8, y as u8, 9, 255]));
        let size = recipe::mask_size([192, 108]);
        let mut motion = Motion {
            mask_size: size,
            ..Motion::default()
        };
        let mask = motion.new_mask("Lights".into());
        mask.drawn = Arc::new(rectangle(size, [0.1, 0.1], [0.4, 0.8]));
        mask.feather = 3.0;
        mask.inverted = true;
        let id = mask.id;
        motion.effects = dreamy();
        motion.effects[0].mask = Some(id);
        motion.effects[0].filter = Some(Filter {
            color: [1, 2, 3],
            tolerance: 0.5,
            exclude: true,
        });
        let dropped = motion.new_mask("Removed".into()).id;
        motion.remove_mask(dropped);
        motion.tidy_values();
        Project {
            picture: Some(picture.unwrap()),
            motion,
            loop_secs: 11.5,
            song: Some("/music/a song.mp3".into()),
        }
    }

    #[test]
    fn save_load_round_trip() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.skorch");
        let project = sample();
        project.save(&path).unwrap();
        let loaded = Project::load(&path).unwrap();
        assert_eq!(loaded.motion, project.motion);
        assert_eq!(loaded.motion.mask_size, [1024, 576]);
        assert_eq!(loaded.loop_secs, 11.5);
        assert_eq!(loaded.song, project.song);
        let (a, b) = (loaded.picture.unwrap(), project.picture.clone().unwrap());
        assert_eq!(a.bytes, b.bytes);
        assert_eq!(a.image, b.image);
        // the corner of the picture, evened out with its neighbours
        let [r, g, b] = a.palette([1024, 576]).at([0, 0]).unwrap();
        assert!(r <= 2 && g <= 2 && b == 9, "{r} {g} {b}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o400, 0o400);
        }

        // saving over it, and a save that fails harms nothing
        let first = fs::read(&path).unwrap();
        let mut broken = sample();
        broken.motion.masks[0].drawn = Arc::new(vec![0; 3]);
        assert!(broken.save(&path).is_err());
        assert_eq!(fs::read(&path).unwrap(), first);
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);

        let empty = Project {
            loop_secs: f64::NAN,
            ..Project::default()
        };
        empty.save(&path).unwrap();
        let loaded = Project::load(&path).unwrap();
        assert!(loaded.picture.is_none());
        assert_eq!(loaded.loop_secs, LOOP_DEFAULT);
    }

    #[test]
    fn loop_length_is_bounded() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.skorch");
        for (given, got) in [(0.0, 1.0), (600.0, 60.0), (f64::INFINITY, 6.0), (7.0, 7.0)] {
            let json = format!(r#"{{"version":1,"recipe":{{}},"loop_secs":{}}}"#, {
                if f64::is_finite(given) {
                    given.to_string()
                } else {
                    "1e999".into()
                }
            });
            fs::write(&path, archive(&[(JSON_NAME, json.as_bytes())])).unwrap();
            match Project::load(&path) {
                Ok(project) => assert_eq!(project.loop_secs, got),
                // a number too large to be one is refused by the reader of JSON
                Err(_) => assert!(!f64::is_finite(given)),
            }
        }
    }

    #[test]
    fn skratch_recipes_still_load() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("1.motion");
        // the first builds saved masks of half the size
        let half = MASK_LONG / 2;
        let mut drawn = vec![0; half * half];
        drawn[half + 2] = 255;
        let mut small = Vec::new();
        PngEncoder::new(&mut small)
            .write_image(&drawn, half as u32, half as u32, ColorType::L8.into())
            .unwrap();
        let recipe = br#"{"masks":[{"id":1,"feather":3.0}],
            "effects":[{"on":true,"mask":1,"kind":{"Snow":{}}}]}"#;
        fs::write(&path, archive(&[(MOTION_NAME, recipe), ("1.png", &small)])).unwrap();
        let project = Project::load(&path).unwrap();
        assert!(project.picture.is_none() && project.song.is_none());
        let motion = project.motion;
        assert_eq!(motion.mask_size, [1024, 1024]);
        assert_eq!(motion.effects[0].filter, None);
        assert_eq!(motion.masks[0].feather, 6.0);
        let drawn = &motion.masks[0].drawn;
        assert_eq!(drawn.iter().filter(|v| **v == 255).count(), 4);
        assert_eq!(drawn[2 * MASK_LONG + 4], 255);
        assert_eq!(drawn[3 * MASK_LONG + 5], 255);

        // and full ones, as Skratch 0.6.0 saves them
        let full = grey(1024, 1024, 255);
        let recipe = br#"{"masks":[{"id":1}],"effects":[],"next_mask_id":2}"#;
        fs::write(&path, archive(&[(MOTION_NAME, recipe), ("1.png", &full)])).unwrap();
        let motion = Project::load(&path).unwrap().motion;
        assert_eq!(motion.masks[0].shaped.len(), 1024 * 1024);
    }

    #[test]
    fn hostile_files_return_errors() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.skorch");
        let check = |bytes: &[u8]| {
            fs::write(&path, bytes).unwrap();
            format!("{:#}", Project::load(&path).unwrap_err())
        };
        let json = br#"{"version":1,"recipe":{},"loop_secs":6}"#.as_slice();
        let one_mask = br#"{"version":1,"recipe":{"masks":[{"id":2}]},"loop_secs":6}"#.as_slice();
        let good = archive(&[(JSON_NAME, json)]);
        let picture = png(4, 4, |_, _| [1, 2, 3, 255]);

        check(b"");
        check(b"not a tar");
        check(&good[..good.len() - 1]);
        check(&good[..700]);
        check(&good[..1024]);
        let mut trailing = good.clone();
        trailing.extend_from_slice(&[1; 512]);
        assert!(check(&trailing).contains("end of archive"));
        check(&archive(&[]));
        check(&archive(&[(JSON_NAME, b"{bad json}")]));
        check(&archive(&[(JSON_NAME, b"{}")]));
        assert!(
            check(&archive(&[(
                JSON_NAME,
                br#"{"version":2,"recipe":{},"loop_secs":6}"#
            )]))
            .contains("version")
        );
        check(&archive(&[(JSON_NAME, json), (JSON_NAME, json)]));
        check(&archive(&[(JSON_NAME, json), (MOTION_NAME, b"{}")]));
        for name in ["picture.gif", "other.txt", "02.png", "-1.png", "x.png"] {
            check(&archive(&[(JSON_NAME, json), (name, &picture)]));
        }
        check(&archive(&[(JSON_NAME, one_mask)]));
        check(&archive(&[(JSON_NAME, one_mask), ("2.png", b"not a PNG")]));
        check(&archive(&[(JSON_NAME, json), ("2.png", &grey(4, 4, 0))]));
        for bad in [grey(1, 1, 0), grey(512, 512, 0), grey(2048, 2048, 0)] {
            let error = check(&archive(&[(JSON_NAME, one_mask), ("2.png", &bad)]));
            assert!(error.contains("mask PNG"), "{error}");
        }
        // a mask size no picture has
        for size in [
            "[0,1024]",
            "[4096,4096]",
            "[512,512]",
            "[-1,1024]",
            "[1e30,1]",
        ] {
            let json = format!(r#"{{"version":1,"recipe":{{"mask_size":{size}}},"loop_secs":6}}"#);
            check(&archive(&[(JSON_NAME, json.as_bytes())]));
        }
        // pictures that are not what they claim
        check(&archive(&[(JSON_NAME, json), ("picture.png", b"nothing")]));
        assert!(check(&archive(&[(JSON_NAME, json), ("picture.jpg", &picture)])).contains("name"));
        check(&archive(&[
            (JSON_NAME, json),
            ("picture.png", &picture[..picture.len() / 2]),
        ]));
        check(&archive(&[
            (JSON_NAME, json),
            ("picture.png", &picture),
            ("picture.webp", &picture),
        ]));
        let large = vec![0; MAX_JSON + 1];
        assert!(check(&archive(&[(JSON_NAME, &large)])).contains("entry is too large"));
        let names: Vec<_> = (0..=MAX_ARCHIVED_MASKS + 1)
            .map(|id| format!("{id}.png"))
            .collect();
        let mut entries = vec![(JSON_NAME, json)];
        entries.extend(names.iter().map(|name| (name.as_str(), b"".as_slice())));
        assert!(check(&archive(&entries)).contains("too many files"));

        let mut traversal = archive(&[(JSON_NAME, json), ("abc", b"x")]);
        let offset = 2 * TAR_BLOCK;
        let mut header = tar::Header::new_ustar();
        header.as_mut_bytes()[..11].copy_from_slice(b"../evil.png");
        header.set_size(1);
        header.set_cksum();
        traversal[offset..offset + TAR_BLOCK].copy_from_slice(header.as_bytes());
        assert!(check(&traversal).contains("entry name"));
        // a link, and a size past the end
        let mut link = archive(&[(JSON_NAME, json), ("abc", b"")]);
        let mut header = tar::Header::new_ustar();
        header.set_path("2.png").unwrap();
        header.set_entry_type(tar::EntryType::Symlink);
        header.set_size(0);
        header.set_cksum();
        link[offset..offset + TAR_BLOCK].copy_from_slice(header.as_bytes());
        assert!(check(&link).contains("entry type"));
        header.set_entry_type(tar::EntryType::Regular);
        header.set_size(1_000_000);
        header.set_cksum();
        link[offset..offset + TAR_BLOCK].copy_from_slice(header.as_bytes());
        assert!(check(&link).contains("truncated"));

        File::create(&path)
            .unwrap()
            .set_len(MAX_FILE as u64 + 1)
            .unwrap();
        assert!(format!("{:#}", Project::load(&path).unwrap_err()).contains("too large"));
        assert!(Project::load(dir.path()).is_err());
        assert!(Project::load(&dir.path().join("missing")).is_err());
        assert!(Picture::open(Path::new("/dev/zero")).is_err());

        // any byte of a good file changed: an error or a project, never a panic
        let whole = dir.path().join("whole.skorch");
        sample().save(&whole).unwrap();
        let whole = fs::read(whole).unwrap();
        for at in (0..whole.len()).step_by(37) {
            let mut bytes = whole.clone();
            bytes[at] ^= 0x5a;
            fs::write(&path, &bytes).unwrap();
            let _ = Project::load(&path);
        }
    }

    #[test]
    fn pictures_are_turned_and_refused_when_too_large() {
        // a JPEG whose EXIF says it was taken on its side
        let image = image::RgbImage::from_fn(32, 16, |x, _| {
            image::Rgb(if x < 16 { [255, 0, 0] } else { [0, 0, 255] })
        });
        let mut jpeg = Vec::new();
        image
            .write_to(&mut Cursor::new(&mut jpeg), ImageFormat::Jpeg)
            .unwrap();
        // APP1, then a little-endian TIFF with one entry: orientation 6, turn it clockwise
        let mut exif = b"Exif\0\0II*\0\x08\0\0\0\x01\0".to_vec();
        exif.extend_from_slice(&[0x12, 0x01, 3, 0, 1, 0, 0, 0, 6, 0, 0, 0, 0, 0, 0, 0]);
        let mut turned = jpeg[..2].to_vec();
        turned.extend_from_slice(&[0xff, 0xe1]);
        turned.extend_from_slice(&(exif.len() as u16 + 2).to_be_bytes());
        turned.extend_from_slice(&exif);
        turned.extend_from_slice(&jpeg[2..]);
        let picture = Picture::from_bytes(turned).unwrap();
        assert_eq!(picture.image.size, [16, 32]);
        let (top, bottom) = (
            picture.image.pixels[4 * 16 + 8],
            picture.image.pixels[28 * 16 + 8],
        );
        assert!(top.r() > 200 && bottom.b() > 200, "{top:?} {bottom:?}");
        assert_eq!(Picture::from_bytes(jpeg).unwrap().image.size, [32, 16]);

        assert!(Picture::from_bytes(Vec::new()).is_err());
        assert!(Picture::from_bytes(b"GIF89a".to_vec()).is_err());
        assert!(Picture::from_bytes(grey(20000, 1, 0)).is_err());
        assert!(Picture::from_bytes(grey(9000, 9000, 0)).is_err());
        assert!(Picture::from_bytes(vec![0; MAX_PICTURE_BYTES + 1]).is_err());
    }
}

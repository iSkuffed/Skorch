//! A picture with its recipe: opening, saving and what is unsaved. No UI, so the window, the AI
//! bridge and the export panel share it.
use super::work::Work;
use anyhow::{Context as _, Result};
use skorch_engine::{
    project::{Picture, Project},
    recipe::{Filters, Motion, mask_size},
};
use std::path::{Path, PathBuf};

/// Loop length of a new recipe, in seconds.
pub const LOOP_DEFAULT: f64 = 6.0;

pub struct Document {
    pub work: Work,
    pub picture: Picture,
    /// The song it goes with: a path only, set by the song panel.
    pub song: Option<PathBuf>,
    /// Its `.skorch` file, once it has one.
    pub path: Option<PathBuf>,
    /// What to call it: the file it came from, without its ending.
    pub name: String,
    filters: Filters,
    saved: (Motion, f64, Option<PathBuf>),
}

/// An effects file that came without a picture (a Skratch `.motion`), waiting for one.
#[derive(Clone)]
pub struct Waiting {
    pub motion: Motion,
    pub loop_secs: f64,
    pub song: Option<PathBuf>,
    pub name: String,
}

pub enum Opened {
    Document(Box<Document>),
    NeedsPicture(Box<Waiting>),
}

/// Whether a path names an effects file rather than a picture.
pub fn is_recipe(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("skorch") || e.eq_ignore_ascii_case("motion"))
}

/// Opens a picture, a `.skorch` or a `.motion`. A picture takes the effects that were `waiting`
/// for one.
pub fn open(path: &Path, waiting: Option<Waiting>) -> Result<Opened> {
    let name = path
        .file_stem()
        .map_or_else(|| "Untitled".into(), |s| s.to_string_lossy().into_owned());
    if !is_recipe(path) {
        let picture = Picture::open(path)?;
        let waiting = waiting.unwrap_or(Waiting {
            motion: Motion::default(),
            loop_secs: LOOP_DEFAULT,
            song: None,
            name,
        });
        return Ok(Opened::Document(Box::new(Document::new(picture, waiting))));
    }
    let project = Project::load(path)?;
    let recipe = Waiting {
        motion: project.motion,
        loop_secs: project.loop_secs,
        song: project.song,
        name,
    };
    Ok(match project.picture {
        Some(picture) => {
            let mut document = Document::new(picture, recipe);
            document.path = Some(path.to_owned());
            Opened::Document(Box::new(document))
        }
        None => Opened::NeedsPicture(Box::new(recipe)),
    })
}

impl Document {
    pub fn new(picture: Picture, recipe: Waiting) -> Self {
        let Waiting {
            mut motion,
            loop_secs,
            song,
            name,
        } = recipe;
        let size = mask_size(picture.image.size);
        // a recipe made for another shape is stretched over this one
        motion.set_mask_size(size);
        // the lists show areas by name, and a recipe made elsewhere may have none
        for mask in motion.masks.iter_mut().filter(|m| m.name.is_empty()) {
            mask.name = format!("Area {}", mask.id);
        }
        let saved = (motion.clone(), loop_secs, song.clone());
        Self {
            work: Work::new(motion, loop_secs, picture.palette(size)),
            picture,
            song,
            path: None,
            name,
            filters: Filters::default(),
            saved,
        }
    }

    /// Whether anything would be lost by closing.
    pub fn dirty(&self) -> bool {
        self.work.motion != self.saved.0
            || self.work.loop_secs != self.saved.1
            || self.song != self.saved.2
    }

    /// The recipe to draw this moment, with its color filters made into areas.
    pub fn shown(&mut self) -> Motion {
        self.filters.apply(&self.work.motion, &self.work.palette)
    }

    /// What goes into a file.
    pub fn project(&self) -> Project {
        Project {
            picture: Some(self.picture.clone()),
            motion: self.work.finished(),
            loop_secs: self.work.loop_secs,
            song: self.song.clone(),
        }
    }

    pub fn save(&mut self, path: &Path) -> Result<()> {
        self.project()
            .save(path)
            .with_context(|| format!("Could not save {}", path.display()))?;
        self.saved = (
            self.work.motion.clone(),
            self.work.loop_secs,
            self.song.clone(),
        );
        self.path = Some(path.to_owned());
        if let Some(stem) = path.file_stem() {
            self.name = stem.to_string_lossy().into_owned();
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use skorch_engine::recipe::{self, Combine};

    #[test]
    fn a_picture_is_opened_saved_and_opened_again() {
        let folder = tempfile::tempdir().unwrap();
        let png = folder.path().join("sunset.png");
        image::RgbImage::from_pixel(300, 100, image::Rgb([200, 90, 40]))
            .save(&png)
            .unwrap();
        let Opened::Document(mut document) = open(&png, None).unwrap() else {
            panic!("a picture is a document");
        };
        assert_eq!(document.name, "sunset");
        assert_eq!(document.work.motion.mask_size, mask_size([300, 100]));
        assert!(!document.dirty() && document.path.is_none());
        document
            .work
            .select(&recipe::everything(mask_size([300, 100])), Combine::Replace);
        document.work.add(recipe::light_snow());
        document.work.loop_secs = 8.0;
        assert!(document.dirty());

        let file = folder.path().join("snowy.skorch");
        document.save(&file).unwrap();
        assert!(!document.dirty() && document.name == "snowy");
        let Opened::Document(again) = open(&file, None).unwrap() else {
            panic!("a .skorch has its picture");
        };
        assert_eq!(again.work.motion, document.work.motion);
        assert_eq!(again.work.loop_secs, 8.0);
        assert_eq!(again.path.as_deref(), Some(file.as_path()));
        assert!(!again.dirty());
        // a failed save keeps it unsaved
        document.work.loop_secs = 9.0;
        assert!(
            document
                .save(&folder.path().join("no/such.skorch"))
                .is_err()
        );
        assert!(document.dirty());
    }

    #[test]
    fn a_square_recipe_stretches_over_a_wide_picture() {
        let folder = tempfile::tempdir().unwrap();
        let png = folder.path().join("wide.png");
        image::RgbImage::new(400, 200).save(&png).unwrap();
        let mut motion = Motion::default();
        let square = motion.mask_size;
        let id = motion.try_new_mask("Left".into()).unwrap().id;
        let mask = motion.mask_mut(id).unwrap();
        mask.drawn = std::sync::Arc::new(recipe::rectangle(square, [0.0, 0.0], [0.5, 1.0]));
        mask.reshape();
        motion.try_new_mask(String::new()).unwrap();
        let waiting = Waiting {
            motion,
            loop_secs: 4.0,
            song: None,
            name: "old".into(),
        };
        let Opened::Document(document) = open(&png, Some(waiting)).unwrap() else {
            panic!("a picture is a document");
        };
        let size = mask_size([400, 200]);
        let mask = document.work.motion.mask(id).unwrap();
        assert_eq!(mask.shaped.len(), size[0] * size[1]);
        let at = |x: usize, y: usize| mask.shaped[y * size[0] + x];
        assert_eq!((at(100, 400), at(900, 400)), (255, 0));
        assert!(!document.dirty() && document.name == "old");
        assert!(
            document
                .work
                .motion
                .masks
                .iter()
                .all(|m| !m.name.is_empty())
        );
    }
}

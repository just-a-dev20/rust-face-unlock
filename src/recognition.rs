use std::{fs, path::Path};

use anyhow::{Context, Result, bail, ensure};
use facecore::{BgrImage, FaceEngine, Settings, config, cosine_similarity};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MATCH: f64 = 0.55;
const CENTER: f32 = 0.10;
const TURN: f32 = 0.17;

pub fn load(dir: &Path) -> Result<FaceEngine> {
    let model = |name: &str| -> Result<Vec<u8>> {
        let path = dir.join(name);
        let bytes = fs::read(&path).with_context(|| format!("Modell {} lesen", path.display()))?;
        let checksum = format!("{:x}  {name}", Sha256::digest(&bytes));
        ensure!(
            include_str!("../models.sha256")
                .lines()
                .any(|line| line == checksum),
            "Falsche Prüfsumme für {name}"
        );
        Ok(bytes)
    };
    let settings = Settings {
        min_face_px: 80.0,
        reject_blurry: true,
        max_image_side: 1920,
        max_image_pixels: 1920 * 1080,
        ..Settings::default()
    };
    FaceEngine::from_bytes(
        settings,
        &model(config::DETECTOR_FILE)?,
        &model(config::RECOGNIZER_FILE)?,
    )
}

#[derive(Serialize, Deserialize)]
pub struct Template {
    rgb: Vec<f32>,
    ir: Vec<f32>,
}

impl Template {
    pub fn validate(&self) -> Result<()> {
        for vector in [&self.rgb, &self.ir] {
            let norm: f32 = vector.iter().map(|x| x * x).sum();
            ensure!(
                vector.len() == config::EMBEDDING_DIM && (0.999..=1.001).contains(&norm),
                "Ungültiges Gesichtsprofil"
            );
        }
        Ok(())
    }

    fn matches(&self, other: &Self) -> bool {
        cosine_similarity(&self.rgb, &other.rgb).is_some_and(|s| s >= MATCH)
            && cosine_similarity(&self.ir, &other.ir).is_some_and(|s| s >= MATCH)
    }
}

pub struct Observation {
    face: Template,
    yaw: [f32; 2],
}

// Project the nose onto the eye axis, in units of eye separation. Positive
// means the person's left in an unmirrored camera image.
fn yaw([a, b, nose, _, _]: [[f32; 2]; 5]) -> Result<f32> {
    let (x, y) = (b[0] - a[0], b[1] - a[1]);
    let distance_sq = x * x + y * y;
    ensure!(distance_sq >= 20.0 * 20.0, "Augenabstand zu klein");
    let offset = ((nose[0] - a[0]) * x + (nose[1] - a[1]) * y) / distance_sq - 0.5;
    ensure!(offset.is_finite(), "Ungültige Gesichtsmerkmale");
    Ok(offset)
}

fn analyze(engine: &FaceEngine, image: &BgrImage, rgb: bool) -> Result<Option<(Vec<f32>, f32)>> {
    let face = match engine.analyze(image) {
        Ok(face) => face,
        Err(err) => match err.code {
            "NO_FACE" | "FACE_TOO_SMALL" | "FACE_BLURRY" => return Ok(None),
            "MULTIPLE_FACES" => bail!("Mehr als ein Gesicht erkannt"),
            _ => return Err(err.into()),
        },
    };
    if rgb {
        let pixels = face.aligned.data.as_chunks::<3>().0.iter();
        let count = pixels.len();
        let colored = pixels
            .filter(|p| p[0].abs_diff(p[1]).max(p[1].abs_diff(p[2])) > 5)
            .count();
        ensure!(
            colored * 10 >= count,
            "RGB-Gesicht ohne ausreichende Farbinformation"
        );
    }
    Ok(Some((engine.embed(&face)?, yaw(face.face.landmarks())?)))
}

pub fn observe(engine: &FaceEngine, images: (BgrImage, BgrImage)) -> Result<Option<Observation>> {
    let Some((rgb, x)) = analyze(engine, &images.0, true).context("RGB")? else {
        return Ok(None);
    };
    let Some((ir, y)) = analyze(engine, &images.1, false).context("IR")? else {
        return Ok(None);
    };
    let face = Template { rgb, ir };
    face.validate()?;
    Ok(Some(Observation { face, yaw: [x, y] }))
}

#[derive(Default)]
pub struct Enrollment(Vec<Template>);

impl Enrollment {
    pub fn count(&self) -> usize {
        self.0.len()
    }
    pub fn add(&mut self, observation: Observation) -> Result<Option<Template>> {
        if !observation.yaw.iter().all(|v| v.abs() <= CENTER) {
            return Ok(None);
        }
        ensure!(
            self.0.iter().all(|t| t.matches(&observation.face)),
            "Aufnahmen passen nicht zusammen"
        );
        self.0.push(observation.face);
        if self.0.len() < 5 {
            return Ok(None);
        }
        let average = |select: fn(&Template) -> &[f32]| {
            let mut sum = vec![0.0; config::EMBEDDING_DIM];
            for template in &self.0 {
                for (value, sample) in sum.iter_mut().zip(select(template)) {
                    *value += sample;
                }
            }
            let norm = sum.iter().map(|x| x * x).sum::<f32>().sqrt();
            sum.iter().map(|x| x / norm).collect()
        };
        let face = Template {
            rgb: average(|t| &t.rgb),
            ir: average(|t| &t.ir),
        };
        face.validate()?;
        Ok(Some(face))
    }
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum Stage {
    Center,
    Turn,
    Return,
    Done,
}

pub struct Challenge {
    left: bool,
    stage: Stage,
    consecutive: u8,
}

impl Challenge {
    pub fn new(left: bool) -> Self {
        Self {
            left,
            stage: Stage::Center,
            consecutive: 0,
        }
    }

    pub fn prompt(&self) -> &'static str {
        match self.stage {
            Stage::Center => "Gerade in die Kameras schauen.",
            Stage::Turn if self.left => "Kopf leicht nach links drehen und kurz halten.",
            Stage::Turn => "Kopf leicht nach rechts drehen und kurz halten.",
            Stage::Return => "Wieder geradeaus schauen.",
            Stage::Done => "Gesicht erkannt.",
        }
    }

    pub fn advance(&mut self, profile: &Template, sample: Option<Observation>) -> Result<Stage> {
        let Some(observation) = sample else {
            self.consecutive = 0;
            return Ok(self.stage);
        };
        ensure!(
            profile.matches(&observation.face),
            "Gesicht stimmt nicht überein"
        );
        let matches = observation.yaw.iter().all(|&x| match self.stage {
            Stage::Center | Stage::Return => x.abs() <= CENTER,
            Stage::Turn if self.left => x >= TURN,
            Stage::Turn => x <= -TURN,
            Stage::Done => false,
        });
        self.consecutive = if matches { self.consecutive + 1 } else { 0 };
        if self.consecutive == 2 {
            self.consecutive = 0;
            self.stage = match self.stage {
                Stage::Center => Stage::Turn,
                Stage::Turn => Stage::Return,
                Stage::Return | Stage::Done => Stage::Done,
            };
        }
        Ok(self.stage)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vector(index: usize) -> Vec<f32> {
        let mut v = vec![0.0; config::EMBEDDING_DIM];
        v[index] = 1.0;
        v
    }

    fn sample(rgb: f32, ir: f32) -> Observation {
        Observation {
            face: Template {
                rgb: vector(0),
                ir: vector(1),
            },
            yaw: [rgb, ir],
        }
    }

    #[test]
    fn both_cameras_must_match() {
        let profile = sample(0., 0.).face;
        for (rgb, ir) in [(0, 2), (2, 1), (1, 0)] {
            let other = Template {
                rgb: vector(rgb),
                ir: vector(ir),
            };
            assert!(!profile.matches(&other));
        }
    }

    #[test]
    fn malformed_templates_are_rejected() {
        for v in [vec![], vec![0.0; 128], vec![f32::NAN; 128], vec![1.0; 128]] {
            let profile = Template {
                rgb: vector(0),
                ir: v,
            };
            assert!(profile.validate().is_err());
        }
    }

    #[test]
    fn enrollment_needs_five_consistent_pairs() {
        let mut enrollment = Enrollment::default();
        for _ in 0..4 {
            assert!(enrollment.add(sample(0., 0.)).unwrap().is_none());
        }
        let mut mismatch = sample(0., 0.);
        mismatch.face.ir = vector(0);
        assert!(enrollment.add(mismatch).is_err());
        let profile = enrollment.add(sample(0., 0.)).unwrap().unwrap();
        assert!(profile.matches(&sample(0., 0.).face));
    }

    #[test]
    fn requires_synchronized_turn_and_return_in_requested_direction() {
        for sign in [1., -1.] {
            let mut challenge = Challenge::new(sign > 0.);
            let profile = sample(0., 0.).face;
            let turn = sign * 0.22;
            let mut feed = |pair| challenge.advance(&profile, pair).unwrap();
            assert_eq!(feed(Some(sample(0., 0.))), Stage::Center);
            assert_eq!(feed(None), Stage::Center);
            assert_eq!(feed(Some(sample(0., 0.))), Stage::Center);
            assert_eq!(feed(Some(sample(0., 0.))), Stage::Turn);
            for _ in 0..4 {
                assert_eq!(feed(Some(sample(0., 0.))), Stage::Turn);
                assert_eq!(feed(Some(sample(turn, 0.))), Stage::Turn);
                assert_eq!(feed(Some(sample(-turn, -turn))), Stage::Turn);
            }
            assert_eq!(feed(Some(sample(turn, turn))), Stage::Turn);
            assert_eq!(feed(Some(sample(turn, turn))), Stage::Return);
            assert_eq!(feed(Some(sample(0., 0.))), Stage::Return);
            assert_eq!(feed(Some(sample(0., 0.))), Stage::Done);
        }
    }

    #[test]
    #[ignore = "requires make models and OpenCV test fixtures"]
    fn real_models() -> Result<()> {
        let engine = load(Path::new("models"))?;
        let mut faces = Vec::new();
        for name in ["david1", "david2", "100040721_1"] {
            let image = engine.decode(&fs::read(format!("target/fixtures/{name}.jpg"))?)?;
            let rgb = facecore::resize::resize_area(&image, image.width * 2, image.height * 2);
            // Exercise the monochrome path. These fixtures are not real IR data.
            let mut gray = rgb.clone();
            for (p, luma) in gray
                .data
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .zip(rgb.to_gray())
            {
                p.fill(luma);
            }
            let observation = observe(&engine, (rgb, gray))?.context("no face")?;
            assert!(observation.yaw.iter().all(|v| v.abs() < CENTER));
            faces.push(observation.face);
        }
        assert!(faces[0].matches(&faces[1]));
        assert!(!faces[0].matches(&faces[2]));
        let blank = BgrImage::new(640, 480);
        assert!(observe(&engine, (blank.clone(), blank))?.is_none());
        Ok(())
    }
}

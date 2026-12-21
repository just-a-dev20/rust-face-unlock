use std::{
    fs,
    path::Path,
    time::{Duration, Instant},
};

use anyhow::{Context, Result, bail, ensure};
use facecore::{BgrImage, FaceEngine, Settings, config, cosine_similarity};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const MATCH: f64 = 0.55;
const CENTER: f32 = 0.10;
const TURN: f32 = 0.17;
const MAX_YAW_DIFF: f32 = 0.15;
const MAX_CENTER_SHIFT: f32 = 0.15;
const MIN_SCALE_RATIO: f32 = 0.70;
const MAX_SCALE_RATIO: f32 = 1.43;
const STEP_TIMEOUT: Duration = Duration::from_secs(5);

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

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq)]
pub struct Alignment {
    center_delta: [f32; 2],
    scale_ratio: f32,
}

impl Alignment {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.center_delta
                .iter()
                .all(|v| v.is_finite() && v.abs() <= 1.0)
                && self.scale_ratio.is_finite()
                && (0.2..=5.0).contains(&self.scale_ratio),
            "Ungültiges Gesichtsprofil"
        );
        Ok(())
    }

    fn matches(&self, other: &Self) -> bool {
        let dx = (self.center_delta[0] - other.center_delta[0]).abs();
        let dy = (self.center_delta[1] - other.center_delta[1]).abs();
        let ratio = other.scale_ratio / self.scale_ratio;
        dx <= MAX_CENTER_SHIFT
            && dy <= MAX_CENTER_SHIFT
            && (MIN_SCALE_RATIO..=MAX_SCALE_RATIO).contains(&ratio)
    }
}

#[derive(Serialize, Deserialize)]
pub struct Template {
    rgb: Vec<f32>,
    ir: Vec<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    alignment: Option<Alignment>,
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
        if let Some(alignment) = &self.alignment {
            alignment.validate()?;
        }
        Ok(())
    }

    fn matches(&self, other: &Self) -> bool {
        cosine_similarity(&self.rgb, &other.rgb).is_some_and(|s| s >= MATCH)
            && cosine_similarity(&self.ir, &other.ir).is_some_and(|s| s >= MATCH)
    }

    fn alignment_matches(&self, observed: Alignment) -> bool {
        self.alignment
            .is_none_or(|expected| expected.matches(&observed))
    }
}

pub struct Observation {
    face: Template,
    yaw: [f32; 2],
    alignment: Alignment,
}

#[derive(Clone, Copy)]
struct Pose {
    yaw: f32,
    center: [f32; 2],
    scale: f32,
}

// Project the nose onto the eye axis, in units of eye separation. Positive
// means the person's left in an unmirrored camera image.
fn pose([a, b, nose, _, _]: [[f32; 2]; 5], image: &BgrImage) -> Result<Pose> {
    let (x, y) = (b[0] - a[0], b[1] - a[1]);
    let distance_sq = x * x + y * y;
    ensure!(distance_sq >= 20.0 * 20.0, "Augenabstand zu klein");
    let offset = ((nose[0] - a[0]) * x + (nose[1] - a[1]) * y) / distance_sq - 0.5;
    let w = image.width.max(1) as f32;
    let h = image.height.max(1) as f32;
    let center = [(a[0] + b[0]) * 0.5 / w, (a[1] + b[1]) * 0.5 / h];
    let scale = distance_sq.sqrt() / w.min(h);
    ensure!(
        offset.is_finite()
            && center.iter().all(|v| v.is_finite())
            && scale.is_finite()
            && scale > 0.0,
        "Ungültige Gesichtsmerkmale"
    );
    Ok(Pose {
        yaw: offset,
        center,
        scale,
    })
}

fn analyze(engine: &FaceEngine, image: &BgrImage, rgb: bool) -> Result<Option<(Vec<f32>, Pose)>> {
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
    Ok(Some((
        engine.embed(&face)?,
        pose(face.face.landmarks(), image)?,
    )))
}

pub fn observe(engine: &FaceEngine, images: (BgrImage, BgrImage)) -> Result<Option<Observation>> {
    let Some((rgb, rgb_pose)) = analyze(engine, &images.0, true).context("RGB")? else {
        return Ok(None);
    };
    let Some((ir, ir_pose)) = analyze(engine, &images.1, false).context("IR")? else {
        return Ok(None);
    };
    let alignment = Alignment {
        center_delta: [
            ir_pose.center[0] - rgb_pose.center[0],
            ir_pose.center[1] - rgb_pose.center[1],
        ],
        scale_ratio: ir_pose.scale / rgb_pose.scale,
    };
    alignment.validate()?;
    let face = Template {
        rgb,
        ir,
        alignment: Some(alignment),
    };
    face.validate()?;
    Ok(Some(Observation {
        face,
        yaw: [rgb_pose.yaw, ir_pose.yaw],
        alignment,
    }))
}

#[derive(Default)]
pub struct Enrollment {
    samples: Vec<Template>,
    alignments: Vec<Alignment>,
}

impl Enrollment {
    pub fn count(&self) -> usize {
        self.samples.len()
    }
    pub fn add(&mut self, observation: Observation) -> Result<Option<Template>> {
        if !observation.yaw.iter().all(|v| v.abs() <= CENTER)
            || (observation.yaw[0] - observation.yaw[1]).abs() > MAX_YAW_DIFF
        {
            return Ok(None);
        }
        ensure!(
            self.samples.iter().all(|t| t.matches(&observation.face)),
            "Aufnahmen passen nicht zusammen"
        );
        self.samples.push(observation.face);
        self.alignments.push(observation.alignment);
        if self.samples.len() < 5 {
            return Ok(None);
        }
        let average = |select: fn(&Template) -> &[f32]| {
            let mut sum = vec![0.0; config::EMBEDDING_DIM];
            for template in &self.samples {
                for (value, sample) in sum.iter_mut().zip(select(template)) {
                    *value += sample;
                }
            }
            let norm = sum.iter().map(|x| x * x).sum::<f32>().sqrt();
            sum.iter().map(|x| x / norm).collect()
        };
        let n = self.alignments.len() as f32;
        let alignment = Alignment {
            center_delta: [
                self.alignments
                    .iter()
                    .map(|a| a.center_delta[0])
                    .sum::<f32>()
                    / n,
                self.alignments
                    .iter()
                    .map(|a| a.center_delta[1])
                    .sum::<f32>()
                    / n,
            ],
            scale_ratio: self.alignments.iter().map(|a| a.scale_ratio).sum::<f32>() / n,
        };
        let face = Template {
            rgb: average(|t| &t.rgb),
            ir: average(|t| &t.ir),
            alignment: Some(alignment),
        };
        face.validate()?;
        Ok(Some(face))
    }
}

#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum Stage {
    Center,
    Turn(usize),
    Return(usize),
    Done,
}

pub struct Challenge {
    turns: [bool; 2],
    holds: [u8; 2],
    stage: Stage,
    consecutive: u8,
    opposite: u8,
    step_deadline: Instant,
}

impl Challenge {
    pub fn from_entropy(entropy: u32, now: Instant) -> Self {
        let turns = [entropy & 1 == 0, entropy & 2 == 0];
        let holds = [
            2 + ((entropy >> 2) & 1) as u8,
            2 + ((entropy >> 3) & 1) as u8,
        ];
        Self::new(turns, holds, now)
    }

    pub fn new(turns: [bool; 2], holds: [u8; 2], now: Instant) -> Self {
        Self {
            turns,
            holds: holds.map(|h| h.max(2)),
            stage: Stage::Center,
            consecutive: 0,
            opposite: 0,
            step_deadline: now + STEP_TIMEOUT,
        }
    }

    pub fn prompt(&self) -> &'static str {
        match self.stage {
            Stage::Center => "Gerade in die Kameras schauen.",
            Stage::Turn(i) if self.turns[i] => "Kopf leicht nach links drehen und kurz halten.",
            Stage::Turn(_) => "Kopf leicht nach rechts drehen und kurz halten.",
            Stage::Return(_) => "Wieder geradeaus schauen.",
            Stage::Done => "Gesicht erkannt.",
        }
    }

    fn required_hold(&self) -> u8 {
        match self.stage {
            Stage::Turn(i) => self.holds[i],
            Stage::Center | Stage::Return(_) | Stage::Done => 2,
        }
    }

    pub fn advance(
        &mut self,
        profile: &Template,
        sample: Option<Observation>,
        now: Instant,
    ) -> Result<Stage> {
        ensure!(
            now < self.step_deadline,
            "Zeit für den aktuellen Schritt abgelaufen."
        );
        let Some(observation) = sample else {
            self.consecutive = 0;
            self.opposite = 0;
            return Ok(self.stage);
        };
        ensure!(
            profile.matches(&observation.face),
            "Gesicht stimmt nicht überein"
        );
        ensure!(
            profile.alignment_matches(observation.alignment),
            "Kameras erfassen nicht dasselbe Gesicht"
        );
        if (observation.yaw[0] - observation.yaw[1]).abs() > MAX_YAW_DIFF {
            self.consecutive = 0;
            self.opposite = 0;
            return Ok(self.stage);
        }
        if let Stage::Turn(i) = self.stage {
            let wrong_direction = observation
                .yaw
                .iter()
                .all(|&x| if self.turns[i] { x <= -TURN } else { x >= TURN });
            self.opposite = if wrong_direction {
                self.opposite + 1
            } else {
                0
            };
            ensure!(self.opposite < 2, "Kopf in die falsche Richtung gedreht");
        } else {
            self.opposite = 0;
        }
        let matches = observation.yaw.iter().all(|&x| match self.stage {
            Stage::Center | Stage::Return(_) => x.abs() <= CENTER,
            Stage::Turn(i) if self.turns[i] => x >= TURN,
            Stage::Turn(_) => x <= -TURN,
            Stage::Done => false,
        });
        self.consecutive = if matches { self.consecutive + 1 } else { 0 };
        if self.consecutive == self.required_hold() {
            self.consecutive = 0;
            self.opposite = 0;
            self.step_deadline = now + STEP_TIMEOUT;
            self.stage = match self.stage {
                Stage::Center => Stage::Turn(0),
                Stage::Turn(i) => Stage::Return(i),
                Stage::Return(0) => Stage::Turn(1),
                Stage::Return(_) | Stage::Done => Stage::Done,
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

    fn base_alignment() -> Alignment {
        Alignment {
            center_delta: [0.0, 0.0],
            scale_ratio: 1.0,
        }
    }

    fn sample(rgb: f32, ir: f32) -> Observation {
        sample_with_alignment(rgb, ir, base_alignment())
    }

    fn sample_with_alignment(rgb: f32, ir: f32, alignment: Alignment) -> Observation {
        Observation {
            face: Template {
                rgb: vector(0),
                ir: vector(1),
                alignment: Some(alignment),
            },
            yaw: [rgb, ir],
            alignment,
        }
    }

    #[test]
    fn both_cameras_must_match() {
        let profile = sample(0., 0.).face;
        for (rgb, ir) in [(0, 2), (2, 1), (1, 0)] {
            let other = Template {
                rgb: vector(rgb),
                ir: vector(ir),
                alignment: Some(base_alignment()),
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
                alignment: None,
            };
            assert!(profile.validate().is_err());
        }
        let bad_align = Template {
            rgb: vector(0),
            ir: vector(1),
            alignment: Some(Alignment {
                center_delta: [f32::NAN, 0.0],
                scale_ratio: 1.0,
            }),
        };
        assert!(bad_align.validate().is_err());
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
        assert!(profile.alignment.is_some());
    }

    #[test]
    fn requires_synchronized_turns_and_rejects_wrong_direction() {
        let now = Instant::now();
        for (turns, holds) in [([true, false], [2, 3]), ([false, true], [3, 2])] {
            let mut challenge = Challenge::new(turns, holds, now);
            let profile = sample(0., 0.).face;
            let sign = |i: usize| if turns[i] { 1. } else { -1. };
            let mut feed = |pair| challenge.advance(&profile, pair, now).unwrap();

            assert_eq!(feed(Some(sample(0., 0.))), Stage::Center);
            assert_eq!(feed(None), Stage::Center);
            assert_eq!(feed(Some(sample(0., 0.))), Stage::Center);
            assert_eq!(feed(Some(sample(0., 0.))), Stage::Turn(0));

            let t0 = sign(0) * 0.22;
            // Desynced yaw does not advance and a single wrong-way sample does not fail immediately.
            assert_eq!(feed(Some(sample(t0, 0.))), Stage::Turn(0));
            assert_eq!(feed(Some(sample(-t0, -t0))), Stage::Turn(0));
            assert_eq!(feed(Some(sample(0., 0.))), Stage::Turn(0));
            for step in 1..holds[0] {
                assert_eq!(feed(Some(sample(t0, t0))), Stage::Turn(0));
                assert!(step < holds[0]);
            }
            assert_eq!(feed(Some(sample(t0, t0))), Stage::Return(0));
            assert_eq!(feed(Some(sample(0., 0.))), Stage::Return(0));
            assert_eq!(feed(Some(sample(0., 0.))), Stage::Turn(1));

            let t1 = sign(1) * 0.22;
            for _ in 1..holds[1] {
                assert_eq!(feed(Some(sample(t1, t1))), Stage::Turn(1));
            }
            assert_eq!(feed(Some(sample(t1, t1))), Stage::Return(1));
            assert_eq!(feed(Some(sample(0., 0.))), Stage::Return(1));
            assert_eq!(feed(Some(sample(0., 0.))), Stage::Done);

            // Confirmed opposite turn fails immediately.
            let mut wrong = Challenge::new(turns, holds, now);
            assert_eq!(
                wrong.advance(&profile, Some(sample(0., 0.)), now).unwrap(),
                Stage::Center
            );
            assert_eq!(
                wrong.advance(&profile, Some(sample(0., 0.)), now).unwrap(),
                Stage::Turn(0)
            );
            assert_eq!(
                wrong
                    .advance(&profile, Some(sample(-t0, -t0)), now)
                    .unwrap(),
                Stage::Turn(0)
            );
            assert!(
                wrong
                    .advance(&profile, Some(sample(-t0, -t0)), now)
                    .is_err()
            );
        }
    }

    #[test]
    fn rejects_cross_camera_alignment_mismatch_and_step_timeout() {
        let now = Instant::now();
        let profile = sample(0., 0.).face;
        let mut challenge = Challenge::new([true, false], [2, 2], now);
        let shifted = sample_with_alignment(
            0.,
            0.,
            Alignment {
                center_delta: [0.25, 0.0],
                scale_ratio: 1.0,
            },
        );
        assert!(challenge.advance(&profile, Some(shifted), now).is_err());
        assert!(
            challenge
                .advance(&profile, Some(sample(0., 0.)), now + STEP_TIMEOUT)
                .is_err()
        );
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

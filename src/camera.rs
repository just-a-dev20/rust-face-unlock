use std::{fs, path::Path, time::Duration};

use anyhow::{Context, Result, ensure};
use facecore::{BgrImage, FaceEngine};
use nix::time::{ClockId, clock_gettime};
use serde::{Deserialize, Serialize};
use v4l::{
    Device, Format, FourCC,
    buffer::{Flags, Type},
    io::{mmap::Stream, traits::CaptureStream},
    video::Capture,
};

#[derive(Debug, PartialEq, Serialize, Deserialize)]
pub struct CameraId {
    pub index: usize,
    bus: String,
    driver: String,
    pub card: String,
}

fn sanitize_label(raw: &str) -> String {
    raw.chars()
        .filter(|c| !c.is_control())
        .collect::<String>()
        .trim()
        .to_owned()
}

fn is_hardware_device(path: &Path, driver: &str, bus: &str) -> bool {
    if !path.starts_with("/sys/devices")
        || path.starts_with("/sys/devices/virtual")
        || driver == "vivid"
        || bus.is_empty()
    {
        return false;
    }
    let has_vhci = path.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|s| s.starts_with("vhci_hcd"))
    });
    if has_vhci {
        return false;
    }
    path.components().any(|c| {
        c.as_os_str()
            .to_str()
            .is_some_and(|s| s.starts_with("pci") || s.starts_with("usb"))
    })
}

fn open(index: usize) -> Result<(Device, CameraId)> {
    let device = Device::new(index).with_context(|| format!("/dev/video{index} öffnen"))?;
    let path = fs::canonicalize(format!("/sys/class/video4linux/video{index}"))?;
    let caps = device.query_caps()?;
    ensure!(
        is_hardware_device(&path, &caps.driver, &caps.bus),
        "Virtuelle oder nicht unterstützte Kamera abgelehnt"
    );
    let id = CameraId {
        index,
        bus: caps.bus,
        driver: caps.driver,
        card: sanitize_label(&caps.card),
    };
    Ok((device, id))
}

const RGB: &[&[u8; 4]] = &[b"MJPG", b"YUYV"];
const IR: &[&[u8; 4]] = &[b"GREY", b"Y10 ", b"Y12 ", b"Y16 "];

type Formats = &'static [&'static [u8; 4]];

fn supports(device: &Device, formats: Formats) -> Result<Option<FourCC>> {
    let offered = device.enum_formats()?;
    Ok(formats
        .iter()
        .map(|code| FourCC::new(code))
        .find(|code| offered.iter().any(|f| f.fourcc == *code)))
}

#[derive(Serialize)]
pub struct Choice {
    index: usize,
    role: &'static str,
    label: String,
}

pub fn choices() -> Vec<Choice> {
    let mut choices = Vec::new();
    for node in v4l::context::enum_devices() {
        let Some(index) = node
            .path()
            .to_str()
            .and_then(|s| s.strip_prefix("/dev/video"))
            .and_then(|s| s.parse().ok())
        else {
            continue;
        };
        match open(index) {
            Ok((device, id)) => {
                for (role, formats) in [("RGB", RGB), ("IR", IR)] {
                    if let Ok(Some(code)) = supports(&device, formats) {
                        choices.push(Choice {
                            index,
                            role,
                            label: format!("{} · /dev/video{index} · {code}", id.card),
                        });
                    }
                }
            }
            Err(err) => eprintln!("{err:#}"),
        }
    }
    choices.sort_by_key(|c| c.index);
    choices
}

pub fn list() -> Result<()> {
    let cameras = choices();
    for camera in &cameras {
        let role = if camera.role == "IR" { "IR?" } else { "RGB" };
        println!("{role}  {}", camera.label);
    }
    ensure!(
        !cameras.is_empty(),
        "Keine zugängliche, unterstützte V4L2-Kamera gefunden"
    );
    Ok(())
}

#[derive(Serialize, Deserialize)]
pub struct Devices {
    pub rgb: CameraId,
    pub ir: CameraId,
}

pub struct Cameras {
    rgb: Camera,
    ir: Camera,
}

impl Cameras {
    pub fn start(rgb: usize, ir: usize, expected: Option<&Devices>) -> Result<Self> {
        ensure!(rgb != ir, "RGB und IR benötigen verschiedene Videogeräte");
        Ok(Self {
            rgb: Camera::start(rgb, RGB, expected.map(|d| &d.rgb)).context("RGB-Kamera")?,
            ir: Camera::start(ir, IR, expected.map(|d| &d.ir)).context("IR-Kamera")?,
        })
    }

    pub fn devices(self) -> Devices {
        Devices {
            rgb: self.rgb.id,
            ir: self.ir.id,
        }
    }

    pub fn capture(&mut self, engine: &FaceEngine) -> Result<(BgrImage, BgrImage)> {
        // Discard frames buffered during inference or before the latest prompt.
        let since = monotonic()?;
        let (rgb_time, rgb) = self.rgb.fresh(engine, since).context("RGB-Aufnahme")?;
        let (ir_time, ir) = self.ir.fresh(engine, since).context("IR-Aufnahme")?;
        ensure!(
            synchronized(rgb_time, ir_time),
            "RGB- und IR-Bilder liegen zeitlich zu weit auseinander"
        );
        Ok((rgb, ir))
    }
}

fn synchronized(rgb: Duration, ir: Duration) -> bool {
    rgb.abs_diff(ir) <= Duration::from_millis(120)
}

fn monotonic() -> Result<Duration> {
    Ok(clock_gettime(ClockId::CLOCK_MONOTONIC)?.into())
}

struct Camera {
    id: CameraId,
    format: Format,
    stream: Stream<'static>,
}

impl Camera {
    fn start(index: usize, formats: Formats, expected: Option<&CameraId>) -> Result<Self> {
        let (device, id) = open(index)?;
        ensure!(
            expected.is_none_or(|old| old == &id),
            "Kamera hat sich geändert"
        );
        let supported = device.enum_formats()?;
        let format = formats
            .iter()
            .copied()
            .filter(|code| supported.iter().any(|f| f.fourcc.repr == **code))
            .find_map(|code| {
                let request = Format::new(640, 480, FourCC::new(code));
                device.set_format(&request).ok().filter(|f| {
                    f.fourcc == request.fourcc
                        && (160..=1920).contains(&f.width)
                        && (120..=1080).contains(&f.height)
                })
            })
            .context("Kein passendes Videoformat (Auflösung oder Pixelformat)")?;
        let mut stream = Stream::with_buffers(&device, Type::VideoCapture, 3)?;
        stream.set_timeout(Duration::from_secs(2));
        // Let the camera adjust its exposure before measuring face quality.
        for _ in 0..4 {
            stream.next()?;
        }
        Ok(Self { id, format, stream })
    }

    fn fresh(&mut self, engine: &FaceEngine, since: Duration) -> Result<(Duration, BgrImage)> {
        for _ in 0..12 {
            let (buffer, meta) = self.stream.next()?;
            ensure!(
                !meta.flags.contains(Flags::ERROR),
                "Fehlerhaftes Kamerabild"
            );
            ensure!(
                meta.flags & Flags::TIMESTAMP_MASK == Flags::TIMESTAMP_MONOTONIC,
                "Treiber liefert keine monotonen Zeitstempel"
            );
            let ts = meta.timestamp;
            ensure!(
                ts.sec >= 0 && (0..1_000_000).contains(&ts.usec),
                "Fehlerhafter Zeitstempel"
            );
            let time = Duration::from(ts);
            if time < since {
                continue;
            }
            ensure!(time <= monotonic()?, "Zeitstempel liegt in der Zukunft");
            let data = buffer
                .get(..meta.bytesused as usize)
                .context("Ungültige Bildlänge")?;
            let frame = if self.format.fourcc.repr == *b"MJPG" {
                ensure!(data.starts_with(&[0xff, 0xd8]), "Ungültiges MJPEG-Bild");
                let frame = engine.decode(data)?;
                ensure!(
                    (frame.width, frame.height)
                        == (self.format.width as usize, self.format.height as usize),
                    "Unerwartete MJPEG-Auflösung"
                );
                frame
            } else {
                raw_image(&self.format, data)?
            };
            return Ok((time, frame));
        }
        anyhow::bail!("Kamera liefert keine aktuellen Bilder")
    }
}

fn raw_image(format: &Format, data: &[u8]) -> Result<BgrImage> {
    let (w, h) = (format.width as usize, format.height as usize);
    let bits = match &format.fourcc.repr {
        b"GREY" => 8,
        b"Y10 " => 10,
        b"Y12 " => 12,
        b"Y16 " => 16,
        b"YUYV" if w.is_multiple_of(2) => 0,
        _ => anyhow::bail!("Ungültiges Pixelformat"),
    };
    let row_len = if bits == 8 { w } else { w * 2 };
    let stride = format.stride as usize;
    ensure!(
        stride >= row_len && data.len() >= stride * h,
        "Unvollständiges Kamerabild"
    );
    let mut image = BgrImage::new(w, h);
    for (row, out) in data
        .chunks_exact(stride)
        .zip(image.data.chunks_exact_mut(w * 3))
    {
        if bits == 8 {
            for (pixel, &y) in out.as_chunks_mut::<3>().0.iter_mut().zip(row) {
                pixel.fill(y);
            }
        } else if bits > 8 {
            for (pixel, bytes) in out
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .zip(row.as_chunks::<2>().0.iter())
            {
                let value = u16::from_le_bytes([bytes[0], bytes[1]]);
                pixel.fill((value >> (bits - 8)) as u8);
            }
        } else {
            // ITU-R BT.601 limited range. Each pair of pixels shares U and V.
            for (pair, dest) in row[..row_len]
                .as_chunks::<4>()
                .0
                .iter()
                .zip(out.as_chunks_mut::<6>().0.iter_mut())
            {
                let u = i32::from(pair[1]) - 128;
                let v = i32::from(pair[3]) - 128;
                for (y, pixel) in [pair[0], pair[2]]
                    .into_iter()
                    .zip(dest.as_chunks_mut::<3>().0.iter_mut())
                {
                    let luma = 298 * (i32::from(y) - 16) + 128;
                    let channel = |c: i32| ((luma + c) >> 8).clamp(0, 255) as u8;
                    pixel.copy_from_slice(&[
                        channel(516 * u),
                        channel(-100 * u - 208 * v),
                        channel(409 * v),
                    ]);
                }
            }
        }
    }
    Ok(image)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn converts_yuyv_with_padding_and_rejects_short_buffers() {
        let mut format = Format::new(2, 2, FourCC::new(b"YUYV"));
        format.stride = 6;
        let data = [16, 128, 235, 128, 0, 0, 81, 90, 81, 240, 0, 0];
        let frame = raw_image(&format, &data).unwrap();
        assert_eq!(frame.px(0, 0), [0; 3]);
        assert_eq!(frame.px(1, 0), [255; 3]);
        assert_eq!(frame.px(0, 1), [0, 0, 255]);
        assert!(raw_image(&format, &data[..7]).is_err());
    }

    #[test]
    fn rejects_stale_pairs_in_either_order() {
        let start = Duration::from_secs(40);
        let late = start + Duration::from_millis(121);
        assert!(synchronized(start, start + Duration::from_millis(120)));
        assert!(!synchronized(start, late));
        assert!(!synchronized(late, start));
    }

    #[test]
    fn rejects_shared_device() {
        assert!(Cameras::start(1, 1, None).is_err());
    }

    #[test]
    fn converts_ir_words() {
        for (code, max) in [(b"Y10 ", 1023u16), (b"Y12 ", 4095), (b"Y16 ", 65535)] {
            let mut format = Format::new(1, 1, FourCC::new(code));
            format.stride = 2;
            assert_eq!(
                raw_image(&format, &max.to_le_bytes()).unwrap().data,
                [255; 3]
            );
        }
    }

    #[test]
    fn converts_grey() {
        let mut format = Format::new(2, 1, FourCC::new(b"GREY"));
        format.stride = 2;
        assert_eq!(
            raw_image(&format, &[4, 9]).unwrap().data,
            [4, 4, 4, 9, 9, 9]
        );
    }

    #[test]
    fn filters_virtual_and_emulated_devices_and_strips_control_chars() {
        assert!(is_hardware_device(
            Path::new("/sys/devices/pci0000:00/0000:00:14.0/usb3/3-4/video4linux/video0"),
            "uvcvideo",
            "usb-0000:00:14.0-4",
        ));
        assert!(!is_hardware_device(
            Path::new("/sys/devices/virtual/video4linux/video0"),
            "v4l2loopback",
            "platform:v4l2loopback-000",
        ));
        assert!(!is_hardware_device(
            Path::new("/sys/devices/platform/vivid.0/video4linux/video0"),
            "vivid",
            "platform:vivid-000",
        ));
        assert!(!is_hardware_device(
            Path::new("/sys/devices/platform/vhci_hcd.0/usb5/5-1/video4linux/video0"),
            "uvcvideo",
            "usb-vhci_hcd.0-1",
        ));
        assert_eq!(sanitize_label("Cam\x1b[31m\n\t0"), "Cam[31m0");
    }
}

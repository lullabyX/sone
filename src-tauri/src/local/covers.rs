use image::codecs::jpeg::JpegEncoder;
use image::imageops::FilterType;
use image::{DynamicImage, ImageReader, Limits};
use sha2::{Digest, Sha256};
use std::collections::HashSet;
use std::fs;
use std::io::{self, Cursor};
use std::panic::catch_unwind;
use std::path::PathBuf;

const JPEG_QUALITY: u8 = 85;
const MAX_IMAGE_SIDE: u32 = 10_000;
/// Fits an RGB image with both sides at the limit.
const MAX_DECODED_BYTES: u64 = 3 * (MAX_IMAGE_SIDE as u64).pow(2);

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum CoverSize {
    Small = 320,
    Large = 1280,
}

/// A song's picture, scaled down and encoded, ready to be saved.
pub struct Cover {
    pub key: String,
    pub small: Vec<u8>,
    pub large: Vec<u8>,
}

impl Cover {
    /// Slow for large images: call it without holding any lock.
    pub fn from_image(bytes: &[u8]) -> Option<Self> {
        // A damaged file must not take the scan down if a decoder panics on it.
        catch_unwind(|| {
            let large = shrink(decode(bytes)?, CoverSize::Large);
            Some(Self {
                key: cover_key(bytes),
                large: jpeg(&large)?,
                small: jpeg(&shrink(large, CoverSize::Small))?,
            })
        })
        .ok()?
    }
}

/// Same picture, same key: the songs of an album share one cover.
pub fn cover_key(image: &[u8]) -> String {
    let digest = Sha256::digest(image);
    digest[..8].iter().map(|b| format!("{b:02x}")).collect()
}

/// What the frontend gets as `album.cover`; it appends "/320" or "/1280" to load it.
pub fn reference(key: &str) -> String {
    format!("local:{key}")
}

/// Also true for malformed references, so none is ever taken for an address.
pub fn is_local_cover(url: &str) -> bool {
    url.starts_with("local:")
}

pub fn parse_reference(reference: &str) -> Option<(&str, CoverSize)> {
    let (key, size) = reference.strip_prefix("local:")?.split_once('/')?;
    let size = match size {
        "320" => CoverSize::Small,
        "1280" => CoverSize::Large,
        _ => return None,
    };
    let is_key = key.len() == 16 && key.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    is_key.then_some((key, size))
}

/// The folder with the saved covers.
pub struct Covers {
    dir: PathBuf,
}

impl Covers {
    pub fn new(dir: PathBuf) -> Self {
        Self { dir }
    }

    pub fn path(&self, key: &str, size: CoverSize) -> PathBuf {
        self.dir.join(file_name(key, size))
    }

    pub fn read(&self, key: &str, size: CoverSize) -> Option<Vec<u8>> {
        fs::read(self.path(key, size)).ok()
    }

    /// An empty file, which a power cut can leave behind, doesn't count.
    pub fn has(&self, key: &str) -> bool {
        [CoverSize::Small, CoverSize::Large]
            .into_iter()
            .all(|size| fs::metadata(self.path(key, size)).is_ok_and(|meta| meta.len() > 0))
    }

    pub fn save(&self, cover: &Cover) -> io::Result<()> {
        fs::create_dir_all(&self.dir)?;
        for (size, bytes) in [
            (CoverSize::Small, &cover.small),
            (CoverSize::Large, &cover.large),
        ] {
            let path = self.path(&cover.key, size);
            let tmp = path.with_extension("jpg.tmp");
            fs::write(&tmp, bytes)?;
            fs::rename(&tmp, path)?;
        }
        Ok(())
    }

    /// Best effort: a cover left behind is only wasted space.
    pub fn remove_unused(&self, used: &HashSet<String>) {
        let keep: HashSet<_> = used
            .iter()
            .flat_map(|key| [CoverSize::Small, CoverSize::Large].map(|size| file_name(key, size)))
            .collect();
        for entry in fs::read_dir(&self.dir).into_iter().flatten().flatten() {
            if !entry.file_name().to_str().is_some_and(|n| keep.contains(n)) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

fn file_name(key: &str, size: CoverSize) -> String {
    format!("{key}-{}.jpg", size as u32)
}

/// The side limit also bounds the memory `resize` needs, which grows with the longer side.
fn decode(bytes: &[u8]) -> Option<DynamicImage> {
    let mut limits = Limits::default();
    limits.max_image_width = Some(MAX_IMAGE_SIDE);
    limits.max_image_height = Some(MAX_IMAGE_SIDE);
    limits.max_alloc = Some(MAX_DECODED_BYTES);
    let mut reader = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    reader.limits(limits);
    reader.decode().ok()
}

fn shrink(image: DynamicImage, size: CoverSize) -> DynamicImage {
    let max = size as u32;
    if image.width() <= max && image.height() <= max {
        return image;
    }
    image.resize(max, max, FilterType::Lanczos3)
}

fn jpeg(image: &DynamicImage) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    image
        .to_rgb8()
        .write_with_encoder(JpegEncoder::new_with_quality(&mut out, JPEG_QUALITY))
        .ok()?;
    Some(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::ImageFormat;

    fn encoded(width: u32, height: u32, format: ImageFormat) -> Vec<u8> {
        let mut out = Cursor::new(Vec::new());
        image::RgbImage::from_pixel(width, height, image::Rgb([200, 30, 30]))
            .write_to(&mut out, format)
            .unwrap();
        out.into_inner()
    }

    fn png(width: u32, height: u32) -> Vec<u8> {
        encoded(width, height, ImageFormat::Png)
    }

    fn size(jpeg: &[u8]) -> (u32, u32) {
        assert_eq!(image::guess_format(jpeg).unwrap(), ImageFormat::Jpeg);
        let image = image::load_from_memory(jpeg).unwrap();
        (image.width(), image.height())
    }

    #[test]
    fn covers_only_shrink_and_keep_their_shape() {
        let sizes = |width, height| {
            let cover = Cover::from_image(&png(width, height)).unwrap();
            (size(&cover.small), size(&cover.large))
        };
        assert_eq!(sizes(2000, 1000), ((320, 160), (1280, 640)));
        assert_eq!(sizes(500, 500), ((320, 320), (500, 500)));
        assert_eq!(sizes(100, 80), ((100, 80), (100, 80)));
    }

    #[test]
    fn an_image_that_does_not_decode_is_no_cover() {
        assert!(Cover::from_image(b"not an image").is_none());
        let half = png(200, 200);
        assert!(Cover::from_image(&half[..half.len() / 2]).is_none());
    }

    #[test]
    fn an_image_with_a_side_over_the_limit_is_no_cover() {
        for format in [ImageFormat::Jpeg, ImageFormat::Png, ImageFormat::WebP] {
            let cover = |width, height| Cover::from_image(&encoded(width, height, format));
            assert!(cover(10_001, 1).is_none(), "wide {format:?}");
            assert!(cover(1, 10_001).is_none(), "tall {format:?}");
            assert!(cover(10_000, 1).is_some(), "at the limit {format:?}");
            assert!(cover(600, 600).is_some(), "normal {format:?}");
        }
    }

    #[test]
    fn the_key_is_the_start_of_the_image_sha256() {
        assert_eq!(cover_key(b"abc"), "ba7816bf8f01cfea");
        let image = png(10, 10);
        assert_eq!(Cover::from_image(&image).unwrap().key, cover_key(&image));
    }

    #[test]
    fn only_well_formed_references_parse() {
        let key = "0123456789abcdef";
        assert_eq!(
            parse_reference("local:0123456789abcdef/320"),
            Some((key, CoverSize::Small))
        );
        assert_eq!(
            parse_reference("local:0123456789abcdef/1280"),
            Some((key, CoverSize::Large))
        );
        for bad in [
            "",
            "local:abc",
            "local:abc/320",
            "local:0123456789abcdef",
            "local:0123456789abcdef/",
            "local:0123456789abcdef/640",
            "local:0123456789abcdef/320/320",
            "local:0123456789ABCDEF/320",
            "local:../../x/320",
            "local:/etc/passwd",
            "0123456789abcdef/320",
        ] {
            assert_eq!(parse_reference(bad), None, "{bad}");
        }
    }

    #[test]
    fn every_local_reference_is_told_apart_from_addresses() {
        for local in [
            "local:0123456789abcdef/320",
            "local:0123456789abcdef",
            "local:../../etc/passwd",
            "local:",
        ] {
            assert!(is_local_cover(local), "{local}");
        }
        for other in [
            "https://resources.example/local:0123456789abcdef/320",
            "file:///etc/passwd",
            "",
        ] {
            assert!(!is_local_cover(other), "{other}");
        }
    }

    #[test]
    fn unused_covers_and_leftovers_are_removed() {
        let dir = tempfile::tempdir().unwrap();
        let covers = Covers::new(dir.path().join("covers"));
        covers.remove_unused(&HashSet::new());

        let used = Cover::from_image(&png(10, 10)).unwrap();
        let unused = Cover::from_image(&png(20, 20)).unwrap();
        covers.save(&used).unwrap();
        covers.save(&unused).unwrap();
        std::fs::write(dir.path().join("covers/half.jpg.tmp"), b"x").unwrap();

        covers.remove_unused(&HashSet::from([used.key.clone()]));
        assert_eq!(covers.read(&used.key, CoverSize::Small), Some(used.small));
        assert_eq!(covers.read(&used.key, CoverSize::Large), Some(used.large));
        assert_eq!(covers.read(&unused.key, CoverSize::Small), None);
        assert_eq!(
            std::fs::read_dir(dir.path().join("covers"))
                .unwrap()
                .count(),
            2
        );
    }
}

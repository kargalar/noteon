use std::cell::OnceCell;
use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Seek};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use base64::{Engine, engine::general_purpose::STANDARD};
use eframe::egui;
use image::{ImageDecoder, ImageFormat, ImageReader, Pixel};
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};

pub(crate) const MAX_IMAGES: usize = 4;
pub(crate) const MAX_IMAGE_BYTES: usize = 3 * 1024 * 1024;
const MAX_SOURCE_BYTES: usize = 32 * 1024 * 1024;
const IMAGE_EDGE: u32 = 2048;
const PREVIEW_EDGE: u32 = 96;
#[cfg(not(target_os = "android"))]
const EXTENSIONS: &[&str] = &["png", "jpg", "jpeg", "webp", "gif", "bmp", "tif", "tiff"];

#[derive(Clone, Deserialize, Serialize)]
pub(crate) struct ImagePreview {
    pub name: String,
    thumbnail: String,
    #[serde(skip)]
    texture: OnceCell<Option<egui::TextureHandle>>,
}

impl ImagePreview {
    pub fn texture(&self, context: &egui::Context) -> Option<&egui::TextureHandle> {
        self.texture
            .get_or_init(|| {
                let bytes = STANDARD.decode(&self.thumbnail).ok()?;
                let reader =
                    ImageReader::with_format(Cursor::new(bytes.as_slice()), ImageFormat::Jpeg);
                let (width, height) = reader.into_dimensions().ok()?;
                if !(1..=PREVIEW_EDGE).contains(&width) || !(1..=PREVIEW_EDGE).contains(&height) {
                    return None;
                }
                let rgb = image::load_from_memory_with_format(&bytes, ImageFormat::Jpeg)
                    .ok()?
                    .into_rgb8();
                let preview =
                    egui::ColorImage::from_rgb([width as usize, height as usize], rgb.as_raw());
                Some(context.load_texture("assistant-image", preview, egui::TextureOptions::LINEAR))
            })
            .as_ref()
    }
}

#[derive(Default)]
struct Batch {
    images: Vec<(ImagePreview, Vec<u8>)>,
    error: Option<String>,
}

#[derive(Default)]
pub(crate) struct Attachments {
    images: Vec<(ImagePreview, Vec<u8>)>,
    load: Option<Receiver<Batch>>,
    pub error: Option<String>,
}

impl Attachments {
    pub fn is_loading(&self) -> bool {
        self.load.is_some()
    }

    pub fn is_empty(&self) -> bool {
        self.images.is_empty()
    }

    pub fn can_add(&self) -> bool {
        !self.is_loading() && self.images.len() < MAX_IMAGES
    }

    pub fn previews(&self) -> impl Iterator<Item = &ImagePreview> {
        self.images.iter().map(|(preview, _)| preview)
    }

    pub fn remove(&mut self, index: usize) {
        self.images.remove(index);
        self.error = None;
    }

    pub fn take(&mut self) -> (Vec<ImagePreview>, Vec<Vec<u8>>) {
        self.error = None;
        std::mem::take(&mut self.images).into_iter().unzip()
    }

    pub fn pick(&mut self, context: &egui::Context) {
        self.load_files(context, || {
            pick_images()
                .into_iter()
                .map(|path| egui::DroppedFile {
                    path: Some(path),
                    ..Default::default()
                })
                .collect()
        });
    }

    pub fn drop_files(&mut self, context: &egui::Context, files: Vec<egui::DroppedFile>) {
        self.load_files(context, move || files);
    }

    fn load_files(
        &mut self,
        context: &egui::Context,
        files: impl FnOnce() -> Vec<egui::DroppedFile> + Send + 'static,
    ) {
        if self.is_loading() {
            return;
        }
        let remaining = MAX_IMAGES - self.images.len();
        if remaining == 0 {
            self.error = Some(image_limit());
            return;
        }
        let (sender, receiver) = mpsc::channel();
        let context = context.clone();
        self.error = None;
        match std::thread::Builder::new()
            .name("noteon-assistant-images".into())
            .spawn(move || {
                let _ = sender.send(prepare_batch(files(), remaining));
                context.request_repaint();
            }) {
            Ok(_) => self.load = Some(receiver),
            Err(error) => self.error = Some(error.to_string()),
        }
    }

    pub fn poll(&mut self) {
        let Some(receiver) = &self.load else {
            return;
        };
        let batch = match receiver.try_recv() {
            Ok(batch) => batch,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => Batch {
                error: Some("Could not load the selected images.".into()),
                ..Batch::default()
            },
        };
        self.load = None;
        self.error = batch.error;
        self.images.extend(batch.images);
    }
}

fn pick_images() -> Vec<PathBuf> {
    let dialog = crate::platform::FileDialog::new();
    #[cfg(target_os = "android")]
    return dialog.pick_image().into_iter().collect();
    #[cfg(not(target_os = "android"))]
    dialog
        .add_filter("Images", EXTENSIONS)
        .pick_files()
        .unwrap_or_default()
}

fn image_limit() -> String {
    format!("You can attach up to {MAX_IMAGES} images per message.")
}

fn prepare_batch(files: Vec<egui::DroppedFile>, remaining: usize) -> Batch {
    let mut batch = Batch::default();
    for file in files {
        let result = if batch.images.len() < remaining {
            prepare_image(&file)
        } else {
            Err(Error::Invalid(image_limit()))
        };
        if let Some(path) = &file.path {
            crate::platform::finish_import(path);
        }
        match result {
            Ok(image) => batch.images.push(image),
            Err(error) => {
                batch.error.get_or_insert_with(|| error.to_string());
            }
        }
    }
    batch
}

fn prepare_image(file: &egui::DroppedFile) -> Result<(ImagePreview, Vec<u8>)> {
    let name = file
        .path
        .as_deref()
        .and_then(|path| path.file_name())
        .map(|name| name.to_string_lossy().into_owned())
        .or_else(|| (!file.name.is_empty()).then(|| file.name.clone()))
        .unwrap_or_else(|| "Image".into());
    let invalid_image = || Error::Invalid(format!("Could not open {name} as an image."));
    let rgb = match (&file.path, &file.bytes) {
        (Some(path), _) => read_image(path)?,
        (None, Some(bytes)) if bytes.len() <= MAX_SOURCE_BYTES => {
            decode_image(Cursor::new(bytes.as_ref())).map_err(|_| invalid_image())?
        }
        _ => return Err(invalid_image()),
    };
    let jpeg = encode_jpeg(&rgb)?;
    let thumbnail = image::DynamicImage::ImageRgb8(rgb)
        .thumbnail(PREVIEW_EDGE, PREVIEW_EDGE)
        .into_rgb8();
    Ok((
        ImagePreview {
            name,
            thumbnail: STANDARD.encode(encode_jpeg(&thumbnail)?),
            texture: OnceCell::new(),
        },
        jpeg,
    ))
}

pub(super) fn read_jpeg(path: &Path) -> Result<Vec<u8>> {
    encode_jpeg(&read_image(path)?)
}

fn read_image(path: &Path) -> Result<image::RgbImage> {
    let metadata = std::fs::metadata(path)?;
    if !metadata.is_file() || metadata.len() > MAX_SOURCE_BYTES as u64 {
        return Err(Error::Invalid(
            "Choose an image file smaller than 32 MB.".into(),
        ));
    }
    decode_image(BufReader::new(File::open(path)?))
        .map_err(|_| Error::Invalid("The image file could not be decoded.".into()))
}

fn decode_image(source: impl BufRead + Seek) -> image::ImageResult<image::RgbImage> {
    let mut reader = ImageReader::new(source).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(16_384);
    limits.max_image_height = Some(16_384);
    limits.max_alloc = Some(128 * 1024 * 1024);
    reader.limits(limits);
    let mut decoder = reader.into_decoder()?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut image = image::DynamicImage::from_decoder(decoder)?;
    image.apply_orientation(orientation);
    let image = if image.width() > IMAGE_EDGE || image.height() > IMAGE_EDGE {
        image.thumbnail(IMAGE_EDGE, IMAGE_EDGE)
    } else {
        image
    };
    Ok(if image.color().has_alpha() {
        let rgba = image.to_rgba8();
        image::RgbImage::from_fn(rgba.width(), rgba.height(), |x, y| {
            let mut white = image::Rgba([255; 4]);
            white.blend(rgba.get_pixel(x, y));
            white.to_rgb()
        })
    } else {
        image.to_rgb8()
    })
}

fn encode_jpeg(rgb: &image::RgbImage) -> Result<Vec<u8>> {
    let mut jpeg = Vec::new();
    image::codecs::jpeg::JpegEncoder::new_with_quality(&mut jpeg, 90)
        .encode_image(rgb)
        .map_err(|_| Error::Invalid("The image file could not be encoded.".into()))?;
    if jpeg.len() > MAX_IMAGE_BYTES {
        return Err(Error::Invalid("The image is too large to send.".into()));
    }
    Ok(jpeg)
}

pub(crate) fn valid_image_size(size: usize) -> bool {
    (1..=MAX_IMAGE_BYTES).contains(&size)
}

pub(crate) fn validate_jpeg(bytes: &[u8]) -> Result<()> {
    if valid_image_size(bytes.len())
        && ImageReader::with_format(Cursor::new(bytes), ImageFormat::Jpeg)
            .into_dimensions()
            .is_ok_and(|(width, height)| {
                (1..=IMAGE_EDGE).contains(&width) && (1..=IMAGE_EDGE).contains(&height)
            })
    {
        return Ok(());
    }
    Err(Error::Invalid("Invalid assistant image attachment.".into()))
}

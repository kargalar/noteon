use eframe::egui::{
    self, Color32, ColorImage, Context, CornerRadius, FontId, Rect, RichText, Sense, Stroke,
    TextureHandle, TextureOptions, Ui, Vec2, pos2, vec2,
};
use image::ImageDecoder;
use std::cell::RefCell;
use std::collections::HashMap;
#[cfg(not(target_os = "android"))]
use std::io::Read;
use std::path::{Path, PathBuf};
#[cfg(not(target_os = "android"))]
use std::process::{Child, Command, Stdio};
#[cfg(not(target_os = "android"))]
use std::sync::Arc;
#[cfg(not(target_os = "android"))]
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
#[cfg(not(target_os = "android"))]
use std::sync::mpsc::{SyncSender, TrySendError};
use std::thread;

use crate::domain::model::BlockKind;
use crate::ui::palette::Palette;

#[cfg(not(target_os = "android"))]
const VIDEO_WIDTH: usize = 640;
#[cfg(not(target_os = "android"))]
const VIDEO_HEIGHT: usize = 360;
#[cfg(not(target_os = "android"))]
const VIDEO_FRAME_BYTES: usize = VIDEO_WIDTH * VIDEO_HEIGHT * 4;
const IMAGE_CACHE_LIMIT: usize = 128;
#[cfg(not(target_os = "android"))]
const VIDEO_CACHE_LIMIT: usize = 4;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct MediaGalleryItem {
    pub path: PathBuf,
    pub is_video: bool,
}

enum CachedImageState {
    Loading,
    Loaded(TextureHandle),
    Failed,
}

enum ImageLookup {
    Loading,
    Loaded(TextureHandle),
    Failed,
}

struct ImageLoadRequest {
    key: String,
    path: PathBuf,
    video_thumbnail: bool,
    context: Context,
}

struct ImageLoadResponse {
    key: String,
    result: Result<ColorImage, ()>,
}

struct ImageLoader {
    request_tx: Sender<ImageLoadRequest>,
    response_rx: Receiver<ImageLoadResponse>,
    cache: HashMap<String, CachedImageState>,
}

fn decode_image_file(path: &Path) -> Result<ColorImage, ()> {
    let reader = image::ImageReader::open(path).map_err(|_| ())?;
    let reader = reader.with_guessed_format().map_err(|_| ())?;
    let mut decoder = reader.into_decoder().map_err(|_| ())?;
    let orientation = decoder
        .orientation()
        .unwrap_or(image::metadata::Orientation::NoTransforms);
    let mut img = image::DynamicImage::from_decoder(decoder).map_err(|_| ())?;
    img.apply_orientation(orientation);
    let thumb = if img.width() > 1600 || img.height() > 1600 {
        img.thumbnail(1600, 1600).to_rgba8()
    } else {
        img.to_rgba8()
    };
    let size = [thumb.width() as usize, thumb.height() as usize];
    Ok(ColorImage::from_rgba_unmultiplied(size, thumb.as_raw()))
}

impl ImageLoader {
    fn new() -> Self {
        let (request_tx, request_rx) = mpsc::channel::<ImageLoadRequest>();
        let (response_tx, response_rx) = mpsc::channel::<ImageLoadResponse>();
        let _ = thread::Builder::new()
            .name("noteon-image-loader".into())
            .spawn(move || {
                while let Ok(request) = request_rx.recv() {
                    let result = if request.video_thumbnail {
                        decode_video_thumbnail(&request.path)
                    } else {
                        decode_image_file(&request.path)
                    };
                    let _ = response_tx.send(ImageLoadResponse {
                        key: request.key,
                        result,
                    });
                    request.context.request_repaint();
                }
            });

        Self {
            request_tx,
            response_rx,
            cache: HashMap::new(),
        }
    }
}

#[cfg(windows)]
fn windows_video_thumbnail(path: &Path) -> Option<ColorImage> {
    use windows::Storage::FileProperties::{ThumbnailMode, ThumbnailOptions, ThumbnailType};
    use windows::Storage::{StorageFile, Streams::DataReader};
    use windows::core::HSTRING;

    let file = StorageFile::GetFileFromPathAsync(&HSTRING::from(path.as_os_str()))
        .ok()?
        .join()
        .ok()?;
    let thumbnail = file
        .GetThumbnailAsync(ThumbnailMode::SingleItem, 256, ThumbnailOptions::None)
        .ok()?
        .join()
        .ok()?;
    if thumbnail.Type().ok()? != ThumbnailType::Image {
        return None;
    }
    let size = u32::try_from(thumbnail.Size().ok()?).ok()?;
    if size == 0 || size > 4 * 1024 * 1024 {
        return None;
    }
    let reader = DataReader::CreateDataReader(&thumbnail.GetInputStreamAt(0).ok()?).ok()?;
    if reader.LoadAsync(size).ok()?.join().ok()? != size {
        return None;
    }
    let mut bytes = vec![0; size as usize];
    reader.ReadBytes(&mut bytes).ok()?;
    color_image_from_thumbnail(&bytes).ok()
}

#[cfg(not(target_os = "android"))]
fn color_image_from_thumbnail(bytes: &[u8]) -> Result<ColorImage, ()> {
    let pixels = image::load_from_memory(bytes).map_err(|_| ())?.to_rgba8();
    Ok(ColorImage::from_rgba_unmultiplied(
        [pixels.width() as usize, pixels.height() as usize],
        pixels.as_raw(),
    ))
}

#[cfg(not(target_os = "android"))]
fn decode_video_thumbnail(path: &Path) -> Result<ColorImage, ()> {
    #[cfg(windows)]
    if let Some(thumbnail) = windows_video_thumbnail(path) {
        return Ok(thumbnail);
    }

    let mut command = Command::new("ffmpeg");
    command
        .args(["-nostdin", "-loglevel", "error", "-i"])
        .arg(path)
        .args([
            "-map",
            "0:V:0",
            "-frames:v",
            "1",
            "-vf",
            "scale=256:256:force_original_aspect_ratio=decrease",
            "-c:v",
            "png",
            "-f",
            "image2pipe",
            "pipe:1",
        ]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        command.creation_flags(0x08000000);
    }
    let output = command.output().map_err(|_| ())?;
    if !output.status.success() {
        return Err(());
    }
    color_image_from_thumbnail(&output.stdout)
}

#[cfg(target_os = "android")]
fn decode_video_thumbnail(_path: &Path) -> Result<ColorImage, ()> {
    Err(())
}

struct FullscreenState {
    id: String,
    items: Vec<MediaGalleryItem>,
    index: usize,
    fallback_texture: Option<TextureHandle>,
    zoom: f32,
    pan: Vec2,
}

thread_local! {
    static IMAGE_LOADER: RefCell<ImageLoader> = RefCell::new(ImageLoader::new());
    #[cfg(not(target_os = "android"))]
    static VIDEOS: RefCell<HashMap<String, VideoState>> = RefCell::default();
    static FULLSCREEN: RefCell<Option<FullscreenState>> = const { RefCell::new(None) };
}

#[cfg(not(target_os = "android"))]
struct VideoState {
    receiver: Receiver<Result<Vec<u8>, ()>>,
    running: Arc<AtomicBool>,
    texture: Option<TextureHandle>,
    failed: bool,
    audio_player: Option<Child>,
}

#[cfg(any(target_os = "android", test))]
pub fn format_duration(duration_ms: u64) -> String {
    let total_seconds = duration_ms / 1000;
    let hours = total_seconds / 3600;
    let minutes = (total_seconds % 3600) / 60;
    let seconds = total_seconds % 60;
    if hours > 0 {
        format!("{hours}:{minutes:02}:{seconds:02}")
    } else {
        format!("{minutes}:{seconds:02}")
    }
}

pub fn cached_media_aspect(kind: BlockKind, path: &Path) -> Option<f32> {
    match kind {
        BlockKind::Image => {
            let key = path.to_string_lossy();
            IMAGE_LOADER.with(|loader| match loader.borrow().cache.get(key.as_ref()) {
                Some(CachedImageState::Loaded(texture)) => {
                    let size = texture.size_vec2();
                    (size.y > 0.0).then(|| (size.x / size.y).clamp(0.25, 4.0))
                }
                _ => None,
            })
        }
        BlockKind::Video => {
            #[cfg(target_os = "android")]
            {
                if let crate::platform::android::VideoPreviewState::Ready(info) =
                    crate::platform::android::video_preview(path)
                {
                    if let Some((w, h)) = info.size
                        && h > 0
                    {
                        return Some((w as f32 / h as f32).clamp(0.25, 4.0));
                    }
                    if let Some(thumb) = info.thumb_path
                        && let Some(aspect) = cached_media_aspect(BlockKind::Image, &thumb)
                    {
                        return Some(aspect);
                    }
                }
            }
            let _ = path;
            None
        }
        _ => None,
    }
}

pub fn mobile_media_height(
    screen_height: f32,
    target_width: f32,
    kind: BlockKind,
    path: &Path,
) -> f32 {
    let default_aspect = if kind == BlockKind::Video {
        16.0 / 9.0
    } else {
        4.0 / 3.0
    };
    let aspect = cached_media_aspect(kind, path).unwrap_or(default_aspect);
    let max_h = (screen_height * 0.56).clamp(220.0, 440.0);
    (target_width / aspect.clamp(0.35, 3.0)).clamp(120.0, max_h) + 12.0
}

pub fn is_fullscreen_open() -> bool {
    FULLSCREEN.with(|fullscreen| fullscreen.borrow().is_some())
}

pub fn close_fullscreen() -> bool {
    FULLSCREEN.with(|fullscreen| fullscreen.borrow_mut().take().is_some())
}

pub fn show_image(
    ui: &mut Ui,
    path: &Path,
    available: Vec2,
    fullscreen_id: &str,
    gallery: &[MediaGalleryItem],
    palette: Palette,
) -> Option<Vec2> {
    let path_key = path.to_string_lossy().into_owned();
    let mobile = crate::ui::mobile::is_mobile(ui.ctx());
    let rounding = CornerRadius::same(if mobile { 12 } else { 6 });
    let result = match lookup_image(ui.ctx(), &path_key, path) {
        ImageLookup::Loaded(texture) => {
            let native = texture.size_vec2();
            let max_scale = if mobile { 2.0 } else { 1.0 };
            let scale = (available.x / native.x.max(1.0))
                .min(available.y / native.y.max(1.0))
                .clamp(0.01, max_scale);
            let size = native * scale;
            let card_rect = Rect::from_min_size(ui.cursor().min, available);
            if mobile {
                ui.painter().rect_filled(card_rect, rounding, palette.code);
                ui.painter().rect_stroke(
                    card_rect,
                    rounding,
                    Stroke::new(1.0_f32, palette.border),
                    egui::StrokeKind::Inside,
                );
            }
            let image_rect = Rect::from_center_size(card_rect.center(), size);
            let response = ui.interact(
                if mobile { card_rect } else { image_rect },
                ui.id().with(("image-card", fullscreen_id)),
                Sense::click(),
            );
            egui::Image::new((texture.id(), size))
                .corner_radius(rounding)
                .paint_at(ui, image_rect);
            if response.hovered() && !mobile {
                ui.ctx().set_cursor_icon(egui::CursorIcon::PointingHand);
            }
            if response.clicked() {
                open_media_viewer(
                    ui.ctx(),
                    fullscreen_id,
                    path,
                    false,
                    gallery,
                    Some(texture.clone()),
                );
            }
            Some(size)
        }
        ImageLookup::Loading => {
            let card_rect = Rect::from_min_size(ui.cursor().min, available);
            ui.painter().rect_filled(card_rect, rounding, palette.code);
            ui.allocate_ui(available, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.spinner();
                });
            });
            None
        }
        ImageLookup::Failed => {
            let card_rect = Rect::from_min_size(ui.cursor().min, available);
            ui.painter().rect_filled(card_rect, rounding, palette.code);
            ui.painter().rect_stroke(
                card_rect,
                rounding,
                Stroke::new(1.0_f32, palette.border),
                egui::StrokeKind::Inside,
            );
            ui.allocate_ui(available, |ui| {
                ui.centered_and_justified(|ui| {
                    ui.label(RichText::new("Could not load image").color(palette.muted));
                });
            });
            None
        }
    };
    if fullscreen_active(fullscreen_id) {
        show_fullscreen(ui.ctx(), palette);
    }
    result
}

#[cfg(target_os = "android")]
pub fn show_video(
    ui: &mut Ui,
    path: &Path,
    size: Vec2,
    fullscreen_id: &str,
    gallery: &[MediaGalleryItem],
    palette: Palette,
) {
    crate::platform::android::request_video_preview(path);
    let card_rect = Rect::from_min_size(ui.cursor().min, size);
    let rounding = CornerRadius::same(12);
    let response = ui.interact(
        card_rect,
        ui.id().with(("android-video-card", fullscreen_id)),
        Sense::click(),
    );
    ui.painter()
        .rect_filled(card_rect, rounding, Color32::from_rgb(18, 18, 22));
    ui.painter().rect_stroke(
        card_rect,
        rounding,
        Stroke::new(1.0_f32, palette.border),
        egui::StrokeKind::Inside,
    );

    let preview_state = crate::platform::android::video_preview(path);
    let mut painted_thumb = false;
    let mut duration_label = None;

    if let crate::platform::android::VideoPreviewState::Ready(info) = preview_state {
        duration_label = info.duration_ms.map(format_duration);
        if let Some(thumb_path) = info.thumb_path {
            let thumb_key = thumb_path.to_string_lossy().into_owned();
            if let ImageLookup::Loaded(texture) = lookup_image(ui.ctx(), &thumb_key, &thumb_path) {
                let thumb_size = fit_size(texture.size_vec2(), size);
                let thumb_rect = Rect::from_center_size(card_rect.center(), thumb_size);
                egui::Image::new((texture.id(), thumb_size))
                    .corner_radius(rounding)
                    .paint_at(ui, thumb_rect);
                ui.painter()
                    .rect_filled(card_rect, rounding, Color32::from_black_alpha(64));
                painted_thumb = true;
            }
        }
    }

    // Play circle button centered on the video card.
    let center = card_rect.center();
    let play_bg = if response.is_pointer_button_down_on() {
        Color32::from_black_alpha(200)
    } else {
        Color32::from_black_alpha(150)
    };
    ui.painter().circle(
        center,
        26.0,
        play_bg,
        Stroke::new(1.5_f32, Color32::from_white_alpha(200)),
    );
    let tri = vec![
        pos2(center.x - 6.0, center.y - 10.0),
        pos2(center.x + 11.0, center.y),
        pos2(center.x - 6.0, center.y + 10.0),
    ];
    ui.painter().add(egui::Shape::convex_polygon(
        tri,
        Color32::WHITE,
        Stroke::NONE,
    ));

    if let Some(duration) = duration_label {
        let galley =
            ui.painter()
                .layout_no_wrap(duration, FontId::proportional(11.5), Color32::WHITE);
        let badge_size = galley.size() + vec2(12.0, 6.0);
        let badge_rect = Rect::from_min_size(
            pos2(
                card_rect.right() - badge_size.x - 10.0,
                card_rect.bottom() - badge_size.y - 10.0,
            ),
            badge_size,
        );
        ui.painter().rect_filled(
            badge_rect,
            CornerRadius::same(6),
            Color32::from_black_alpha(185),
        );
        ui.painter()
            .galley(badge_rect.min + vec2(6.0, 3.0), galley, Color32::WHITE);
    }

    if !painted_thumb {
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("Video");
        let galley = ui.painter().layout(
            name.to_owned(),
            FontId::proportional(12.0),
            Color32::from_white_alpha(210),
            (card_rect.width() - 96.0).max(60.0),
        );
        let label_pos = pos2(
            card_rect.left() + 12.0,
            card_rect.bottom() - galley.size().y - 12.0,
        );
        ui.painter()
            .with_clip_rect(card_rect)
            .galley(label_pos, galley, Color32::WHITE);
    }

    if response.clicked() {
        open_media_viewer(ui.ctx(), fullscreen_id, path, true, gallery, None);
    }
}

#[cfg(not(target_os = "android"))]
pub fn show_video(
    ui: &mut Ui,
    path: &Path,
    size: Vec2,
    fullscreen_id: &str,
    gallery: &[MediaGalleryItem],
    palette: Palette,
) {
    let key = path.to_string_lossy().into_owned();
    let mobile = crate::ui::mobile::is_mobile(ui.ctx());
    let texture = VIDEOS.with(|videos| {
        let mut videos = videos.borrow_mut();
        let state = videos.entry(key.clone()).or_insert_with(|| VideoState {
            receiver: mpsc::channel().1,
            running: Arc::new(AtomicBool::new(false)),
            texture: None,
            failed: false,
            audio_player: None,
        });
        while let Ok(frame) = state.receiver.try_recv() {
            let Ok(frame) = frame else {
                state.failed = true;
                continue;
            };
            let image = ColorImage::from_rgba_unmultiplied([VIDEO_WIDTH, VIDEO_HEIGHT], &frame);
            state.texture = Some(ui.ctx().load_texture(
                format!("video-frame-{fullscreen_id}"),
                image,
                TextureOptions::LINEAR,
            ));
            ui.ctx().request_repaint();
        }
        state.texture.clone()
    });

    if let Some(texture) = texture {
        let frame_size = fit_size(vec2(VIDEO_WIDTH as f32, VIDEO_HEIGHT as f32), size);
        let card_rect = Rect::from_min_size(ui.cursor().min, size);
        if mobile {
            ui.painter().rect_filled(
                card_rect,
                CornerRadius::same(12),
                Color32::from_rgb(18, 18, 22),
            );
        }
        ui.allocate_ui_with_layout(
            size,
            egui::Layout::centered_and_justified(egui::Direction::TopDown),
            |ui| {
                let resp = ui.add(
                    egui::Image::new((texture.id(), frame_size))
                        .corner_radius(CornerRadius::same(if mobile { 12 } else { 4 }))
                        .sense(Sense::click()),
                );
                if resp.clicked() {
                    open_media_viewer(
                        ui.ctx(),
                        fullscreen_id,
                        path,
                        true,
                        gallery,
                        Some(texture.clone()),
                    );
                }
            },
        );
    } else if mobile {
        let card_rect = Rect::from_min_size(ui.cursor().min, size);
        ui.painter().rect_filled(
            card_rect,
            CornerRadius::same(12),
            Color32::from_rgb(18, 18, 22),
        );
        ui.painter().rect_stroke(
            card_rect,
            CornerRadius::same(12),
            Stroke::new(1.0_f32, palette.border),
            egui::StrokeKind::Inside,
        );
        let failed = videos_failed(&key);
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("Video");
        ui.allocate_ui(size, |ui| {
            if failed {
                ui.centered_and_justified(|ui| {
                    ui.label(
                        RichText::new("FFmpeg is required to preview videos here.")
                            .color(Color32::from_white_alpha(200)),
                    );
                });
            } else {
                ui.vertical_centered(|ui| {
                    ui.add_space(((size.y - 68.0) * 0.5).max(8.0));
                    if ui
                        .add(
                            egui::Button::new(
                                RichText::new("▶  Play video")
                                    .color(Color32::WHITE)
                                    .strong(),
                            )
                            .fill(Color32::from_black_alpha(150))
                            .stroke(Stroke::new(1.0_f32, Color32::from_white_alpha(160)))
                            .corner_radius(CornerRadius::same(22))
                            .min_size(vec2(140.0, 44.0)),
                        )
                        .clicked()
                    {
                        start_video(ui.ctx().clone(), key.clone());
                    }
                    ui.add_space(6.0);
                    ui.label(
                        RichText::new(name)
                            .small()
                            .color(Color32::from_white_alpha(170)),
                    );
                });
            }
        });
    } else {
        let preview = lookup_thumbnail(ui.ctx(), &format!("video-thumbnail:{key}"), path, true);
        ui.allocate_ui(size, |ui| {
            ui.centered_and_justified(|ui| {
                if let ImageLookup::Loaded(preview) = preview {
                    let frame_size = fit_size(preview.size_vec2(), size);
                    ui.add(egui::Image::new((preview.id(), frame_size)).corner_radius(4));
                } else if videos_failed(&key) {
                    ui.label("FFmpeg is required. Add it to PATH and restart Noteon.");
                } else {
                    ui.label("Press ▶ to play the video.");
                }
            });
        });
    }

    if fullscreen_active(fullscreen_id) {
        show_fullscreen(ui.ctx(), palette);
    }

    let min_btn = if mobile { vec2(0.0, 38.0) } else { Vec2::ZERO };
    ui.horizontal(|ui| {
        let playing = videos_playing(&key);
        let label = if playing { "⏸ Pause" } else { "▶ Play" };
        if ui.add(egui::Button::new(label).min_size(min_btn)).clicked() {
            if playing {
                pause_video(&key);
            } else {
                start_video(ui.ctx().clone(), key.clone());
            }
        }
        if ui
            .add(egui::Button::new("⛶ Full screen").min_size(min_btn))
            .clicked()
            && let Some(texture) = video_texture(&key)
        {
            open_media_viewer(ui.ctx(), fullscreen_id, path, true, gallery, Some(texture));
        }
        if ui
            .add(egui::Button::new("⟲ Restart").min_size(min_btn))
            .clicked()
        {
            pause_video(&key);
            VIDEOS.with(|videos| {
                if let Some(state) = videos.borrow_mut().get_mut(&key) {
                    state.texture = None;
                    state.failed = false;
                }
            });
            start_video(ui.ctx().clone(), key);
        }
    });
}

pub fn open_media_viewer(
    ctx: &Context,
    fullscreen_id: &str,
    path: &Path,
    is_video: bool,
    gallery: &[MediaGalleryItem],
    texture: Option<TextureHandle>,
) {
    #[cfg(target_os = "android")]
    {
        let _ = (ctx, fullscreen_id, texture);
        let items: Vec<(PathBuf, bool)> = if gallery.is_empty() {
            vec![(path.to_path_buf(), is_video)]
        } else {
            gallery
                .iter()
                .map(|item| (item.path.clone(), item.is_video))
                .collect()
        };
        let start_index = items
            .iter()
            .position(|(item_path, item_video)| item_path == path && *item_video == is_video)
            .unwrap_or(0);
        crate::platform::android::show_media_gallery(&items, start_index);
    }
    #[cfg(not(target_os = "android"))]
    {
        if is_video {
            let key = path.to_string_lossy().into_owned();
            if texture.is_none() && video_texture(&key).is_none() {
                start_video(ctx.clone(), key);
                return;
            }
        }
        let items = if gallery.is_empty() {
            vec![MediaGalleryItem {
                path: path.to_path_buf(),
                is_video,
            }]
        } else {
            gallery.to_vec()
        };
        let index = items
            .iter()
            .position(|item| item.path == path && item.is_video == is_video)
            .unwrap_or(0);
        FULLSCREEN.with(|fullscreen| {
            *fullscreen.borrow_mut() = Some(FullscreenState {
                id: fullscreen_id.to_owned(),
                items,
                index,
                fallback_texture: texture,
                zoom: 1.0,
                pan: Vec2::ZERO,
            });
        });
    }
}

fn lookup_image(context: &Context, key: &str, path: &Path) -> ImageLookup {
    lookup_thumbnail(context, key, path, false)
}

fn lookup_thumbnail(
    context: &Context,
    key: &str,
    path: &Path,
    video_thumbnail: bool,
) -> ImageLookup {
    IMAGE_LOADER.with(|loader| {
        let mut loader = loader.borrow_mut();
        while let Ok(response) = loader.response_rx.try_recv() {
            match response.result {
                Ok(color_image) => {
                    let texture = context.load_texture(
                        format!("page-image-{}", response.key),
                        color_image,
                        TextureOptions::LINEAR,
                    );
                    loader
                        .cache
                        .insert(response.key, CachedImageState::Loaded(texture));
                }
                Err(()) => {
                    loader.cache.insert(response.key, CachedImageState::Failed);
                }
            }
        }

        match loader.cache.get(key) {
            Some(CachedImageState::Loaded(texture)) => ImageLookup::Loaded(texture.clone()),
            Some(CachedImageState::Loading) => ImageLookup::Loading,
            Some(CachedImageState::Failed) => ImageLookup::Failed,
            None => {
                if loader.cache.len() >= IMAGE_CACHE_LIMIT {
                    let evictable = loader
                        .cache
                        .iter()
                        .find(|(_, state)| !matches!(state, CachedImageState::Loading))
                        .map(|(key, _)| key.clone());
                    if let Some(oldest) = evictable {
                        loader.cache.remove(&oldest);
                    } else {
                        return ImageLookup::Loading;
                    }
                }
                loader
                    .cache
                    .insert(key.to_owned(), CachedImageState::Loading);
                let _ = loader.request_tx.send(ImageLoadRequest {
                    key: key.to_owned(),
                    path: path.to_path_buf(),
                    video_thumbnail,
                    context: context.clone(),
                });
                ImageLookup::Loading
            }
        }
    })
}

pub(super) fn paint_drop_previews(
    ui: &Ui,
    pointer: egui::Pos2,
    area: Rect,
    palette: Palette,
    files: &[MediaGalleryItem],
) {
    const THUMBNAIL_SIZE: Vec2 = vec2(144.0, 96.0);
    const GAP: f32 = 6.0;
    if files.is_empty() || area.width() < 48.0 || area.height() < 50.0 {
        return;
    }
    let width = THUMBNAIL_SIZE.x.min(area.width() - GAP * 2.0);
    let height = THUMBNAIL_SIZE.y.min(area.height() - GAP * 2.0);
    let count = files
        .len()
        .min(3)
        .min(((area.width() - GAP) / (width + GAP)).floor() as usize);
    let panel_width = count as f32 * (width + GAP) - GAP;
    let x = (pointer.x + 18.0)
        .min(area.right() - panel_width - GAP)
        .max(area.left() + GAP);
    let below = pointer.y + 20.0;
    let y = if below + height <= area.bottom() {
        below
    } else {
        (pointer.y - height - 20.0).max(area.top() + GAP)
    };
    let painter = ui
        .ctx()
        .layer_painter(egui::LayerId::new(
            egui::Order::Tooltip,
            ui.id().with("media-drop-preview"),
        ))
        .with_clip_rect(area);
    for (index, file) in files.iter().take(count).enumerate() {
        let rect = Rect::from_min_size(
            pos2(x + index as f32 * (width + GAP), y),
            vec2(width, height),
        );
        let preview = drop_thumbnail(ui.ctx(), file);
        painter.rect_filled(rect, 7.0, palette.background);
        let inner = rect.shrink(5.0);
        let label = Rect::from_min_max(pos2(inner.left(), inner.bottom() - 19.0), inner.max);
        let preview_area = Rect::from_min_max(inner.min, pos2(inner.right(), label.top()));
        match preview {
            ImageLookup::Loaded(texture) => {
                painter.image(
                    texture.id(),
                    Rect::from_center_size(
                        preview_area.center(),
                        fit_size(texture.size_vec2(), preview_area.size()),
                    ),
                    Rect::from_min_max(egui::Pos2::ZERO, pos2(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            ImageLookup::Loading | ImageLookup::Failed => {
                let placeholder = match preview {
                    ImageLookup::Loading => "Loading preview…",
                    _ if file.is_video => "▶  Video",
                    _ => "Image",
                };
                painter.with_clip_rect(preview_area).text(
                    preview_area.center(),
                    egui::Align2::CENTER_CENTER,
                    placeholder,
                    FontId::proportional(11.0),
                    palette.muted,
                );
            }
        }
        let name = file
            .path
            .file_name()
            .unwrap_or(file.path.as_os_str())
            .to_string_lossy();
        painter.with_clip_rect(label).text(
            label.left_center(),
            egui::Align2::LEFT_CENTER,
            name,
            FontId::proportional(11.0),
            palette.text,
        );
        painter.rect_stroke(
            rect,
            7.0,
            Stroke::new(1.0_f32, palette.accent),
            egui::StrokeKind::Inside,
        );
    }
    if files.len() > count {
        let right = x + panel_width - 6.0;
        let badge = Rect::from_min_max(pos2(right - 35.0, y + 7.0), pos2(right, y + 26.0));
        painter.rect_filled(badge, 4.0, palette.background);
        painter.text(
            badge.center(),
            egui::Align2::CENTER_CENTER,
            format!("+{}", files.len() - count),
            FontId::proportional(11.0),
            palette.text,
        );
    }
}

fn drop_thumbnail(context: &Context, file: &MediaGalleryItem) -> ImageLookup {
    let key = file.path.to_string_lossy();
    if !file.is_video {
        return lookup_image(context, &key, &file.path);
    }
    #[cfg(target_os = "android")]
    {
        use crate::platform::android::{VideoPreviewState, request_video_preview, video_preview};
        request_video_preview(&file.path);
        return match video_preview(&file.path) {
            VideoPreviewState::Ready(info) => info.thumb_path.map_or(ImageLookup::Failed, |path| {
                lookup_image(context, &path.to_string_lossy(), &path)
            }),
            VideoPreviewState::Loading => ImageLookup::Loading,
            VideoPreviewState::Unavailable => ImageLookup::Failed,
        };
    }
    #[cfg(not(target_os = "android"))]
    lookup_thumbnail(context, &format!("video-thumbnail:{key}"), &file.path, true)
}

pub fn paint_cover(ui: &Ui, path: &Path, rect: egui::Rect, focus: Vec2) -> Option<Vec2> {
    let key = path.to_string_lossy().into_owned();
    let ImageLookup::Loaded(texture) = lookup_image(ui.ctx(), &key, path) else {
        return None;
    };
    let image_size = texture.size_vec2();
    let view_ratio = rect.width() / rect.height().max(1.0);
    let image_ratio = image_size.x / image_size.y.max(1.0);
    let (u_span, v_span) = if image_ratio > view_ratio {
        (view_ratio / image_ratio, 1.0)
    } else {
        (1.0, image_ratio / view_ratio)
    };
    let u_start = focus.x.clamp(0.0, 1.0) * (1.0 - u_span);
    let v_start = focus.y.clamp(0.0, 1.0) * (1.0 - v_span);
    let uv = egui::Rect::from_min_max(
        egui::pos2(u_start, v_start),
        egui::pos2(u_start + u_span, v_start + v_span),
    );
    ui.painter()
        .with_clip_rect(rect)
        .image(texture.id(), rect, uv, egui::Color32::WHITE);
    Some(image_size)
}

fn show_fullscreen(context: &Context, palette: Palette) {
    if context.input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::Escape)) {
        close_fullscreen();
        return;
    }

    let screen = context.screen_rect();
    let mobile = crate::ui::mobile::is_mobile(context);
    let mut should_close = false;

    egui::Area::new(egui::Id::new("media-fullscreen-overlay"))
        .order(egui::Order::Foreground)
        .fixed_pos(screen.min)
        .show(context, |ui| {
            ui.set_min_size(screen.size());
            ui.set_max_size(screen.size());
            ui.painter()
                .rect_filled(screen, CornerRadius::ZERO, Color32::from_black_alpha(238));

            let bar_h = if mobile { 52.0 } else { 44.0 };
            let top_bar_rect = Rect::from_min_size(screen.min, vec2(screen.width(), bar_h));
            ui.painter().rect_filled(
                top_bar_rect,
                CornerRadius::ZERO,
                Color32::from_black_alpha(180),
            );

            FULLSCREEN.with(|slot| {
                let mut borrow = slot.borrow_mut();
                let Some(state) = borrow.as_mut() else {
                    return;
                };
                if state.items.is_empty() {
                    should_close = true;
                    return;
                }
                if state.index >= state.items.len() {
                    state.index = state.items.len() - 1;
                }

                let total = state.items.len();
                if total > 1 {
                    if context
                        .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowLeft))
                        && state.index > 0
                    {
                        state.index -= 1;
                        state.zoom = 1.0;
                        state.pan = Vec2::ZERO;
                    }
                    if context
                        .input_mut(|i| i.consume_key(egui::Modifiers::NONE, egui::Key::ArrowRight))
                        && state.index + 1 < total
                    {
                        state.index += 1;
                        state.zoom = 1.0;
                        state.pan = Vec2::ZERO;
                    }
                }

                let current = state.items[state.index].clone();
                let file_name = current
                    .path
                    .file_name()
                    .and_then(|n| n.to_str())
                    .unwrap_or("Media")
                    .to_owned();

                let min_btn = vec2(
                    if mobile { 38.0 } else { 28.0 },
                    if mobile { 38.0 } else { 28.0 },
                );
                let title_text = if total > 1 {
                    format!("{}  ({} / {})", file_name, state.index + 1, total)
                } else {
                    file_name
                };
                ui.scope_builder(
                    egui::UiBuilder::new().max_rect(top_bar_rect.shrink2(vec2(12.0, 4.0))),
                    |ui| {
                        ui.horizontal_centered(|ui| {
                            let right_reserve = if current.is_video {
                                100.0
                            } else if mobile {
                                220.0
                            } else {
                                240.0
                            };
                            let title_w = (ui.available_width() - right_reserve).max(60.0);
                            ui.allocate_ui(vec2(title_w, min_btn.y), |ui| {
                                ui.horizontal_centered(|ui| {
                                    ui.add(
                                        egui::Label::new(
                                            RichText::new(title_text)
                                                .color(Color32::WHITE)
                                                .strong(),
                                        )
                                        .truncate(),
                                    );
                                });
                            });
                            ui.with_layout(
                                egui::Layout::right_to_left(egui::Align::Center),
                                |ui| {
                                    if ui
                                        .add(egui::Button::new("✕ Close").min_size(min_btn))
                                        .clicked()
                                    {
                                        should_close = true;
                                    }
                                    if !current.is_video {
                                        if state.zoom > 1.01
                                            && ui
                                                .add(egui::Button::new("Reset").min_size(min_btn))
                                                .clicked()
                                        {
                                            state.zoom = 1.0;
                                            state.pan = Vec2::ZERO;
                                        }
                                        if ui
                                            .add(egui::Button::new("+").min_size(min_btn))
                                            .clicked()
                                        {
                                            state.zoom = (state.zoom * 1.25).clamp(1.0, 5.0);
                                        }
                                        ui.label(
                                            RichText::new(format!(
                                                "{}%",
                                                (state.zoom * 100.0).round() as i32
                                            ))
                                            .small()
                                            .color(Color32::from_white_alpha(200)),
                                        );
                                        if ui
                                            .add(egui::Button::new("−").min_size(min_btn))
                                            .clicked()
                                        {
                                            state.zoom = (state.zoom / 1.25).clamp(1.0, 5.0);
                                            if state.zoom <= 1.01 {
                                                state.zoom = 1.0;
                                                state.pan = Vec2::ZERO;
                                            }
                                        }
                                    }
                                },
                            );
                        });
                    },
                );

                let stage_rect = Rect::from_min_max(
                    pos2(screen.min.x + 12.0, top_bar_rect.bottom() + 8.0),
                    pos2(screen.max.x - 12.0, screen.max.y - 12.0),
                );
                let stage_resp = ui.interact(
                    stage_rect,
                    ui.id().with("media-fullscreen-stage"),
                    Sense::click_and_drag(),
                );

                let texture = if current.is_video {
                    #[cfg(not(target_os = "android"))]
                    {
                        video_texture(current.path.to_string_lossy().as_ref())
                            .or_else(|| state.fallback_texture.clone())
                    }
                    #[cfg(target_os = "android")]
                    {
                        state.fallback_texture.clone()
                    }
                } else {
                    let key = current.path.to_string_lossy().into_owned();
                    match lookup_image(context, &key, &current.path) {
                        ImageLookup::Loaded(tex) => Some(tex),
                        ImageLookup::Loading => state.fallback_texture.clone(),
                        ImageLookup::Failed => None,
                    }
                };

                if let Some(tex) = texture {
                    let base_size = fit_size(tex.size_vec2(), stage_rect.size());
                    if !current.is_video {
                        let zoom_delta = context.input(|i| i.zoom_delta());
                        if (zoom_delta - 1.0).abs() > 0.001 {
                            state.zoom = (state.zoom * zoom_delta).clamp(1.0, 5.0);
                        }
                        if stage_resp.hovered() {
                            let scroll_y = context.input(|i| i.smooth_scroll_delta.y);
                            if scroll_y.abs() > 0.5 {
                                let factor = (1.0 + scroll_y * 0.003).clamp(0.75, 1.35);
                                state.zoom = (state.zoom * factor).clamp(1.0, 5.0);
                            }
                        }
                        if stage_resp.double_clicked() {
                            if state.zoom > 1.25 {
                                state.zoom = 1.0;
                                state.pan = Vec2::ZERO;
                            } else {
                                state.zoom = 2.5;
                            }
                        }
                        if state.zoom > 1.01 && stage_resp.dragged() {
                            state.pan += stage_resp.drag_delta();
                        }
                        if state.zoom <= 1.01 {
                            state.zoom = 1.0;
                            state.pan = Vec2::ZERO;
                        }
                    }

                    let zoomed_size = base_size * state.zoom;
                    state.pan = clamp_pan(state.pan, zoomed_size, stage_rect.size());
                    let image_rect =
                        Rect::from_center_size(stage_rect.center() + state.pan, zoomed_size);
                    ui.painter().with_clip_rect(stage_rect).image(
                        tex.id(),
                        image_rect,
                        Rect::from_min_max(pos2(0.0, 0.0), pos2(1.0, 1.0)),
                        Color32::WHITE,
                    );
                    if stage_resp.clicked()
                        && state.zoom <= 1.01
                        && let Some(pos) = stage_resp.interact_pointer_pos()
                        && !image_rect.contains(pos)
                    {
                        should_close = true;
                    }
                } else {
                    ui.painter().text(
                        stage_rect.center(),
                        egui::Align2::CENTER_CENTER,
                        "Could not load media",
                        FontId::proportional(15.0),
                        palette.muted,
                    );
                    if stage_resp.clicked() {
                        should_close = true;
                    }
                }

                if total > 1 {
                    let nav_size = vec2(44.0, 52.0);
                    if state.index > 0 {
                        let prev_rect = Rect::from_center_size(
                            pos2(stage_rect.left() + 26.0, stage_rect.center().y),
                            nav_size,
                        );
                        if ui
                            .put(
                                prev_rect,
                                egui::Button::new(
                                    RichText::new("‹").size(22.0).color(Color32::WHITE),
                                )
                                .fill(Color32::from_black_alpha(160))
                                .corner_radius(CornerRadius::same(12)),
                            )
                            .clicked()
                        {
                            state.index -= 1;
                            state.zoom = 1.0;
                            state.pan = Vec2::ZERO;
                        }
                    }
                    if state.index + 1 < total {
                        let next_rect = Rect::from_center_size(
                            pos2(stage_rect.right() - 26.0, stage_rect.center().y),
                            nav_size,
                        );
                        if ui
                            .put(
                                next_rect,
                                egui::Button::new(
                                    RichText::new("›").size(22.0).color(Color32::WHITE),
                                )
                                .fill(Color32::from_black_alpha(160))
                                .corner_radius(CornerRadius::same(12)),
                            )
                            .clicked()
                        {
                            state.index += 1;
                            state.zoom = 1.0;
                            state.pan = Vec2::ZERO;
                        }
                    }
                }
            });
        });

    if should_close {
        close_fullscreen();
    }
}

pub fn clamp_pan(pan: Vec2, image_size: Vec2, viewport_size: Vec2) -> Vec2 {
    let max_x = ((image_size.x - viewport_size.x) * 0.5).max(0.0);
    let max_y = ((image_size.y - viewport_size.y) * 0.5).max(0.0);
    vec2(pan.x.clamp(-max_x, max_x), pan.y.clamp(-max_y, max_y))
}

fn fit_size(native: Vec2, available: Vec2) -> Vec2 {
    let scale = (available.x / native.x.max(1.0)).min(available.y / native.y.max(1.0));
    native * scale
}

fn fullscreen_active(id: &str) -> bool {
    FULLSCREEN.with(|fullscreen| {
        fullscreen
            .borrow()
            .as_ref()
            .is_some_and(|state| state.id == id)
    })
}

#[cfg(not(target_os = "android"))]
fn start_video(context: Context, key: String) {
    let (sender, receiver) = mpsc::sync_channel(2);
    let running = Arc::new(AtomicBool::new(true));
    let audio_player = spawn_audio_player(&key);
    let worker_running = Arc::clone(&running);
    let path = key.clone();
    let spawned = thread::Builder::new()
        .name("noteon-video-decoder".into())
        .spawn(move || decode_video(&path, sender, worker_running, context));
    let failed = spawned.is_err();
    VIDEOS.with(|videos| {
        let mut videos = videos.borrow_mut();
        if videos.len() >= VIDEO_CACHE_LIMIT
            && !videos.contains_key(&key)
            && let Some(oldest) = videos.keys().next().cloned()
            && let Some(mut old) = videos.remove(&oldest)
        {
            old.running.store(false, Ordering::Relaxed);
            if let Some(mut player) = old.audio_player.take() {
                let _ = player.kill();
                let _ = player.wait();
            }
        }
        videos.insert(
            key,
            VideoState {
                receiver,
                running,
                texture: None,
                failed,
                audio_player,
            },
        );
    });
}

#[cfg(not(target_os = "android"))]
fn decode_video(
    path: &str,
    sender: SyncSender<Result<Vec<u8>, ()>>,
    running: Arc<AtomicBool>,
    context: Context,
) {
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;
    #[cfg(windows)]
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let mut command = Command::new("ffmpeg");
    command
        .args([
            "-loglevel", "error", "-re", "-i", path, "-vf",
            "scale=640:360:force_original_aspect_ratio=decrease,pad=640:360:(ow-iw)/2:(oh-ih)/2,fps=24",
            "-an", "-f", "rawvideo", "-pix_fmt", "rgba", "pipe:1",
        ])
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    let Ok(mut child) = command.spawn() else {
        let _ = sender.try_send(Err(()));
        running.store(false, Ordering::Relaxed);
        context.request_repaint();
        return;
    };
    let Some(mut output) = child.stdout.take() else {
        return;
    };
    while running.load(Ordering::Relaxed) {
        let mut frame = vec![0; VIDEO_FRAME_BYTES];
        if output.read_exact(&mut frame).is_err() {
            break;
        }
        match sender.try_send(Ok(frame)) {
            Ok(()) | Err(TrySendError::Full(_)) => context.request_repaint(),
            Err(TrySendError::Disconnected(_)) => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    running.store(false, Ordering::Relaxed);
    context.request_repaint();
}

#[cfg(not(target_os = "android"))]
fn pause_video(key: &str) {
    VIDEOS.with(|videos| {
        if let Some(state) = videos.borrow_mut().get_mut(key) {
            state.running.store(false, Ordering::Relaxed);
            if let Some(mut player) = state.audio_player.take() {
                let _ = player.kill();
                let _ = player.wait();
            }
        }
    });
}

#[cfg(not(target_os = "android"))]
fn spawn_audio_player(path: &str) -> Option<Child> {
    #[cfg(windows)]
    use std::os::windows::process::CommandExt;
    #[cfg(windows)]
    const CREATE_NO_WINDOW: u32 = 0x08000000;

    let mut command = Command::new("ffplay");
    command
        .args(["-nodisp", "-autoexit", "-loglevel", "error", path])
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());
    #[cfg(windows)]
    command.creation_flags(CREATE_NO_WINDOW);
    command.spawn().ok()
}

#[cfg(not(target_os = "android"))]
fn videos_playing(key: &str) -> bool {
    VIDEOS.with(|videos| {
        videos
            .borrow()
            .get(key)
            .is_some_and(|state| state.running.load(Ordering::Relaxed))
    })
}

#[cfg(not(target_os = "android"))]
fn videos_failed(key: &str) -> bool {
    VIDEOS.with(|videos| videos.borrow().get(key).is_some_and(|state| state.failed))
}

#[cfg(not(target_os = "android"))]
fn video_texture(key: &str) -> Option<TextureHandle> {
    VIDEOS.with(|videos| {
        videos
            .borrow()
            .get(key)
            .and_then(|state| state.texture.clone())
    })
}

#[cfg(test)]
mod tests {
    use super::{clamp_pan, decode_image_file, fit_size, format_duration, mobile_media_height};
    use crate::domain::model::BlockKind;
    use eframe::egui::{Vec2, vec2};
    use std::path::Path;

    #[test]
    fn fullscreen_image_fits_without_changing_aspect_ratio() {
        let fitted = fit_size(vec2(1600.0, 900.0), vec2(800.0, 600.0));

        assert_eq!(fitted, vec2(800.0, 450.0));
    }

    #[test]
    fn duration_formats_seconds_minutes_and_hours() {
        assert_eq!(format_duration(0), "0:00");
        assert_eq!(format_duration(42_000), "0:42");
        assert_eq!(format_duration(725_000), "12:05");
        assert_eq!(format_duration(3_723_000), "1:02:03");
    }

    #[test]
    fn clamp_pan_locks_unzoomed_and_bounds_zoomed() {
        assert_eq!(
            clamp_pan(vec2(120.0, -80.0), vec2(300.0, 200.0), vec2(400.0, 600.0)),
            Vec2::ZERO
        );
        assert_eq!(
            clamp_pan(vec2(300.0, -250.0), vec2(800.0, 600.0), vec2(400.0, 400.0)),
            vec2(200.0, -100.0)
        );
    }

    #[test]
    fn mobile_media_height_respects_bounds() {
        let h = mobile_media_height(844.0, 340.0, BlockKind::Video, Path::new("missing.mp4"));
        assert!((132.0..=452.0).contains(&h));
    }

    #[test]
    fn decode_image_file_loads_valid_png_and_rejects_corrupt_bytes() {
        let temp_dir = tempfile::tempdir().expect("temp dir");
        let valid_path = temp_dir.path().join("valid.png");
        let img = image::RgbaImage::from_pixel(4, 2, image::Rgba([255, 0, 0, 255]));
        img.save(&valid_path).expect("save png");

        let decoded = decode_image_file(&valid_path).expect("valid png decodes");
        assert_eq!(decoded.size, [4, 2]);

        let corrupt_path = temp_dir.path().join("corrupt.png");
        std::fs::write(&corrupt_path, b"not an image").expect("write corrupt");
        assert!(decode_image_file(&corrupt_path).is_err());
    }
}

use super::{DesktopApp, Event};
use eframe::egui;
use gramwave_application::tasks::JobClass;
use gramwave_domain::TrackId;
use serde::{Deserialize, Serialize};
use std::{
    collections::{HashMap, HashSet},
    io::{BufReader, Read},
    path::{Path, PathBuf},
    time::{Instant, SystemTime},
};

const TEXTURES: usize = 512;
const COVER_BYTES: usize = 8 * 1024 * 1024;
const COVER_EDGE: u32 = 160;
const HINTS: usize = 4096;
const DECODES: usize = 2;

#[derive(Clone, Copy, Debug, Eq, Hash, PartialEq, Serialize, Deserialize)]
pub(crate) enum CoverKey {
    Chat(i64),
    Track(TrackId),
}

impl CoverKey {
    fn chat(self) -> i64 {
        match self {
            Self::Chat(chat) => chat,
            Self::Track(track) => track.chat,
        }
    }
}

#[derive(Clone, Eq, PartialEq, Serialize, Deserialize)]
struct Fingerprint {
    size: u64,
    modified: SystemTime,
}

impl Fingerprint {
    fn of(metadata: &std::fs::Metadata) -> Option<Self> {
        metadata.is_file().then_some(Self {
            size: metadata.len(),
            modified: metadata.modified().ok()?,
        })
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Hint {
    path: String,
    fingerprint: Fingerprint,
}

pub(crate) struct DecodedCover {
    detail: u32,
    pixels: egui::ColorImage,
    hint: Option<Hint>,
}

#[derive(Clone, Copy, Eq, PartialEq)]
pub(crate) enum CoverMiss {
    Missing,
    Invalid,
    Interrupted,
}

struct Cover {
    decoded: DecodedCover,
    texture: Option<egui::TextureHandle>,
    used: Instant,
}

impl Cover {
    fn bytes(&self) -> usize {
        self.decoded.pixels.pixels.len()
            * size_of::<egui::Color32>()
            * (1 + usize::from(self.texture.is_some()))
    }
}

#[derive(Default)]
pub(crate) struct Covers {
    root: Option<PathBuf>,
    connection: Option<u64>,
    generation: u64,
    track_edge: u32,
    ready: HashMap<String, Cover>,
    pending: HashSet<String>,
    painted: HashSet<String>,
    speculative: Option<String>,
    failed: HashMap<String, CoverMiss>,
    stale: HashSet<String>,
    shown: HashMap<CoverKey, String>,
    hints: HashMap<CoverKey, Hint>,
    order: Vec<CoverKey>,
    wanted: Vec<(CoverKey, String, Option<Hint>)>,
    dirtied: bool,
}

impl Covers {
    pub(super) fn begin_frame(&mut self, pixels_per_point: f32) {
        self.track_edge = ((crate::screens::NOW_PLAYING_ARTWORK_SIZE * pixels_per_point).ceil()
            as u32)
            .clamp(1, COVER_EDGE)
            .next_multiple_of(16);
        self.wanted.clear();
        self.painted.clear();
    }

    pub(super) fn visible_requests(&self) -> usize {
        self.wanted.len()
    }

    fn trim(&mut self) {
        let mut bytes: usize = self.ready.values().map(Cover::bytes).sum();
        while bytes > COVER_BYTES || self.ready.len() > TEXTURES {
            let victim = self
                .ready
                .iter()
                .min_by_key(|(path, cover)| (self.painted.contains(path.as_str()), cover.used))
                .map(|(path, _)| path.clone())
                .unwrap();
            bytes -= self.ready.remove(&victim).unwrap().bytes();
            self.stale.remove(&victim);
            self.shown.retain(|_, path| *path != victim);
        }
    }

    pub(super) fn open(root: &Path, demo: bool) -> Self {
        let mut cache = Self::default();
        if !demo {
            let path = root.join("artwork-index.json");
            if let Ok(file) = std::fs::File::open(path) {
                let decoded: Result<Vec<(CoverKey, Hint)>, _> =
                    serde_json::from_reader(file.take(4 * 1024 * 1024));
                for (key, hint) in decoded.unwrap_or_default().into_iter().take(HINTS) {
                    cache.order.push(key);
                    cache.hints.insert(key, hint);
                }
            }
            cache.root = Some(root.to_owned());
        }
        cache
    }

    pub(crate) fn save(&self) {
        let Some(root) = self.root.as_ref().filter(|_| self.dirtied) else {
            return;
        };
        let entries: Vec<_> = self
            .order
            .iter()
            .filter_map(|key| self.hints.get(key).map(|hint| (key, hint)))
            .collect();
        if let Ok(mut file) = tempfile::NamedTempFile::new_in(root)
            && serde_json::to_writer(file.as_file_mut(), &entries).is_ok()
        {
            let _ = file.persist(root.join("artwork-index.json"));
        }
    }

    fn request(&mut self, key: CoverKey, path: Option<&str>, absent: bool) -> Option<&str> {
        if absent {
            self.shown.remove(&key);
            self.remove_hint(key);
            return None;
        }
        // Live paths take priority. The hint can still supply pixels while the live path decodes.
        let hint = self.hints.get(&key).cloned();
        if let Some(path) = path {
            self.wanted.push((key, path.to_owned(), None));
        }
        if let Some(hint) = &hint
            && path != Some(&hint.path)
            && path.is_none_or(|live| !self.ready.contains_key(live))
            && !self.shown.contains_key(&key)
        {
            self.wanted
                .push((key, hint.path.clone(), Some(hint.clone())));
        }
        if let Some(path) = path.filter(|path| self.ready.contains_key(*path)) {
            return Some(self.bind(key, path));
        }
        if let Some(hint) = hint.filter(|hint| self.ready.contains_key(&hint.path))
            && !self.shown.contains_key(&key)
        {
            return Some(self.bind(key, &hint.path));
        }
        self.shown.get(&key).map(String::as_str)
    }

    fn bind(&mut self, key: CoverKey, path: &str) -> &str {
        if let Some(hint) = self.ready[path]
            .decoded
            .hint
            .clone()
            .filter(|_| !self.stale.contains(path))
            && self
                .hints
                .get(&key)
                .is_none_or(|old| old.path != hint.path || old.fingerprint != hint.fingerprint)
        {
            self.remove_hint(key);
            if self.order.len() == HINTS {
                self.hints.remove(&self.order.remove(0));
            }
            self.order.push(key);
            self.hints.insert(key, hint);
            self.dirtied = true;
        }
        self.shown
            .entry(key)
            .and_modify(|old| {
                if old != path {
                    *old = path.to_owned();
                }
            })
            .or_insert_with(|| path.to_owned())
    }

    fn remove_hint(&mut self, key: CoverKey) {
        if self.hints.remove(&key).is_some() {
            self.order.retain(|entry| *entry != key);
            self.dirtied = true;
        }
    }

    pub(crate) fn release_textures(&mut self) {
        for cover in self.ready.values_mut() {
            cover.texture = None;
        }
    }

    pub(super) fn new_connection(&mut self, connection: Option<u64>) {
        if self.connection != connection {
            self.connection = connection;
            self.generation = self.generation.wrapping_add(1);
            self.shown.clear();
            self.ready.clear();
            self.failed.clear();
            self.stale.clear();
            self.wanted.clear();
        }
    }

    pub(super) fn file_ready(&mut self, path: &str) {
        self.failed.remove(path);
    }

    pub(super) fn evicted(&mut self, path: &str) {
        self.failed.remove(path);
        if self.ready.contains_key(path) {
            self.stale.insert(path.to_owned());
        }
        self.hints.retain(|_, hint| hint.path != path);
        self.order.retain(|key| self.hints.contains_key(key));
        self.dirtied = true;
    }

    pub(crate) fn clear(&mut self, chat: Option<i64>) {
        self.generation = self.generation.wrapping_add(1);
        self.failed.clear();
        self.wanted.clear();
        let selected = |key: &CoverKey| chat.is_none_or(|chat| chat == key.chat());
        let removed: HashSet<_> = self
            .shown
            .iter()
            .filter(|(key, _)| selected(key))
            .map(|(_, path)| path.clone())
            .collect();
        self.shown.retain(|key, _| !selected(key));
        self.hints.retain(|key, _| !selected(key));
        self.order.retain(|key| self.hints.contains_key(key));
        self.ready.retain(|path, _| {
            !removed.contains(path) || self.shown.values().any(|shown| shown == path)
        });
        if chat.is_none() {
            self.ready.clear();
        }
        self.stale.retain(|path| self.ready.contains_key(path));
        self.dirtied = true;
        self.save();
    }

    pub(super) fn complete(
        &mut self,
        generation: u64,
        path: String,
        result: Result<DecodedCover, CoverMiss>,
    ) {
        self.pending.remove(&path);
        if self.speculative.as_deref() == Some(&path) {
            self.speculative = None;
        }
        if generation != self.generation {
            return;
        }
        match result {
            Ok(decoded) => {
                self.stale.remove(&path);
                self.ready.insert(
                    path,
                    Cover {
                        decoded,
                        texture: None,
                        used: Instant::now(),
                    },
                );
                self.trim();
            }
            Err(CoverMiss::Interrupted) => {}
            Err(error) => {
                self.evicted(&path);
                if self.failed.len() >= HINTS {
                    self.failed.clear();
                }
                self.failed.insert(path, error);
            }
        }
    }
}

impl DesktopApp {
    pub(crate) fn cover_texture(
        &self,
        ctx: &egui::Context,
        key: CoverKey,
        path: Option<&str>,
        absent: bool,
    ) -> Option<egui::load::SizedTexture> {
        let mut covers = self.covers.borrow_mut();
        let path = covers.request(key, path, absent)?.to_owned();
        if !covers.ready.contains_key(&path) {
            return None;
        }
        covers.painted.insert(path.clone());
        let cover = covers.ready.get_mut(&path)?;
        cover.used = Instant::now();
        let texture = cover.texture.get_or_insert_with(|| {
            ctx.load_texture(
                "cover",
                cover.decoded.pixels.clone(),
                egui::TextureOptions::LINEAR,
            )
        });
        Some(egui::load::SizedTexture::from_handle(texture))
    }

    pub(crate) fn track_cover(
        &self,
        ctx: &egui::Context,
        track: &crate::Track,
    ) -> Option<egui::load::SizedTexture> {
        let (key, path, absent) = self.track_image(track);
        self.cover_texture(ctx, key, path, absent)
    }

    fn track_image<'a>(&self, track: &'a crate::Track) -> (CoverKey, Option<&'a str>, bool) {
        (
            CoverKey::Track(track.id()),
            track.image_path.as_deref(),
            (track.file != 0 && track.image_file <= 0 && track.image_path.is_none())
                || (track.file == 0 && self.state.library().source_changed(track.id())),
        )
    }

    pub(super) fn warm_track_image(&self, track: &crate::Track) {
        let (key, path, absent) = self.track_image(track);
        self.warm_cover(key, path, absent);
    }

    pub(super) fn warm_chat_image(&self, chat: i64) {
        let art = self.state.library().playlist_artwork(chat);
        self.warm_cover(CoverKey::Chat(chat), art.path.as_deref(), false);
    }

    pub(super) fn warm_cover(&self, key: CoverKey, path: Option<&str>, absent: bool) {
        self.covers.borrow_mut().request(key, path, absent);
    }

    pub(crate) fn chat_cover(
        &self,
        ctx: &egui::Context,
        chat: i64,
    ) -> Option<egui::load::SizedTexture> {
        let art = self.state.library().playlist_artwork(chat);
        self.cover_texture(
            ctx,
            CoverKey::Chat(chat),
            art.path.as_deref(),
            self.state.library().knows_playlist_artwork(chat)
                && art.file <= 0
                && art.path.is_none(),
        )
    }

    pub(super) fn pump_cover_decodes(&self, visible: usize) {
        let mut covers = self.covers.borrow_mut();
        let wanted = std::mem::take(&mut covers.wanted);
        let generation = covers.generation;
        covers.trim();
        if covers.shown.len() > HINTS {
            let wanted_keys: HashSet<_> = wanted.iter().map(|(key, _, _)| *key).collect();
            covers.shown.retain(|key, _| wanted_keys.contains(key));
        }
        for (index, (key, path, hint)) in wanted.into_iter().enumerate() {
            let edge = match key {
                CoverKey::Chat(_) => COVER_EDGE,
                CoverKey::Track(_) => covers.track_edge.max(16),
            };
            if covers
                .ready
                .get(&path)
                .is_some_and(|cover| cover.decoded.detail >= edge)
                && !covers.stale.contains(&path)
            {
                if hint.is_none() || !covers.shown.contains_key(&key) {
                    covers.bind(key, &path);
                }
                continue;
            }
            let speculative = index >= visible;
            if covers.pending.len() >= DECODES
                || (speculative && covers.speculative.is_some())
                || covers.failed.contains_key(&path)
                || !covers.pending.insert(path.clone())
            {
                continue;
            }
            if speculative {
                covers.speculative = Some(path.clone());
            }
            let root = covers.root.clone();
            let failed = path.clone();
            self.async_event(
                JobClass::Background,
                generation,
                async move {
                    let work_path = path.clone();
                    let result = tokio::task::spawn_blocking(move || {
                        decode(&work_path, root.as_deref(), hint.as_ref(), edge).ok_or_else(|| {
                            if Path::new(&work_path).is_file() {
                                CoverMiss::Invalid
                            } else {
                                CoverMiss::Missing
                            }
                        })
                    })
                    .await
                    .unwrap_or(Err(CoverMiss::Interrupted));
                    Event::CoverDecoded(generation, path, result)
                },
                move |_| {
                    Event::CoverDecoded(generation, failed.clone(), Err(CoverMiss::Interrupted))
                },
            );
        }
    }

    pub(super) fn cover_needs_file(&self, path: &str) -> bool {
        self.covers.borrow().failed.get(path) == Some(&CoverMiss::Missing)
    }
}

fn decode(path: &str, root: Option<&Path>, hint: Option<&Hint>, edge: u32) -> Option<DecodedCover> {
    let local = |root: &Path| {
        let cache = root.join("cache").canonicalize().ok()?;
        let path = Path::new(path).canonicalize().ok()?;
        path.starts_with(cache).then_some(path)
    };
    let verified = root.and_then(local);
    if hint.is_some() && verified.is_none() {
        return None;
    }
    let file = std::fs::File::open(verified.as_deref().unwrap_or_else(|| Path::new(path))).ok()?;
    let fingerprint = Fingerprint::of(&file.metadata().ok()?)?;
    if fingerprint.size > 8 * 1024 * 1024
        || hint.is_some_and(|hint| fingerprint != hint.fingerprint)
    {
        return None;
    }
    let mut reader = image::ImageReader::new(BufReader::new(file))
        .with_guessed_format()
        .ok()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(4096);
    limits.max_image_height = Some(4096);
    limits.max_alloc = Some(32 * 1024 * 1024);
    reader.limits(limits);
    let image = reader.decode().ok()?;
    let (image, detail) = if image.width().max(image.height()) > edge {
        (image.thumbnail(edge, edge), edge)
    } else {
        // The entire source is already available at its native resolution.
        (image, COVER_EDGE)
    };
    let pixels = image.into_rgba8();
    Some(DecodedCover {
        detail,
        pixels: egui::ColorImage::from_rgba_unmultiplied(
            [pixels.width() as usize, pixels.height() as usize],
            pixels.as_raw(),
        ),
        hint: verified.map(|_| Hint {
            path: path.to_owned(),
            fingerprint,
        }),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_cover_hints_survive_restart_and_reject_changed_files() {
        let profile = tempfile::tempdir().unwrap();
        let cache = profile.path().join("cache");
        std::fs::create_dir(&cache).unwrap();
        let path = cache.join("telegram-photo");
        let image = image::RgbImage::from_pixel(4, 4, image::Rgb([12, 34, 56]));
        image
            .save_with_format(&path, image::ImageFormat::Png)
            .unwrap();
        let path = path.to_str().unwrap();
        let key = CoverKey::Chat(42);
        let mut covers = Covers::open(profile.path(), false);
        let decoded = decode(path, Some(profile.path()), None, COVER_EDGE).unwrap();
        covers.complete(0, path.to_owned(), Ok(decoded));
        assert_eq!(covers.request(key, Some(path), false), Some(path));
        covers.save();

        let mut reopened = Covers::open(profile.path(), false);
        assert!(reopened.request(key, None, false).is_none());
        let (_, path, hint) = reopened.wanted.pop().unwrap();
        let hint = hint.unwrap();
        let decoded = decode(&path, Some(profile.path()), Some(&hint), COVER_EDGE).unwrap();
        assert_eq!(decoded.pixels.size, [4, 4]);
        std::fs::write(&path, b"changed").unwrap();
        assert!(decode(&path, Some(profile.path()), Some(&hint), COVER_EDGE).is_none());
        reopened.clear(Some(42));
        assert!(Covers::open(profile.path(), false).hints.is_empty());
    }

    #[test]
    fn track_covers_match_display_scale_and_reuse_small_sources() {
        let file = tempfile::NamedTempFile::new().unwrap();
        let path = file.path().to_str().unwrap();
        let image = image::RgbImage::from_pixel(120, 60, image::Rgb([12, 34, 56]));
        image
            .save_with_format(path, image::ImageFormat::Png)
            .unwrap();
        let mut covers = Covers::default();
        covers.begin_frame(1.);
        let small = decode(path, None, None, covers.track_edge).unwrap();
        assert_eq!(small.pixels.size, [48, 24]);
        covers.begin_frame(2.);
        assert!(small.detail < covers.track_edge);
        let large = decode(path, None, None, covers.track_edge).unwrap();
        assert_eq!(large.pixels.size, [96, 48]);
        covers.begin_frame(3.);
        let native = decode(path, None, None, covers.track_edge).unwrap();
        assert_eq!(native.pixels.size, [120, 60]);
        assert_eq!(native.detail, COVER_EDGE);
    }

    #[test]
    fn cover_budget_evicts_older_images_before_painted_ones() {
        let mut covers = Covers::default();
        let image = || DecodedCover {
            detail: COVER_EDGE,
            pixels: egui::ColorImage::filled([160, 160], egui::Color32::WHITE),
            hint: None,
        };
        let ctx = egui::Context::default();
        covers.complete(0, "visible".into(), Ok(image()));
        let cover = covers.ready.get_mut("visible").unwrap();
        cover.texture = Some(ctx.load_texture(
            "cover",
            cover.decoded.pixels.clone(),
            egui::TextureOptions::LINEAR,
        ));
        covers.painted.insert("visible".into());
        covers.bind(CoverKey::Chat(1), "visible");
        for i in 0..200 {
            covers.complete(0, i.to_string(), Ok(image()));
        }
        assert!(covers.ready.values().map(Cover::bytes).sum::<usize>() <= COVER_BYTES);
        assert!(covers.ready.contains_key("visible"));
        assert!(!covers.ready.contains_key("0"));
        assert_eq!(covers.shown[&CoverKey::Chat(1)], "visible");
    }

    #[test]
    fn shown_cover_survives_eviction_until_its_replacement_is_ready() {
        let key = CoverKey::Chat(42);
        let mut covers = Covers::default();
        let decoded = || DecodedCover {
            detail: COVER_EDGE,
            pixels: egui::ColorImage::filled([1, 1], egui::Color32::WHITE),
            hint: None,
        };
        covers.complete(0, "old".into(), Ok(decoded()));
        assert_eq!(covers.request(key, Some("old"), false), Some("old"));
        covers.evicted("old");
        assert_eq!(covers.request(key, Some("new"), false), Some("old"));
        covers.complete(0, "new".into(), Ok(decoded()));
        assert_eq!(covers.request(key, Some("new"), false), Some("new"));
        assert_eq!(covers.request(key, None, true), None);
    }
}

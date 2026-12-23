//! Affiches et portraits : décodés à la bonne taille en arrière-plan, gardés tant qu'ils servent.
use eframe::egui::{ColorImage, Context, TextureHandle, TextureOptions};
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Condvar, Mutex};

type Key = (PathBuf, u32);
enum Slot { Waiting, Missing, Ready(TextureHandle) }

struct Inner {
    ctx: Context,
    slots: Mutex<HashMap<Key, (Slot, u64)>>,
    queue: Mutex<Vec<Key>>,
    bell: Condvar,
}
#[derive(Clone)]
pub struct Images(Arc<Inner>);

/// Mémoire vidéo : au-delà, les images les plus anciennes sont rendues.
const KEEP: usize = 180;

impl Images {
    pub fn new(ctx: &Context) -> Images {
        let me = Images(Arc::new(Inner { ctx: ctx.clone(), slots: Default::default(), queue: Default::default(), bell: Condvar::new() }));
        for _ in 0..3 {
            let i = me.0.clone();
            std::thread::spawn(move || loop {
                let mut q = i.queue.lock().unwrap();
                while q.is_empty() { q = i.bell.wait(q).unwrap() }
                let key = q.pop().unwrap();          // la dernière demandée est celle qu'on regarde
                drop(q);
                let slot = read(&key.0, key.1).map_or(Slot::Missing, |c| Slot::Ready(i.ctx.load_texture(key.0.to_string_lossy(), c, TextureOptions::LINEAR)));
                if let Some(s) = i.slots.lock().unwrap().get_mut(&key) { s.0 = slot }
                i.ctx.request_repaint();
            });
        }
        me
    }

    /// La texture si elle est prête ; sinon elle est mise en route. `height` en pixels d'écran.
    pub fn get(&self, path: &Path, height: f32, frame: u64) -> Option<TextureHandle> {
        let size = [330, 660, 1080, 2160].into_iter().find(|s| height <= *s as f32 * 1.1).unwrap_or(2160);
        let key = (path.to_path_buf(), size);
        let mut slots = self.0.slots.lock().unwrap();
        if let Some((slot, used)) = slots.get_mut(&key) {
            *used = frame;
            return if let Slot::Ready(t) = slot { Some(t.clone()) } else { None };
        }
        slots.insert(key.clone(), (Slot::Waiting, frame));
        drop(slots);
        self.0.queue.lock().unwrap().push(key);
        self.0.bell.notify_one();
        None
    }

    pub fn tidy(&self, frame: u64) {
        let mut slots = self.0.slots.lock().unwrap();
        if slots.len() <= KEEP { return }
        let mut ages: Vec<u64> = slots.values().map(|s| s.1).collect();
        ages.sort_unstable();
        let limit = ages[slots.len() - KEEP].min(frame.saturating_sub(2));
        slots.retain(|_, (s, used)| *used >= limit || matches!(s, Slot::Waiting));
    }
}

fn read(path: &Path, height: u32) -> Option<ColorImage> {
    let img = image::ImageReader::open(path).ok()?.with_guessed_format().ok()?.decode().ok()?;
    let img = if img.height() > height {
        img.resize(u32::MAX / 4, height, image::imageops::FilterType::CatmullRom)
    } else { img };
    let rgb = img.into_rgb8();
    Some(ColorImage::from_rgb([rgb.width() as usize, rgb.height() as usize], rgb.as_raw()))
}

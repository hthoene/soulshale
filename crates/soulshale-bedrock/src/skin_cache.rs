//! The Java skins and capes of all sessions, loaded once each in the background.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use rustc_hash::FxHashMap;
use soulshale_platform::time::{Duration, Instant};
use tokio::sync::mpsc::Sender;

use crate::session::Event;
use crate::skin::{Cape, CapeTexture, Skin, Texture};

/// Images loaded at the same time, of each kind.
const LOADS: usize = 4;
/// Time a load holds one of the [`LOADS`] slots at least.
const LOAD_SLOT: Duration = Duration::from_millis(200);
/// Failed loads are retried after this time.
const RETRY: Duration = Duration::from_secs(600);
/// Loads waiting or running at most (the default skins always load).
const MAX_QUEUED: usize = 256;

/// An image of the texture server.
pub(crate) trait Image: Sized + Send + Sync + 'static {
    type Key: Clone + Eq + std::hash::Hash + Send + Sync + 'static;
    /// Images kept.
    const MAX_KEPT: usize;

    /// Loads the image (blocking).
    fn fetch(key: &Self::Key) -> Option<Self>;

    /// What a waiting session hears of a finished load.
    fn event(key: &Self::Key, image: Option<&Arc<Self>>) -> Event;

    /// Loads even when too many others wait.
    fn always(_key: &Self::Key) -> bool {
        false
    }
}

impl Image for Skin {
    type Key = Texture;
    const MAX_KEPT: usize = 4096;

    fn fetch(key: &Texture) -> Option<Self> {
        crate::skin::fetch_java(key)
    }

    fn event(key: &Texture, image: Option<&Arc<Self>>) -> Event {
        Event::Skin(key.clone(), image.cloned())
    }

    fn always(key: &Texture) -> bool {
        key.is_default()
    }
}

impl Image for Cape {
    type Key = CapeTexture;
    /// Many players share the few capes there are (8 KiB each).
    const MAX_KEPT: usize = 512;

    fn fetch(key: &CapeTexture) -> Option<Self> {
        crate::skin::fetch_cape(key)
    }

    fn event(key: &CapeTexture, _image: Option<&Arc<Self>>) -> Event {
        Event::Cape(key.clone())
    }
}

pub(crate) type SkinCache = ImageCache<Skin>;
/// Apart from the skins, so that capes never take their places in the queue.
pub(crate) type CapeCache = ImageCache<Cape>;

#[derive(Debug)]
enum State<I> {
    /// Being loaded; these sessions hear of the result.
    Loading(Vec<Sender<Event>>),
    /// The load failed at this time.
    Failed(Instant),
    Loaded(Arc<I>),
}

/// What the cache knows of an image.
#[derive(Debug)]
pub(crate) enum Lookup<I> {
    Loaded(Arc<I>),
    /// The session gets the [`Image::event`] with the result.
    Loading,
    /// Failed a short while ago, or too many loads wait.
    Failed,
}

pub(crate) struct ImageCache<I: Image> {
    images: Mutex<FxHashMap<I::Key, State<I>>>,
    slots: tokio::sync::Semaphore,
    /// Loads waiting or running.
    queued: AtomicUsize,
}

impl<I: Image> Default for ImageCache<I> {
    fn default() -> Self {
        Self {
            images: Mutex::default(),
            slots: tokio::sync::Semaphore::new(LOADS),
            queued: AtomicUsize::new(0),
        }
    }
}

impl<I: Image> ImageCache<I> {
    /// The image if it is loaded.
    pub(crate) fn loaded(&self, texture: &I::Key) -> Option<Arc<I>> {
        match self.images.lock().ok()?.get(texture)? {
            State::Loaded(image) => Some(Arc::clone(image)),
            _ => None,
        }
    }

    /// The image, or its load in the background with an event to `session` at the end.
    pub(crate) fn get(self: &Arc<Self>, texture: &I::Key, session: &Sender<Event>) -> Lookup<I> {
        if let Some(known) = self.request(texture, session, soulshale_platform::time::now()) {
            return known;
        }
        let cache = Arc::clone(self);
        let texture = texture.clone();
        tokio::spawn(async move {
            // A few loads at a time, each holding its slot for a while: a player who places
            // heads with ever new textures cannot make the server hammer the texture host.
            let permit = cache.slots.acquire().await;
            let started = soulshale_platform::time::now();
            let wanted = texture.clone();
            let image = tokio::task::spawn_blocking(move || I::fetch(&wanted))
                .await
                .ok()
                .flatten();
            cache.finish(&texture, image.map(Arc::new).as_ref());
            tokio::time::sleep(LOAD_SLOT.saturating_sub(started.elapsed())).await;
            drop(permit);
            cache.queued.fetch_sub(1, Ordering::AcqRel);
        });
        Lookup::Loading
    }

    /// What is known of an image; `None`: the caller has to load it (counted in `queued`).
    pub(crate) fn request(
        &self,
        texture: &I::Key,
        session: &Sender<Event>,
        now: Instant,
    ) -> Option<Lookup<I>> {
        let Ok(mut images) = self.images.lock() else {
            return Some(Lookup::Failed);
        };
        match images.get_mut(texture) {
            Some(State::Loaded(image)) => return Some(Lookup::Loaded(Arc::clone(image))),
            Some(State::Loading(waiting)) => {
                if !waiting.iter().any(|w| w.same_channel(session)) {
                    waiting.push(session.clone());
                }
                return Some(Lookup::Loading);
            }
            Some(State::Failed(at)) if now.saturating_duration_since(*at) < RETRY => {
                return Some(Lookup::Failed);
            }
            _ => {}
        }
        if self.queued.load(Ordering::Acquire) >= MAX_QUEUED && !I::always(texture) {
            return Some(Lookup::Failed);
        }
        if images.len() >= I::MAX_KEPT {
            images.retain(|_, s| !matches!(s, State::Failed(_)));
            if images.len() >= I::MAX_KEPT {
                images.retain(|_, s| matches!(s, State::Loading(_)));
            }
        }
        images.insert(texture.clone(), State::Loading(vec![session.clone()]));
        self.queued.fetch_add(1, Ordering::AcqRel);
        None
    }

    /// Stores the result of a load and tells the sessions that wait for it.
    pub(crate) fn finish(&self, texture: &I::Key, image: Option<&Arc<I>>) {
        let state = image.map_or_else(
            || State::Failed(soulshale_platform::time::now()),
            |s| State::Loaded(Arc::clone(s)),
        );
        let before = self
            .images
            .lock()
            .ok()
            .and_then(|mut images| images.insert(texture.clone(), state));
        if let Some(State::Loading(waiting)) = before {
            for session in waiting {
                let _ = session.try_send(I::event(texture, image));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_waiting_session_hears_of_a_load_once() {
        let cache = SkinCache::default();
        let now = soulshale_platform::time::now();
        let texture = Texture::default_of(0);
        let (a, mut a_rx) = tokio::sync::mpsc::channel(4);
        let (b, mut b_rx) = tokio::sync::mpsc::channel(4);
        assert!(cache.request(&texture, &a, now).is_none(), "a loads it");
        for session in [&a, &b, &b] {
            let known = cache.request(&texture, session, now);
            assert!(matches!(known, Some(Lookup::Loading)));
        }
        cache.finish(&texture, Some(&Arc::new(Skin::plain())));
        for rx in [&mut a_rx, &mut b_rx] {
            assert!(matches!(rx.try_recv(), Ok(Event::Skin(t, Some(_))) if t == texture));
            assert!(rx.try_recv().is_err());
        }
        assert!(cache.loaded(&texture).is_some());

        // Without the texture server the sessions hear that too, and nobody asks again soon.
        let other = Texture::default_of(1);
        assert!(cache.request(&other, &a, now).is_none());
        cache.finish(&other, None);
        assert!(matches!(a_rx.try_recv(), Ok(Event::Skin(t, None)) if t == other));
        let now = soulshale_platform::time::now();
        let known = cache.request(&other, &a, now);
        assert!(matches!(known, Some(Lookup::Failed)));
        assert!(cache.request(&other, &a, now + RETRY).is_none());
    }
}

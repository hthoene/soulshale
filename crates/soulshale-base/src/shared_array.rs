//! A shared copy-on-write value with its count in an allocation of its own.
//!
//! An [`Arc`](std::sync::Arc) puts 16 bytes of counts before the value. For arrays of a power of
//! two that is the worst size there is: an allocator hands out the next size class (2560 bytes for
//! a light layer of 2048, 10 KiB for a section of 8 KiB), a fifth of the memory unused. Here the
//! value fills its size class exactly, and a read goes straight to it, as with an `Arc`.

use std::ops::Deref;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicUsize, Ordering, fence};

/// More owners than this is a leak in a loop: the process ends, as with an `Arc`.
const MAX_OWNERS: usize = isize::MAX.cast_unsigned();

/// Shared ownership of a `T`, copied on write ([`Self::make_mut`]). Without weak references.
pub struct SharedArray<T> {
    value: NonNull<T>,
    owners: NonNull<AtomicUsize>,
}

// SAFETY: as `Arc`: an owner may read the value from any thread (`T: Sync`), and the last one
// drops it on its own (`T: Send`); the count is atomic.
unsafe impl<T: Send + Sync> Send for SharedArray<T> {}
// SAFETY: see above; a shared reference gives a shared value and a further owner.
unsafe impl<T: Send + Sync> Sync for SharedArray<T> {}

impl<T> SharedArray<T> {
    /// `value` with one owner.
    #[inline]
    pub fn new(value: T) -> Self {
        Self {
            value: NonNull::from(Box::leak(Box::new(value))),
            owners: NonNull::from(Box::leak(Box::new(AtomicUsize::new(1)))),
        }
    }

    #[inline]
    fn count(&self) -> &AtomicUsize {
        // SAFETY: allocated in `new` and freed only by the last owner; `self` is one.
        unsafe { self.owners.as_ref() }
    }

    /// Whether both own the same allocation.
    #[inline]
    pub fn ptr_eq(a: &Self, b: &Self) -> bool {
        a.value == b.value
    }

    /// Whether nothing else owns the value now.
    #[inline]
    pub fn is_unique(this: &Self) -> bool {
        // Acquire: what earlier owners did with the value happened before they let go of it.
        this.count().load(Ordering::Acquire) == 1
    }

    /// The value for writing, if nothing else owns it.
    #[inline]
    pub fn get_mut(this: &mut Self) -> Option<&mut T> {
        if !Self::is_unique(this) {
            return None;
        }
        // SAFETY: `this` is the only owner, borrowed mutably: nobody can read the value or become
        // an owner while the reference lives.
        Some(unsafe { this.value.as_mut() })
    }
}

impl<T: Clone> SharedArray<T> {
    /// The value for writing, copied first if something else owns it too.
    #[inline]
    pub fn make_mut(this: &mut Self) -> &mut T {
        if !Self::is_unique(this) {
            *this = Self::new(T::clone(this));
        }
        // SAFETY: as in `get_mut`: `this` is the only owner now.
        unsafe { this.value.as_mut() }
    }
}

impl<T> Clone for SharedArray<T> {
    #[inline]
    fn clone(&self) -> Self {
        // Relaxed: a new owner comes from one that keeps the value alive.
        if self.count().fetch_add(1, Ordering::Relaxed) > MAX_OWNERS {
            soulshale_platform::process::abort();
        }
        Self { ..*self }
    }
}

impl<T> Drop for SharedArray<T> {
    #[inline]
    fn drop(&mut self) {
        if self.count().fetch_sub(1, Ordering::Release) != 1 {
            return;
        }
        // What the other owners did with the value happens before it is freed.
        fence(Ordering::Acquire);
        // SAFETY: both come from `Box::leak` in `new`, and the last owner frees them once.
        unsafe {
            drop(Box::from_raw(self.value.as_ptr()));
            drop(Box::from_raw(self.owners.as_ptr()));
        }
    }
}

impl<T> Deref for SharedArray<T> {
    type Target = T;

    #[inline]
    fn deref(&self) -> &T {
        // SAFETY: the value lives as long as an owner does; it is written only through the only
        // owner, borrowed mutably.
        unsafe { self.value.as_ref() }
    }
}

impl<T: PartialEq> PartialEq for SharedArray<T> {
    #[inline]
    fn eq(&self, other: &Self) -> bool {
        **self == **other
    }
}

impl<T: Eq> Eq for SharedArray<T> {}

impl<T: std::fmt::Debug> std::fmt::Debug for SharedArray<T> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        (**self).fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn copies_on_write_and_frees_once() {
        let live = std::sync::Arc::new(());
        let mut a = SharedArray::new((1, std::sync::Arc::clone(&live)));
        let b = a.clone();
        assert!(SharedArray::ptr_eq(&a, &b) && SharedArray::get_mut(&mut a).is_none());
        SharedArray::make_mut(&mut a).0 = 2;
        assert_eq!((a.0, b.0), (2, 1));
        assert!(SharedArray::is_unique(&a) && SharedArray::is_unique(&b));
        assert_eq!(std::sync::Arc::strong_count(&live), 3);
        drop((a, b));
        assert_eq!(std::sync::Arc::strong_count(&live), 1);
    }

    #[test]
    fn owners_on_many_threads() {
        let shared = SharedArray::new([7u8; 2048]);
        std::thread::scope(|scope| {
            for i in 0..4 {
                let mut own = shared.clone();
                scope.spawn(move || {
                    for _ in 0..200 {
                        let copy = own.clone();
                        let next = own[i].wrapping_add(1);
                        SharedArray::make_mut(&mut own)[i] = next;
                        assert_eq!(copy[2047], 7);
                    }
                    assert_eq!(own[i], 7u8.wrapping_add(200));
                });
            }
        });
        assert!(SharedArray::is_unique(&shared) && *shared == [7; 2048]);
    }
}

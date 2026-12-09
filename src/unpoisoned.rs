//! Locks that keep working after a thread panicked while holding them.

use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Takes a lock even when it is poisoned. A panic while the lock was held
/// leaves the data as that thread last wrote it, and the panic itself is the
/// report: [`crate::app_log::log_panics`] writes it to `app.log`.
pub(crate) trait Unpoisoned<T> {
    fn lock_unpoisoned(&self) -> MutexGuard<'_, T>;
    fn get_mut_unpoisoned(&mut self) -> &mut T;
}

impl<T> Unpoisoned<T> for Mutex<T> {
    fn lock_unpoisoned(&self) -> MutexGuard<'_, T> {
        #[expect(
            clippy::disallowed_methods,
            reason = "a poisoned lock still guards the data the panicking thread left"
        )]
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
    fn get_mut_unpoisoned(&mut self) -> &mut T {
        #[expect(
            clippy::disallowed_methods,
            reason = "a poisoned lock still guards the data the panicking thread left"
        )]
        self.get_mut().unwrap_or_else(PoisonError::into_inner)
    }
}

/// [`Unpoisoned`] for both halves of an `RwLock`.
pub(crate) trait RwUnpoisoned<T> {
    fn read_unpoisoned(&self) -> RwLockReadGuard<'_, T>;
    fn write_unpoisoned(&self) -> RwLockWriteGuard<'_, T>;
}

impl<T> RwUnpoisoned<T> for RwLock<T> {
    fn read_unpoisoned(&self) -> RwLockReadGuard<'_, T> {
        #[expect(
            clippy::disallowed_methods,
            reason = "a poisoned lock still guards the data the panicking thread left"
        )]
        self.read().unwrap_or_else(PoisonError::into_inner)
    }
    fn write_unpoisoned(&self) -> RwLockWriteGuard<'_, T> {
        #[expect(
            clippy::disallowed_methods,
            reason = "a poisoned lock still guards the data the panicking thread left"
        )]
        self.write().unwrap_or_else(PoisonError::into_inner)
    }
}

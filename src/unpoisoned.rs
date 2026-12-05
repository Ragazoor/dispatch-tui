//! Locks that keep working after a thread panicked while holding them.

use std::sync::{Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard};

/// Takes a lock even when it is poisoned. A panic while the lock was held
/// leaves the data as that thread last wrote it, and the panic itself is the
/// report.
pub(crate) trait Unpoisoned<T> {
    fn lock_unpoisoned(&self) -> MutexGuard<'_, T>;
    fn get_mut_unpoisoned(&mut self) -> &mut T;
}

impl<T> Unpoisoned<T> for Mutex<T> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a poisoned lock still guards the data the panicking thread left"
    )]
    fn lock_unpoisoned(&self) -> MutexGuard<'_, T> {
        self.lock().unwrap_or_else(PoisonError::into_inner)
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a poisoned lock still guards the data the panicking thread left"
    )]
    fn get_mut_unpoisoned(&mut self) -> &mut T {
        self.get_mut().unwrap_or_else(PoisonError::into_inner)
    }
}

/// [`Unpoisoned`] for both halves of an `RwLock`.
pub(crate) trait RwUnpoisoned<T> {
    fn read_unpoisoned(&self) -> RwLockReadGuard<'_, T>;
    fn write_unpoisoned(&self) -> RwLockWriteGuard<'_, T>;
}

impl<T> RwUnpoisoned<T> for RwLock<T> {
    #[allow(
        clippy::disallowed_methods,
        reason = "a poisoned lock still guards the data the panicking thread left"
    )]
    fn read_unpoisoned(&self) -> RwLockReadGuard<'_, T> {
        self.read().unwrap_or_else(PoisonError::into_inner)
    }
    #[allow(
        clippy::disallowed_methods,
        reason = "a poisoned lock still guards the data the panicking thread left"
    )]
    fn write_unpoisoned(&self) -> RwLockWriteGuard<'_, T> {
        self.write().unwrap_or_else(PoisonError::into_inner)
    }
}

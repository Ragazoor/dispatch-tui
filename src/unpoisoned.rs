//! Locks that keep working after a thread panicked while holding them.

use std::sync::{
    LockResult, Mutex, MutexGuard, PoisonError, RwLock, RwLockReadGuard, RwLockWriteGuard,
};

/// Takes a lock even when it is poisoned. A panic while the lock was held
/// leaves the data as that thread last wrote it, and the panic itself is the
/// report: [`crate::app_log::log_panics`] writes it to `app.log`.
pub(crate) trait Unpoisoned<T> {
    fn lock_unpoisoned(&self) -> MutexGuard<'_, T>;
    fn get_mut_unpoisoned(&mut self) -> &mut T;
}

impl<T> Unpoisoned<T> for Mutex<T> {
    fn lock_unpoisoned(&self) -> MutexGuard<'_, T> {
        recover(self.lock())
    }
    fn get_mut_unpoisoned(&mut self) -> &mut T {
        recover(self.get_mut())
    }
}

/// [`Unpoisoned`] for both halves of an `RwLock`.
pub(crate) trait RwUnpoisoned<T> {
    fn read_unpoisoned(&self) -> RwLockReadGuard<'_, T>;
    fn write_unpoisoned(&self) -> RwLockWriteGuard<'_, T>;
}

impl<T> RwUnpoisoned<T> for RwLock<T> {
    fn read_unpoisoned(&self) -> RwLockReadGuard<'_, T> {
        recover(self.read())
    }
    fn write_unpoisoned(&self) -> RwLockWriteGuard<'_, T> {
        recover(self.write())
    }
}

/// The guard a lock call returned, poisoned or not.
fn recover<G>(result: LockResult<G>) -> G {
    #[expect(
        clippy::disallowed_methods,
        reason = "a poisoned lock still guards the data the panicking thread left"
    )]
    result.unwrap_or_else(PoisonError::into_inner)
}

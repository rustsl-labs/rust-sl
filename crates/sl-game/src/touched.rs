//! A value that tells whether anybody may have changed it, for work that only has to be done again after a change.
use std::ops::{Deref, DerefMut};

#[derive(Debug, Default)]
pub(crate) struct Touched<T> {
    value: T,
    version: u64,
}
impl<T> Touched<T> {
    /// Stays the same for as long as nobody borrows the value to change it.
    pub fn version(&self) -> u64 {
        self.version
    }
}
impl<T> Deref for Touched<T> {
    type Target = T;
    fn deref(&self) -> &T {
        &self.value
    }
}
impl<T> DerefMut for Touched<T> {
    fn deref_mut(&mut self) -> &mut T {
        self.version += 1;
        &mut self.value
    }
}

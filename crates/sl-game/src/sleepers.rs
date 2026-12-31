//! A list of things that mostly stand still. One that has nothing left to do sleeps, which costs nothing, until somebody
//! borrows it to change it.
use std::ops::{Deref, Index, IndexMut};

pub(crate) trait Sleeper: Sized {
    /// Whether an update would leave everything as it is.
    fn rests(&self) -> bool;
    /// The others whose state its update looks at. They wake and sleep together.
    fn kin(_: &[Self], _: usize) -> impl Iterator<Item = usize> + '_ {
        std::iter::empty()
    }
}

pub(crate) struct Sleepers<T> {
    all: Vec<T>,
    awake: Vec<bool>,
}
impl<T> Default for Sleepers<T> {
    fn default() -> Self {
        Self { all: Vec::new(), awake: Vec::new() }
    }
}
impl<T: Sleeper> Sleepers<T> {
    pub fn push(&mut self, item: T) {
        self.all.push(item);
        self.awake.push(true);
    }
    pub fn awake(&self, i: usize) -> bool {
        self.awake[i]
    }
    /// For the update itself, which looks at the end who comes to rest.
    pub fn quiet(&mut self, i: usize) -> &mut T {
        &mut self.all[i]
    }
    /// The end of an update: whoever has nothing left to do falls asleep.
    pub fn sleep(&mut self) {
        for i in 0..self.all.len() {
            if self.awake[i] && self.all[i].rests() && T::kin(&self.all, i).all(|k| self.all[k].rests()) {
                self.awake[i] = false;
            }
        }
    }
}
impl<T> Deref for Sleepers<T> {
    type Target = [T];
    fn deref(&self) -> &[T] {
        &self.all
    }
}
impl<T> Index<usize> for Sleepers<T> {
    type Output = T;
    fn index(&self, i: usize) -> &T {
        &self.all[i]
    }
}
impl<T: Sleeper> IndexMut<usize> for Sleepers<T> {
    fn index_mut(&mut self, i: usize) -> &mut T {
        self.awake[i] = true;
        for k in T::kin(&self.all, i) {
            self.awake[k] = true;
        }
        &mut self.all[i]
    }
}

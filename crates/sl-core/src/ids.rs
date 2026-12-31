//! A map from the small whole numbers of Mirror, the ids of its objects and connections.
//!
//! Looking up an id takes two steps through memory whatever the number of entries, and nearly everything in a frame looks
//! something up. The entries are in the order of their ids, like in a `BTreeMap`, which has the same methods.
use std::marker::PhantomData;

const SHIFT: u32 = 8;
const SIZE: usize = 1 << SHIFT;
/// Every id of an object. A negative one of a connection is a mistake.
const MOST: usize = 1 << 32;

pub trait Id: Copy {
    fn index(self) -> usize;
}
impl Id for u32 {
    fn index(self) -> usize {
        self as usize
    }
}
impl Id for i32 {
    fn index(self) -> usize {
        usize::try_from(self).unwrap_or(usize::MAX)
    }
}

struct Page<K, T> {
    /// A bit for every entry.
    used: [u64; SIZE / 64],
    entries: [Option<(K, T)>; SIZE],
}
pub struct IdMap<K, T> {
    pages: Vec<Option<Box<Page<K, T>>>>,
    length: usize,
    key: PhantomData<K>,
}
impl<K, T> Default for IdMap<K, T> {
    fn default() -> Self {
        Self { pages: Vec::new(), length: 0, key: PhantomData }
    }
}

/// The set bits of the words, from the lowest one on.
fn bits(used: [u64; SIZE / 64]) -> impl DoubleEndedIterator<Item = usize> {
    (0..SIZE / 64).flat_map(move |word| Bits(used[word]).map(move |bit| word * 64 + bit))
}
struct Bits(u64);
impl Iterator for Bits {
    type Item = usize;
    fn next(&mut self) -> Option<usize> {
        let bit = self.0.trailing_zeros();
        (bit < 64).then(|| {
            self.0 &= self.0 - 1;
            bit as usize
        })
    }
}
impl DoubleEndedIterator for Bits {
    fn next_back(&mut self) -> Option<usize> {
        let zeros = self.0.leading_zeros();
        (zeros < 64).then(|| {
            let bit = 63 - zeros;
            self.0 &= !(1 << bit);
            bit as usize
        })
    }
}

impl<K: Id, T> IdMap<K, T> {
    pub fn len(&self) -> usize {
        self.length
    }
    pub fn is_empty(&self) -> bool {
        self.length == 0
    }
    #[inline]
    pub fn get(&self, id: &K) -> Option<&T> {
        let index = id.index();
        let page = self.pages.get(index >> SHIFT)?.as_deref()?;
        page.entries[index & (SIZE - 1)].as_ref().map(|e| &e.1)
    }
    #[inline]
    pub fn get_mut(&mut self, id: &K) -> Option<&mut T> {
        let index = id.index();
        let page = self.pages.get_mut(index >> SHIFT)?.as_deref_mut()?;
        page.entries[index & (SIZE - 1)].as_mut().map(|e| &mut e.1)
    }
    pub fn contains_key(&self, id: &K) -> bool {
        self.get(id).is_some()
    }
    pub fn insert(&mut self, id: K, value: T) -> Option<T> {
        let index = id.index();
        assert!(index < MOST, "id out of range");
        let number = index >> SHIFT;
        if number >= self.pages.len() {
            self.pages.resize_with(number + 1, || None);
        }
        let page = self.pages[number].get_or_insert_with(|| {
            // Built where it stays. A page of connections is larger than what fits on the stack of some thread.
            let mut page = Box::<Page<K, T>>::new_uninit();
            // SAFETY: every field and entry is written before the page counts as initialized.
            unsafe {
                let p = page.as_mut_ptr();
                (&raw mut (*p).used).write([0; SIZE / 64]);
                let entries = (&raw mut (*p).entries).cast::<Option<(K, T)>>();
                (0..SIZE).for_each(|i| entries.add(i).write(None));
                page.assume_init()
            }
        });
        let slot = index & (SIZE - 1);
        page.used[slot / 64] |= 1 << (slot % 64);
        let old = page.entries[slot].replace((id, value)).map(|e| e.1);
        self.length += usize::from(old.is_none());
        old
    }
    pub fn remove(&mut self, id: &K) -> Option<T> {
        let index = id.index();
        let page = self.pages.get_mut(index >> SHIFT)?.as_deref_mut()?;
        let slot = index & (SIZE - 1);
        let old = page.entries[slot].take()?;
        page.used[slot / 64] &= !(1 << (slot % 64));
        self.length -= 1;
        // The ids of objects only go up while a server runs, for weeks. Pages behind them would never be used again.
        if page.used == [0; SIZE / 64] && index >> SHIFT != 0 {
            self.pages[index >> SHIFT] = None;
        }
        Some(old.1)
    }
    pub fn clear(&mut self) {
        self.pages.clear();
        self.length = 0;
    }
    pub fn iter(&self) -> impl DoubleEndedIterator<Item = (&K, &T)> {
        self.pages.iter().flatten().flat_map(|p| bits(p.used).filter_map(|i| p.entries[i].as_ref()).map(|e| (&e.0, &e.1)))
    }
    pub fn keys(&self) -> impl DoubleEndedIterator<Item = &K> {
        self.iter().map(|e| e.0)
    }
    pub fn values(&self) -> impl DoubleEndedIterator<Item = &T> {
        self.iter().map(|e| e.1)
    }
    pub fn values_mut(&mut self) -> impl Iterator<Item = &mut T> {
        // Pages are few and mostly full, so looking at every entry is no loss.
        self.pages.iter_mut().flatten().flat_map(|p| p.entries.iter_mut().flatten()).map(|e| &mut e.1)
    }
}
impl<K: Id, T> std::ops::Index<&K> for IdMap<K, T> {
    type Output = T;
    fn index(&self, id: &K) -> &T {
        self.get(id).expect("no entry with this id")
    }
}
impl<'a, K: Id, T> IntoIterator for &'a IdMap<K, T> {
    type Item = (&'a K, &'a T);
    type IntoIter = Box<dyn Iterator<Item = Self::Item> + 'a>;
    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.iter())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{Rng, SeedableRng};
    use std::collections::BTreeMap;

    #[test]
    fn it_holds_the_same_as_a_btree_map() {
        let mut rng = rand::rngs::StdRng::seed_from_u64(1);
        let (mut ids, mut tree) = (IdMap::default(), BTreeMap::new());
        for step in 0..40_000_u32 {
            // Few ids at the bottom and at the top, like connections and dummies.
            let id = if rng.gen() { rng.gen_range(0..700) } else { rng.gen_range(65_400..65_536) };
            match rng.gen_range(0..5) {
                0 | 1 => assert_eq!(ids.insert(id, vec![step]), tree.insert(id, vec![step])),
                2 => assert_eq!(ids.remove(&id), tree.remove(&id)),
                3 => {
                    if let Some(v) = ids.get_mut(&id) {
                        v.push(step);
                    }
                    if let Some(v) = tree.get_mut(&id) {
                        v.push(step);
                    }
                }
                _ => assert_eq!(ids.get(&id), tree.get(&id)),
            }
            if step % 500 == 0 {
                assert!(ids.iter().eq(tree.iter()) && ids.len() == tree.len());
                assert!(ids.keys().rev().eq(tree.keys().rev()) && ids.values().eq(tree.values()));
                assert!(ids.values_mut().eq(tree.values_mut()));
                assert!((&ids).into_iter().eq(&tree));
            }
        }
        assert!(ids.get(&u32::MAX).is_none() && ids.remove(&u32::MAX).is_none());
        ids.clear();
        assert!(ids.is_empty() && ids.iter().next().is_none());
        // Like the objects of a server that runs for a long time: a few that stay and many that come and go.
        (0..10).for_each(|id| drop(ids.insert(id, vec![id])));
        for id in 10..100_000 {
            ids.insert(id, vec![id]);
            if id >= 300 {
                assert_eq!(ids.remove(&(id - 200)), Some(vec![id - 200]));
            }
        }
        assert!(ids.pages.iter().flatten().count() <= 3 && ids.len() == 300 && ids.get(&99_999).is_some());
        assert!(IdMap::<i32, ()>::default().get(&-1).is_none());
    }
}

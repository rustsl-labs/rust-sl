//! Randomness that does not come from UnityEngine.Random. A test can make it repeatable.
use rand::RngCore;

#[cfg(test)]
thread_local! {
    pub(crate) static SEEDED: std::cell::RefCell<Option<rand::rngs::StdRng>> = const { std::cell::RefCell::new(None) };
}

/// Like `rand::thread_rng`.
pub(crate) struct Chance;
impl RngCore for Chance {
    fn next_u32(&mut self) -> u32 {
        self.next_u64() as u32
    }
    fn next_u64(&mut self) -> u64 {
        #[cfg(test)]
        if let Some(value) = SEEDED.with_borrow_mut(|rng| rng.as_mut().map(RngCore::next_u64)) {
            return value;
        }
        rand::thread_rng().next_u64()
    }
    fn fill_bytes(&mut self, dest: &mut [u8]) {
        rand_core_fill(self, dest)
    }
    fn try_fill_bytes(&mut self, dest: &mut [u8]) -> Result<(), rand::Error> {
        rand_core_fill(self, dest);
        Ok(())
    }
}
fn rand_core_fill(rng: &mut Chance, dest: &mut [u8]) {
    for chunk in dest.chunks_mut(8) {
        let bytes = rng.next_u64().to_le_bytes();
        chunk.copy_from_slice(&bytes[..chunk.len()]);
    }
}
/// The calendar time.
pub(crate) fn utc() -> time::OffsetDateTime {
    #[cfg(test)]
    if SEEDED.with_borrow(|rng| rng.is_some()) {
        return time::OffsetDateTime::from_unix_timestamp(1_800_000_000).unwrap();
    }
    time::OffsetDateTime::now_utc()
}
pub(crate) fn random<T>() -> T
where
    rand::distributions::Standard: rand::distributions::Distribution<T>,
{
    rand::Rng::gen(&mut Chance)
}
